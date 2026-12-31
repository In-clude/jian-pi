use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot, Mutex, RwLock};

use crate::config::{self, AppConfig};
use crate::gaiacpp::GaiaCppRuntime;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeState {
    Stopped,
    Starting,
    Ready,
    Busy,
    #[allow(dead_code)]
    Restarting,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct PiLocation {
    pub program: String,
    pub prefix_args: Vec<String>,
    pub display: String,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ImageInput {
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "mimeType")]
    pub mime_type: String,
    #[serde(default)]
    pub data: String,
}

struct Inner {
    child: Option<Child>,
    stdin_tx: Option<mpsc::Sender<String>>,
    state: RuntimeState,
    detail: String,
    location: Option<PiLocation>,
}

pub struct Runtime {
    app: AppHandle,
    root: PathBuf,
    cfg: Arc<RwLock<AppConfig>>,
    inner: Mutex<Inner>,
    pending: std::sync::Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>,
    gaiacpp: Arc<GaiaCppRuntime>,
}

pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

impl Runtime {
    pub fn new(app: AppHandle, root: PathBuf, cfg: AppConfig) -> Self {
        let cfg = Arc::new(RwLock::new(cfg));
        let gaiacpp = Arc::new(GaiaCppRuntime::new(
            app.clone(),
            root.clone(),
            Arc::clone(&cfg),
        ));
        Self {
            app,
            root,
            cfg,
            inner: Mutex::new(Inner {
                child: None,
                stdin_tx: None,
                state: RuntimeState::Stopped,
                detail: "尚未启动".into(),
                location: None,
            }),
            pending: std::sync::Mutex::new(HashMap::new()),
            gaiacpp,
        }
    }

    pub async fn config(&self) -> AppConfig {
        self.cfg.read().await.clone()
    }

    pub async fn replace_config(&self, cfg: AppConfig) -> Result<(), String> {
        let mut cfg = cfg;
        cfg.normalize_core()?;
        cfg.gaiacpp.normalize_approval_mode();
        let old_core = self.config().await.core;
        let auto_approval = cfg.gaiacpp.is_auto_approval();
        config::save(&self.root, &cfg)?;
        *self.cfg.write().await = cfg;
        if old_core != self.config().await.core {
            // 两种内核不能同时存活；切换配置后停掉旧进程，由 /reload 或重启启动新内核。
            self.stop_pi_internal().await;
            let _ = self.gaiacpp.stop().await;
        }
        if auto_approval {
            self.gaiacpp.approve_pending_automatically().await;
        }
        Ok(())
    }

    async fn is_gaiacpp(&self) -> bool {
        self.cfg.read().await.is_gaiacpp()
    }

    pub async fn snapshot(&self) -> Value {
        let cfg = self.cfg.read().await.clone();
        if cfg.is_gaiacpp() {
            let mut snap = self.gaiacpp.snapshot().await;
            if let Some(obj) = snap.as_object_mut() {
                obj.insert("dataDir".into(), json!(self.root));
                obj.insert("core".into(), json!("gaiacpp"));
            }
            return snap;
        }
        let inner = self.inner.lock().await;
        json!({
            "state": inner.state.clone(),
            "detail": inner.detail.clone(),
            "location": inner.location.clone(),
            "dataDir": self.root,
            "core": "pi",
        })
    }

    async fn set_state(&self, state: RuntimeState, detail: impl Into<String>) {
        let detail = detail.into();
        {
            let mut inner = self.inner.lock().await;
            inner.state = state.clone();
            inner.detail = detail.clone();
        }
        let _ = self.app.emit(
            "agent:state",
            json!({ "state": state, "detail": detail }),
        );
    }

    pub async fn start(self: &Arc<Self>) -> Result<Value, String> {
        if self.is_gaiacpp().await {
            // 先确保旧 Pi 进程不会和新内核同时存在。
            let pi_active = {
                let inner = self.inner.lock().await;
                matches!(
                    inner.state,
                    RuntimeState::Starting | RuntimeState::Ready | RuntimeState::Busy
                )
            };
            if pi_active {
                self.stop_pi_internal().await;
            }
            let gaia = Arc::clone(&self.gaiacpp);
            return gaia.start().await;
        }
        let gaia_active = {
            let snap = self.gaiacpp.snapshot().await;
            matches!(
                snap.get("state").and_then(Value::as_str),
                Some("starting" | "ready" | "busy")
            )
        };
        if gaia_active {
            let _ = self.gaiacpp.stop().await;
        }
        self.start_pi().await
    }

    async fn start_pi(self: &Arc<Self>) -> Result<Value, String> {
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

        self.stop_pi_internal().await;

        let mut cfg = self.cfg.write().await.clone();
        if cfg.agent.session_id.trim().is_empty() {
            cfg.agent.session_id = cfg.resolve_session_id();
            config::save(&self.root, &cfg)?;
            *self.cfg.write().await = cfg.clone();
        }

        self.set_state(RuntimeState::Starting, "正在启动 Pi 核心").await;
        match self.start_process(&cfg).await {
            Ok(value) => Ok(value),
            Err(e) => {
                // Starting 不能是终态：停掉可能已拉起的子进程后落到 Failed，允许重试。
                self.stop_pi_internal().await;
                self.set_state(RuntimeState::Failed, format!("Pi 启动失败：{e}"))
                    .await;
                Err(e)
            }
        }
    }

    async fn start_process(self: &Arc<Self>, cfg: &AppConfig) -> Result<Value, String> {
        let location = locate(cfg, &self.root).await?;
        let workspace = cfg.resolve_workspace(&self.root);
        std::fs::create_dir_all(&workspace).map_err(|e| e.to_string())?;
        let agent_dir = self.root.join("agent");
        let session_dir = self.root.join("sessions");

        let mut cmd = Command::new(&location.program);
        cmd.args(&location.prefix_args)
            .arg("--mode")
            .arg("rpc")
            .arg("--agent-dir")
            .arg(&agent_dir)
            .arg("--session-dir")
            .arg(&session_dir)
            .arg("--session-id")
            .arg(&cfg.agent.session_id)
            .arg("--name")
            .arg("JianPi")
            .current_dir(&workspace)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        for (env_name, secret_name) in [
            ("DEEPSEEK_API_KEY", "provider/deepseek"),
            ("OPENAI_API_KEY", "provider/openai"),
            ("ANTHROPIC_API_KEY", "provider/anthropic"),
            ("OPENROUTER_API_KEY", "provider/openrouter"),
            ("GEMINI_API_KEY", "provider/gemini"),
            // Pi 对 OpenCode Zen 和 Go 都只认 OPENCODE_API_KEY，所以两个 /key 入口共用这一条凭据。
            ("OPENCODE_API_KEY", "provider/opencode"),
        ] {
            if let Ok(key) = crate::secrets::get(secret_name) {
                if !key.trim().is_empty() {
                    cmd.env(env_name, key);
                }
            }
        }

        let mut child = cmd.spawn().map_err(|e| {
            format!(
                "无法启动 Pi（{}）：{e}",
                location.program
            )
        })?;
        let stdin = child.stdin.take().ok_or("Pi stdin 不可用")?;
        let stdout = child.stdout.take().ok_or("Pi stdout 不可用")?;
        let stderr = child.stderr.take().ok_or("Pi stderr 不可用")?;

        let (tx, mut rx) = mpsc::channel::<String>(128);
        tokio::spawn(async move {
            let mut stdin = stdin;
            while let Some(line) = rx.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
                if stdin.flush().await.is_err() {
                    break;
                }
            }
            let _ = stdin.shutdown().await;
        });

        {
            let mut inner = self.inner.lock().await;
            inner.child = Some(child);
            inner.stdin_tx = Some(tx);
            inner.location = Some(location.clone());
        }

        let this = Arc::clone(self);
        tokio::spawn(async move {
            this.read_stdout(stdout).await;
        });
        let this = Arc::clone(self);
        tokio::spawn(async move {
            this.read_stderr(stderr).await;
        });

        match self
            .command(json!({"type":"get_state"}), Duration::from_secs(20))
            .await
        {
            Ok(data) => {
                let session_id = data
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                if let Some(id) = session_id {
                    let mut cfg = self.cfg.write().await.clone();
                    if !id.is_empty() && cfg.agent.session_id != id {
                        cfg.agent.session_id = id;
                        let _ = config::save(&self.root, &cfg);
                        *self.cfg.write().await = cfg;
                    }
                }
                self.apply_agent_defaults(cfg).await;
                self.set_state(RuntimeState::Ready, "Pi 核心已就绪").await;
                Ok(json!({
                    "state": RuntimeState::Ready,
                    "location": location,
                    "session": data,
                }))
            }
            Err(e) => Err(e),
        }
    }

    /// 用配置里的持久化默认值覆盖 Pi 当前的模型/思考档位。`/new` 与重启都会把 Pi
    /// 的内存状态恢复成全局默认，所以配置才是唯一事实来源。失败只告警：保存的模型
    /// 可能已不可用，不应因此让启动或新建会话失败。
    async fn apply_agent_defaults(&self, cfg: &AppConfig) {
        let thinking = cfg.agent.thinking.trim();
        if !thinking.is_empty() {
            if let Err(e) = self
                .command(
                    json!({"type":"set_thinking_level","level": thinking}),
                    Duration::from_secs(15),
                )
                .await
            {
                tracing::warn!("failed to apply default thinking level {thinking:?}: {e}");
            }
        }

        let provider = cfg.agent.default_provider.trim();
        let model = cfg.agent.default_model.trim();
        if !provider.is_empty() && !model.is_empty() {
            if let Err(e) = self
                .command(
                    json!({"type":"set_model","provider": provider,"modelId": model}),
                    Duration::from_secs(30),
                )
                .await
            {
                tracing::warn!("failed to apply default model {provider}/{model}: {e}");
            }
        }
    }

    async fn read_stdout(self: Arc<Self>, stdout: tokio::process::ChildStdout) {
        const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;
        let mut reader = BufReader::new(stdout);
        let mut buf = Vec::<u8>::new();
        let mut overflow = false;
        loop {
            match read_bounded_line(&mut reader, &mut buf, MAX_LINE_BYTES).await {
                Ok(LineOutcome::Line) => {
                    if buf.is_empty() {
                        continue;
                    }
                    let value: Value = match serde_json::from_slice(&buf) {
                        Ok(v) => v,
                        Err(e) => {
                            tracing::warn!("invalid pi record: {e}");
                            continue;
                        }
                    };
                    self.handle_record(value).await;
                }
                Ok(LineOutcome::Eof) => break,
                Ok(LineOutcome::Overflow) => {
                    overflow = true;
                    break;
                }
                Err(e) => {
                    tracing::warn!("pi stdout error: {e}");
                    break;
                }
            }
        }

        if overflow {
            tracing::error!("pi stdout line exceeds {MAX_LINE_BYTES} bytes; stopping pi");
            const DETAIL: &str = "Pi 输出单行超过 8 MB，已停止";
            let child = {
                let mut inner = self.inner.lock().await;
                inner.stdin_tx = None;
                inner.child.take()
            };
            if let Some(mut child) = child {
                let _ = child.kill().await;
            }
            // 超限时正在等待的 RPC 不会再有响应，立即失败而不是让调用方等到超时。
            if let Ok(mut map) = self.pending.lock() {
                for (_, tx) in map.drain() {
                    let _ = tx.send(Err(DETAIL.to_string()));
                }
            }
            self.set_state(RuntimeState::Failed, DETAIL).await;
            return;
        }

        let mut inner = self.inner.lock().await;
        inner.child = None;
        inner.stdin_tx = None;
        if inner.state != RuntimeState::Stopped {
            inner.state = RuntimeState::Stopped;
            inner.detail = "Pi 进程已退出".into();
        }
        drop(inner);
        let _ = self.app.emit(
            "agent:state",
            json!({ "state": RuntimeState::Stopped, "detail": "Pi 进程已退出" }),
        );
    }

    async fn read_stderr(self: Arc<Self>, stderr: tokio::process::ChildStderr) {
        let mut reader = BufReader::new(stderr);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line).await {
                Ok(0) => break,
                Ok(_) => {
                    let text = line.trim_end();
                    if !text.is_empty() {
                        tracing::info!("pi stderr: {text}");
                    }
                }
                Err(_) => break,
            }
        }
    }

    async fn handle_record(&self, value: Value) {
        let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
        if kind == "response" {
            if let Some(id) = value.get("id").and_then(Value::as_str) {
                let tx = self
                    .pending
                    .lock()
                    .ok()
                    .and_then(|mut map| map.remove(id));
                if let Some(tx) = tx {
                    if value.get("success").and_then(Value::as_bool).unwrap_or(false) {
                        let _ = tx.send(Ok(value.get("data").cloned().unwrap_or(Value::Null)));
                    } else {
                        let err = value
                            .get("error")
                            .and_then(Value::as_str)
                            .unwrap_or("Pi 命令失败")
                            .to_string();
                        let _ = tx.send(Err(err));
                    }
                }
            }
            return;
        }

        match kind {
            "agent_start" => self.set_state(RuntimeState::Busy, "运行中").await,
            "agent_settled" => {
                let aborted = value.get("aborted").and_then(Value::as_bool).unwrap_or(false);
                self.set_state(
                    RuntimeState::Ready,
                    if aborted { "已中止" } else { "Pi 核心已就绪" },
                )
                .await;
            }
            "session_info_changed" => {}
            _ => {}
        }

        let _ = self.app.emit("agent:event", value);
    }

    pub async fn command(&self, mut cmd: Value, timeout: Duration) -> Result<Value, String> {
        if self.is_gaiacpp().await {
            return Err("gaiacpp 内核不支持 Pi RPC 命令".into());
        }
        let id = uuid::Uuid::new_v4().to_string();
        cmd["id"] = Value::String(id.clone());
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .map_err(|_| "pending map poisoned")?
            .insert(id.clone(), tx);

        let line = serde_json::to_string(&cmd).map_err(|e| e.to_string())? + "\n";
        let sender = {
            let inner = self.inner.lock().await;
            inner.stdin_tx.clone()
        }
        .ok_or("Pi 尚未启动")?;
        if sender.send(line).await.is_err() {
            return Err("Pi stdin 已关闭".into());
        }

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("Pi 响应通道关闭".into()),
            Err(_) => {
                if let Ok(mut map) = self.pending.lock() {
                    map.remove(&id);
                }
                Err("Pi 命令超时".into())
            }
        }
    }

    pub async fn send_raw(&self, value: Value) -> Result<(), String> {
        if self.is_gaiacpp().await {
            return Err("gaiacpp 内核不支持 Pi 扩展 UI 协议".into());
        }
        let line = serde_json::to_string(&value).map_err(|e| e.to_string())? + "\n";
        let sender = {
            let inner = self.inner.lock().await;
            inner.stdin_tx.clone()
        }
        .ok_or("Pi 尚未启动")?;
        sender.send(line).await.map_err(|_| "Pi stdin 已关闭".to_string())
    }

    pub async fn submit(
        &self,
        text: &str,
        mode: Option<&str>,
        context: &[Value],
        images: &[ImageInput],
    ) -> Result<Value, String> {
        if self.is_gaiacpp().await {
            let gaia = Arc::clone(&self.gaiacpp);
            return gaia.submit_with_context_images(text, mode, context, images).await;
        }
        let busy = {
            let inner = self.inner.lock().await;
            matches!(inner.state, RuntimeState::Busy)
        };
        let image_values: Vec<Value> = images
            .iter()
            .filter(|image| !image.data.trim().is_empty())
            .map(|image| {
                json!({
                    "type": "image",
                    "data": image.data.trim(),
                    "mimeType": if image.mime_type.trim().is_empty() { "image/png" } else { image.mime_type.trim() },
                })
            })
            .collect();
        match mode {
            Some("steer") => {
                let mut cmd = json!({"type":"steer","message":text});
                if !image_values.is_empty() {
                    cmd["images"] = json!(image_values);
                }
                self.command(cmd, Duration::from_secs(30)).await
            }
            Some("follow") => {
                let mut cmd = json!({"type":"follow_up","message":text});
                if !image_values.is_empty() {
                    cmd["images"] = json!(image_values);
                }
                self.command(cmd, Duration::from_secs(30)).await
            }
            _ => {
                let mut cmd = json!({"type":"prompt","message":text});
                if !image_values.is_empty() {
                    cmd["images"] = json!(image_values);
                }
                if busy {
                    cmd["streamingBehavior"] = Value::String("steer".into());
                }
                self.command(cmd, Duration::from_secs(30)).await
            }
        }
    }

    pub async fn abort(&self) -> Result<Value, String> {
        if self.is_gaiacpp().await {
            return self.gaiacpp.abort().await;
        }
        self.command(json!({"type":"abort"}), Duration::from_secs(60))
            .await
    }

    pub async fn new_session(&self) -> Result<Value, String> {
        if self.is_gaiacpp().await {
            return self.gaiacpp.new_session().await;
        }
        self.new_session_pi().await
    }

    async fn new_session_pi(&self) -> Result<Value, String> {
        let data = self
            .command(json!({"type":"new_session"}), Duration::from_secs(30))
            .await?;
        // `/new` 会把 Pi 的模型/思考档位重置成全局默认，立即用配置里的默认值覆盖回来。
        let cfg = self.config().await;
        self.apply_agent_defaults(&cfg).await;
        if let Ok(state) = self
            .command(json!({"type":"get_state"}), Duration::from_secs(15))
            .await
        {
            if let Some(id) = state.get("sessionId").and_then(Value::as_str) {
                let mut cfg = self.cfg.write().await.clone();
                cfg.agent.session_id = id.to_string();
                let _ = config::save(&self.root, &cfg);
                *self.cfg.write().await = cfg;
            }
        }
        Ok(data)
    }

    pub async fn tool_decision(&self, confirm_id: &str, decision: &str) -> Result<Value, String> {
        if !self.is_gaiacpp().await {
            return Err("当前内核是 Pi，不支持 gaiacpp 审批回执".into());
        }
        self.gaiacpp.decide(confirm_id, decision).await
    }

    pub async fn set_approval_mode(&self, mode: &str) -> Result<Value, String> {
        let mode = mode.trim().to_ascii_lowercase();
        if mode != "manual" && mode != "auto" {
            return Err("无效的审批模式：只能是 manual 或 auto".into());
        }
        let mut cfg = self.config().await;
        cfg.gaiacpp.approval_mode = mode.clone();
        self.replace_config(cfg).await?;
        Ok(json!({ "mode": mode }))
    }

    pub async fn websearch_proxy_status(&self) -> Value {
        let cfg = self.config().await;
        let resolution = crate::websearch::resolve_proxy(&cfg.web_search.proxy);
        let snapshot = self.gaiacpp.snapshot().await;
        let bridge = snapshot
            .get("webSearch")
            .cloned()
            .unwrap_or(Value::Null);
        let bridge_active = bridge.is_object();
        let bridge_uses_proxy = bridge
            .get("usesProxy")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        json!({
            "configured": cfg.web_search.proxy,
            "mode": crate::websearch::proxy_mode(&cfg.web_search.proxy),
            "effectiveProxy": resolution.url,
            "source": resolution.source,
            "bridgeActive": bridge_active,
            "bridgeUsesProxy": bridge_uses_proxy,
            "bridge": bridge,
        })
    }

    pub async fn set_websearch_proxy(&self, raw: &str) -> Result<Value, String> {
        let normalized = crate::websearch::parse_proxy_setting(raw)?;
        let mut cfg = self.config().await;
        cfg.web_search.proxy = normalized;
        let resolved = crate::websearch::resolve_proxy(&cfg.web_search.proxy);
        self.replace_config(cfg).await?;
        let bridge_updated = self.gaiacpp.apply_search_proxy(resolved.url).await?;
        let mut status = self.websearch_proxy_status().await;
        if let Some(obj) = status.as_object_mut() {
            obj.insert("bridgeUpdated".into(), json!(bridge_updated));
        }
        Ok(status)
    }

    pub async fn gaiacpp_set_provider(
        &self,
        provider: &str,
        model: Option<&str>,
    ) -> Result<Value, String> {
        if !self.is_gaiacpp().await {
            return Err("当前不是 gaiacpp 内核，不能用 /provider 切换 provider".into());
        }
        let provider = provider.trim().to_ascii_lowercase();
        let Some((base_url, default_model)) = config::provider_preset(&provider) else {
            return Err(format!(
                "不支持的 gaiacpp provider：{provider}（可用：deepseek、opencode-go、opencode）"
            ));
        };
        let model = model
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .unwrap_or(default_model);
        if model.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err("模型 id 不能包含空白或控制字符".into());
        }
        let mut cfg = self.config().await;
        cfg.gaiacpp.provider = provider.clone();
        cfg.gaiacpp.base_url = base_url.to_string();
        cfg.gaiacpp.model = model.to_string();
        config::save(&self.root, &cfg)?;
        *self.cfg.write().await = cfg;
        let gaia = Arc::clone(&self.gaiacpp);
        let _ = gaia.stop().await;
        let started = gaia.start().await?;
        Ok(json!({
            "provider": provider,
            "model": model,
            "started": started,
        }))
    }

    pub async fn get_state(&self) -> Result<Value, String> {
        if self.is_gaiacpp().await {
            return Ok(self.snapshot().await);
        }
        self.command(json!({"type":"get_state"}), Duration::from_secs(15))
            .await
    }

    pub async fn get_messages(&self) -> Result<Value, String> {
        if self.is_gaiacpp().await {
            return Err("gaiacpp 内核不支持 get_messages；历史只由前端持久化保存".into());
        }
        self.command(json!({"type":"get_messages"}), Duration::from_secs(20))
            .await
    }

    pub async fn set_model(&self, provider: &str, model_id: &str) -> Result<Value, String> {
        if self.is_gaiacpp().await {
            let gaia = Arc::clone(&self.gaiacpp);
            return gaia.set_model(model_id).await;
        }
        self.command(
            json!({"type":"set_model","provider":provider,"modelId":model_id}),
            Duration::from_secs(30),
        )
        .await
    }

    pub async fn get_models(&self) -> Result<Value, String> {
        if self.is_gaiacpp().await {
            return Err("gaiacpp 内核不支持 get_models；请发送 /model 查询列表".into());
        }
        self.command(
            json!({"type":"get_available_models"}),
            Duration::from_secs(20),
        )
        .await
    }

    pub async fn set_thinking(&self, level: &str) -> Result<Value, String> {
        if self.is_gaiacpp().await {
            let level = level.trim();
            if level.is_empty() || level.chars().any(char::is_whitespace) {
                return Err("思考等级必须是单个词（如 low / medium / high）".into());
            }
            return self.gaiacpp.set_thinking(level).await;
        }
        self.command(
            json!({"type":"set_thinking_level","level":level}),
            Duration::from_secs(15),
        )
        .await
    }

    pub async fn get_commands(&self) -> Result<Value, String> {
        if self.is_gaiacpp().await {
            return Ok(json!({ "commands": [] }));
        }
        self.command(
            json!({"type":"get_commands"}),
            Duration::from_secs(15),
        )
        .await
    }

    /// Pi 内核：直接发一条 Pi RPC 命令（给 /resume、/session、/name、/export 等内置命令用）。
    pub async fn pi_rpc(&self, cmd: Value) -> Result<Value, String> {
        if self.is_gaiacpp().await {
            return Err("gaiacpp 内核不支持 Pi RPC 命令".into());
        }
        self.command(cmd, Duration::from_secs(60)).await
    }

    /// 列出 Pi 的会话文件（`<root>/sessions` 下的 .jsonl），解析 id、名称、时间与工作目录。
    pub async fn pi_sessions(&self) -> Result<Value, String> {
        let dir = self.root.join("sessions");
        let mut pending = vec![dir];
        let mut sessions: Vec<(u128, Value)> = Vec::new();
        while let Some(current) = pending.pop() {
            let Ok(entries) = std::fs::read_dir(&current) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                    continue;
                }
                if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
                    continue;
                }
                let (modified, value) = describe_pi_session(&path);
                sessions.push((modified, value));
            }
        }
        sessions.sort_by(|a, b| b.0.cmp(&a.0));
        Ok(json!({ "sessions": sessions.into_iter().map(|(_, v)| v).collect::<Vec<_>>() }))
    }

    pub async fn bash(&self, command: &str) -> Result<Value, String> {
        if self.is_gaiacpp().await {
            return Err("gaiacpp 内核不支持 /bash 命令；请改用普通对话让 gaiacpp 调用工具".into());
        }
        self.command(
            json!({"type":"bash","command":command}),
            Duration::from_secs(300),
        )
        .await
    }

    pub async fn compact(&self) -> Result<Value, String> {
        if self.is_gaiacpp().await {
            return Err("gaiacpp 内核不支持 /compact 命令".into());
        }
        self.command(
            json!({"type":"compact"}),
            Duration::from_secs(300),
        )
        .await
    }

    async fn stop_pi_internal(&self) {
        let (child, sender) = {
            let mut inner = self.inner.lock().await;
            (inner.child.take(), inner.stdin_tx.take())
        };
        drop(sender);
        if let Some(mut child) = child {
            let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
            let _ = child.kill().await;
        }
        self.set_state(RuntimeState::Stopped, "已停止").await;
    }

    pub async fn stop(&self) -> Result<Value, String> {
        self.stop_pi_internal().await;
        let _ = self.gaiacpp.stop().await;
        Ok(self.snapshot().await)
    }

    /// `/core`：保存目标内核、停止旧进程并启动新内核。启动失败时配置保留，
    /// 由调用方把 `startError` 展示给用户；此时可修复环境后重试 `/core`。
    pub async fn switch_core(self: &Arc<Self>, raw: &str) -> Result<Value, String> {
        let target = normalize_core_choice(raw)?;
        let previous = self.config().await.core;
        let changed = previous != target;
        if changed {
            let mut cfg = self.config().await;
            cfg.core = target.to_string();
            // replace_config 保存配置，并在 core 变化时停掉旧内核进程。
            self.replace_config(cfg).await?;
        }
        let runtime = Arc::clone(self);
        let started = runtime.start().await;
        let mut result = json!({
            "core": target,
            "previous": previous,
            "changed": changed,
            "started": started.is_ok(),
        });
        if let Err(e) = started {
            result["startError"] = json!(e);
        }
        Ok(result)
    }
}

fn normalize_core_choice(raw: &str) -> Result<&'static str, String> {
    let trimmed = raw.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "pi" => Ok("pi"),
        "gaiacpp" => Ok("gaiacpp"),
        _ => Err(format!(
            "未知内核 {:?}，只能选择 pi 或 gaiacpp",
            trimmed
        )),
    }
}

pub(crate) enum LineOutcome {
    /// 取到一行；换行符与可选 `\r` 已去掉，内容可能为空。
    Line,
    /// 单行内容超过上限；`buf` 中没有追加超限的字节。
    Overflow,
    /// 正常 EOF，且没有待处理的残留内容。
    Eof,
}

/// 读一行到 `buf`。按 `fill_buf` 返回的块先检查长度再追加，一行超限时不会
/// 无界缓冲；`consume` 放在块借用结束之后。
pub(crate) async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_line_bytes: usize,
) -> std::io::Result<LineOutcome> {
    buf.clear();
    let mut eof = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            eof = true;
            break;
        }
        let (taken, has_newline) = match available.iter().position(|&b| b == b'\n') {
            Some(idx) => (idx + 1, true),
            None => (available.len(), false),
        };
        // 换行符本身不计入单行上限。
        let content_len = if has_newline { taken - 1 } else { taken };
        if buf.len() + content_len > max_line_bytes {
            return Ok(LineOutcome::Overflow);
        }
        buf.extend_from_slice(&available[..taken]);
        reader.consume(taken);
        if has_newline {
            break;
        }
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    if eof && buf.is_empty() {
        Ok(LineOutcome::Eof)
    } else {
        Ok(LineOutcome::Line)
    }
}

/// 读一个 Pi 会话文件：返回（修改时间毫秒，{path,id,name,cwd,timestamp}）。
/// 只扫一遍文件：首行是会话头，后面找最近的 session_info（/name 写入的名称）。
fn describe_pi_session(path: &Path) -> (u128, Value) {
    use std::io::BufRead;
    let modified = std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0);
    let (mut id, mut cwd, mut timestamp, mut name) =
        (String::new(), String::new(), String::new(), String::new());
    if let Ok(file) = std::fs::File::open(path) {
        for line in std::io::BufReader::new(file).lines().map_while(Result::ok) {
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            match value.get("type").and_then(|v| v.as_str()) {
                Some("session") => {
                    id = value.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    cwd = value.get("cwd").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    timestamp = value
                        .get("timestamp")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                }
                Some("session_info") => {
                    if let Some(named) = value.get("name").and_then(|v| v.as_str()) {
                        if !named.trim().is_empty() {
                            name = named.trim().to_string();
                        }
                    }
                }
                _ => {}
            }
        }
    }
    (
        modified,
        json!({
            "path": path.display().to_string(),
            "id": id,
            "name": name,
            "cwd": cwd,
            "timestamp": timestamp,
            "modified": modified,
        }),
    )
}

pub async fn locate(cfg: &AppConfig, root: &Path) -> Result<PiLocation, String> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if !cfg.pi.binary.trim().is_empty() {
        candidates.push(PathBuf::from(cfg.pi.binary.trim()));
    }
    if let Ok(p) = std::env::var("JIANPI_PI_BIN") {
        if !p.trim().is_empty() {
            candidates.push(PathBuf::from(p));
        }
    }
    candidates.push(
        root.join("runtime")
            .join("pi")
            .join(&cfg.pi.managed_version)
            .join("pi.exe"),
    );
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let npm = PathBuf::from(appdata).join("npm");
        for name in ["pi.exe", "pi.cmd", "pi.bat"] {
            candidates.push(npm.join(name));
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for name in ["pi.exe", "pi.cmd", "pi.bat"] {
                candidates.push(dir.join(name));
            }
        }
    }

    for path in candidates {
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
        let version = probe_version(&program, &prefix_args).await;
        return Ok(PiLocation {
            program,
            prefix_args,
            display,
            version,
        });
    }

    Err("未找到 Pi。请安装 @earendil-works/pi-coding-agent，或在设置中指定 pi 路径。".into())
}

async fn probe_version(program: &str, prefix_args: &[String]) -> Option<String> {
    let mut cmd = Command::new(program);
    cmd.args(prefix_args)
        .arg("--version")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .stdin(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = tokio::time::timeout(Duration::from_secs(15), cmd.output())
        .await
        .ok()?
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .find(|l| !l.trim().is_empty())
        .map(|l| l.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::BufReader as TokioBufReader;

    async fn read_all(input: &[u8], capacity: usize, max: usize) -> (Vec<Vec<u8>>, bool) {
        let mut reader = TokioBufReader::with_capacity(capacity, input);
        let mut buf = Vec::new();
        let mut lines = Vec::new();
        loop {
            match read_bounded_line(&mut reader, &mut buf, max)
                .await
                .expect("read bounded line")
            {
                LineOutcome::Line => lines.push(buf.clone()),
                LineOutcome::Eof => return (lines, false),
                LineOutcome::Overflow => return (lines, true),
            }
        }
    }

    #[tokio::test]
    async fn bounded_lines_strip_crlf_keep_empty_and_final_unterminated_line() {
        let (lines, overflow) = read_all(b"\r\nabc\r\n\n{\"type\":\"x\"}\nlast", 4, 1024).await;
        assert!(!overflow);
        assert_eq!(
            lines,
            vec![
                b"".to_vec(),
                b"abc".to_vec(),
                b"".to_vec(),
                b"{\"type\":\"x\"}".to_vec(),
                b"last".to_vec(),
            ]
        );
    }

    #[tokio::test]
    async fn bounded_line_allows_exact_limit_and_flags_one_byte_over() {
        let (lines, overflow) = read_all(b"12345678\nrest", 3, 8).await;
        assert!(!overflow);
        assert_eq!(lines, vec![b"12345678".to_vec(), b"rest".to_vec()]);

        let (lines, overflow) = read_all(b"ok\n123456789\n", 4, 8).await;
        assert!(overflow);
        assert_eq!(lines, vec![b"ok".to_vec()]);
    }

    #[test]
    fn core_choice_accepts_only_pi_and_gaiacpp() {
        assert_eq!(normalize_core_choice(" pi ").unwrap(), "pi");
        assert_eq!(normalize_core_choice("GAIACPP").unwrap(), "gaiacpp");
        for bad in ["", "llama", "gaiacpp2", "pi gaiacpp"] {
            let err = normalize_core_choice(bad).unwrap_err();
            assert!(err.contains("pi") && err.contains("gaiacpp"), "{err}");
        }
    }

    #[test]
    fn describe_pi_session_reads_header_and_latest_name() {
        let dir = std::env::temp_dir().join(format!("jianpi-session-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("2026-12-31_abc.jsonl");
        std::fs::write(
            &file,
            concat!(
                "{\"type\":\"session\",\"version\":3,\"id\":\"abc-123\",\"timestamp\":\"2026-12-31T01:02:03.000Z\",\"cwd\":\"C:\\\\work\"}\n",
                "{\"type\":\"message\",\"id\":\"m1\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n",
                "{\"type\":\"session_info\",\"id\":\"s1\",\"name\":\"旧名字\"}\n",
                "{\"type\":\"session_info\",\"id\":\"s2\",\"name\":\"Debug session\"}\n"
            ),
        )
        .unwrap();
        let (_, value) = describe_pi_session(&file);
        assert_eq!(value["id"], "abc-123");
        assert_eq!(value["name"], "Debug session");
        assert_eq!(value["cwd"], "C:\\work");
        assert_eq!(value["timestamp"], "2026-12-31T01:02:03.000Z");
        assert!(value["modified"].as_u64().unwrap_or(0) > 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
