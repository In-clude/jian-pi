use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot, Mutex, RwLock};
use tokio::task::JoinHandle;

use crate::config::{self, AppConfig, GaiaCppConfig};
use crate::runtime::{RuntimeState, CREATE_NO_WINDOW};

pub const AGENT_STATE_EVENT: &str = "agent:state";
pub const GAIACPP_EVENT: &str = "agent:gaiacpp-event";

const DEFAULT_STARTUP_TIMEOUT: Duration = Duration::from_secs(20);
const DEFAULT_APPROVAL_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const DEFAULT_STOP_GRACE: Duration = Duration::from_secs(2);
const DEFAULT_MAX_LINE_BYTES: usize = 8 * 1024 * 1024;
const SIDE_CAR_BIND: &str = "127.0.0.1";
const STDERR_TAIL_LINES: usize = 12;
pub const BUNDLED_GAIACPP_VERSION: &str = "0.28.2";
// 随主程序内置 amd/gaia 官方 v0.28.2 release 的 Windows x64 单文件构建（静态链接，无随附 DLL）；
// 首次使用时解压到数据目录，安装包与绿色版都无需另带文件。
const BUNDLED_GAIACPP: &[u8] = include_bytes!("../resources/gaiacpp.exe");
// 旧版本地补丁构建曾随附这些 DLL；切到官方单文件后清理托管目录里的遗留副本。
const LEGACY_BUNDLED_GAIACPP_DLLS: &[&str] = &["libssl-3-x64.dll", "libcrypto-3-x64.dll", "libz.dll"];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GaiaCppLocation {
    pub program: String,
    pub prefix_args: Vec<String>,
    pub display: String,
    pub version: Option<String>,
    pub expected_version: String,
}

#[derive(Debug, Clone)]
pub struct Limits {
    pub startup_timeout: Duration,
    pub approval_timeout: Duration,
    pub stop_grace: Duration,
    pub max_line_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            startup_timeout: DEFAULT_STARTUP_TIMEOUT,
            approval_timeout: DEFAULT_APPROVAL_TIMEOUT,
            stop_grace: DEFAULT_STOP_GRACE,
            max_line_bytes: DEFAULT_MAX_LINE_BYTES,
        }
    }
}

#[derive(Debug, Clone)]
struct PendingApproval {
    confirm_id: String,
    run_id: String,
    action: String,
    summary: String,
    risk: Option<String>,
    always_scope: Option<String>,
    created_at: Instant,
}

#[derive(Debug, Clone)]
enum QueryKind {
    Chat,
    ModelList,
    ModelSwitch(String),
}

impl QueryKind {
    fn label(&self) -> &'static str {
        match self {
            QueryKind::Chat => "chat",
            QueryKind::ModelList => "model_list",
            QueryKind::ModelSwitch(_) => "model_switch",
        }
    }
}

#[derive(Debug, Clone)]
struct ActiveQuery {
    kind: QueryKind,
    run_id: String,
    aborted: bool,
}

#[derive(Clone)]
struct SidecarConnection {
    base_url: String,
    token: String,
    session_id: String,
    client: reqwest::Client,
}

struct ActiveProxy {
    base_url: String,
    upstream: String,
    #[allow(dead_code)]
    session_id: String,
    shutdown: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl Drop for ActiveProxy {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        self.task.abort();
    }
}

struct Inner {
    child: Option<Child>,
    stdin_tx: Option<mpsc::Sender<String>>,
    sidecar: Option<SidecarConnection>,
    state: RuntimeState,
    detail: String,
    location: Option<GaiaCppLocation>,
    generation: u64,
    active_query: Option<ActiveQuery>,
    pending_approvals: HashMap<String, PendingApproval>,
    stderr_tail: VecDeque<String>,
    proxy: Option<ActiveProxy>,
    search_bridge: Option<crate::websearch::SearchBridge>,
}

pub struct GaiaCppRuntime {
    app: Option<AppHandle>,
    root: PathBuf,
    cfg: Arc<RwLock<AppConfig>>,
    inner: Mutex<Inner>,
    approval_resolution: Mutex<()>,
    limits: Limits,
    #[cfg(test)]
    events: Option<mpsc::UnboundedSender<(String, Value)>>,
    #[cfg(test)]
    key_override: Option<String>,
}

impl GaiaCppRuntime {
    pub fn new(app: AppHandle, root: PathBuf, cfg: Arc<RwLock<AppConfig>>) -> Self {
        Self {
            app: Some(app),
            root,
            cfg,
            inner: Mutex::new(Inner {
                child: None,
                stdin_tx: None,
                sidecar: None,
                state: RuntimeState::Stopped,
                detail: "尚未启动".into(),
                location: None,
                generation: 0,
                active_query: None,
                pending_approvals: HashMap::new(),
                stderr_tail: VecDeque::new(),
                proxy: None,
                search_bridge: None,
            }),
            approval_resolution: Mutex::new(()),
            limits: Limits::default(),
            #[cfg(test)]
            events: None,
            #[cfg(test)]
            key_override: None,
        }
    }

    #[cfg(test)]
    fn new_for_test(
        root: PathBuf,
        cfg: Arc<RwLock<AppConfig>>,
        limits: Limits,
        key_override: Option<String>,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<(String, Value)>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (
            Arc::new(Self {
                app: None,
                root,
                cfg,
                inner: Mutex::new(Inner {
                    child: None,
                    stdin_tx: None,
                    sidecar: None,
                    state: RuntimeState::Stopped,
                    detail: "尚未启动".into(),
                    location: None,
                    generation: 0,
                    active_query: None,
                    pending_approvals: HashMap::new(),
                    stderr_tail: VecDeque::new(),
                    proxy: None,
                    search_bridge: None,
                }),
                approval_resolution: Mutex::new(()),
                limits,
                events: Some(tx),
                key_override,
            }),
            rx,
        )
    }

    fn emit(&self, event: &str, payload: Value) {
        #[cfg(test)]
        if let Some(tx) = &self.events {
            let _ = tx.send((event.to_string(), payload.clone()));
        }
        if let Some(app) = &self.app {
            let _ = app.emit(event, payload);
        }
    }

    fn emit_state(&self, state: &RuntimeState, detail: &str) {
        self.emit(
            AGENT_STATE_EVENT,
            json!({ "state": state, "detail": detail }),
        );
    }

    fn emit_approval_resolved(&self, confirm_id: &str, decision: &str, reason: &str) {
        self.emit(
            GAIACPP_EVENT,
            json!({
                "type": "approval_resolved",
                "confirm_id": confirm_id,
                "decision": decision,
                "reason": reason,
            }),
        );
    }

    pub async fn snapshot(&self) -> Value {
        let effort = self.cfg.read().await.gaiacpp.effort.clone();
        let inner = self.inner.lock().await;
        let mut pending: Vec<Value> = inner
            .pending_approvals
            .values()
            .map(|p| {
                json!({
                    "confirm_id": p.confirm_id,
                    "run_id": p.run_id,
                    "action": p.action,
                    "summary": p.summary,
                    "risk": p.risk,
                    "always_scope": p.always_scope,
                    "waiting_seconds": p.created_at.elapsed().as_secs(),
                })
            })
            .collect();
        pending.sort_by(|a, b| {
            a.get("confirm_id")
                .and_then(Value::as_str)
                .cmp(&b.get("confirm_id").and_then(Value::as_str))
        });
        json!({
            "state": inner.state,
            "detail": inner.detail,
            "config": { "gaiacpp": { "effort": effort } },
            "location": inner.location,
            "activeQuery": inner.active_query.as_ref().map(|q| q.kind.label()),
            "activeRunId": inner.active_query.as_ref().map(|q| q.run_id.clone()),
            "sidecar": inner.sidecar.as_ref().map(|s| json!({
                "baseUrl": s.base_url,
                "sessionId": s.session_id,
            })),
            "pendingApprovals": pending,
            "stderrTail": inner.stderr_tail.iter().cloned().collect::<Vec<_>>(),
            "proxy": inner.proxy.as_ref().map(|p| json!({
                "baseUrl": p.base_url,
                "upstream": p.upstream,
            })),
            "webSearch": inner.search_bridge.as_ref().map(|b| json!({
                "endpoint": b.base_url,
                "usesProxy": b.uses_proxy(),
            })),
        })
    }

    async fn set_state(&self, state: RuntimeState, detail: impl Into<String>) {
        let detail = detail.into();
        {
            let mut inner = self.inner.lock().await;
            inner.state = state.clone();
            inner.detail = detail.clone();
        }
        self.emit_state(&state, &detail);
    }

    pub async fn start(self: &Arc<Self>) -> Result<Value, String> {
        {
            let inner = self.inner.lock().await;
            if matches!(
                inner.state,
                RuntimeState::Starting | RuntimeState::Ready | RuntimeState::Busy
            ) {
                drop(inner);
                return Ok(self.snapshot().await);
            }
        }

        let _ = self.teardown().await;
        let cfg = self.cfg.read().await.clone();
        self.set_state(RuntimeState::Starting, "正在启动 gaiacpp 核心")
            .await;
        match self.start_process(&cfg).await {
            Ok(value) => Ok(value),
            Err(e) => {
                let _ = self.teardown().await;
                let detail = format!("gaiacpp 启动失败：{e}");
                self.set_state(RuntimeState::Failed, detail).await;
                Err(e)
            }
        }
    }

    async fn start_process(self: &Arc<Self>, cfg: &AppConfig) -> Result<Value, String> {
        let location = locate(cfg, &self.root).await?;
        let workspace = cfg.resolve_gaiacpp_workspace(&self.root);
        std::fs::create_dir_all(&workspace)
            .map_err(|e| format!("无法创建 gaiacpp workspace（{}）：{e}", workspace.display()))?;
        let gaia_home = self.root.join("gaiacpp").join("home");
        std::fs::create_dir_all(&gaia_home)
            .map_err(|e| format!("无法创建 GAIA_HOME（{}）：{e}", gaia_home.display()))?;
        let scratch = self.root.join("gaiacpp").join("tmp");
        std::fs::create_dir_all(&scratch)
            .map_err(|e| format!("无法创建 gaiacpp 临时目录（{}）：{e}", scratch.display()))?;

        let (env_name, secret_name) = cfg.gaiacpp.key_env()?;
        let key = self.resolve_api_key(&env_name, &secret_name)?;
        let upstream_base = normalize_base_url(&cfg.gaiacpp.effective_base_url())?;
        let proxy = if cfg.gaiacpp.needs_opencode_session_proxy() {
            Some(start_session_proxy(&upstream_base)?)
        } else {
            None
        };
        let launch_base_url = proxy
            .as_ref()
            .map(|p| p.base_url.clone())
            .unwrap_or_else(|| upstream_base.clone());
        let external_search_url = std::env::var("GAIA_WEB_SEARCH_URL")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false);
        let search_bridge = if external_search_url {
            None
        } else {
            match crate::websearch::SearchBridge::start(&cfg.web_search.proxy).await {
                Ok(bridge) => Some(bridge),
                Err(e) => {
                    tracing::warn!("{e}");
                    None
                }
            }
        };
        let port = reserve_loopback_port()?;
        let token = uuid::Uuid::new_v4().to_string();
        let base_url = format!("http://127.0.0.1:{port}");
        let session_id = uuid::Uuid::new_v4().to_string();
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| format!("无法创建 gaiacpp sidecar HTTP 客户端：{e}"))?;
        let search_url = search_bridge.as_ref().map(|b| b.base_url.clone()).unwrap_or_default();
        let allowed_hosts = search_bridge.as_ref().map(|b| b.host.clone()).unwrap_or_default();
        let sidecar = SidecarConnection {
            base_url,
            token: token.clone(),
            session_id,
            client,
        };
        let model = cfg.gaiacpp.effective_model();
        let args = build_sidecar_args_resolved(
            &cfg.gaiacpp,
            &workspace,
            &scratch,
            &launch_base_url,
            &model,
            port,
        )?;

        let mut cmd = Command::new(&location.program);
        cmd.args(&location.prefix_args)
            .args(&args)
            .current_dir(&workspace)
            .env("GAIA_HOME", &gaia_home)
            .env("GAIA_RESEND_REASONING", "1")
            .env("GAIA_REASONING_BUDGET", "32768")
            .env("GAIA_GAIA_SIDECAR_TOKEN", &token)
            .env("TEMP", &scratch)
            .env("TMP", &scratch)
            .env("TMPDIR", &scratch)
            .env("GAIA_API_KEY", key)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(bridge) = &search_bridge {
            cmd.env("GAIA_WEB_SEARCH_URL", &bridge.base_url);
            let existing_hosts = std::env::var("GAIA_WEB_ALLOWED_HOSTS").ok();
            cmd.env(
                "GAIA_WEB_ALLOWED_HOSTS",
                crate::websearch::allowed_hosts_env(existing_hosts.as_deref(), &bridge.host),
            );
        }
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("无法启动 gaiacpp sidecar（{}）：{e}", location.program))?;
        let stderr = child.stderr.take().ok_or("gaiacpp stderr 不可用")?;
        let generation = {
            let mut inner = self.inner.lock().await;
            inner.generation = inner.generation.wrapping_add(1);
            let generation = inner.generation;
            inner.child = Some(child);
            inner.stdin_tx = None;
            inner.sidecar = Some(sidecar.clone());
            inner.location = Some(location.clone());
            inner.active_query = None;
            inner.pending_approvals.clear();
            inner.stderr_tail.clear();
            inner.proxy = proxy;
            inner.search_bridge = search_bridge;
            generation
        };

        let this = Arc::clone(self);
        tokio::spawn(async move {
            this.read_stderr(stderr, generation).await;
        });
        let this = Arc::clone(self);
        tokio::spawn(async move {
            this.supervise_child(generation).await;
        });

        let deadline = tokio::time::Instant::now() + self.limits.startup_timeout;
        loop {
            if tokio::time::Instant::now() >= deadline {
                return Err(format!(
                    "gaiacpp sidecar 启动超时（{} 毫秒内 /health 未就绪）",
                    self.limits.startup_timeout.as_millis()
                ));
            }
            let exited = {
                let mut inner = self.inner.lock().await;
                if inner.generation != generation {
                    return Err(inner.detail.clone());
                }
                match inner.child.as_mut().map(Child::try_wait) {
                    Some(Ok(Some(status))) => Some(format!("退出码 {:?}", status.code())),
                    Some(Err(e)) => Some(format!("进程检查失败：{e}")),
                    _ => None,
                }
            };
            if let Some(reason) = exited {
                let stderr = self.inner.lock().await.stderr_tail.back().cloned();
                return Err(match stderr {
                    Some(line) => format!("gaiacpp sidecar 启动失败（{reason}）：{line}"),
                    None => format!("gaiacpp sidecar 启动失败（{reason}）"),
                });
            }
            let health = sidecar
                .client
                .get(format!("{}/health", sidecar.base_url))
                .send()
                .await;
            if let Ok(response) = health {
                if response.status().is_success() {
                    let version = sidecar_get(&sidecar, "/v1/gaia/version").await?;
                    if let Some(agent_version) = version.get("version").and_then(Value::as_str) {
                        if !version_matches(agent_version, &location.expected_version) {
                            return Err(format!(
                                "gaiacpp sidecar 版本不匹配：期望 {}，实际 {}",
                                location.expected_version, agent_version
                            ));
                        }
                    }
                    let status = json!({
                        "type": "status",
                        "message": "ready",
                        "model_id": model,
                        "agent_version": version.get("version").cloned().unwrap_or(Value::Null),
                        "sidecar_api_version": version.get("apiVersion").cloned().unwrap_or(Value::Null),
                        "allow_dir": scratch,
                        "temp_env": scratch,
                        "tmp_env": scratch,
                        "tmpdir_env": scratch,
                        "web_search_url": search_url,
                        "web_allowed_hosts": allowed_hosts,
                    });
                    self.emit(GAIACPP_EVENT, status.clone());
                    return self.finish_start(generation, status, location).await;
                }
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }

    async fn finish_start(
        self: &Arc<Self>,
        generation: u64,
        status: Value,
        location: GaiaCppLocation,
    ) -> Result<Value, String> {
        let detail = "gaiacpp 核心已就绪".to_string();
        let ready = {
            let mut inner = self.inner.lock().await;
            if inner.generation != generation {
                Err("gaiacpp 启动过程中进程状态已变化".to_string())
            } else if inner.state != RuntimeState::Starting {
                Err(inner.detail.clone())
            } else {
                inner.state = RuntimeState::Ready;
                inner.detail = detail.clone();
                Ok(())
            }
        };
        ready?;
        self.emit_state(&RuntimeState::Ready, &detail);
        Ok(json!({
            "state": RuntimeState::Ready,
            "location": location,
            "status": status,
            "core": "gaiacpp",
        }))
    }

    fn resolve_api_key(&self, env_name: &str, secret_name: &str) -> Result<String, String> {
        #[cfg(test)]
        if let Some(key) = &self.key_override {
            return Ok(key.clone());
        }
        if let Ok(key) = crate::secrets::get(secret_name) {
            if !key.trim().is_empty() {
                return Ok(key);
            }
        }
        if let Ok(key) = std::env::var(env_name) {
            if !key.trim().is_empty() {
                return Ok(key);
            }
        }
        let provider = secret_name.strip_prefix("provider/").unwrap_or(secret_name);
        Err(format!(
            "未找到 API Key：Windows 凭据 {secret_name} 不存在且环境变量 {env_name} 未设置；请先用 /key {provider} 设置"
        ))
    }

    async fn read_sse(
        self: Arc<Self>,
        mut response: reqwest::Response,
        run_id: String,
        generation: u64,
    ) {
        let mut buffer = Vec::<u8>::new();
        loop {
            let chunk = match response.chunk().await {
                Ok(Some(chunk)) => chunk,
                Ok(None) => break,
                Err(e) => {
                    self.finish_failed_query(&run_id, format!("sidecar SSE 读取失败：{e}"), generation)
                        .await;
                    return;
                }
            };
            buffer.extend_from_slice(&chunk);
            while let Some(end) = buffer.iter().position(|byte| *byte == b'\n') {
                let mut line = buffer.drain(..=end).collect::<Vec<_>>();
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                if line.len() > self.limits.max_line_bytes {
                    self.finish_failed_query(&run_id, "sidecar SSE 事件超过 8 MB 上限".into(), generation)
                        .await;
                    return;
                }
                let Some(data) = line.strip_prefix(b"data:") else {
                    continue;
                };
                let data = data.strip_prefix(b" ").unwrap_or(data);
                let value: Value = match serde_json::from_slice(data) {
                    Ok(value) => value,
                    Err(e) => {
                        tracing::warn!("invalid gaiacpp SSE event: {e}");
                        continue;
                    }
                };
                let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
                if kind == "needs_confirmation"
                    && value.get("run_id").and_then(Value::as_str) != Some(run_id.as_str())
                {
                    self.finish_failed_query(&run_id, "sidecar 审批事件 run_id 不匹配".into(), generation)
                        .await;
                    return;
                }
                let terminal = matches!(kind, "final" | "error");
                let _resolution = if terminal {
                    Some(self.approval_resolution.lock().await)
                } else {
                    None
                };
                let mut no_ready_event = None;
                self.handle_record(value, generation, &mut no_ready_event).await;
                if terminal {
                    return;
                }
            }
            if buffer.len() > self.limits.max_line_bytes {
                self.finish_failed_query(&run_id, "sidecar SSE 事件超过 8 MB 上限".into(), generation)
                    .await;
                return;
            }
        }
        self.finish_failed_query(
            &run_id,
            "gaiacpp sidecar SSE 在终结事件前关闭".into(),
            generation,
        )
        .await;
    }

    async fn finish_failed_query(self: &Arc<Self>, run_id: &str, detail: String, generation: u64) {
        let (pending, reset) = {
            let mut inner = self.inner.lock().await;
            if inner.generation != generation
                || inner.active_query.as_ref().map(|q| q.run_id.as_str()) != Some(run_id)
            {
                return;
            }
            let pending = inner
                .pending_approvals
                .values()
                .filter(|p| p.run_id == run_id)
                .cloned()
                .collect::<Vec<_>>();
            inner.pending_approvals.retain(|_, p| p.run_id != run_id);
            inner.active_query = None;
            inner.state = RuntimeState::Ready;
            inner.detail = "gaiacpp 核心已就绪".into();
            (pending, inner.detail.clone())
        };
        for approval in pending {
            self.emit_approval_resolved(&approval.confirm_id, "timeout", "turn_ended");
        }
        let event = json!({ "type": "error", "detail": detail, "run_id": run_id });
        self.emit(GAIACPP_EVENT, event);
        self.emit_state(&RuntimeState::Ready, &reset);
    }

    async fn supervise_child(self: Arc<Self>, generation: u64) {
        loop {
            let exited = {
                let mut inner = self.inner.lock().await;
                if inner.generation != generation {
                    return;
                }
                match inner.child.as_mut() {
                    Some(child) => match child.try_wait() {
                        Ok(Some(status)) => Some(format!("gaiacpp sidecar 已退出（退出码 {:?}）", status.code())),
                        Ok(None) => None,
                        Err(e) => Some(format!("gaiacpp sidecar 进程检查失败：{e}")),
                    },
                    None => return,
                }
            };
            if let Some(reason) = exited {
                self.handle_eof(generation, Some(reason), None).await;
                return;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    async fn read_stderr(self: Arc<Self>, stderr: tokio::process::ChildStderr, generation: u64) {
        let mut reader = BufReader::new(stderr);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line).await {
                Ok(0) => break,
                Ok(_) => {
                    let text = line.trim_end();
                    if text.is_empty() {
                        continue;
                    }
                    tracing::info!("gaiacpp stderr: {text}");
                    let mut inner = self.inner.lock().await;
                    if inner.generation != generation {
                        return;
                    }
                    if inner.stderr_tail.len() >= STDERR_TAIL_LINES {
                        inner.stderr_tail.pop_front();
                    }
                    let clipped: String = text.chars().take(400).collect();
                    inner.stderr_tail.push_back(clipped);
                }
                Err(_) => break,
            }
        }
    }

    async fn handle_record(
        self: &Arc<Self>,
        value: Value,
        generation: u64,
        ready_tx: &mut Option<oneshot::Sender<Result<Value, String>>>,
    ) {
        let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
        #[cfg(test)]
        {
            let inner = self.inner.lock().await;
            if inner.generation != generation {
                return;
            }
        }

        match kind {
            "reasoning" => {
                let mut event = value.clone();
                event["type"] = json!("thinking_delta");
                self.emit(GAIACPP_EVENT, event);
            }
            "followup_taken" => {
                self.emit(GAIACPP_EVENT, json!({
                    "type": "status",
                    "message": format!("已加入插话：{}", str_field(&value, "text")),
                }));
            }
            "followup_returned" => {
                self.emit(GAIACPP_EVENT, json!({
                    "type": "status",
                    "message": format!("插话未被本轮采纳：{}", value.get("texts").cloned().unwrap_or(Value::Null)),
                }));
            }
            "draft" | "context_usage" | "plan" => {
                self.emit(GAIACPP_EVENT, value);
            }
            "status" => {
                if let Some(tx) = ready_tx.take() {
                    let _ = tx.send(Ok(value.clone()));
                }
                self.emit(GAIACPP_EVENT, value);
            }
            "token" | "tool_call" | "tool_result" => {
                self.emit(GAIACPP_EVENT, value);
            }
            "needs_confirmation" => {
                let Some(confirm_id) = value
                    .get("confirm_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .map(str::to_string)
                else {
                    tracing::warn!("gaiacpp needs_confirmation without confirm_id; ignoring");
                    return;
                };
                let action = str_field(&value, "action");
                let summary = str_field(&value, "summary");
                let risk = opt_str_field(&value, "risk");
                let always_scope = opt_str_field(&value, "always_scope");
                let run_id = value
                    .get("run_id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| {
                        self.inner
                            .try_lock()
                            .ok()
                            .and_then(|inner| inner.active_query.as_ref().map(|q| q.run_id.clone()))
                    })
                    .unwrap_or_default();
                if run_id.is_empty() {
                    tracing::warn!("gaiacpp needs_confirmation without run_id; ignoring");
                    return;
                }
                if self.cfg.read().await.gaiacpp.is_auto_approval() {
                    let sidecar = {
                        let inner = self.inner.lock().await;
                        if inner.generation != generation {
                            return;
                        }
                        inner.sidecar.clone()
                    };
                    let Some(sidecar) = sidecar else {
                        tracing::warn!("gaiacpp sidecar unavailable during auto-approval");
                        return;
                    };
                    if let Err(e) = sidecar_decision(&sidecar, &run_id, &confirm_id, "allow").await {
                        tracing::warn!("failed to auto-approve gaiacpp confirmation: {e}");
                        return;
                    }
                    self.emit(GAIACPP_EVENT, value);
                    self.emit_approval_resolved(&confirm_id, "allow", "auto");
                    return;
                }
                let inserted = {
                    let mut inner = self.inner.lock().await;
                    if inner.generation != generation {
                        return;
                    }
                    if inner.pending_approvals.contains_key(&confirm_id) {
                        false
                    } else {
                        inner.pending_approvals.insert(
                            confirm_id.clone(),
                            PendingApproval {
                                confirm_id: confirm_id.clone(),
                                run_id: run_id.clone(),
                                action: action.clone(),
                                summary: summary.clone(),
                                risk: risk.clone(),
                                always_scope: always_scope.clone(),
                                created_at: Instant::now(),
                            },
                        );
                        true
                    }
                };
                if !inserted {
                    tracing::warn!("duplicate gaiacpp confirm_id {confirm_id}; ignoring");
                    return;
                }
                self.emit(GAIACPP_EVENT, value);
                let this = Arc::clone(self);
                let timeout = self.limits.approval_timeout;
                tokio::spawn(async move {
                    tokio::time::sleep(timeout).await;
                    this.expire_approval(generation, confirm_id).await;
                });
            }
            "final" => {
                let (pending, active, detail, model_changed) = {
                    let mut inner = self.inner.lock().await;
                    if inner.generation != generation {
                        return;
                    }
                    let active_run = inner.active_query.as_ref().map(|q| q.run_id.clone());
                    let pending: Vec<PendingApproval> = inner
                        .pending_approvals
                        .drain()
                        .filter_map(|(_, p)| {
                            (Some(p.run_id.clone()) == active_run).then_some(p)
                        })
                        .collect();
                    let active = inner.active_query.take();
                    let aborted = active.as_ref().map(|q| q.aborted).unwrap_or(false);
                    let detail = if aborted {
                        "已中止".to_string()
                    } else {
                        "gaiacpp 核心已就绪".to_string()
                    };
                    inner.state = RuntimeState::Ready;
                    inner.detail = detail.clone();
                    let model_changed = match active.as_ref().map(|q| &q.kind) {
                        Some(QueryKind::ModelSwitch(model)) if !aborted => Some(model.clone()),
                        _ => None,
                    };
                    (pending, active, detail, model_changed)
                };
                for p in pending {
                    self.emit_approval_resolved(&p.confirm_id, "timeout", "turn_ended");
                }
                if let Some(model) = model_changed {
                    let saved = {
                        let mut cfg = self.cfg.write().await;
                        cfg.gaiacpp.model = model.clone();
                        config::save(&self.root, &cfg).map_err(|e| {
                            tracing::warn!("failed to persist gaiacpp model {model}: {e}");
                            e
                        })
                    };
                    if saved.is_ok() {
                        self.emit(
                            GAIACPP_EVENT,
                            json!({ "type": "model_changed", "model": model }),
                        );
                    }
                }
                let _ = active;
                self.emit(GAIACPP_EVENT, value);
                self.emit_state(&RuntimeState::Ready, &detail);
            }
            "error" => {
                if let Some(tx) = ready_tx.take() {
                    let detail = value
                        .get("detail")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("gaiacpp 启动失败")
                        .to_string();
                    let _ = tx.send(Err(detail));
                    return;
                }
                let (pending, detail) = {
                    let mut inner = self.inner.lock().await;
                    if inner.generation != generation {
                        return;
                    }
                    let active_run = inner.active_query.as_ref().map(|q| q.run_id.clone());
                    let pending: Vec<PendingApproval> = inner
                        .pending_approvals
                        .drain()
                        .filter_map(|(_, p)| {
                            (Some(p.run_id.clone()) == active_run).then_some(p)
                        })
                        .collect();
                    let aborted = inner
                        .active_query
                        .take()
                        .map(|q| q.aborted)
                        .unwrap_or(false);
                    let detail = if aborted {
                        "已中止".to_string()
                    } else {
                        "gaiacpp 核心已就绪".to_string()
                    };
                    inner.state = RuntimeState::Ready;
                    inner.detail = detail.clone();
                    (pending, detail)
                };
                for p in pending {
                    self.emit_approval_resolved(&p.confirm_id, "timeout", "turn_ended");
                }
                self.emit(GAIACPP_EVENT, value);
                self.emit_state(&RuntimeState::Ready, &detail);
            }
            _ => {
                self.emit(GAIACPP_EVENT, value);
            }
        }
    }

    async fn expire_approval(self: Arc<Self>, generation: u64, confirm_id: String) {
        let _resolution = self.approval_resolution.lock().await;
        let (pending, sidecar) = {
            let mut inner = self.inner.lock().await;
            if inner.generation != generation {
                return;
            }
            let Some(pending) = inner.pending_approvals.remove(&confirm_id) else {
                return;
            };
            (pending, inner.sidecar.clone())
        };
        if let Some(sidecar) = sidecar {
            if let Err(e) = sidecar_decision(&sidecar, &pending.run_id, &confirm_id, "timeout").await {
                tracing::warn!("failed to time out gaiacpp approval: {e}");
            }
        }
        self.emit_approval_resolved(&confirm_id, "timeout", "timeout");
    }

    async fn handle_eof(
        self: &Arc<Self>,
        generation: u64,
        read_error: Option<String>,
        ready_tx: Option<oneshot::Sender<Result<Value, String>>>,
    ) {
        let (child, sender, pending, proxy, search_bridge, stderr_tail) = {
            let mut inner = self.inner.lock().await;
            if inner.generation != generation {
                return;
            }
            inner.generation = inner.generation.wrapping_add(1);
            inner.active_query = None;
            inner.sidecar = None;
            // 先离开 Ready/Busy，避免子进程退出后的等待窗口里新 query 或 start 误判仍在运行。
            inner.state = RuntimeState::Failed;
            inner.detail = "gaiacpp 进程已退出，正在收尾…".into();
            let pending: Vec<PendingApproval> = inner
                .pending_approvals
                .drain()
                .map(|(_, p)| p)
                .collect();
            let stderr_tail: Vec<String> = inner.stderr_tail.iter().cloned().collect();
            (
                inner.child.take(),
                inner.stdin_tx.take(),
                pending,
                inner.proxy.take(),
                inner.search_bridge.take(),
                stderr_tail,
            )
        };
        drop(sender);
        drop(proxy);
        drop(search_bridge);

        let mut exit_code = None;
        if let Some(mut child) = child {
            match tokio::time::timeout(self.limits.stop_grace, child.wait()).await {
                Ok(Ok(status)) => exit_code = status.code(),
                Ok(Err(_)) => {}
                Err(_) => {
                    kill_child_tree(&mut child).await;
                    if let Ok(status) = child.wait().await {
                        exit_code = status.code();
                    }
                }
            }
        }

        let reason = if let Some(err) = read_error {
            format!("gaiacpp 进程异常退出：{err}")
        } else {
            match exit_code {
                Some(0) => "gaiacpp 进程已退出（退出码 0）".to_string(),
                Some(code) => format!("gaiacpp 进程异常退出（退出码 {code}）"),
                None => "gaiacpp 进程异常退出（无退出码）".to_string(),
            }
        };
        let detail = match stderr_tail.last() {
            Some(line) if exit_code.map(|c| c != 0).unwrap_or(true) => {
                format!("{reason}：{line}")
            }
            _ => reason,
        };

        let new_generation = {
            let mut inner = self.inner.lock().await;
            if inner.generation != generation.wrapping_add(1) {
                // 新的一轮启动已经开始；旧进程的退出不能覆盖新状态。
                if let Some(tx) = ready_tx {
                    let _ = tx.send(Err(detail.clone()));
                }
                return;
            }
            inner.state = RuntimeState::Failed;
            inner.detail = detail.clone();
            inner.generation
        };
        let _ = new_generation;
        if let Some(tx) = ready_tx {
            let _ = tx.send(Err(detail.clone()));
        }
        for p in pending {
            self.emit_approval_resolved(&p.confirm_id, "timeout", "process_exit");
        }
        self.emit_state(&RuntimeState::Failed, &detail);
    }

    async fn teardown(&self) -> Vec<PendingApproval> {
        let (child, sender, pending, proxy, search_bridge) = {
            let mut inner = self.inner.lock().await;
            inner.generation = inner.generation.wrapping_add(1);
            inner.active_query = None;
            inner.sidecar = None;
            let pending: Vec<PendingApproval> = inner
                .pending_approvals
                .drain()
                .map(|(_, p)| p)
                .collect();
            inner.stderr_tail.clear();
            (
                inner.child.take(),
                inner.stdin_tx.take(),
                pending,
                inner.proxy.take(),
                inner.search_bridge.take(),
            )
        };
        drop(sender);
        drop(proxy);
        drop(search_bridge);
        if let Some(mut child) = child {
            if tokio::time::timeout(self.limits.stop_grace, child.wait())
                .await
                .is_err()
            {
                kill_child_tree(&mut child).await;
                let _ = child.wait().await;
            }
        }
        pending
    }

    pub async fn stop(&self) -> Result<Value, String> {
        let pending = self.teardown().await;
        for p in pending {
            self.emit_approval_resolved(&p.confirm_id, "timeout", "stopped");
        }
        self.set_state(RuntimeState::Stopped, "已停止").await;
        Ok(self.snapshot().await)
    }

    /// 更新当前搜索桥的代理；搜索桥未运行时返回 false，由下次启动按配置创建。
    pub async fn apply_search_proxy(&self, proxy: Option<String>) -> Result<bool, String> {
        let inner = self.inner.lock().await;
        let Some(bridge) = inner.search_bridge.as_ref() else {
            return Ok(false);
        };
        bridge.set_proxy(proxy)?;
        Ok(true)
    }

    async fn submit_with_kind(
        self: &Arc<Self>,
        text: &str,
        kind: QueryKind,
        context: &[Value],
    ) -> Result<Value, String> {
        let (sidecar, run_id, session_id) = {
            let mut inner = self.inner.lock().await;
            match inner.state {
                RuntimeState::Ready => {}
                RuntimeState::Busy => {
                    return Err(
                        "gaiacpp 正在运行：请等待本轮完成，或用 /steer、/follow 插话".into(),
                    )
                }
                RuntimeState::Starting => return Err("gaiacpp 正在启动，请稍候".into()),
                _ => return Err("gaiacpp 尚未启动".into()),
            }
            let sidecar = inner.sidecar.clone().ok_or("gaiacpp sidecar 尚未启动")?;
            let run_id = uuid::Uuid::new_v4().to_string();
            let session_id = sidecar.session_id.clone();
            inner.state = RuntimeState::Busy;
            inner.detail = "运行中".into();
            inner.active_query = Some(ActiveQuery {
                kind,
                run_id: run_id.clone(),
                aborted: false,
            });
            (sidecar, run_id, session_id)
        };
        let generation = self.inner.lock().await.generation;
        self.emit_state(&RuntimeState::Busy, "运行中");
        // gaiacpp 的 daemon sidecar 不读取启动参数 `--cwd`，会话工作目录默认落到用户主目录；
        // 每轮显式传 working_directory，工具写入才会落在 gaiacpp.workspace 而不是主目录。
        let (workspace, scratch) = {
            let cfg = self.cfg.read().await;
            let absolute = |path: PathBuf| {
                if path.is_absolute() {
                    path
                } else {
                    std::env::current_dir()
                        .map(|cwd| cwd.join(&path))
                        .unwrap_or(path)
                }
            };
            (
                absolute(cfg.resolve_gaiacpp_workspace(&self.root)),
                absolute(self.root.join("gaiacpp").join("tmp")),
            )
        };
        let mut request = json!({
            "query": text,
            "run_id": run_id,
            "session_id": session_id,
            "working_directory": workspace.display().to_string(),
            // sidecar 同样不读取 `--allow-dir`；workspace 与专用临时目录按会话的允许路径下发，
            // 这样工具只在这些目录内工作，审批卡也才会提供“本会话始终允许”。
            "allowed_paths": [
                workspace.display().to_string(),
                scratch.display().to_string(),
            ],
            "reasoning": true,
            "reasoning_effort": self.cfg.read().await.gaiacpp.effort,
        });
        // gaiacpp 只在收到完整轮次（turns + turns_complete）时启用整段会话摘要压缩；
        // 每轮仍只回传前端持久化的 user/assistant 正文，工具调用、结果与思考不重放。
        match text_turns_from_context(context) {
            Some(turns) => {
                request["context"] = json!([]);
                request["turns"] = json!(turns);
                request["turns_complete"] = json!(true);
            }
            None => request["context"] = json!(context),
        }
        let response = match sidecar
            .client
            .post(format!("{}/v1/gaia/query", sidecar.base_url))
            .bearer_auth(&sidecar.token)
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(serde_json::to_vec(&request).map_err(|e| format!("sidecar 请求序列化失败：{e}"))?)
            .send()
            .await
        {
            Ok(response) => response,
            Err(e) => {
                self.finish_failed_query(&run_id, format!("gaiacpp sidecar 请求失败：{e}"), generation).await;
                return Err(format!("gaiacpp sidecar 请求失败：{e}"));
            }
        };
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            self.finish_failed_query(&run_id, format!("sidecar HTTP {status}: {body}"), generation).await;
            return Err(format!("gaiacpp sidecar HTTP {status}"));
        }
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if !content_type.to_ascii_lowercase().starts_with("text/event-stream") {
            self.finish_failed_query(&run_id, "sidecar 返回非 SSE 响应".into(), generation).await;
            return Err("gaiacpp sidecar 返回非 SSE 响应".into());
        }
        let this = Arc::clone(self);
        let event_run_id = run_id.clone();
        tokio::spawn(async move {
            this.read_sse(response, event_run_id, generation).await;
        });
        Ok(json!({ "accepted": true, "runId": run_id }))
    }

    #[cfg(test)]
    async fn submit(self: &Arc<Self>, text: &str, mode: Option<&str>) -> Result<Value, String> {
        self.submit_with_context(text, mode, &[]).await
    }

    pub async fn submit_with_context(
        self: &Arc<Self>,
        text: &str,
        mode: Option<&str>,
        context: &[Value],
    ) -> Result<Value, String> {
        self.submit_with_context_images(text, mode, context, &[]).await
    }

    /// 带图片的提交：`images` 来自输入框粘贴的图片（base64）。
    pub async fn submit_with_context_images(
        self: &Arc<Self>,
        text: &str,
        mode: Option<&str>,
        context: &[Value],
        images: &[crate::runtime::ImageInput],
    ) -> Result<Value, String> {
        if text.trim().is_empty() && images.iter().all(|image| image.data.trim().is_empty()) {
            return Err("消息不能为空".into());
        }
        if matches!(mode, Some("steer") | Some("follow")) {
            return self.followup(text).await;
        }
        let text = self.with_attached_images(text, images)?;
        let kind = classify_query(&text);
        self.submit_with_kind(&text, kind, context).await
    }

    /// gaiacpp sidecar 的 query 接口不接受内联图片：把粘贴的图片存进专用临时目录
    /// （每轮都在 allowed_paths 里），并把文件路径写进消息，模型可用 analyze_image 工具查看。
    fn with_attached_images(
        &self,
        text: &str,
        images: &[crate::runtime::ImageInput],
    ) -> Result<String, String> {
        if images.is_empty() {
            return Ok(text.to_string());
        }
        let dir = self.root.join("gaiacpp").join("tmp").join("attachments");
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("无法创建图片目录（{}）：{e}", dir.display()))?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis())
            .unwrap_or(0);
        let mut lines = Vec::new();
        for (index, image) in images.iter().enumerate() {
            let data = image.data.trim();
            if data.is_empty() {
                continue;
            }
            let bytes = crate::voice::decode_base64(data).map_err(|_| "图片数据编码无效".to_string())?;
            let ext = match image.mime_type.trim() {
                "image/jpeg" | "image/jpg" => "jpg",
                "image/gif" => "gif",
                "image/webp" => "webp",
                "image/bmp" => "bmp",
                _ => "png",
            };
            let path = dir.join(format!("pasted-{stamp}-{}.{ext}", index + 1));
            std::fs::write(&path, &bytes)
                .map_err(|e| format!("无法保存图片（{}）：{e}", path.display()))?;
            lines.push(path.display().to_string());
        }
        if lines.is_empty() {
            return Ok(text.to_string());
        }
        let mut out = text.trim_end().to_string();
        out.push_str(&format!(
            "\n\n[用户附了 {} 张图片，请先用 analyze_image 工具读取，再回答：\n{}\n]",
            lines.len(),
            lines
                .iter()
                .map(|path| format!("- {path}"))
                .collect::<Vec<_>>()
                .join("\n")
        ));
        Ok(out)
    }

    pub async fn set_model(self: &Arc<Self>, model_id: &str) -> Result<Value, String> {
        let model = model_id.trim();
        if model.is_empty() {
            return Err("用法：/model <模型 id>".into());
        }
        if model.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err("模型 id 不能包含空白或控制字符".into());
        }
        let text = format!("/model {model}");
        self.submit_with_kind(&text, QueryKind::ModelSwitch(model.to_string()), &[])
            .await
    }

    pub async fn abort(&self) -> Result<Value, String> {
        let (sidecar, run_id) = {
            let mut inner = self.inner.lock().await;
            if inner.state != RuntimeState::Busy {
                return Ok(json!({ "cancelled": false }));
            }
            let Some(query) = inner.active_query.as_mut() else {
                return Ok(json!({ "cancelled": false }));
            };
            query.aborted = true;
            let run_id = query.run_id.clone();
            inner.detail = "正在中止…".into();
            (inner.sidecar.clone().ok_or("gaiacpp sidecar 尚未启动")?, run_id)
        };
        self.emit_state(&RuntimeState::Busy, "正在中止…");
        sidecar_post(&sidecar, &format!("/v1/gaia/query/{run_id}/cancel"), json!({})).await?;
        Ok(json!({ "cancelled": true, "runId": run_id }))
    }

    pub async fn followup(&self, text: &str) -> Result<Value, String> {
        let (sidecar, run_id) = {
            let inner = self.inner.lock().await;
            if inner.state != RuntimeState::Busy {
                return Err("当前没有运行中的 gaiacpp 任务，不能插话".into());
            }
            let query = inner.active_query.as_ref().ok_or("没有活动的 gaiacpp run")?;
            (inner.sidecar.clone().ok_or("gaiacpp sidecar 尚未启动")?, query.run_id.clone())
        };
        sidecar_post(
            &sidecar,
            &format!("/v1/gaia/query/{run_id}/followup"),
            json!({ "text": text }),
        )
        .await?;
        Ok(json!({ "accepted": true, "runId": run_id }))
    }

    pub async fn new_session(&self) -> Result<Value, String> {
        let mut inner = self.inner.lock().await;
        match inner.state {
            RuntimeState::Ready => {}
            RuntimeState::Busy => return Err("gaiacpp 正在运行，请先 /abort 或等待完成后再新建会话".into()),
            RuntimeState::Starting => return Err("gaiacpp 正在启动，请稍候".into()),
            _ => return Err("gaiacpp 尚未启动".into()),
        }
        let sidecar = inner.sidecar.as_mut().ok_or("gaiacpp sidecar 尚未启动")?;
        sidecar.session_id = uuid::Uuid::new_v4().to_string();
        Ok(json!({ "cleared": true, "sessionId": sidecar.session_id }))
    }

    pub async fn set_thinking(&self, level: &str) -> Result<Value, String> {
        let level = level.trim();
        if level.is_empty() || level.chars().any(char::is_whitespace) {
            return Err("思考等级必须是单个词（如 low / medium / high）".into());
        }
        if self.inner.lock().await.state == RuntimeState::Busy {
            return Err("gaiacpp 正在运行，请等待本轮完成后切换思考等级".into());
        }
        let mut cfg = self.cfg.write().await;
        cfg.gaiacpp.effort = level.to_string();
        config::save(&self.root, &cfg)?;
        Ok(json!({ "thinkingLevel": level }))
    }

    pub async fn decide(&self, confirm_id: &str, decision: &str) -> Result<Value, String> {
        let decision = decision.trim();
        if !matches!(decision, "allow" | "deny" | "always") {
            return Err("无效的审批决定：只能是 allow、deny 或 always".into());
        }
        let confirm_id = confirm_id.trim();
        if confirm_id.is_empty() {
            return Err("缺少 confirm_id".into());
        }
        let _resolution = self.approval_resolution.lock().await;
        let (pending, sidecar) = {
            let mut inner = self.inner.lock().await;
            let pending = inner
                .pending_approvals
                .remove(confirm_id)
                .ok_or("审批已处理、已超时或不存在")?;
            let sidecar = inner.sidecar.clone().ok_or("gaiacpp sidecar 尚未启动")?;
            (pending, sidecar)
        };
        if let Err(e) = sidecar_decision(&sidecar, &pending.run_id, confirm_id, decision).await {
            self.inner
                .lock()
                .await
                .pending_approvals
                .insert(confirm_id.to_string(), pending);
            return Err(e);
        }
        self.emit_approval_resolved(confirm_id, decision, "user");
        drop(_resolution);
        Ok(json!({ "ok": true, "confirm_id": confirm_id, "decision": decision }))
    }

    /// 切换到自动审批时，把已经在等待的审批按自动模式立即允许。
    /// 仅当当前配置确实为 auto 时生效，避免误放行手动模式下的待审批操作。
    pub async fn approve_pending_automatically(&self) -> usize {
        if !self.cfg.read().await.gaiacpp.is_auto_approval() {
            return 0;
        }
        let _resolution = self.approval_resolution.lock().await;
        let (pending, sidecar) = {
            let mut inner = self.inner.lock().await;
            if inner.pending_approvals.is_empty() {
                return 0;
            }
            let mut pending: Vec<PendingApproval> = inner.pending_approvals.drain().map(|(_, p)| p).collect();
            pending.sort_by(|a, b| a.confirm_id.cmp(&b.confirm_id));
            (pending, inner.sidecar.clone())
        };
        let Some(sidecar) = sidecar else {
            for approval in &pending {
                self.emit_approval_resolved(&approval.confirm_id, "timeout", "process_exit");
            }
            return 0;
        };
        let mut allowed = 0;
        for approval in &pending {
            if sidecar_decision(&sidecar, &approval.run_id, &approval.confirm_id, "allow")
                .await
                .is_ok()
            {
                self.emit_approval_resolved(&approval.confirm_id, "allow", "auto");
                allowed += 1;
            } else {
                self.emit_approval_resolved(&approval.confirm_id, "timeout", "process_exit");
            }
        }
        allowed
    }
}

async fn kill_child_tree(child: &mut Child) {
    #[cfg(windows)]
    if let Some(pid) = child.id() {
        let mut command = Command::new("taskkill.exe");
        command
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        command.creation_flags(CREATE_NO_WINDOW);
        let _ = command.status().await;
    }
    let _ = child.start_kill();
}

fn str_field(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn opt_str_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn classify_query(text: &str) -> QueryKind {
    let trimmed = text.trim();
    if trimmed == "/model" {
        return QueryKind::ModelList;
    }
    if let Some(rest) = trimmed.strip_prefix("/model") {
        if rest.starts_with(char::is_whitespace) {
            let id = rest.trim();
            if !id.is_empty() {
                return QueryKind::ModelSwitch(id.to_string());
            }
            return QueryKind::ModelList;
        }
    }
    QueryKind::Chat
}

/// 把前端持久化的 user/assistant 纯文本历史切成 gaiacpp 的完整轮次：每个 user 消息开始一轮，
/// 其后连续的 assistant 回复归入同一轮。遇到非文本条目或空历史时返回 None，退回旧的 `context` 载荷。
fn text_turns_from_context(context: &[Value]) -> Option<Vec<Vec<Value>>> {
    if context.is_empty() {
        return None;
    }
    let mut turns: Vec<Vec<Value>> = Vec::new();
    for message in context {
        let role = message.get("role").and_then(Value::as_str)?;
        let content = message.get("content").and_then(Value::as_str)?;
        if role != "user" && role != "assistant" {
            return None;
        }
        if content.trim().is_empty() {
            continue;
        }
        if role == "user" || turns.is_empty() {
            turns.push(Vec::new());
        }
        turns
            .last_mut()
            .expect("a turn exists after the first message or a user message")
            .push(json!({ "role": role, "content": content }));
    }
    if turns.is_empty() {
        None
    } else {
        Some(turns)
    }
}

fn normalize_base_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("gaiacpp.baseUrl 不能为空，且必须以 /v1 结尾".into());
    }
    if !trimmed.ends_with("/v1") {
        return Err(format!(
            "gaiacpp.baseUrl 必须以 /v1 结尾（当前为 {raw}；例如 https://api.deepseek.com/v1），否则 gaiacpp 会请求 /api/v1 导致 404"
        ));
    }
    Ok(trimmed.to_string())
}

#[cfg(test)]
fn build_args(
    cfg: &GaiaCppConfig,
    workspace: &Path,
    scratch: &Path,
) -> Result<Vec<String>, String> {
    let base_url = normalize_base_url(&cfg.effective_base_url())?;
    let model = cfg.effective_model();
    build_sidecar_args_resolved(cfg, workspace, scratch, &base_url, &model, 43210)
}

fn build_sidecar_args_resolved(
    cfg: &GaiaCppConfig,
    workspace: &Path,
    scratch: &Path,
    base_url: &str,
    model: &str,
    port: u16,
) -> Result<Vec<String>, String> {
    let base_url = normalize_base_url(base_url)?;
    let model = model.trim();
    if model.is_empty() {
        return Err("gaiacpp.model 不能为空".into());
    }
    if cfg.ctx_size == 0 {
        return Err("gaiacpp.ctxSize 必须大于 0".into());
    }
    if cfg.max_tokens == 0 {
        return Err("gaiacpp.maxTokens 必须大于 0".into());
    }
    let effort = cfg.effort.trim();
    if effort.chars().any(char::is_whitespace) {
        return Err("gaiacpp.effort 必须是单个词（例如 low / medium / high）".into());
    }
    let mut args = vec![
        "--host".to_string(),
        SIDE_CAR_BIND.to_string(),
        "--port".to_string(),
        port.to_string(),
        "--cwd".to_string(),
        workspace.to_string_lossy().into_owned(),
        "--base-url".to_string(),
        base_url,
        "-m".to_string(),
        model.to_string(),
        "--native-tools".to_string(),
        "always".to_string(),
        "--ctx-size".to_string(),
        cfg.ctx_size.to_string(),
        "--max-tokens".to_string(),
        cfg.max_tokens.to_string(),
        "--allow-dir".to_string(),
        scratch.to_string_lossy().into_owned(),
    ];
    if !effort.is_empty() {
        args.push("--effort".to_string());
        args.push(effort.to_string());
    }
    Ok(args)
}

fn reserve_loopback_port() -> Result<u16, String> {
    let listener = std::net::TcpListener::bind((SIDE_CAR_BIND, 0))
        .map_err(|e| format!("无法为 gaiacpp sidecar 分配回环端口：{e}"))?;
    listener
        .local_addr()
        .map(|addr| addr.port())
        .map_err(|e| format!("无法读取 gaiacpp sidecar 端口：{e}"))
}

async fn sidecar_get(sidecar: &SidecarConnection, path: &str) -> Result<Value, String> {
    let response = sidecar
        .client
        .get(format!("{}{}", sidecar.base_url, path))
        .bearer_auth(&sidecar.token)
        .send()
        .await
        .map_err(|e| format!("gaiacpp sidecar {path} 请求失败：{e}"))?;
    parse_sidecar_response(response).await
}

async fn sidecar_post(
    sidecar: &SidecarConnection,
    path: &str,
    body: Value,
) -> Result<Value, String> {
    let bytes = serde_json::to_vec(&body).map_err(|e| format!("sidecar 请求序列化失败：{e}"))?;
    let response = sidecar
        .client
        .post(format!("{}{}", sidecar.base_url, path))
        .bearer_auth(&sidecar.token)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(bytes)
        .send()
        .await
        .map_err(|e| format!("gaiacpp sidecar {path} 请求失败：{e}"))?;
    parse_sidecar_response(response).await
}

async fn sidecar_decision(
    sidecar: &SidecarConnection,
    run_id: &str,
    confirm_id: &str,
    decision: &str,
) -> Result<(), String> {
    let path = format!("/v1/gaia/query/{run_id}/tool_decision");
    sidecar_post(
        sidecar,
        &path,
        json!({ "decision": decision, "confirm_id": confirm_id }),
    )
    .await
    .map(|_| ())
}

async fn parse_sidecar_response(response: reqwest::Response) -> Result<Value, String> {
    let status = response.status();
    let body = response
        .bytes()
        .await
        .map_err(|e| format!("读取 gaiacpp sidecar 响应失败：{e}"))?;
    if body.len() > DEFAULT_MAX_LINE_BYTES {
        return Err("gaiacpp sidecar 响应超过 8 MB 上限".into());
    }
    if !status.is_success() {
        return Err(format!(
            "gaiacpp sidecar HTTP {status}: {}",
            String::from_utf8_lossy(&body)
        ));
    }
    if body.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&body).map_err(|e| format!("gaiacpp sidecar 返回无效 JSON：{e}"))
}

fn start_session_proxy(upstream_base: &str) -> Result<ActiveProxy, String> {
    let std_listener = std::net::TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("无法启动 OpenCode 本地代理：{e}"))?;
    std_listener
        .set_nonblocking(true)
        .map_err(|e| format!("无法配置 OpenCode 本地代理：{e}"))?;
    let addr = std_listener
        .local_addr()
        .map_err(|e| format!("无法读取 OpenCode 本地代理地址：{e}"))?;
    let listener = TcpListener::from_std(std_listener)
        .map_err(|e| format!("无法启动 OpenCode 本地代理：{e}"))?;
    let upstream = upstream_base.trim_end_matches('/').to_string();
    let base_url = format!("http://127.0.0.1:{}/v1", addr.port());
    let session_id = format!("jianpi-{}", uuid::Uuid::new_v4());
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| format!("无法创建 OpenCode 代理 HTTP 客户端：{e}"))?;
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
    let upstream_task = upstream.clone();
    let session_task = session_id.clone();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                accepted = listener.accept() => {
                    match accepted {
                        Ok((stream, _)) => {
                            let client = client.clone();
                            let upstream = upstream_task.clone();
                            let session_id = session_task.clone();
                            tokio::spawn(async move {
                                if let Err(e) = handle_proxy_connection(stream, client, &upstream, &session_id).await {
                                    tracing::debug!("opencode session proxy connection ended: {e}");
                                }
                            });
                        }
                        Err(_) => break,
                    }
                }
            }
        }
    });
    Ok(ActiveProxy {
        base_url,
        upstream,
        session_id,
        shutdown: Some(shutdown_tx),
        task,
    })
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

pub(crate) async fn read_http_request(
    stream: &mut TcpStream,
) -> Result<(String, String, Vec<(String, String)>, Vec<u8>), String> {
    let mut buf = Vec::<u8>::new();
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        if let Some(pos) = find_bytes(&buf, b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > 64 * 1024 {
            return Err("请求头过大".into());
        }
        let n = stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("连接提前关闭".into());
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8(buf[..header_end].to_vec())
        .map_err(|_| "请求头不是 UTF-8".to_string())?;
    let mut lines = head.split("\r\n");
    let request_line = lines.next().ok_or("缺少请求行")?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().ok_or("缺少 method")?.to_string();
    let target = parts.next().ok_or("缺少 path")?.to_string();
    let mut headers = Vec::<(String, String)>::new();
    let mut content_length = 0usize;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let (name, value) = line.split_once(':').ok_or("请求头格式错误")?;
        let name = name.trim();
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            content_length = value
                .parse::<usize>()
                .map_err(|_| "无效的 Content-Length".to_string())?;
            if content_length > 32 * 1024 * 1024 {
                return Err("请求体过大".into());
            }
        }
        headers.push((name.to_string(), value.to_string()));
    }
    let is_chunked = headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
    });
    let body_start = header_end + 4;
    if is_chunked {
        let mut wire = buf[body_start..].to_vec();
        let mut pos = 0usize;
        let mut body = Vec::<u8>::new();
        loop {
            let line_end = loop {
                if let Some(rel) = find_bytes(&wire[pos..], b"\r\n") {
                    break pos + rel;
                }
                let n = stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
                if n == 0 {
                    return Err("chunked 请求体不完整".into());
                }
                wire.extend_from_slice(&chunk[..n]);
            };
            let size_text = String::from_utf8_lossy(&wire[pos..line_end]);
            let size_text = size_text.split(';').next().unwrap_or("").trim();
            let size = usize::from_str_radix(size_text, 16)
                .map_err(|_| "无效的 chunked 长度".to_string())?;
            pos = line_end + 2;
            if size == 0 {
                break;
            }
            while wire.len() < pos + size + 2 {
                let n = stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
                if n == 0 {
                    return Err("chunked 请求体不完整".into());
                }
                wire.extend_from_slice(&chunk[..n]);
            }
            if body.len() + size > 32 * 1024 * 1024 {
                return Err("请求体过大".into());
            }
            body.extend_from_slice(&wire[pos..pos + size]);
            pos += size + 2;
        }
        return Ok((method, target, headers, body));
    }
    let mut body = buf[body_start..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("请求体不完整".into());
        }
        body.extend_from_slice(&chunk[..n]);
        if body.len() > 32 * 1024 * 1024 {
            return Err("请求体过大".into());
        }
    }
    body.truncate(content_length);
    Ok((method, target, headers, body))
}

async fn write_proxy_error(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    detail: &str,
) -> Result<(), String> {
    let body = json!({
        "error": {
            "message": detail,
            "type": "proxy_error",
        }
    })
    .to_string();
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(response.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    stream.flush().await.map_err(|e| e.to_string())
}

async fn handle_proxy_connection(
    mut client_stream: TcpStream,
    client: reqwest::Client,
    upstream: &str,
    session_id: &str,
) -> Result<(), String> {
    let (method, target, headers, body) = match read_http_request(&mut client_stream).await {
        Ok(v) => v,
        Err(e) => {
            let _ = write_proxy_error(&mut client_stream, 400, "Bad Request", &e).await;
            return Err(e);
        }
    };
    let suffix = target.strip_prefix("/v1").unwrap_or(&target);
    let url = format!("{upstream}{suffix}");
    let method = reqwest::Method::from_bytes(method.as_bytes())
        .map_err(|e| format!("无效的请求方法：{e}"))?;
    let mut builder = client.request(method, &url);
    let mut has_session = false;
    let mut has_agent = false;
    for (name, value) in &headers {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "host"
                | "content-length"
                | "transfer-encoding"
                | "connection"
                | "keep-alive"
                | "proxy-connection"
                | "upgrade"
                | "accept-encoding"
                | "expect"
        ) {
            continue;
        }
        if lower == "x-opencode-session" {
            has_session = true;
        }
        if lower == "user-agent" {
            has_agent = true;
        }
        builder = builder.header(name.as_str(), value.as_str());
    }
    if !has_session {
        builder = builder.header("x-opencode-session", session_id);
    }
    if !has_agent {
        builder = builder.header("user-agent", "JianPi/0.1");
    }
    let mut response = match builder.body(body).send().await {
        Ok(response) => response,
        Err(e) => {
            let detail = format!("OpenCode 上游请求失败：{e}");
            let _ = write_proxy_error(&mut client_stream, 502, "Bad Gateway", &detail).await;
            return Err(detail);
        }
    };
    let status = response.status();
    let mut head = format!(
        "HTTP/1.1 {} {}\r\n",
        status.as_u16(),
        status.canonical_reason().unwrap_or("OK")
    );
    for (name, value) in response.headers() {
        let lower = name.as_str().to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "content-length"
                | "transfer-encoding"
                | "connection"
                | "keep-alive"
                | "proxy-connection"
                | "upgrade"
        ) {
            continue;
        }
        if let Ok(value) = value.to_str() {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    head.push_str("transfer-encoding: chunked\r\nconnection: close\r\n\r\n");
    client_stream
        .write_all(head.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    client_stream.flush().await.map_err(|e| e.to_string())?;
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if chunk.is_empty() {
                    continue;
                }
                client_stream
                    .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
                    .await
                    .map_err(|e| e.to_string())?;
                client_stream
                    .write_all(&chunk)
                    .await
                    .map_err(|e| e.to_string())?;
                client_stream
                    .write_all(b"\r\n")
                    .await
                    .map_err(|e| e.to_string())?;
                client_stream.flush().await.map_err(|e| e.to_string())?;
            }
            Ok(None) => break,
            Err(e) => return Err(format!("读取上游响应失败：{e}")),
        }
    }
    client_stream
        .write_all(b"0\r\n\r\n")
        .await
        .map_err(|e| e.to_string())?;
    client_stream.flush().await.map_err(|e| e.to_string())
}

fn version_matches(output: &str, expected: &str) -> bool {
    let expected = expected.trim().trim_start_matches('v');
    if expected.is_empty() {
        return true;
    }
    output.split_whitespace().any(|token| {
        let token = token.trim_matches(|c: char| {
            !c.is_ascii_alphanumeric() && c != '.' && c != '-' && c != '+'
        });
        let token = token.strip_prefix('v').unwrap_or(token);
        token == expected
    })
}

fn version_value(output: &str) -> String {
    let first_line = output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    first_line
        .split_whitespace()
        .find_map(|token| {
            let token = token.trim_matches(|c: char| {
                !c.is_ascii_alphanumeric() && c != '.' && c != '-' && c != '+'
            });
            let token = token.strip_prefix('v').unwrap_or(token);
            if token.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false)
                && token.contains('.')
            {
                Some(token.to_string())
            } else {
                None
            }
        })
        .unwrap_or_else(|| first_line.to_string())
}

async fn probe_version(program: &str, prefix_args: &[String]) -> Result<String, String> {
    let mut cmd = Command::new(program);
    cmd.args(prefix_args)
        .arg("--version")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = tokio::time::timeout(Duration::from_secs(15), cmd.output())
        .await
        .map_err(|_| "--version 超时".to_string())?
        .map_err(|e| format!("--version 启动失败：{e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let text = if !stdout.is_empty() { stdout } else { stderr };
    let first = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    if !out.status.success() && first.is_empty() {
        return Err(format!("--version 退出码 {:?}", out.status.code()));
    }
    if first.is_empty() {
        return Err("--version 无输出".into());
    }
    Ok(text)
}

fn bundled_gaiacpp_path(root: &Path) -> PathBuf {
    root.join("runtime")
        .join("gaiacpp")
        .join(BUNDLED_GAIACPP_VERSION)
        .join("gaiacpp.exe")
}

#[cfg(windows)]
fn ensure_medium_integrity(path: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let status = std::process::Command::new("icacls.exe")
        .arg(path)
        .arg("/setintegritylevel")
        .arg("M")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| format!("无法设置内置 gaiacpp 的完整性级别（{}）：{e}", path.display()))?;
    if !status.success() {
        return Err(format!(
            "无法设置内置 gaiacpp 的完整性级别（{}）：icacls 退出码 {:?}",
            path.display(),
            status.code()
        ));
    }
    Ok(())
}

fn bundled_gaiacpp_complete(dest: &Path) -> bool {
    std::fs::metadata(dest)
        .map(|meta| meta.is_file() && meta.len() == BUNDLED_GAIACPP.len() as u64)
        .unwrap_or(false)
}

fn remove_legacy_bundled_gaiacpp_dlls(dir: &Path) {
    for name in LEGACY_BUNDLED_GAIACPP_DLLS {
        let path = dir.join(name);
        if path.is_file() {
            if let Err(e) = std::fs::remove_file(&path) {
                tracing::warn!("无法清理旧版随附 DLL（{}）：{e}", path.display());
            }
        }
    }
}

fn ensure_bundled_gaiacpp(root: &Path) -> Result<PathBuf, String> {
    let dest = bundled_gaiacpp_path(root);
    if bundled_gaiacpp_complete(&dest) {
        #[cfg(windows)]
        if let Err(e) = ensure_medium_integrity(&dest) {
            tracing::warn!("{e}");
        }
        if let Some(dir) = dest.parent() {
            remove_legacy_bundled_gaiacpp_dlls(dir);
        }
        return Ok(dest);
    }
    let dir = dest.parent().ok_or("内置 gaiacpp 目标路径无效")?;
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("无法创建内置 gaiacpp 目录（{}）：{e}", dir.display()))?;
    let tmp = dir.join(format!(
        "gaiacpp.exe.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    if let Err(e) = std::fs::write(&tmp, BUNDLED_GAIACPP) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("无法写出内置 gaiacpp：{e}"));
    }
    if dest.exists() {
        let _ = std::fs::remove_file(&dest);
    }
    if let Err(e) = std::fs::rename(&tmp, &dest) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("无法启用内置 gaiacpp（{}）：{e}", dest.display()));
    }
    #[cfg(windows)]
    if let Err(e) = ensure_medium_integrity(&dest) {
        tracing::warn!("{e}");
    }
    remove_legacy_bundled_gaiacpp_dlls(dir);
    Ok(dest)
}

pub async fn locate(cfg: &AppConfig, root: &Path) -> Result<GaiaCppLocation, String> {
    // (候选路径, 是否用户显式指定)；显式路径版本不匹配时直接报错，不静默回退到内置版本。
    let mut candidates: Vec<(PathBuf, bool)> = Vec::new();
    let configured = cfg.gaiacpp.binary.trim();
    if !configured.is_empty() {
        candidates.push((PathBuf::from(configured), true));
    }
    let env_override = std::env::var("JIANPI_GAIACPP_BIN")
        .ok()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty());
    if let Some(path) = &env_override {
        candidates.push((PathBuf::from(path), true));
    }
    let expected_version = cfg.gaiacpp.managed_version.trim().to_string();
    let mut bundled_error: Option<String> = None;
    if configured.is_empty() && env_override.is_none() {
        match ensure_bundled_gaiacpp(root) {
            Ok(path) => candidates.push((path, false)),
            Err(e) => bundled_error = Some(e),
        }
    }
    let managed = if !expected_version.is_empty() {
        root.join("runtime")
            .join("gaiacpp")
            .join(&expected_version)
            .join("gaiacpp.exe")
    } else {
        root.join("runtime").join("gaiacpp").join("gaiacpp.exe")
    };
    if !candidates.iter().any(|(p, _)| p == &managed) {
        candidates.push((managed, false));
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for name in ["gaiacpp.exe", "gaiacpp.cmd", "gaiacpp.bat"] {
                let candidate = dir.join(name);
                if !candidates.iter().any(|(p, _)| p == &candidate) {
                    candidates.push((candidate, false));
                }
            }
        }
    }

    let mut last_error: Option<String> = None;
    let mut mismatch_error: Option<String> = None;
    for (path, explicit) in candidates {
        if !path.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let (program, prefix_args, display) = if ext == "cmd" || ext == "bat" {
            (
                "cmd.exe".to_string(),
                vec!["/C".to_string(), path.display().to_string()],
                format!("{}（cmd）", path.display()),
            )
        } else {
            (
                path.display().to_string(),
                Vec::new(),
                path.display().to_string(),
            )
        };
        let output = match probe_version(&program, &prefix_args).await {
            Ok(v) => v,
            Err(e) => {
                last_error = Some(format!("{}：{e}", path.display()));
                continue;
            }
        };
        if !expected_version.is_empty() && !version_matches(&output, &expected_version) {
            let actual = version_value(&output);
            let err = format!(
                "gaiacpp 版本不匹配：期望 {expected_version}，实际 {actual}（{}）。请更新 gaiacpp.managedVersion 或指定匹配的二进制",
                path.display()
            );
            if explicit {
                return Err(err);
            }
            mismatch_error = Some(err);
            continue;
        }
        let version = version_value(&output);
        return Ok(GaiaCppLocation {
            program,
            prefix_args,
            display,
            version: (!version.is_empty()).then_some(version),
            expected_version,
        });
    }

    if let Some(err) = mismatch_error {
        return Err(err);
    }
    let suffix = last_error
        .or(bundled_error)
        .map(|e| format!("（最后错误：{e}）"))
        .unwrap_or_default();
    let expected_note = if expected_version.is_empty() {
        BUNDLED_GAIACPP_VERSION.to_string()
    } else {
        expected_version
    };
    Err(format!(
        "未找到可用的 gaiacpp {expected_note}（内置 {BUNDLED_GAIACPP_VERSION} 解压失败或版本不匹配），且未找到外部二进制。可在 config.json 设置 gaiacpp.binary / 环境变量 JIANPI_GAIACPP_BIN{suffix}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tokio::sync::mpsc::UnboundedReceiver;

    fn temp_dir(tag: &str) -> PathBuf {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target");
        let dir = base.join(format!("gaiacpp-test-{tag}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).expect("create test dir");
        dir
    }

    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const FAKE_SCRIPT: &str = r#"
import fs from "node:fs";
import path from "node:path";
import http from "node:http";
import { fileURLToPath } from "node:url";

const dir = path.dirname(fileURLToPath(import.meta.url));
const scenario = fs.readFileSync(path.join(dir, "scenario.txt"), "utf8").trim();
const argv = process.argv.slice(2);
const port = Number(argv[argv.indexOf("--port") + 1]);
if (argv.includes("--version")) {
  console.log(scenario === "bad_version" ? "gaiacpp 9.9.9" : "gaiacpp 0.28.0");
  process.exit(0);
}
if (scenario === "startup_error") {
  process.stderr.write("fake startup failure\n");
  process.exit(1);
}
if (scenario === "stderr_exit") {
  process.stderr.write("fake fatal reason\n");
  process.exit(7);
}
if (scenario === "no_ready") {
  setInterval(() => {}, 1000);
} else {
  let confirmSeq = 0;
  const replies = new Map();
  const server = http.createServer((req, res) => {
    const token = (req.headers.authorization ?? "").replace(/^Bearer /, "");
    if (req.url === "/health") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ status: "ok", service: "fake-gaia" }));
      return;
    }
    if (token !== process.env.GAIA_GAIA_SIDECAR_TOKEN) {
      res.writeHead(401); res.end(); return;
    }
    if (req.url === "/v1/gaia/version") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ version: "0.28.0", apiVersion: "2.27" }));
      return;
    }
    const chunks = [];
    req.on("data", (chunk) => chunks.push(chunk));
    req.on("end", () => {
      let body = {};
      try { body = JSON.parse(Buffer.concat(chunks).toString("utf8") || "{}"); } catch {}
      const emit = (event) => res.write(`data: ${JSON.stringify(event)}\n\n`);
      if (req.url === "/v1/gaia/query" && req.method === "POST") {
        const query = body.query ?? "";
        const run_id = body.run_id;
        if (scenario === "exit_on_query") {
          process.stderr.write("boom from fake\n"); process.exit(9);
        }
        if (scenario === "error_turn") {
          res.writeHead(200, { "content-type": "text/event-stream" });
          emit({ type: "error", status: 500, detail: "model request failed: fake 500" }); res.end(); return;
        }
        res.writeHead(200, { "content-type": "text/event-stream" });
        if (scenario === "overflow") {
          res.write("data: " + JSON.stringify({ type: "token", delta: "x".repeat(4096) }) + "\n\n");
          res.end(); return;
        }
        if (scenario === "approval" || scenario === "approval_timeout") {
          const confirm_id = `confirm-${++confirmSeq}`;
          replies.set(run_id, { res, confirm_id });
          emit({ type: "needs_confirmation", run_id, action: "file_write", summary: "write hello.txt", confirm_id, risk: "write", always_scope: "session" });
          return;
        }
        if (scenario === "cancel") {
          replies.set(run_id, { res });
          emit({ type: "tool_call", tool: "bash_execute", args: { command: "ping -n 30 127.0.0.1" } });
          return;
        }
        if (query.trim() === "/model") {
          emit({ type: "final", answer: "- deepseek-flash\n- deepseek-chat", usage: { steps: 0 } }); res.end(); return;
        }
        if (query.trim().startsWith("/model ")) {
          const model = query.trim().slice(7);
          if (model === "bad-model") emit({ type: "error", detail: "unknown model" });
          else { emit({ type: "status", message: "model switched", model_id: model }); emit({ type: "final", answer: "", usage: { steps: 0 } }); }
          res.end(); return;
        }
        emit({ type: "token", delta: "OK" });
        emit({ type: "tool_call", tool: "file_read", args: { path: "a.txt" } });
        emit({ type: "tool_result", tool: "file_read", data: "GAIACPP_OK_123", preview: "GAIACPP_OK_123" });
        emit({ type: "token", delta: " done" });
        emit({ type: "final", answer: "OK done", usage: { steps: 2 } }); res.end(); return;
      }
      const match = req.url.match(/^\/v1\/gaia\/query\/([^/]+)\/(tool_decision|cancel|followup)$/);
      if (!match) { res.writeHead(404); res.end(); return; }
      const run_id = decodeURIComponent(match[1]);
      const action = match[2];
      const pending = replies.get(run_id);
      res.writeHead(200, { "content-type": "application/json" }); res.end(JSON.stringify({ ok: true }));
      if (action === "followup" && pending) { pending.res.write(`data: ${JSON.stringify({ type: "followup_taken", text: body.text })}\n\n`); return; }
      if (action === "cancel" && pending) { pending.res.write(`data: ${JSON.stringify({ type: "final", answer: "" })}\n\n`); pending.res.end(); replies.delete(run_id); return; }
      if (action === "tool_decision" && pending && body.confirm_id === pending.confirm_id) {
        if (body.decision === "timeout") {
          pending.res.write("data: " + JSON.stringify({ type: "final", answer: "denied-by-timeout" }) + "\n\n");
          pending.res.end(); replies.delete(run_id); return;
        }
        pending.res.write("data: " + JSON.stringify({ type: "token", delta: "decision:" + body.decision + ";" }) + "\n\n");
        pending.res.write(`data: ${JSON.stringify({ type: "final", answer: "" })}\n\n`); pending.res.end(); replies.delete(run_id);
      }
    });
  });
  server.listen(port, "127.0.0.1");
}
"#;

    fn write_fake(tag: &str, scenario: &str) -> (Cleanup, PathBuf) {
        let dir = temp_dir(tag);
        let cleanup = Cleanup(dir.clone());
        fs::write(dir.join("fake-gaiacpp.mjs"), FAKE_SCRIPT).expect("write fake script");
        let syntax = std::process::Command::new("node")
            .arg("--check")
            .arg(dir.join("fake-gaiacpp.mjs"))
            .output()
            .expect("run node syntax check");
        assert!(
            syntax.status.success(),
            "fake sidecar syntax error: {}",
            String::from_utf8_lossy(&syntax.stderr)
        );
        fs::write(dir.join("scenario.txt"), scenario).expect("write scenario");
        let cmd_path = dir.join("fake-gaiacpp.cmd");
        fs::write(
            &cmd_path,
            "@echo off\r\nnode \"%~dp0fake-gaiacpp.mjs\" %*\r\n",
        )
        .expect("write cmd wrapper");
        (cleanup, cmd_path)
    }

    fn test_config(dir: &Path, cmd_path: &Path) -> Arc<RwLock<AppConfig>> {
        let mut cfg = AppConfig::default();
        cfg.core = "gaiacpp".into();
        cfg.gaiacpp.binary = cmd_path.display().to_string();
        cfg.gaiacpp.managed_version = "0.28.0".into();
        cfg.gaiacpp.workspace = dir.join("work").display().to_string();
        Arc::new(RwLock::new(cfg))
    }

    fn small_limits() -> Limits {
        Limits {
            startup_timeout: Duration::from_secs(3),
            approval_timeout: Duration::from_secs(3),
            stop_grace: Duration::from_millis(300),
            max_line_bytes: 1024,
        }
    }

    #[test]
    fn attached_images_are_saved_under_scratch_and_noted_in_the_query() {
        let dir = temp_dir("attach-images");
        let cleanup = Cleanup(dir.clone());
        let cfg = Arc::new(RwLock::new(AppConfig::default()));
        let (rt, _rx) = GaiaCppRuntime::new_for_test(dir.clone(), cfg, small_limits(), None);
        let image = crate::runtime::ImageInput {
            name: "a.png".into(),
            mime_type: "image/png".into(),
            data: "aGVsbG8=".into(), // "hello"
        };
        let text = rt
            .with_attached_images("看看这张图", &[image])
            .expect("attach images");
        assert!(text.starts_with("看看这张图"));
        assert!(text.contains("analyze_image"), "note missing: {text}");
        let attachments = dir.join("gaiacpp").join("tmp").join("attachments");
        let files: Vec<PathBuf> = fs::read_dir(&attachments)
            .expect("attachments dir")
            .flatten()
            .map(|entry| entry.path())
            .collect();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].extension().and_then(|ext| ext.to_str()), Some("png"));
        assert_eq!(fs::read(&files[0]).expect("saved image"), b"hello");
        assert!(text.contains(&files[0].display().to_string()));
        drop(cleanup);
    }

    async fn wait_event(
        rx: &mut UnboundedReceiver<(String, Value)>,
        timeout: Duration,
        mut pred: impl FnMut(&str, &Value) -> bool,
    ) -> (String, Value) {
        let deadline = tokio::time::Instant::now() + timeout;
        let mut seen = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                panic!("timed out waiting for gaiacpp event: {seen:?}");
            }
            match tokio::time::timeout(left, rx.recv()).await {
                Ok(Some((channel, value))) => {
                    seen.push((channel.clone(), value.clone()));
                    if pred(&channel, &value) {
                        return (channel, value);
                    }
                }
                Ok(None) => panic!("event channel closed"),
                Err(_) => panic!("timed out waiting for gaiacpp event: {seen:?}"),
            }
        }
    }

    async fn wait_state(
        rx: &mut UnboundedReceiver<(String, Value)>,
        timeout: Duration,
        state: &str,
    ) -> Value {
        let (_, value) = wait_event(rx, timeout, |channel, value| {
            channel == AGENT_STATE_EVENT && value.get("state").and_then(Value::as_str) == Some(state)
        })
        .await;
        value
    }

    #[test]
    fn build_args_matches_protocol_and_requires_v1_base_url() {
        let mut cfg = GaiaCppConfig::default();
        cfg.effort = "high".into();
        let args = build_args(
            &cfg,
            Path::new("C:\\work"),
            Path::new("C:\\scratch"),
        )
        .unwrap();
        assert_eq!(args[0], "--host");
        assert_eq!(args[1], "127.0.0.1");
        assert_eq!(args[2], "--port");
        assert_eq!(args[3], "43210");
        assert!(args.windows(2).any(|w| w == ["--cwd", "C:\\work"]));
        assert!(args
            .windows(2)
            .any(|w| w == ["--base-url", "https://api.deepseek.com/v1"]));
        assert!(args.windows(2).any(|w| w == ["-m", "deepseek-flash"]));
        assert!(!args.iter().any(|arg| arg == "--api-key-env"));
        assert!(args
            .windows(2)
            .any(|w| w == ["--native-tools", "always"]));
        assert!(args.windows(2).any(|w| w == ["--ctx-size", "131072"]));
        assert!(args.windows(2).any(|w| w == ["--max-tokens", "8192"]));
        assert!(args.windows(2).any(|w| w == ["--effort", "high"]));
        assert!(args
            .windows(2)
            .any(|w| w == ["--allow-dir", "C:\\scratch"]));
        assert!(!args.iter().any(|a| a.contains("yolo")
            || a.contains("full-access")
            || a.contains("dangerously")));

        cfg.base_url = "https://api.deepseek.com".into();
        assert!(build_args(
            &cfg,
            Path::new("C:\\work"),
            Path::new("C:\\scratch")
        )
            .unwrap_err()
            .contains("/v1"));
        cfg.base_url = "https://api.deepseek.com/v1/".into();
        assert!(build_args(
            &cfg,
            Path::new("C:\\work"),
            Path::new("C:\\scratch")
        )
        .is_ok());
        cfg.effort = "two words".into();
        assert!(build_args(
            &cfg,
            Path::new("C:\\work"),
            Path::new("C:\\scratch")
        )
        .is_err());
    }

    #[test]
    fn query_classification_and_version_matching() {
        assert!(matches!(classify_query("/model"), QueryKind::ModelList));
        assert!(matches!(classify_query("/model  "), QueryKind::ModelList));
        assert!(matches!(
            classify_query("/model deepseek-chat"),
            QueryKind::ModelSwitch(id) if id == "deepseek-chat"
        ));
        assert!(matches!(classify_query("/models"), QueryKind::Chat));
        assert!(version_matches("gaiacpp 0.28.0\n", "0.28.0"));
        assert!(version_matches("v0.28.0", "0.28.0"));
        assert!(!version_matches("gaiacpp 0.28.01", "0.28.0"));
        assert_eq!(version_value("gaiacpp 0.28.0"), "0.28.0");
    }

    #[test]
    fn bundled_gaiacpp_is_the_expected_v0282_windows_binary() {
        assert_eq!(BUNDLED_GAIACPP_VERSION, "0.28.2");
        assert_eq!(BUNDLED_GAIACPP.len(), 17_927_168);
        assert!(BUNDLED_GAIACPP.starts_with(b"MZ"));
    }

    #[test]
    fn build_args_opencode_go_uses_go_endpoint_and_model_preset() {
        let mut cfg = GaiaCppConfig::default();
        cfg.provider = "opencode-go".into();
        let args = build_args(
            &cfg,
            Path::new("C:\\work"),
            Path::new("C:\\scratch"),
        )
        .unwrap();
        assert!(args.windows(2).any(|w| {
            w == [
                "--base-url",
                crate::config::OPENCODE_GO_BASE_URL,
            ]
        }));
        assert!(args
            .windows(2)
            .any(|w| w == ["-m", "deepseek-v4.1-flash"]));
        assert!(!args.iter().any(|arg| arg == "--api-key-env"));
        assert!(args.windows(2).any(|w| w == ["--effort", "high"]));

        cfg.model = "deepseek-v4-pro".into();
        let args = build_args(
            &cfg,
            Path::new("C:\\work"),
            Path::new("C:\\scratch"),
        )
        .unwrap();
        assert!(args.windows(2).any(|w| w == ["-m", "deepseek-v4-pro"]));
    }

    #[tokio::test]
    async fn opencode_session_proxy_injects_header_and_relays_response() {
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_addr = upstream_listener.local_addr().unwrap();
        let (seen_tx, seen_rx) = oneshot::channel::<String>();
        let upstream_task = tokio::spawn(async move {
            let mut seen_tx = Some(seen_tx);
            let (mut sock, _) = upstream_listener.accept().await.unwrap();
            let mut buf = Vec::<u8>::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = sock.read(&mut chunk).await.unwrap();
                assert!(n > 0);
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = find_bytes(&buf, b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..pos]).to_string();
                    let content_length = head
                        .lines()
                        .find_map(|line| {
                            let lower = line.to_ascii_lowercase();
                            lower
                                .strip_prefix("content-length:")
                                .and_then(|v| v.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if buf.len() >= pos + 4 + content_length {
                        if let Some(tx) = seen_tx.take() {
                            let _ = tx.send(head);
                        }
                        break;
                    }
                }
            }
            let response_body = "{\"ok\":true}";
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            );
            sock.write_all(response.as_bytes()).await.unwrap();
            sock.flush().await.unwrap();
        });

        let proxy = start_session_proxy(&format!("http://{upstream_addr}/v1"))
            .expect("start opencode session proxy");
        let proxy_host = proxy
            .base_url
            .strip_prefix("http://")
            .unwrap()
            .strip_suffix("/v1")
            .unwrap()
            .to_string();
        let mut stream = TcpStream::connect(&proxy_host).await.unwrap();
        let request = format!(
            "POST /v1/chat/completions HTTP/1.1\r\nHost: {proxy_host}\r\nAuthorization: Bearer test-key\r\nContent-Type: application/json\r\nContent-Length: 7\r\nConnection: close\r\n\r\n{{\"x\":1}}"
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.unwrap();
        let text = String::from_utf8_lossy(&response);
        assert!(text.starts_with("HTTP/1.1 200"), "response was {text}");
        assert!(text.contains("\"ok\":true"), "response was {text}");

        let seen_head = seen_rx.await.unwrap();
        let lower = seen_head.to_ascii_lowercase();
        assert!(
            lower.contains("x-opencode-session: jianpi-"),
            "upstream request head was {seen_head}"
        );
        assert!(
            lower.contains("authorization: bearer test-key"),
            "upstream request head was {seen_head}"
        );
        upstream_task.abort();
        drop(proxy);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn bundled_gaiacpp_extracts_to_managed_path_and_probes_version() {
        let root = temp_dir("bundled");
        let _cleanup = Cleanup(root.clone());
        // 模拟从旧版本地补丁构建升级：托管目录里还留着随附 DLL。
        let managed_dir = root.join("runtime").join("gaiacpp").join("0.28.2");
        fs::create_dir_all(&managed_dir).unwrap();
        for name in LEGACY_BUNDLED_GAIACPP_DLLS {
            fs::write(managed_dir.join(name), b"legacy dll").unwrap();
        }
        let path = ensure_bundled_gaiacpp(&root).expect("extract bundled gaiacpp");
        assert_eq!(
            path,
            root.join("runtime")
                .join("gaiacpp")
                .join("0.28.2")
                .join("gaiacpp.exe")
        );
        assert_eq!(
            fs::metadata(&path).expect("extracted metadata").len() as usize,
            BUNDLED_GAIACPP.len()
        );
        for name in LEGACY_BUNDLED_GAIACPP_DLLS {
            assert!(
                !managed_dir.join(name).exists(),
                "legacy dll {name} should be removed"
            );
        }
        let output = probe_version(path.to_str().unwrap(), &[])
            .await
            .expect("bundled gaiacpp --version");
        assert!(version_matches(&output, "0.28.2"));
        // 已存在且大小一致时直接复用，不会每次重写 18 MB 的运行时。
        assert_eq!(ensure_bundled_gaiacpp(&root).unwrap(), path);
    }

    #[tokio::test]
    async fn fake_process_streams_tools_models_and_clear_history() {
        let (cleanup, cmd_path) = write_fake("protocol", "normal");
        let root = cleanup.0.clone();
        let scratch = root.join("gaiacpp").join("tmp");
        let cfg = test_config(&root, &cmd_path);
        let (rt, mut rx) = GaiaCppRuntime::new_for_test(
            root,
            cfg.clone(),
            Limits {
                startup_timeout: Duration::from_secs(5),
                approval_timeout: Duration::from_secs(3),
                stop_grace: Duration::from_millis(300),
                max_line_bytes: 64 * 1024,
            },
            Some("test-key".into()),
        );
        let started = rt.start().await.expect("fake gaiacpp should start");
        assert_eq!(started["state"], "ready");
        let snap = rt.snapshot().await;
        assert_eq!(snap["state"], "ready");
        assert_eq!(snap["location"]["version"], "0.28.0");
        let initial_status = started["status"].clone();
        let scratch_text = scratch.display().to_string();
        assert_eq!(initial_status["allow_dir"], scratch_text);
        assert!(scratch.is_dir(), "gaiacpp scratch dir should exist");
        assert_eq!(initial_status["temp_env"], scratch_text);
        assert_eq!(initial_status["tmp_env"], scratch_text);
        assert_eq!(initial_status["tmpdir_env"], scratch_text);
        // gaiacpp 的 web_search 必须接到宿主的本地搜索桥（Bing → DuckDuckGo HTML）。
        let search_url = initial_status["web_search_url"].as_str().unwrap_or("");
        assert!(
            search_url.starts_with("http://127.66.66.66:") && search_url.ends_with("/html/"),
            "web_search_url was {search_url}"
        );
        let allowed_hosts = initial_status["web_allowed_hosts"]
            .as_str()
            .unwrap_or("");
        assert!(
            allowed_hosts.split(',').any(|h| h == "127.66.66.66"),
            "web_allowed_hosts was {allowed_hosts}"
        );

        rt.submit("hello", None).await.expect("submit");
        let mut saw_token = false;
        let mut saw_call = false;
        let mut saw_result = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
        loop {
            if tokio::time::Instant::now() >= deadline {
                panic!("did not see all protocol events");
            }
            let (_, value) = wait_event(&mut rx, Duration::from_secs(2), |c, _| {
                c == GAIACPP_EVENT || c == AGENT_STATE_EVENT
            })
            .await;
            match value.get("type").and_then(Value::as_str) {
                Some("token") => saw_token = true,
                Some("tool_call") => saw_call = true,
                Some("tool_result") => {
                    saw_result = value["data"] == "GAIACPP_OK_123";
                }
                Some("final") => break,
                _ => {}
            }
        }
        assert!(saw_token && saw_call && saw_result);
        wait_state(&mut rx, Duration::from_secs(2), "ready").await;

        // 串行 query：运行中再次 submit 必须被拒绝，而不是并发写 stdin。
        rt.submit("first", None).await.expect("first");
        let err = rt.submit("second", None).await.unwrap_err();
        assert!(err.contains("正在运行"));
        // 等第一轮 final 收尾。
        wait_event(&mut rx, Duration::from_secs(3), |c, v| {
            c == GAIACPP_EVENT && v["type"] == "final"
        })
        .await;
        wait_state(&mut rx, Duration::from_secs(2), "ready").await;

        // 模型切换：成功后写回独立字段 gaiacpp.model，不碰 Pi 的 agent 字段。
        {
            let mut c = cfg.write().await;
            c.agent.default_model = "pi-model".into();
            c.agent.session_id = "pi-session".into();
            c.gaiacpp.model = "deepseek-flash".into();
        }
        rt.set_model("deepseek-chat").await.expect("model switch");
        wait_event(&mut rx, Duration::from_secs(3), |c, v| {
            c == GAIACPP_EVENT && v["type"] == "model_changed" && v["model"] == "deepseek-chat"
        })
        .await;
        {
            let c = cfg.read().await;
            assert_eq!(c.gaiacpp.model, "deepseek-chat");
            assert_eq!(c.agent.default_model, "pi-model");
            assert_eq!(c.agent.session_id, "pi-session");
        }
        wait_state(&mut rx, Duration::from_secs(2), "ready").await;

        // 失败的模型切换不能覆盖已保存的模型。
        rt.set_model("bad-model").await.expect("send bad model");
        wait_event(&mut rx, Duration::from_secs(3), |c, v| {
            c == GAIACPP_EVENT && v["type"] == "error"
        })
        .await;
        wait_state(&mut rx, Duration::from_secs(2), "ready").await;
        assert_eq!(cfg.read().await.gaiacpp.model, "deepseek-chat");

        let old_session = rt.snapshot().await["sidecar"]["sessionId"].as_str().unwrap().to_string();
        rt.new_session().await.expect("new sidecar session");
        let new_session = rt.snapshot().await["sidecar"]["sessionId"].as_str().unwrap().to_string();
        assert_ne!(old_session, new_session);

        rt.stop().await.expect("stop");
        assert_eq!(rt.snapshot().await["state"], "stopped");
        drop(cleanup);
    }

    #[tokio::test]
    async fn fake_process_approval_allow_deny_always_and_timeout() {
        let (cleanup, cmd_path) = write_fake("approval", "approval");
        let root = cleanup.0.clone();
        let cfg = test_config(&root, &cmd_path);
        let (rt, mut rx) = GaiaCppRuntime::new_for_test(
            root,
            cfg,
            Limits {
                startup_timeout: Duration::from_secs(5),
                approval_timeout: Duration::from_millis(600),
                stop_grace: Duration::from_millis(300),
                max_line_bytes: 64 * 1024,
            },
            Some("test-key".into()),
        );
        let started = rt.start().await.expect("start");
        assert_eq!(started["state"], "ready");

        // allow：事件卡片 + 回执 + approval_resolved。
        rt.submit("write hello", None).await.expect("submit");
        let (_, confirm) = wait_event(&mut rx, Duration::from_secs(2), |c, v| {
            c == GAIACPP_EVENT && v["type"] == "needs_confirmation"
        })
        .await;
        let confirm_id = confirm["confirm_id"].as_str().unwrap().to_string();
        assert_eq!(confirm["action"], "file_write");
        let pending = rt.snapshot().await;
        assert_eq!(pending["pendingApprovals"].as_array().unwrap().len(), 1);
        assert!(rt.decide(&confirm_id, "maybe").await.is_err());
        let decided = rt.decide(&confirm_id, "allow").await.expect("allow");
        assert_eq!(decided["decision"], "allow");
        assert!(rt.decide(&confirm_id, "deny").await.is_err());
        wait_state(&mut rx, Duration::from_secs(2), "ready").await;

        // deny / always 走同样的回执。
        for decision in ["deny", "always"] {
            rt.submit("again", None).await.expect("submit");
            let (_, confirm) = wait_event(&mut rx, Duration::from_secs(2), |c, v| {
                c == GAIACPP_EVENT && v["type"] == "needs_confirmation"
            })
            .await;
            let id = confirm["confirm_id"].as_str().unwrap().to_string();
            rt.decide(&id, decision).await.expect("decide");
            wait_event(&mut rx, Duration::from_secs(2), |c, v| {
                c == GAIACPP_EVENT && v["type"] == "final"
            })
            .await;
            wait_state(&mut rx, Duration::from_secs(2), "ready").await;
        }

        // 不回答：宿主在自身超时后发送 timeout（拒绝），并清理待审批状态。
        rt.submit("timeout me", None).await.expect("submit");
        wait_event(&mut rx, Duration::from_secs(2), |c, v| {
            c == GAIACPP_EVENT && v["type"] == "needs_confirmation"
        })
        .await;
        wait_event(&mut rx, Duration::from_secs(2), |c, v| {
            c == GAIACPP_EVENT
                && v["type"] == "approval_resolved"
                && v["decision"] == "timeout"
                && v["reason"] == "timeout"
        })
        .await;
        wait_event(&mut rx, Duration::from_secs(2), |c, v| {
            c == GAIACPP_EVENT && v["type"] == "final" && v["answer"] == "denied-by-timeout"
        })
        .await;
        wait_state(&mut rx, Duration::from_secs(2), "ready").await;
        assert_eq!(
            rt.snapshot().await["pendingApprovals"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
        rt.stop().await.expect("stop");
        drop(cleanup);
    }

    #[tokio::test]
    async fn fake_process_auto_approval_and_switching_pending_approvals() {
        let (cleanup, cmd_path) = write_fake("auto-approval", "approval");
        let root = cleanup.0.clone();
        let cfg = test_config(&root, &cmd_path);
        let (rt, mut rx) = GaiaCppRuntime::new_for_test(
            root,
            Arc::clone(&cfg),
            Limits {
                startup_timeout: Duration::from_secs(5),
                approval_timeout: Duration::from_millis(600),
                stop_grace: Duration::from_millis(300),
                max_line_bytes: 64 * 1024,
            },
            Some("test-key".into()),
        );
        rt.start().await.expect("start");

        // 自动模式：新的 needs_confirmation 由宿主立即 allow，不进入待审批表。
        cfg.write().await.gaiacpp.approval_mode = "auto".into();
        rt.submit("write hello", None).await.expect("submit");
        let (_, confirm) = wait_event(&mut rx, Duration::from_secs(2), |c, v| {
            c == GAIACPP_EVENT && v["type"] == "needs_confirmation"
        })
        .await;
        let confirm_id = confirm["confirm_id"].as_str().unwrap().to_string();
        wait_event(&mut rx, Duration::from_secs(2), |c, v| {
            c == GAIACPP_EVENT
                && v["type"] == "approval_resolved"
                && v["confirm_id"] == confirm_id.as_str()
                && v["decision"] == "allow"
                && v["reason"] == "auto"
        })
        .await;
        assert_eq!(
            rt.snapshot().await["pendingApprovals"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
        let mut tokens = String::new();
        loop {
            let (_, value) = wait_event(&mut rx, Duration::from_secs(2), |c, _| {
                c == GAIACPP_EVENT || c == AGENT_STATE_EVENT
            })
            .await;
            if value.get("type").and_then(Value::as_str) == Some("token") {
                tokens.push_str(value["delta"].as_str().unwrap_or(""));
            }
            if value.get("type").and_then(Value::as_str) == Some("final") {
                break;
            }
        }
        assert!(tokens.contains("decision:allow"));
        wait_state(&mut rx, Duration::from_secs(2), "ready").await;

        // 手动模式下已经等待的审批，在切到 auto 后立即被自动允许。
        cfg.write().await.gaiacpp.approval_mode = "manual".into();
        rt.submit("manual then auto", None).await.expect("submit");
        let (_, confirm) = wait_event(&mut rx, Duration::from_secs(2), |c, v| {
            c == GAIACPP_EVENT && v["type"] == "needs_confirmation"
        })
        .await;
        let pending_id = confirm["confirm_id"].as_str().unwrap().to_string();
        assert_eq!(
            rt.snapshot().await["pendingApprovals"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        cfg.write().await.gaiacpp.approval_mode = "auto".into();
        assert_eq!(rt.approve_pending_automatically().await, 1);
        wait_event(&mut rx, Duration::from_secs(2), |c, v| {
            c == GAIACPP_EVENT
                && v["type"] == "approval_resolved"
                && v["confirm_id"] == pending_id.as_str()
                && v["decision"] == "allow"
                && v["reason"] == "auto"
        })
        .await;
        assert_eq!(
            rt.snapshot().await["pendingApprovals"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
        wait_state(&mut rx, Duration::from_secs(2), "ready").await;
        rt.stop().await.expect("stop");
        drop(cleanup);
    }

    #[tokio::test]
    async fn fake_process_cancel_and_error_turn_return_to_idle() {
        let (cleanup, cmd_path) = write_fake("cancel", "cancel");
        let root = cleanup.0.clone();
        let cfg = test_config(&root, &cmd_path);
        let (rt, mut rx) = GaiaCppRuntime::new_for_test(
            root.clone(),
            cfg,
            Limits {
                startup_timeout: Duration::from_secs(5),
                approval_timeout: Duration::from_secs(3),
                stop_grace: Duration::from_millis(300),
                max_line_bytes: 64 * 1024,
            },
            Some("test-key".into()),
        );
        rt.start().await.expect("start");
        wait_state(&mut rx, Duration::from_secs(2), "ready").await;
        rt.submit("ping", None).await.expect("submit");
        wait_state(&mut rx, Duration::from_secs(2), "busy").await;
        wait_event(&mut rx, Duration::from_secs(2), |c, v| {
            c == GAIACPP_EVENT && v["type"] == "tool_call" && v["tool"] == "bash_execute"
        })
        .await;
        let aborted = rt.abort().await.expect("abort");
        assert_eq!(aborted["cancelled"], true);
        wait_event(&mut rx, Duration::from_secs(2), |c, v| {
            c == GAIACPP_EVENT && v["type"] == "final" && v["answer"] == ""
        })
        .await;
        let state = wait_state(&mut rx, Duration::from_secs(2), "ready").await;
        assert_eq!(state["detail"], "已中止");
        assert_eq!(rt.snapshot().await["state"], "ready");
        // 空闲时 abort 不应写入协议。
        assert_eq!(rt.abort().await.unwrap()["cancelled"], false);
        rt.stop().await.expect("stop");
        drop(cleanup);

        let (cleanup, cmd_path) = write_fake("error-turn", "error_turn");
        let root = cleanup.0.clone();
        let cfg = test_config(&root, &cmd_path);
        let (rt, mut rx) = GaiaCppRuntime::new_for_test(
            root,
            cfg,
            small_limits(),
            Some("test-key".into()),
        );
        rt.start().await.expect("start");
        wait_state(&mut rx, Duration::from_secs(2), "ready").await;
        rt.submit("fail", None).await.expect("submit");
        wait_event(&mut rx, Duration::from_secs(2), |c, v| {
            c == GAIACPP_EVENT && v["type"] == "error" && v["detail"] == "model request failed: fake 500"
        })
        .await;
        wait_state(&mut rx, Duration::from_secs(2), "ready").await;
        assert_eq!(rt.snapshot().await["state"], "ready");
        rt.stop().await.expect("stop");
        drop(cleanup);
    }

    #[tokio::test]
    async fn fake_process_startup_failures_timeout_exit_and_overlong_line() {
        // 启动前就报错退出：start 返回 detail，状态 Failed。
        let (cleanup, cmd_path) = write_fake("startup-error", "startup_error");
        let cfg = test_config(&cleanup.0, &cmd_path);
        let (rt, _rx) = GaiaCppRuntime::new_for_test(
            cleanup.0.clone(),
            cfg,
            small_limits(),
            Some("test-key".into()),
        );
        let err = rt.start().await.unwrap_err();
        assert!(err.contains("fake startup failure"), "err was {err}");
        let snap = rt.snapshot().await;
        assert_eq!(snap["state"], "failed");
        assert!(snap["detail"].as_str().unwrap().contains("启动失败"));
        drop(cleanup);

        // 启动后一直不发 status：启动超时，状态 Failed。
        let (cleanup, cmd_path) = write_fake("no-ready", "no_ready");
        let cfg = test_config(&cleanup.0, &cmd_path);
        let (rt, _rx) = GaiaCppRuntime::new_for_test(
            cleanup.0.clone(),
            cfg,
            Limits {
                startup_timeout: Duration::from_millis(200),
                approval_timeout: Duration::from_secs(3),
                stop_grace: Duration::from_millis(200),
                max_line_bytes: 1024,
            },
            Some("test-key".into()),
        );
        let err = rt.start().await.unwrap_err();
        assert!(err.contains("启动超时"));
        assert_eq!(rt.snapshot().await["state"], "failed");
        drop(cleanup);

        // 就绪后异常退出：Failed + 退出码/stderr 原因。
        let (cleanup, cmd_path) = write_fake("exit-on-query", "exit_on_query");
        let cfg = test_config(&cleanup.0, &cmd_path);
        let (rt, mut rx) = GaiaCppRuntime::new_for_test(
            cleanup.0.clone(),
            cfg,
            small_limits(),
            Some("test-key".into()),
        );
        rt.start().await.expect("start");
        wait_state(&mut rx, Duration::from_secs(2), "ready").await;
        assert!(rt.submit("trigger exit", None).await.is_err());
        let (_, state) = wait_event(&mut rx, Duration::from_secs(3), |c, v| {
            c == AGENT_STATE_EVENT && v["state"] == "failed"
        })
        .await;
        let detail = state["detail"].as_str().unwrap();
        assert!(detail.contains("退出码 Some(9)"), "detail was {detail}");
        assert!(detail.contains("boom from fake"), "detail was {detail}");
        assert_eq!(rt.snapshot().await["state"], "failed");
        drop(cleanup);

        // 超长单行：kill 子进程并进入 Failed。
        let (cleanup, cmd_path) = write_fake("overflow", "overflow");
        let cfg = test_config(&cleanup.0, &cmd_path);
        let (rt, mut rx) = GaiaCppRuntime::new_for_test(
            cleanup.0.clone(),
            cfg,
            small_limits(),
            Some("test-key".into()),
        );
        rt.start().await.expect("start");
        wait_state(&mut rx, Duration::from_secs(2), "ready").await;
        rt.submit("overflow", None).await.expect("submit overflow");
        let (_, overflow) = wait_event(&mut rx, Duration::from_secs(3), |c, v| {
            c == GAIACPP_EVENT && v["type"] == "error"
        })
        .await;
        assert!(overflow["detail"].as_str().unwrap().contains("8 MB 上限"));
        wait_state(&mut rx, Duration::from_secs(2), "ready").await;
        rt.stop().await.expect("stop oversized frame sidecar");
        drop(cleanup);

        // 版本校验：配置期望 0.28.0，实际 9.9.9 时拒绝启动。
        let (cleanup, cmd_path) = write_fake("bad-version", "bad_version");
        let cfg = test_config(&cleanup.0, &cmd_path);
        let (rt, _rx) = GaiaCppRuntime::new_for_test(
            cleanup.0.clone(),
            cfg,
            small_limits(),
            Some("test-key".into()),
        );
        let err = rt.start().await.unwrap_err();
        assert!(err.contains("版本不匹配"), "err was {err}");
        assert!(err.contains("9.9.9"), "err was {err}");
        drop(cleanup);
    }

    /// 真实 gaiacpp 冒烟测试默认不跑；设置 JIANPI_GAIACPP_REAL_SMOKE=1 才执行。
    /// 需要可用的 gaiacpp v0.28.2 二进制（JIANPI_GAIACPP_BIN 或数据目录 runtime/gaiacpp/0.28.2）
    /// 以及 DeepSeek Key（Windows 凭据 provider/deepseek 或环境变量 DEEPSEEK_API_KEY）。
    #[tokio::test]
    async fn real_gaiacpp_smoke_is_env_gated() {
        if std::env::var("JIANPI_GAIACPP_REAL_SMOKE").as_deref() != Ok("1") {
            return;
        }
        let root = std::env::var("JIANPI_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("target")
                    .join("gaiacpp-real-smoke")
            });
        fs::create_dir_all(&root).expect("create smoke root");
        let mut cfg = AppConfig::default();
        cfg.core = "gaiacpp".into();
        if let Ok(provider) = std::env::var("JIANPI_GAIACPP_SMOKE_PROVIDER") {
            if !provider.trim().is_empty() {
                cfg.gaiacpp.provider = provider.trim().to_string();
            }
        }
        if let Ok(bin) = std::env::var("JIANPI_GAIACPP_BIN") {
            if !bin.trim().is_empty() {
                cfg.gaiacpp.binary = bin.trim().to_string();
            }
        }
        if let Ok(url) = std::env::var("JIANPI_GAIACPP_SMOKE_BASE_URL") {
            if !url.trim().is_empty() {
                cfg.gaiacpp.base_url = url.trim().to_string();
            }
        }
        if let Ok(model) = std::env::var("JIANPI_GAIACPP_SMOKE_MODEL") {
            if !model.trim().is_empty() {
                cfg.gaiacpp.model = model.trim().to_string();
            }
        }
        let cfg = Arc::new(RwLock::new(cfg));
        let key_override = std::env::var("JIANPI_GAIACPP_SMOKE_API_KEY")
            .ok()
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());
        let (rt, mut rx) =
            GaiaCppRuntime::new_for_test(root, cfg, Limits::default(), key_override);
        rt.start().await.expect("real gaiacpp should start with configured key");
        wait_state(&mut rx, Duration::from_secs(5), "ready").await;
        rt.submit("只回复：OK", None).await.expect("submit smoke query");
        let mut answer = String::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(!left.is_zero(), "real gaiacpp smoke timed out; answer={answer}");
            let (_, value) = wait_event(&mut rx, left, |c, v| {
                c == GAIACPP_EVENT
                    && matches!(
                        v.get("type").and_then(Value::as_str),
                        Some("token" | "final" | "error")
                    )
            })
            .await;
            match value.get("type").and_then(Value::as_str) {
                Some("token") => answer.push_str(value["delta"].as_str().unwrap_or("")),
                Some("final") => {
                    let final_answer = value["answer"].as_str().unwrap_or("");
                    if answer.trim().is_empty() {
                        answer = final_answer.to_string();
                    }
                    break;
                }
                Some("error") => panic!(
                    "real gaiacpp returned error: {}",
                    value["detail"].as_str().unwrap_or("")
                ),
                _ => {}
            }
        }
        assert!(
            answer.to_uppercase().contains("OK"),
            "unexpected real gaiacpp answer: {answer:?}"
        );
        rt.stop().await.expect("stop real gaiacpp");
    }

    // ------------------------------------------------------------------
    // 真实多轮长程验收（默认不跑）：JIANPI_GAIACPP_REAL_ACCEPTANCE=1。
    // 真实凭据来自 Windows 凭据管理器（provider/deepseek 或 provider/opencode）；
    // 可用 JIANPI_GAIACPP_SMOKE_PROVIDER / JIANPI_GAIACPP_SMOKE_MODEL 指定 provider 与模型。
    // ------------------------------------------------------------------

    const ACCEPTANCE_TURN_TIMEOUT: Duration = Duration::from_secs(300);

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum AcceptanceApproval {
        Allow,
        Deny,
        Always,
        Auto,
        Timeout,
    }

    #[derive(Default)]
    struct AcceptanceTurn {
        answer: String,
        statuses: Vec<Value>,
        history_cuts: Vec<Value>,
        approvals: Vec<Value>,
        resolved: Vec<Value>,
        tools: Vec<Value>,
        error: Option<Value>,
        elapsed_ms: u128,
    }

    fn acceptance_enabled() -> bool {
        std::env::var("JIANPI_GAIACPP_REAL_ACCEPTANCE").as_deref() == Ok("1")
    }

    fn acceptance_root(tag: &str) -> PathBuf {
        let base = std::env::var("JIANPI_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("target")
                    .join("gaiacpp-real-acceptance")
            });
        let root = base.join(tag);
        fs::create_dir_all(&root).expect("create acceptance root");
        root
    }

    fn acceptance_config(root: &Path) -> AppConfig {
        let mut cfg = AppConfig::default();
        cfg.core = "gaiacpp".into();
        if let Ok(provider) = std::env::var("JIANPI_GAIACPP_SMOKE_PROVIDER") {
            if !provider.trim().is_empty() {
                cfg.gaiacpp.provider = provider.trim().to_string();
            }
        }
        if let Ok(bin) = std::env::var("JIANPI_GAIACPP_BIN") {
            if !bin.trim().is_empty() {
                cfg.gaiacpp.binary = bin.trim().to_string();
            }
        }
        if let Ok(url) = std::env::var("JIANPI_GAIACPP_SMOKE_BASE_URL") {
            if !url.trim().is_empty() {
                cfg.gaiacpp.base_url = url.trim().to_string();
            }
        }
        if let Ok(model) = std::env::var("JIANPI_GAIACPP_SMOKE_MODEL") {
            if !model.trim().is_empty() {
                cfg.gaiacpp.model = model.trim().to_string();
            }
        }
        if let Ok(effort) = std::env::var("JIANPI_GAIACPP_ACCEPTANCE_EFFORT") {
            if !effort.trim().is_empty() {
                cfg.gaiacpp.effort = effort.trim().to_string();
            }
        }
        cfg.gaiacpp.workspace = root.join("workspace").display().to_string();
        cfg
    }

    async fn drive_real_turn(
        rt: &Arc<GaiaCppRuntime>,
        rx: &mut UnboundedReceiver<(String, Value)>,
        text: &str,
        context: &[Value],
        action: AcceptanceApproval,
        timeout: Duration,
    ) -> AcceptanceTurn {
        let started = Instant::now();
        rt.submit_with_context(text, None, context)
            .await
            .expect("submit real gaiacpp query");
        let mut out = AcceptanceTurn::default();
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(
                !left.is_zero(),
                "real gaiacpp turn timed out after {} ms; statuses={:?} approvals={:?}",
                timeout.as_millis(),
                out.statuses,
                out.approvals
            );
            let (channel, value) = tokio::time::timeout(left, rx.recv())
                .await
                .expect("waiting for gaiacpp event timed out")
                .expect("gaiacpp event channel closed");
            if channel != GAIACPP_EVENT {
                continue;
            }
            match value.get("type").and_then(Value::as_str).unwrap_or("") {
                "status" => {
                    if value.get("history_cut").is_some() {
                        out.history_cuts.push(value.clone());
                    }
                    out.statuses.push(value);
                }
                "needs_confirmation" => {
                    out.approvals.push(value.clone());
                    if matches!(
                        action,
                        AcceptanceApproval::Allow
                            | AcceptanceApproval::Deny
                            | AcceptanceApproval::Always
                    ) {
                        let confirm_id = value
                            .get("confirm_id")
                            .and_then(Value::as_str)
                            .expect("needs_confirmation without confirm_id");
                        let decision = match action {
                            AcceptanceApproval::Allow => "allow",
                            AcceptanceApproval::Deny => "deny",
                            AcceptanceApproval::Always => "always",
                            _ => unreachable!(),
                        };
                        rt.decide(confirm_id, decision)
                            .await
                            .expect("send real approval decision");
                    }
                }
                "approval_resolved" => out.resolved.push(value),
                "token" => out
                    .answer
                    .push_str(value.get("delta").and_then(Value::as_str).unwrap_or("")),
                "tool_call" | "tool_result" => out.tools.push(value),
                "final" => {
                    let final_answer = value.get("answer").and_then(Value::as_str).unwrap_or("");
                    if out.answer.trim().is_empty() {
                        out.answer = final_answer.to_string();
                    }
                    break;
                }
                "error" => {
                    out.error = Some(value);
                    break;
                }
                _ => {}
            }
        }
        out.elapsed_ms = started.elapsed().as_millis();
        out
    }

    fn acceptance_notes(index: usize) -> String {
        let mut notes = String::new();
        for line in 0..90 {
            notes.push_str(&format!(
                "第 {index}-{line:02} 条值班资料：区域 A{index}，机柜 R{line:02}，温度 {}.{}°C，电压 {}.{}V，链路正常，值班员 王{}，备注：巡检无异常，交接班继续观察。\n",
                line % 10,
                20 + line % 5,
                200 + (line % 5) * 10,
                line % 10,
                "五六七八九".chars().nth((index + line) % 5).unwrap_or('五'),
            ));
        }
        notes
    }

    fn acceptance_resolved(turn: &AcceptanceTurn, decision: &str, reason: &str) -> bool {
        turn.resolved.iter().any(|e| {
            e.get("decision").and_then(Value::as_str) == Some(decision)
                && e.get("reason").and_then(Value::as_str) == Some(reason)
        })
    }

    #[test]
    fn context_is_grouped_into_complete_turns_for_gaiacpp() {
        let context = vec![
            json!({"role": "user", "content": "u1"}),
            json!({"role": "assistant", "content": "a1"}),
            json!({"role": "user", "content": "u2"}),
            json!({"role": "assistant", "content": "a2"}),
        ];
        let turns = text_turns_from_context(&context).expect("turns");
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].len(), 2);
        assert_eq!(turns[0][0]["role"], "user");
        assert_eq!(turns[0][1]["content"], "a1");
        assert_eq!(turns[1][0]["content"], "u2");
        assert_eq!(turns[1][1]["content"], "a2");
        assert!(text_turns_from_context(&[]).is_none());
        assert!(text_turns_from_context(&[json!({"role": "system", "content": "s"})]).is_none());
    }

    /// 真实多轮长程：前端每轮回传全文上下文，gaiacpp 在小窗口下触发整段会话摘要压缩，
    /// 压缩后仍能回答第一轮给出的编号。
    #[tokio::test]
    async fn real_gaiacpp_acceptance_long_context_is_env_gated() {
        if !acceptance_enabled() {
            return;
        }
        let root = acceptance_root("long-context");
        let mut cfg = acceptance_config(&root);
        // 小窗口让摘要压缩在几轮内发生；低于约 38K 时系统提示会占满预算、退回丢弃最旧轮次。
        cfg.gaiacpp.ctx_size = 40960;
        cfg.gaiacpp.approval_mode = "manual".into();
        let cfg = Arc::new(RwLock::new(cfg));
        let (rt, mut rx) = GaiaCppRuntime::new_for_test(root.clone(), cfg, Limits::default(), None);
        rt.start().await.expect("real gaiacpp should start for long-context");
        wait_state(&mut rx, Duration::from_secs(15), "ready").await;

        let code = "K7-ALPHA-3219";
        let mut context: Vec<Value> = Vec::new();
        let mut summary_cut: Option<Value> = None;
        let mut turns_used = 0usize;
        for index in 1..=10 {
            let text = if index == 1 {
                format!(
                    "请记住我的储物柜编号是 {code}。下面是一批值班资料，只需回复“已记录”。\n\n{}",
                    acceptance_notes(index)
                )
            } else {
                format!(
                    "继续记录第 {index} 批值班资料，只需回复“已记录”。\n\n{}",
                    acceptance_notes(index)
                )
            };
            let turn = drive_real_turn(
                &rt,
                &mut rx,
                &text,
                &context,
                AcceptanceApproval::Deny,
                ACCEPTANCE_TURN_TIMEOUT,
            )
            .await;
            assert!(
                turn.error.is_none(),
                "long-context turn {index} failed: {:?}",
                turn.error
            );
            assert!(
                !turn.answer.trim().is_empty(),
                "long-context turn {index} had an empty answer"
            );
            context.push(json!({"role": "user", "content": text}));
            context.push(json!({"role": "assistant", "content": turn.answer}));
            turns_used = index;
            println!(
                "[acceptance] long-context turn {index}: {} ms, history_cuts={:?}",
                turn.elapsed_ms, turn.history_cuts
            );
            summary_cut = turn
                .history_cuts
                .iter()
                .find(|cut| {
                    cut.get("message")
                        .and_then(Value::as_str)
                        .map(|m| m.starts_with("Summarized "))
                        .unwrap_or(false)
                })
                .cloned();
            if summary_cut.is_some() {
                assert!(
                    turn.statuses.iter().any(|s| {
                        s.get("phase").and_then(Value::as_str) == Some("summarizing")
                            && s.get("message")
                                .and_then(Value::as_str)
                                .map(|m| m.starts_with("Summarizing "))
                                .unwrap_or(false)
                    }),
                    "summary completion event without the summarizing progress event: {:?}",
                    turn.statuses
                );
                break;
            }
        }
        let cut = summary_cut.unwrap_or_else(|| {
            panic!("gaiacpp did not summarize history within {turns_used} real turns")
        });
        let folded = cut["history_cut"]["turns"].as_u64().unwrap_or(0);
        assert!(folded >= 1, "summary event folded no turns: {cut:?}");
        println!(
            "[acceptance] summarized {folded} turns after {turns_used} turns; tokens={}",
            cut["history_cut"]["tokens"]
        );

        let recall = drive_real_turn(
            &rt,
            &mut rx,
            "我的储物柜编号是多少？只回复编号。",
            &context,
            AcceptanceApproval::Deny,
            ACCEPTANCE_TURN_TIMEOUT,
        )
        .await;
        assert!(recall.error.is_none(), "recall turn failed: {:?}", recall.error);
        assert!(
            recall.answer.to_uppercase().contains(code),
            "history summary lost the first-turn code: {:?}",
            recall.answer
        );
        println!(
            "[acceptance] recall after summary: {:?} ({} ms)",
            recall.answer.trim(),
            recall.elapsed_ms
        );
        rt.stop().await.expect("stop real gaiacpp");
    }

    #[derive(Default, Debug, Clone, Copy)]
    struct InjectorCounters {
        chat_requests: usize,
        injected_429: usize,
        forwarded: usize,
    }

    /// 本地注入代理：前 `inject_count` 次 chat/completions 返回 429 + Retry-After: 0，
    /// 其余请求原样流式转发给真实 provider，用来验证 gaiacpp 的真实限流重试链路。
    struct RateLimitInjector {
        base_url: String,
        counters: Arc<std::sync::Mutex<InjectorCounters>>,
        shutdown: Option<oneshot::Sender<()>>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for RateLimitInjector {
        fn drop(&mut self) {
            if let Some(tx) = self.shutdown.take() {
                let _ = tx.send(());
            }
            self.task.abort();
        }
    }

    impl RateLimitInjector {
        async fn start(upstream_base: &str, inject_count: usize) -> Self {
            let std_listener =
                std::net::TcpListener::bind("127.0.0.1:0").expect("bind rate-limit injector");
            std_listener
                .set_nonblocking(true)
                .expect("configure rate-limit injector");
            let addr = std_listener.local_addr().expect("rate-limit injector addr");
            let listener =
                TcpListener::from_std(std_listener).expect("start rate-limit injector");
            let upstream = upstream_base.trim_end_matches('/').to_string();
            let counters = Arc::new(std::sync::Mutex::new(InjectorCounters::default()));
            let client = reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(30))
                .build()
                .expect("create injector client");
            let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
            let shared = Arc::clone(&counters);
            let task = tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = &mut shutdown_rx => break,
                        accepted = listener.accept() => {
                            match accepted {
                                Ok((stream, _)) => {
                                    let client = client.clone();
                                    let upstream = upstream.clone();
                                    let counters = Arc::clone(&shared);
                                    tokio::spawn(async move {
                                        if let Err(e) = handle_injector_connection(
                                            stream, client, &upstream, counters, inject_count,
                                        )
                                        .await
                                        {
                                            eprintln!("[acceptance] rate-limit injector: {e}");
                                        }
                                    });
                                }
                                Err(_) => break,
                            }
                        }
                    }
                }
            });
            Self {
                base_url: format!("http://127.0.0.1:{}/v1", addr.port()),
                counters,
                shutdown: Some(shutdown_tx),
                task,
            }
        }

        fn counters(&self) -> InjectorCounters {
            *self.counters.lock().expect("injector counters")
        }
    }

    async fn handle_injector_connection(
        mut stream: TcpStream,
        client: reqwest::Client,
        upstream: &str,
        counters: Arc<std::sync::Mutex<InjectorCounters>>,
        inject_count: usize,
    ) -> Result<(), String> {
        let (method, target, headers, body) = read_http_request(&mut stream).await?;
        let is_chat = target
            .split('?')
            .next()
            .unwrap_or(&target)
            .ends_with("/chat/completions");
        let inject = if is_chat {
            let mut state = counters.lock().expect("injector counters");
            state.chat_requests += 1;
            if state.chat_requests <= inject_count {
                state.injected_429 += 1;
                true
            } else {
                false
            }
        } else {
            false
        };
        if inject {
            let payload = json!({
                "error": {
                    "message": "rate limit injected by JianPi acceptance test",
                    "type": "rate_limit_error",
                    "code": "rate_limit_exceeded"
                }
            })
            .to_string();
            let response = format!(
                "HTTP/1.1 429 Too Many Requests\r\ncontent-type: application/json\r\nretry-after: 0\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
                payload.len()
            );
            stream
                .write_all(response.as_bytes())
                .await
                .map_err(|e| e.to_string())?;
            return stream.flush().await.map_err(|e| e.to_string());
        }
        let suffix = target.strip_prefix("/v1").unwrap_or(&target);
        let url = format!("{upstream}{suffix}");
        let method = reqwest::Method::from_bytes(method.as_bytes())
            .map_err(|e| format!("invalid injector method: {e}"))?;
        let mut builder = client.request(method, &url);
        for (name, value) in &headers {
            let lower = name.to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "host"
                    | "content-length"
                    | "transfer-encoding"
                    | "connection"
                    | "keep-alive"
                    | "proxy-connection"
                    | "upgrade"
                    | "accept-encoding"
                    | "expect"
            ) {
                continue;
            }
            builder = builder.header(name.as_str(), value.as_str());
        }
        let mut response = builder
            .body(body)
            .send()
            .await
            .map_err(|e| format!("injector upstream request failed: {e}"))?;
        {
            let mut state = counters.lock().expect("injector counters");
            state.forwarded += 1;
        }
        let status = response.status();
        let mut head = format!(
            "HTTP/1.1 {} {}\r\n",
            status.as_u16(),
            status.canonical_reason().unwrap_or("OK")
        );
        for (name, value) in response.headers() {
            let lower = name.as_str().to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "content-length"
                    | "transfer-encoding"
                    | "connection"
                    | "keep-alive"
                    | "proxy-connection"
                    | "upgrade"
            ) {
                continue;
            }
            if let Ok(value) = value.to_str() {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
        }
        head.push_str("transfer-encoding: chunked\r\nconnection: close\r\n\r\n");
        stream
            .write_all(head.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        stream.flush().await.map_err(|e| e.to_string())?;
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if chunk.is_empty() {
                        continue;
                    }
                    stream
                        .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
                        .await
                        .map_err(|e| e.to_string())?;
                    stream
                        .write_all(&chunk)
                        .await
                        .map_err(|e| e.to_string())?;
                    stream
                        .write_all(b"\r\n")
                        .await
                        .map_err(|e| e.to_string())?;
                    stream.flush().await.map_err(|e| e.to_string())?;
                }
                Ok(None) => break,
                Err(e) => return Err(format!("injector reading upstream failed: {e}")),
            }
        }
        stream
            .write_all(b"0\r\n\r\n")
            .await
            .map_err(|e| e.to_string())?;
        stream.flush().await.map_err(|e| e.to_string())
    }

    /// 真实限流重试：真实 provider 前面挂一个只注入 429 的本地回环代理，
    /// 前两次 chat/completions 返回 429 + Retry-After: 0，gaiacpp 重试后拿到真实回答。
    #[tokio::test]
    async fn real_gaiacpp_acceptance_rate_limit_retry_is_env_gated() {
        if !acceptance_enabled() {
            return;
        }
        let root = acceptance_root("rate-limit");
        let mut cfg = acceptance_config(&root);
        let real_base = normalize_base_url(&cfg.gaiacpp.effective_base_url())
            .expect("real provider base url");
        let injector = RateLimitInjector::start(&real_base, 2).await;
        cfg.gaiacpp.base_url = injector.base_url.clone();
        cfg.gaiacpp.approval_mode = "auto".into();
        let cfg = Arc::new(RwLock::new(cfg));
        let (rt, mut rx) = GaiaCppRuntime::new_for_test(root.clone(), cfg, Limits::default(), None);
        rt.start().await.expect("real gaiacpp should start for rate-limit");
        wait_state(&mut rx, Duration::from_secs(15), "ready").await;

        let turn = drive_real_turn(
            &rt,
            &mut rx,
            "只回复：RETRY_OK",
            &[],
            AcceptanceApproval::Auto,
            ACCEPTANCE_TURN_TIMEOUT,
        )
        .await;
        let counters = injector.counters();
        println!(
            "[acceptance] rate-limit: {} ms, counters={counters:?}, statuses={:?}",
            turn.elapsed_ms,
            turn.statuses
                .iter()
                .filter_map(|s| s.get("message").and_then(Value::as_str))
                .collect::<Vec<_>>()
        );
        assert!(turn.error.is_none(), "rate-limit turn failed: {:?}", turn.error);
        assert!(
            turn.answer.to_uppercase().contains("RETRY_OK"),
            "unexpected answer after 429 retries: {:?}",
            turn.answer
        );
        assert_eq!(counters.injected_429, 2, "expected two injected 429s: {counters:?}");
        assert!(
            counters.forwarded >= 1,
            "no request reached the real provider: {counters:?}"
        );
        let retry_statuses: Vec<&str> = turn
            .statuses
            .iter()
            .filter_map(|s| s.get("message").and_then(Value::as_str))
            .filter(|m| m.to_lowercase().contains("retry"))
            .collect();
        assert!(
            retry_statuses.len() >= 2,
            "expected gaiacpp retry warnings for both 429s: {retry_statuses:?}"
        );
        rt.stop().await.expect("stop real gaiacpp");
    }

    /// 真实审批全链路：真实模型调用 file_write，宿主手动审批 allow / deny / always /
    /// 超时与显式 auto 模式，并验证文件副作用与 approval_resolved 事件。
    #[tokio::test]
    async fn real_gaiacpp_acceptance_approval_chain_is_env_gated() {
        if !acceptance_enabled() {
            return;
        }
        let root = acceptance_root("approvals");
        let mut cfg = acceptance_config(&root);
        cfg.gaiacpp.approval_mode = "manual".into();
        let workspace = PathBuf::from(&cfg.gaiacpp.workspace);
        if workspace.exists() {
            fs::remove_dir_all(&workspace).expect("clean approval workspace");
        }
        let cfg = Arc::new(RwLock::new(cfg));
        let limits = Limits {
            approval_timeout: Duration::from_secs(5),
            ..Limits::default()
        };
        let (rt, mut rx) = GaiaCppRuntime::new_for_test(root.clone(), cfg.clone(), limits, None);
        rt.start().await.expect("real gaiacpp should start for approvals");
        wait_state(&mut rx, Duration::from_secs(15), "ready").await;

        let write_prompt = |name: &str, content: &str| {
            format!(
                "请使用 file_write 工具在当前工作目录创建文件 {name}，内容严格为 {content}（不要使用 bash）。写完后只回复：WRITTEN。"
            )
        };

        // 1) 允许一次：文件落盘，事件 reason=user。
        let allow_file = workspace.join("allow-once.txt");
        let turn = drive_real_turn(
            &rt,
            &mut rx,
            &write_prompt("allow-once.txt", "ALLOW_ONCE_OK"),
            &[],
            AcceptanceApproval::Allow,
            ACCEPTANCE_TURN_TIMEOUT,
        )
        .await;
        assert!(turn.error.is_none(), "allow turn failed: {:?}", turn.error);
        assert!(
            turn.approvals
                .iter()
                .any(|e| e.get("action").and_then(Value::as_str) == Some("file_write")),
            "expected a real file_write approval card: {:?}",
            turn.approvals
        );
        assert!(
            turn.tools.iter().any(|e| {
                e.get("type").and_then(Value::as_str) == Some("tool_result")
                    && e.get("tool").and_then(Value::as_str) == Some("file_write")
            }),
            "allowed file_write produced no tool_result: {:?}",
            turn.tools
        );
        assert!(
            acceptance_resolved(&turn, "allow", "user"),
            "missing approval_resolved allow/user: {:?}",
            turn.resolved
        );
        assert_eq!(
            fs::read_to_string(&allow_file).unwrap_or_default().trim(),
            "ALLOW_ONCE_OK",
            "file_write was allowed but the file content is wrong: {}",
            allow_file.display()
        );
        println!("[acceptance] approval allow: {} ms", turn.elapsed_ms);

        // 2) 拒绝：文件不出现，事件 reason=user。
        let deny_file = workspace.join("deny-once.txt");
        let turn = drive_real_turn(
            &rt,
            &mut rx,
            &write_prompt("deny-once.txt", "DENY_ONCE_SHOULD_NOT_EXIST"),
            &[],
            AcceptanceApproval::Deny,
            ACCEPTANCE_TURN_TIMEOUT,
        )
        .await;
        assert!(turn.error.is_none(), "deny turn failed: {:?}", turn.error);
        assert!(!turn.approvals.is_empty(), "deny turn never asked for approval");
        assert!(
            acceptance_resolved(&turn, "deny", "user"),
            "missing approval_resolved deny/user: {:?}",
            turn.resolved
        );
        assert!(
            !deny_file.exists(),
            "denied file_write still created {}",
            deny_file.display()
        );
        println!("[acceptance] approval deny: {} ms", turn.elapsed_ms);

        // 3) 宿主超时：5 秒后自动回执 timeout，文件不出现。
        let timeout_file = workspace.join("timeout-once.txt");
        let turn = drive_real_turn(
            &rt,
            &mut rx,
            &write_prompt("timeout-once.txt", "TIMEOUT_SHOULD_NOT_EXIST"),
            &[],
            AcceptanceApproval::Timeout,
            ACCEPTANCE_TURN_TIMEOUT,
        )
        .await;
        assert!(turn.error.is_none(), "timeout turn failed: {:?}", turn.error);
        assert!(
            acceptance_resolved(&turn, "timeout", "timeout"),
            "missing approval_resolved timeout/timeout: {:?}",
            turn.resolved
        );
        assert!(
            !timeout_file.exists(),
            "timed-out file_write still created {}",
            timeout_file.display()
        );
        assert!(
            turn.elapsed_ms >= 4000,
            "approval timeout returned too early: {} ms",
            turn.elapsed_ms
        );
        println!("[acceptance] approval timeout: {} ms", turn.elapsed_ms);

        // 4) 显式 auto 模式：宿主自动回执 allow，reason=auto，文件落盘。
        cfg.write().await.gaiacpp.approval_mode = "auto".into();
        let auto_file = workspace.join("auto-once.txt");
        let turn = drive_real_turn(
            &rt,
            &mut rx,
            &write_prompt("auto-once.txt", "AUTO_ALLOW_OK"),
            &[],
            AcceptanceApproval::Auto,
            ACCEPTANCE_TURN_TIMEOUT,
        )
        .await;
        cfg.write().await.gaiacpp.approval_mode = "manual".into();
        assert!(turn.error.is_none(), "auto turn failed: {:?}", turn.error);
        assert!(
            !turn.approvals.is_empty(),
            "auto turn never reached needs_confirmation"
        );
        assert!(
            acceptance_resolved(&turn, "allow", "auto"),
            "missing approval_resolved allow/auto: {:?}",
            turn.resolved
        );
        assert_eq!(
            fs::read_to_string(&auto_file).unwrap_or_default().trim(),
            "AUTO_ALLOW_OK"
        );
        println!("[acceptance] approval auto: {} ms", turn.elapsed_ms);

        // 5) 本会话始终允许：第一次允许同目录写入，第二次不再出审批卡。
        let always_one = workspace.join("always-1.txt");
        let turn = drive_real_turn(
            &rt,
            &mut rx,
            &write_prompt("always-1.txt", "ALWAYS_ONE_OK"),
            &[],
            AcceptanceApproval::Always,
            ACCEPTANCE_TURN_TIMEOUT,
        )
        .await;
        assert!(turn.error.is_none(), "always turn failed: {:?}", turn.error);
        assert!(
            acceptance_resolved(&turn, "always", "user"),
            "missing approval_resolved always/user: {:?}",
            turn.resolved
        );
        assert!(
            turn.approvals
                .iter()
                .any(|e| e.get("always_scope").and_then(Value::as_str).is_some()),
            "non-hidden workspace write should offer an always grant: {:?}",
            turn.approvals
        );
        assert_eq!(
            fs::read_to_string(&always_one).unwrap_or_default().trim(),
            "ALWAYS_ONE_OK"
        );
        let always_two = workspace.join("always-2.txt");
        let turn = drive_real_turn(
            &rt,
            &mut rx,
            &write_prompt("always-2.txt", "ALWAYS_TWO_OK"),
            &[],
            AcceptanceApproval::Deny,
            ACCEPTANCE_TURN_TIMEOUT,
        )
        .await;
        assert!(turn.error.is_none(), "always reuse turn failed: {:?}", turn.error);
        assert!(
            turn.approvals.is_empty(),
            "always grant did not cover the second write: approvals={:?} answer={:?} statuses={:?}",
            turn.approvals, turn.answer, turn.statuses
        );
        assert_eq!(
            fs::read_to_string(&always_two).unwrap_or_default().trim(),
            "ALWAYS_TWO_OK"
        );
        println!("[acceptance] approval always: {} ms", turn.elapsed_ms);
        rt.stop().await.expect("stop real gaiacpp");
    }
}
