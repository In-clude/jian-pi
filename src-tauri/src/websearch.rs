//! gaiacpp `web_search` 的宿主侧搜索桥。
//!
//! gaiacpp 0.28.0 的 web_search 只请求 DuckDuckGo 的 HTML 接口；DuckDuckGo 在部分网络
//! 不可达，而连接失败时它不会触发内置的 Tavily / Brave / SearXNG 回退。这里在专用回环
//! 地址上起一个 HTTP 服务，再由启动 gaiacpp 的代码通过 GAIA_WEB_SEARCH_URL /
//! GAIA_WEB_ALLOWED_HOSTS 接上：
//! - 检测到 HTTP(S) 代理时，优先经代理由宿主转发 DuckDuckGo HTML 响应，失败再经代理查 Bing；
//! - 没有代理时，直连 Bing 并把结果渲染成 gaiacpp 认识的 DuckDuckGo HTML 结构。

use std::net::Ipv4Addr;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::gaiacpp::read_http_request;

/// 用专用回环地址而不是 127.0.0.1：GAIA_WEB_ALLOWED_HOSTS 会同时放开 web_fetch 对同一
/// 主机的访问，专用地址让其他本地服务不会被顺带暴露。
const BRIDGE_HOST: Ipv4Addr = Ipv4Addr::new(127, 66, 66, 66);
const BING_SEARCH_URL: &str = "https://cn.bing.com/search";
const BING_FALLBACK_SEARCH_URL: &str = "https://www.bing.com/search";
const DUCKDUCKGO_HTML_URL: &str = "https://html.duckduckgo.com/html/";
const DUCKDUCKGO_LITE_URL: &str = "https://lite.duckduckgo.com/lite/";
const SO360_SEARCH_URL: &str = "https://www.so.com/s";
/// DeepSeek 的网页搜索接口（`POST /v1/tools/search`）：与对话模型同一把 DeepSeek Key，
/// 返回结构化 JSON（title/url/snippet/summary），按成功请求计费。
const DEEPSEEK_SEARCH_URL: &str = "https://api.deepseek.com/v1/tools/search";
const DEEPSEEK_KEY_ENV: &str = "DEEPSEEK_API_KEY";
const DEEPSEEK_KEY_SECRET: &str = "provider/deepseek";
const BROWSER_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";
const MAX_RESULTS: usize = 10;

// 上游搜索对自动化请求很敏感：DuckDuckGo 在没有节流时很快返回人机验证（HTTP 202），
// 之前 gaiacpp 自己的 1.5 秒/次节流只对 duckduckgo.com 生效，经过本地桥就不再生效。
const DDG_MIN_INTERVAL: Duration = Duration::from_millis(1500);
const DDG_COOLDOWN_MIN: Duration = Duration::from_secs(60);
const DDG_COOLDOWN_MAX: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Default)]
struct Upstreams {
    bing: Vec<String>,
    duckduckgo: Vec<String>,
    /// 360 搜索（so.com）：DuckDuckGo 被限流时中文查询的兜底。
    so360: Vec<String>,
    /// DeepSeek 搜索接口（需 DeepSeek Key；有 Key 时最先尝试）。
    deepseek: Vec<String>,
}

#[derive(Default)]
struct DdgGate {
    last_request: Option<std::time::Instant>,
    cooldown_until: Option<std::time::Instant>,
    blocked_in_a_row: u32,
}

type SearchGate = Arc<std::sync::Mutex<DdgGate>>;

fn is_ddg_cooling_down(gate: &SearchGate) -> bool {
    let guard = gate.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .cooldown_until
        .map(|until| std::time::Instant::now() < until)
        .unwrap_or(false)
}

/// Wait for the next paced DuckDuckGo slot; false means DuckDuckGo is cooling down
/// after a bot check and must be left alone for now.
async fn wait_for_ddg_slot(gate: &SearchGate) -> bool {
    let wait = {
        let mut guard = gate.lock().unwrap_or_else(|e| e.into_inner());
        let now = std::time::Instant::now();
        if let Some(until) = guard.cooldown_until {
            if now < until {
                return false;
            }
            guard.cooldown_until = None;
        }
        let slot = match guard.last_request {
            Some(last) if last + DDG_MIN_INTERVAL > now => last + DDG_MIN_INTERVAL,
            _ => now,
        };
        guard.last_request = Some(slot);
        slot.saturating_duration_since(now)
    };
    if !wait.is_zero() {
        tokio::time::sleep(wait).await;
    }
    true
}

fn ddg_succeeded(gate: &SearchGate) {
    let mut guard = gate.lock().unwrap_or_else(|e| e.into_inner());
    guard.blocked_in_a_row = 0;
    guard.cooldown_until = None;
}

fn ddg_blocked(gate: &SearchGate, retry_after: Option<Duration>) {
    let mut guard = gate.lock().unwrap_or_else(|e| e.into_inner());
    let doublings = guard.blocked_in_a_row.min(4);
    let wait = retry_after
        .unwrap_or(DDG_COOLDOWN_MIN)
        .max(Duration::from_secs(DDG_COOLDOWN_MIN.as_secs() << doublings))
        .min(DDG_COOLDOWN_MAX);
    guard.blocked_in_a_row = guard.blocked_in_a_row.saturating_add(1);
    guard.cooldown_until = Some(std::time::Instant::now() + wait);
    tracing::warn!("web_search: DuckDuckGo 要求人机验证或暂时不可用，{wait:?} 内不再请求它");
}

pub struct SearchBridge {
    pub host: String,
    pub base_url: String,
    proxy_client: Arc<RwLock<Option<reqwest::Client>>>,
    shutdown: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl Drop for SearchBridge {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        self.task.abort();
    }
}

impl SearchBridge {
    pub async fn start(configured_proxy: &str) -> Result<Self, String> {
        let resolved = resolve_proxy(configured_proxy);
        Self::start_with_config(
            Upstreams {
                bing: vec![
                    BING_SEARCH_URL.to_string(),
                    BING_FALLBACK_SEARCH_URL.to_string(),
                ],
                duckduckgo: vec![
                    DUCKDUCKGO_HTML_URL.to_string(),
                    DUCKDUCKGO_LITE_URL.to_string(),
                ],
                so360: vec![SO360_SEARCH_URL.to_string()],
                deepseek: vec![DEEPSEEK_SEARCH_URL.to_string()],
            },
            resolved.url,
        )
        .await
    }

    pub fn uses_proxy(&self) -> bool {
        self.proxy_client
            .read()
            .map(|guard| guard.is_some())
            .unwrap_or(false)
    }

    /// 在不重启 gaiacpp 的情况下切换代理；`proxy` 为已规范化的 HTTP(S) URL 或 None（直连）。
    pub fn set_proxy(&self, proxy: Option<String>) -> Result<(), String> {
        let new_client = match proxy.as_deref() {
            Some(url) => Some(build_http_client(Some(url))?),
            None => None,
        };
        let mut guard = self
            .proxy_client
            .write()
            .map_err(|_| "web_search 代理状态暂不可用".to_string())?;
        *guard = new_client;
        Ok(())
    }

    /// 测试用入口：只配置 Bing 上游，不启用代理。
    #[cfg(test)]
    async fn start_with(endpoints: Vec<String>) -> Result<Self, String> {
        Self::start_with_config(
            Upstreams {
                bing: endpoints,
                duckduckgo: Vec::new(),
                so360: Vec::new(),
                deepseek: Vec::new(),
            },
            None,
        )
        .await
    }

    async fn start_with_config(
        upstreams: Upstreams,
        proxy: Option<String>,
    ) -> Result<Self, String> {
        let listener = TcpListener::bind((BRIDGE_HOST, 0))
            .await
            .map_err(|e| format!("无法启动 web_search 搜索桥（{BRIDGE_HOST}）：{e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("无法读取 web_search 搜索桥地址：{e}"))?
            .port();
        let direct = build_http_client(None)?;
        let initial_proxy = match proxy.as_deref() {
            Some(proxy) => match build_http_client(Some(proxy)) {
                Ok(client) => Some(client),
                Err(e) => {
                    tracing::warn!("web_search 代理不可用，退回直连 Bing：{e}");
                    None
                }
            },
            None => None,
        };
        let proxy_client = Arc::new(RwLock::new(initial_proxy));
        let task_proxy_client = Arc::clone(&proxy_client);
        let gate: SearchGate = Arc::new(std::sync::Mutex::new(DdgGate::default()));
        let task_gate = Arc::clone(&gate);
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accepted = listener.accept() => match accepted {
                        Ok((stream, _)) => {
                            let direct = direct.clone();
                            let proxy_client = Arc::clone(&task_proxy_client);
                            let upstreams = upstreams.clone();
                            let gate = Arc::clone(&task_gate);
                            tokio::spawn(async move {
                                handle_connection(stream, direct, proxy_client, upstreams, gate).await;
                            });
                        }
                        Err(_) => break,
                    },
                }
            }
        });
        Ok(Self {
            host: BRIDGE_HOST.to_string(),
            base_url: format!("http://{BRIDGE_HOST}:{port}/html/"),
            proxy_client,
            shutdown: Some(shutdown_tx),
            task,
        })
    }
}

fn build_http_client(proxy: Option<&str>) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(20))
        .user_agent(BROWSER_USER_AGENT);
    if let Some(proxy) = proxy {
        let configured = reqwest::Proxy::all(proxy)
            .map_err(|_| "web_search 代理地址无效或不受支持（仅支持 http:// 或 https:// 代理）".to_string())?;
        builder = builder.proxy(configured);
    }
    builder
        .build()
        .map_err(|e| format!("无法创建 web_search 搜索桥 HTTP 客户端：{e}"))
}

fn is_direct_proxy_setting(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "direct" | "off" | "none" | "false" | "0"
    )
}

fn validate_proxy_url(url: &str) -> Result<(), String> {
    let parsed = reqwest::Url::parse(url).map_err(|e| format!("代理地址格式错误：{e}"))?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err("仅支持 HTTP(S) 代理，不支持 SOCKS".into());
    }
    if parsed.host_str().is_none() {
        return Err("代理地址缺少主机名".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("不支持在代理地址中内嵌账号或密码".into());
    }
    if !matches!(parsed.path(), "" | "/") || parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("代理地址只能是 http://主机:端口，不能带路径、查询参数或片段".into());
    }
    reqwest::Proxy::all(url).map_err(|e| format!("无效的代理地址：{e}"))?;
    Ok(())
}

/// 解析 `/proxy` 的输入：`auto` 清空为自动检测，`direct`/`off`/`none` 强制直连，
/// 其余按 HTTP(S) 代理地址规范化并校验。
pub fn parse_proxy_setting(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(
            "代理地址不能为空；使用 /proxy auto 恢复自动检测，/proxy direct 强制直连".into(),
        );
    }
    let lower = trimmed.to_ascii_lowercase();
    if matches!(lower.as_str(), "auto" | "default" | "reset") {
        return Ok(String::new());
    }
    if is_direct_proxy_setting(trimmed) {
        return Ok("direct".into());
    }
    let Some(url) = normalize_proxy_url(trimmed) else {
        return Err(format!(
            "不支持的代理地址：{trimmed}；仅支持 http:// 或 https:// 代理（不支持 SOCKS）"
        ));
    };
    validate_proxy_url(&url)?;
    Ok(url)
}

fn normalize_proxy_url(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let with_scheme = if raw.contains("://") {
        raw.to_string()
    } else {
        format!("http://{raw}")
    };
    let scheme = with_scheme.split("://").next()?.to_ascii_lowercase();
    // reqwest 未启用 socks feature，只接受 HTTP(S) 代理。
    if scheme != "http" && scheme != "https" {
        return None;
    }
    Some(with_scheme)
}

/// Windows 注册表的 ProxyServer 可能是 host:port，也可以是
/// `http=host:port;https=host:port;socks=...` 这样的按协议列表。
fn proxy_from_server_setting(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if !raw.contains('=') {
        return normalize_proxy_url(raw);
    }
    let mut https = None;
    let mut http = None;
    for part in raw.split(';') {
        let Some((scheme, address)) = part.trim().split_once('=') else {
            continue;
        };
        let address = address.trim();
        if address.is_empty() {
            continue;
        }
        if scheme.eq_ignore_ascii_case("https") {
            https = Some(address);
        } else if scheme.eq_ignore_ascii_case("http") {
            http = Some(address);
        }
    }
    normalize_proxy_url(https.or(http)?)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyResolution {
    pub url: Option<String>,
    /// "config" | "direct" | "env" | "system" | "none" | "invalid"
    pub source: &'static str,
}

pub fn proxy_mode(configured: &str) -> &'static str {
    let trimmed = configured.trim();
    if trimmed.is_empty() {
        "auto"
    } else if is_direct_proxy_setting(trimmed) {
        "direct"
    } else {
        "custom"
    }
}

#[cfg(windows)]
fn windows_system_proxy() -> Option<String> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings")
        .ok()?;
    let enabled = key
        .get_value::<u32, _>("ProxyEnable")
        .map(|v| v != 0)
        .or_else(|_| key.get_value::<String, _>("ProxyEnable").map(|v| v.trim() == "1"))
        .unwrap_or(false);
    if !enabled {
        return None;
    }
    let server: String = key.get_value("ProxyServer").ok()?;
    proxy_from_server_setting(&server)
}

/// `/proxy` 保存的配置优先（`direct` 强制直连，空值则自动检测）；
/// 自动检测时 `JIANPI_WEBSEARCH_PROXY` 显式优先（设为 direct/off/none 可强制直连）；
/// 其次是标准环境变量；最后是 Windows 系统代理（互联网设置里的“使用代理服务器”）。
pub fn resolve_proxy(configured: &str) -> ProxyResolution {
    let configured = configured.trim();
    if !configured.is_empty() {
        if is_direct_proxy_setting(configured) {
            return ProxyResolution {
                url: None,
                source: "direct",
            };
        }
        return match normalize_proxy_url(configured) {
            Some(url) => ProxyResolution {
                url: Some(url),
                source: "config",
            },
            None => ProxyResolution {
                url: None,
                source: "invalid",
            },
        };
    }
    if let Ok(explicit) = std::env::var("JIANPI_WEBSEARCH_PROXY") {
        let explicit = explicit.trim();
        if !explicit.is_empty() {
            if is_direct_proxy_setting(explicit) {
                return ProxyResolution {
                    url: None,
                    source: "env",
                };
            }
            return match normalize_proxy_url(explicit) {
                Some(url) => ProxyResolution {
                    url: Some(url),
                    source: "env",
                },
                None => ProxyResolution {
                    url: None,
                    source: "invalid",
                },
            };
        }
    }
    for name in [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        if let Ok(value) = std::env::var(name) {
            let value = value.trim();
            if value.is_empty() || is_direct_proxy_setting(value) {
                continue;
            }
            if let Some(proxy) = normalize_proxy_url(value) {
                return ProxyResolution {
                    url: Some(proxy),
                    source: "env",
                };
            }
        }
    }
    #[cfg(windows)]
    {
        if let Some(proxy) = windows_system_proxy() {
            return ProxyResolution {
                url: Some(proxy),
                source: "system",
            };
        }
    }
    ProxyResolution {
        url: None,
        source: "none",
    }
}

/// 把桥的专用地址并入已有的 GAIA_WEB_ALLOWED_HOSTS，不覆盖用户自己配置的主机。
pub fn allowed_hosts_env(existing: Option<&str>, host: &str) -> String {
    let mut hosts: Vec<String> = existing
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .map(str::to_string)
        .collect();
    if !hosts.iter().any(|h| h.eq_ignore_ascii_case(host)) {
        hosts.push(host.to_string());
    }
    hosts.join(",")
}

async fn handle_connection(
    mut stream: TcpStream,
    direct: reqwest::Client,
    proxy_client: Arc<RwLock<Option<reqwest::Client>>>,
    upstreams: Upstreams,
    gate: SearchGate,
) {
    let (method, target, _headers, body) = match read_http_request(&mut stream).await {
        Ok(request) => request,
        Err(e) => {
            tracing::debug!("web_search bridge got a bad request: {e}");
            let _ = write_response(&mut stream, 400, "Bad Request", "bad request").await;
            return;
        }
    };
    let query = if method.eq_ignore_ascii_case("POST") {
        form_value(&body, "q")
    } else {
        query_value(&target, "q")
    };
    let Some(query) = query.map(|q| q.trim().to_string()).filter(|q| !q.is_empty()) else {
        let _ = write_response(
            &mut stream,
            400,
            "Bad Request",
            "<!doctype html><meta charset=\"utf-8\"><p>Search query must not be empty.</p>",
        )
        .await;
        return;
    };
    let active_proxy = proxy_client.read().ok().and_then(|guard| guard.clone());
    match search_html(&direct, active_proxy.as_ref(), &upstreams, &gate, &query).await {
        Ok(html) => {
            let _ = write_response(&mut stream, 200, "OK", &html).await;
        }
        Err(e) => {
            tracing::warn!("web_search bridge failed: {e}");
            let html = format!(
                "<!doctype html><meta charset=\"utf-8\"><p>{}</p>",
                escape_html(&e)
            );
            let _ = write_response(&mut stream, 502, "Bad Gateway", &html).await;
        }
    }
}

async fn search_html(
    direct: &reqwest::Client,
    proxy_client: Option<&reqwest::Client>,
    upstreams: &Upstreams,
    gate: &SearchGate,
    query: &str,
) -> Result<String, String> {
    let client = proxy_client.unwrap_or(direct);
    let mut failures: Vec<String> = Vec::new();

    // DeepSeek 的独立搜索接口（与对话模型同一把 DeepSeek Key）：有 Key 时最先用它 ——
    // 结果已按相关度排好，不受 DuckDuckGo 人机验证影响。没有 Key、请求失败或没有结果时，
    // 继续走下面免 Key 的链路。
    if !upstreams.deepseek.is_empty() {
        if let Some(key) = deepseek_api_key() {
            match search_deepseek(client, &upstreams.deepseek, &key, query).await {
                Ok(hits) if !hits.is_empty() => return Ok(render_search_html(&hits)),
                Ok(_) => failures.push("DeepSeek 搜索没有返回结果".to_string()),
                Err(e) => failures.push(format!("DeepSeek 搜索失败：{e}")),
            }
        }
    }

    // DuckDuckGo 仍是配置了代理时的首选（直连在部分网络不可达）；节流和冷却只作用于它。
    if proxy_client.is_some() && !upstreams.duckduckgo.is_empty() {
        if is_ddg_cooling_down(gate) {
            failures.push("DuckDuckGo 冷却中（之前被人机验证拦过）".to_string());
        } else if wait_for_ddg_slot(gate).await {
            if let Some(html) = duckduckgo_through_proxy(client, &upstreams.duckduckgo, query).await {
                ddg_succeeded(gate);
                return Ok(html);
            }
            ddg_blocked(gate, None);
            failures.push("DuckDuckGo 被人机验证或暂时不可用".to_string());
        }
    }

    // 中文查询先试 360：Bing 的 HTML 结果在中英文查询上都出现过与查询词完全无关的
    // “成功”响应；360 对中文生活类查询更稳定。英文查询仍先试 Bing。
    let engines: &[&str] = if contains_cjk(query) {
        &["so360", "bing"]
    } else {
        &["bing", "so360"]
    };
    for engine in engines {
        match *engine {
            "so360" if !upstreams.so360.is_empty() => {
                match search_so360(client, &upstreams.so360, query).await {
                    Ok(hits) => {
                        let kept = relevant_hits(query, hits);
                        if !kept.is_empty() {
                            return Ok(render_search_html(&kept));
                        }
                        failures.push("360 搜索没有返回与查询相关的结果".to_string());
                    }
                    Err(e) => failures.push(format!("360 搜索失败：{e}")),
                }
            }
            "bing" if !upstreams.bing.is_empty() => {
                match search(client, &upstreams.bing, query).await {
                    Ok(hits) => {
                        let kept = relevant_hits(query, hits);
                        if !kept.is_empty() {
                            return Ok(render_search_html(&kept));
                        }
                        failures.push("Bing 只返回了与查询无关的结果".to_string());
                    }
                    Err(e) => failures.push(format!("Bing 搜索失败：{e}")),
                }
            }
            _ => {}
        }
    }

    if failures.is_empty() {
        Err("没有可用的搜索上游".to_string())
    } else {
        Err(format!("没有可用的搜索结果（已丢弃无关结果）：{}", failures.join("；")))
    }
}

fn is_duckduckgo_challenge(html: &str) -> bool {
    let low = html.to_ascii_lowercase();
    ["anomaly-modal", "id=\"challenge-form\"", "bots use duckduckgo too"]
        .iter()
        .any(|marker| low.contains(marker))
}

async fn duckduckgo_through_proxy(
    client: &reqwest::Client,
    endpoints: &[String],
    query: &str,
) -> Option<String> {
    for endpoint in endpoints {
        let mut url = endpoint.clone();
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str("q=");
        url.push_str(&url_encode(query));
        let response = client
            .get(&url)
            .header(
                reqwest::header::ACCEPT,
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
            .header(
                reqwest::header::ACCEPT_LANGUAGE,
                "zh-CN,zh;q=0.9,en;q=0.8",
            )
            .send()
            .await;
        let Ok(response) = response else {
            continue;
        };
        if !response.status().is_success() {
            continue;
        }
        let Ok(html) = response.text().await else {
            continue;
        };
        if html.trim().is_empty() || is_duckduckgo_challenge(&html) {
            continue;
        }
        return Some(html);
    }
    None
}

async fn write_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    body: &str,
) -> Result<(), String> {
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(response.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    stream.flush().await.map_err(|e| e.to_string())?;
    let _ = stream.shutdown().await;
    Ok(())
}

fn hex_value(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => match (hex_value(bytes[i + 1]), hex_value(bytes[i + 2])) {
                (Some(hi), Some(lo)) => {
                    out.push((hi << 4) | lo);
                    i += 3;
                }
                _ => {
                    out.push(bytes[i]);
                    i += 1;
                }
            },
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn form_value(body: &[u8], name: &str) -> Option<String> {
    let text = String::from_utf8_lossy(body);
    for pair in text.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key == name {
            return Some(percent_decode(value));
        }
    }
    None
}

fn query_value(target: &str, name: &str) -> Option<String> {
    let query = target.split_once('?')?.1;
    form_value(query.as_bytes(), name)
}

fn url_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for byte in text.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(*byte as char);
        } else if *byte == b' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[derive(Debug, Clone)]
struct SearchHit {
    title: String,
    url: String,
    snippet: String,
}

fn describe_error(error: &(dyn std::error::Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(inner) = source {
        text.push_str("：");
        text.push_str(&inner.to_string());
        source = inner.source();
    }
    text
}

async fn search(
    client: &reqwest::Client,
    endpoints: &[String],
    query: &str,
) -> Result<Vec<SearchHit>, String> {
    let mut last_error = "没有可用的搜索端点".to_string();
    let mut any_answered = false;
    for endpoint in endpoints {
        let mut url = endpoint.clone();
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str("q=");
        url.push_str(&url_encode(query));
        url.push_str("&count=10");
        let response = client
            .get(&url)
            .header(reqwest::header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8")
            .send()
            .await;
        let response = match response {
            Ok(r) => r,
            Err(e) => {
                last_error = format!("无法请求 {endpoint}：{}", describe_error(&e));
                continue;
            }
        };
        let status = response.status();
        if !status.is_success() {
            last_error = format!("{endpoint} 返回 HTTP {status}");
            continue;
        }
        let html = match response.text().await {
            Ok(html) => html,
            Err(e) => {
                last_error = format!("读取 {endpoint} 响应失败：{}", describe_error(&e));
                continue;
            }
        };
        any_answered = true;
        let hits = parse_bing_results(&html);
        if !hits.is_empty() {
            return Ok(hits);
        }
        last_error = format!("{endpoint} 返回的页面里没有找到搜索结果");
    }
    if any_answered {
        Ok(Vec::new())
    } else {
        Err(last_error)
    }
}

/// DeepSeek Key：与对话模型 / 语音共用，先看 Windows 凭据管理器，再看环境变量。
fn deepseek_api_key() -> Option<String> {
    if let Ok(key) = crate::secrets::get(DEEPSEEK_KEY_SECRET) {
        let key = key.trim().to_string();
        if !key.is_empty() {
            return Some(key);
        }
    }
    if let Ok(key) = std::env::var(DEEPSEEK_KEY_ENV) {
        let key = key.trim().to_string();
        if !key.is_empty() {
            return Some(key);
        }
    }
    None
}

/// DeepSeek `POST /v1/tools/search` 的响应解析：`results[]` 的 title/url/snippet
/// （snippet 为空时用长摘要 summary），缺 url 或 title 的条目丢弃。
fn parse_deepseek_results(payload: &serde_json::Value) -> Vec<SearchHit> {
    let mut hits = Vec::new();
    let Some(items) = payload.get("results").and_then(|value| value.as_array()) else {
        return hits;
    };
    for item in items {
        let url = item
            .get("url")
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let title = item
            .get("title")
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if url.is_empty() || title.is_empty() {
            continue;
        }
        let snippet = ["snippet", "summary"]
            .iter()
            .filter_map(|key| item.get(*key).and_then(|value| value.as_str()))
            .map(str::trim)
            .find(|text| !text.is_empty())
            .unwrap_or("")
            .to_string();
        hits.push(SearchHit { title, url, snippet });
        if hits.len() >= MAX_RESULTS {
            break;
        }
    }
    hits
}

async fn search_deepseek(
    client: &reqwest::Client,
    endpoints: &[String],
    key: &str,
    query: &str,
) -> Result<Vec<SearchHit>, String> {
    let mut last_error = "没有可用的 DeepSeek 搜索端点".to_string();
    let body = serde_json::json!({ "query": query, "count": MAX_RESULTS }).to_string();
    for endpoint in endpoints {
        let response = client
            .post(endpoint)
            .bearer_auth(key)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body.clone())
            .send()
            .await;
        let response = match response {
            Ok(response) => response,
            Err(e) => {
                last_error = format!("无法请求 {endpoint}：{}", describe_error(&e));
                continue;
            }
        };
        let status = response.status();
        if !status.is_success() {
            let detail: String = response
                .text()
                .await
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect();
            last_error = format!("{endpoint} 返回 HTTP {status}：{detail}");
            continue;
        }
        let text = match response.text().await {
            Ok(text) => text,
            Err(e) => {
                last_error = format!("读取 {endpoint} 响应失败：{}", describe_error(&e));
                continue;
            }
        };
        let payload: serde_json::Value = match serde_json::from_str(&text) {
            Ok(payload) => payload,
            Err(e) => {
                last_error = format!("{endpoint} 返回的不是 JSON：{e}");
                continue;
            }
        };
        let hits = parse_deepseek_results(&payload);
        if !hits.is_empty() {
            return Ok(hits);
        }
        last_error = format!("{endpoint} 没有返回搜索结果");
    }
    Err(last_error)
}

fn is_cjk_char(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2A6DF
            | 0x2A700..=0x2EBEF
            | 0x30000..=0x3134F
    )
}

fn contains_cjk(text: &str) -> bool {
    text.chars().any(is_cjk_char)
}

/// 把查询拆成用于相关性核对的“词”：按空白和标点切分，英文词整体匹配，
/// 中文词额外加入二元字组以便“为什么天空是蓝色的”这种连写查询也能命中。
fn query_term_groups(query: &str) -> Vec<Vec<String>> {
    let mut words: Vec<String> = Vec::new();
    let mut current = String::new();
    for c in query.chars() {
        if c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | '+') {
            current.extend(c.to_lowercase());
        } else if !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        words.push(current);
    }

    let mut groups = Vec::new();
    for word in words {
        let chars: Vec<char> = word.chars().collect();
        // 单个拉丁字母在几乎任何页面里都能匹配到，不能当作有效证据。
        if !chars.iter().any(|c| is_cjk_char(*c)) && chars.len() < 2 {
            continue;
        }
        let mut members = vec![word.clone()];
        if chars.len() >= 2 && chars.iter().any(|c| is_cjk_char(*c)) {
            for pair in chars.windows(2) {
                if pair.iter().any(|c| is_cjk_char(*c)) {
                    members.push(pair.iter().collect());
                }
            }
        }
        groups.push(members);
    }
    groups
}

fn group_matches(group: &[String], text: &str) -> bool {
    if text.contains(&group[0]) {
        return true;
    }
    if group.len() <= 1 {
        return false;
    }
    // 连写中文查询往往没有原样出现在标题里；至少命中两个二元字组才算相关，
    // 避免只沾到“广州”或“天气”一个词的泛化页面被当成结果。
    let matches = group[1..].iter().filter(|part| text.contains(part.as_str())).count();
    matches >= (group.len() - 1).min(2)
}

fn relevant_hits(query: &str, hits: Vec<SearchHit>) -> Vec<SearchHit> {
    let groups = query_term_groups(query);
    if groups.is_empty() {
        return hits.into_iter().take(MAX_RESULTS).collect();
    }
    // 两个词以内必须全部命中；更长的查询至少覆盖一半的词才算相关。
    // 例如“北京 天气 今天”只沾到“北京”的泛化百科页通不过，而“北京天气预报”页面
    // 能同时命中北京、天气、今天；“澳门 必去景点 推荐 攻略”只命中澳门+攻略的
    // 攻略页仍可保留（4 个词命中 2 个）。
    let required = if groups.len() <= 2 {
        groups.len()
    } else {
        (groups.len() + 1) / 2
    };
    let total = hits.len();
    let kept: Vec<SearchHit> = hits
        .into_iter()
        .filter(|hit| {
            let text = format!("{} {} {}", hit.title, hit.snippet, hit.url).to_lowercase();
            groups.iter().filter(|group| group_matches(group, &text)).count() >= required
        })
        .take(MAX_RESULTS)
        .collect();
    if kept.is_empty() && total > 0 {
        tracing::debug!(
            "web_search: dropped {total} unrelated results for query {query:?}"
        );
    }
    kept
}

fn attr_value(tag: &str, name: &str) -> Option<String> {
    let low = tag.to_ascii_lowercase();
    let needle = name.to_ascii_lowercase();
    let mut from = 0;
    while let Some(rel) = low[from..].find(&needle) {
        let start = from + rel;
        let after = start + needle.len();
        let boundary_ok = start == 0
            || low.as_bytes()[start - 1].is_ascii_whitespace()
            || low.as_bytes()[start - 1] == b'<';
        if !boundary_ok {
            from = after;
            continue;
        }
        let mut pos = after;
        let bytes = low.as_bytes();
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos >= bytes.len() || bytes[pos] != b'=' {
            from = after;
            continue;
        }
        pos += 1;
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos >= bytes.len() {
            return None;
        }
        let quote = bytes[pos];
        if quote == b'"' || quote == b'\'' {
            let value_start = pos + 1;
            let value_end = tag[value_start..].find(quote as char)? + value_start;
            return Some(tag[value_start..value_end].to_string());
        }
        let value_start = pos;
        let mut value_end = bytes.len();
        for (offset, b) in bytes[pos..].iter().enumerate() {
            if b.is_ascii_whitespace() || *b == b'>' {
                value_end = pos + offset;
                break;
            }
        }
        return Some(tag[value_start..value_end].to_string());
    }
    None
}

fn has_class(tag: &str, wanted: &str) -> bool {
    attr_value(tag, "class")
        .map(|classes| classes.split_whitespace().any(|c| c == wanted))
        .unwrap_or(false)
}

fn decode_entity(entity: &str) -> Option<String> {
    let named = match entity {
        "amp" => Some("&"),
        "lt" => Some("<"),
        "gt" => Some(">"),
        "quot" => Some("\""),
        "apos" => Some("'"),
        "nbsp" => Some(" "),
        "ensp" | "emsp" => Some(" "),
        "hellip" => Some("…"),
        "mdash" => Some("—"),
        "ndash" => Some("–"),
        "lsquo" => Some("‘"),
        "rsquo" => Some("’"),
        "ldquo" => Some("“"),
        "rdquo" => Some("”"),
        _ => None,
    };
    if let Some(text) = named {
        return Some(text.to_string());
    }
    let (digits, radix) = if let Some(rest) = entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X")) {
        (rest, 16)
    } else if let Some(rest) = entity.strip_prefix('#') {
        (rest, 10)
    } else {
        return None;
    };
    if digits.is_empty() || digits.len() > 8 {
        return None;
    }
    let code = u32::from_str_radix(digits, radix).ok()?;
    char::from_u32(code).map(|c| c.to_string())
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Bing 的标题 / 摘要带内嵌标签与实体，转成 gaiacpp 期望的纯文本。
fn html_to_text(html: &str) -> String {
    let bytes = html.as_bytes();
    let mut out = String::with_capacity(html.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            match html[i..].find('>') {
                Some(rel) => i += rel + 1,
                None => break,
            }
        } else if bytes[i] == b'&' {
            let decoded = html[i..]
                .find(';')
                .filter(|semi| *semi > 1 && *semi <= 12)
                .and_then(|semi| decode_entity(&html[i + 1..i + semi]));
            match decoded {
                Some(text) => {
                    out.push_str(&text);
                    i = html[i..].find(';').map(|semi| i + semi + 1).unwrap_or(i + 1);
                }
                None => {
                    out.push('&');
                    i += 1;
                }
            }
        } else if bytes[i].is_ascii_whitespace() {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            i += 1;
        } else {
            let ch = html[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out.trim().to_string()
}

fn decode_base64_url(input: &str) -> Option<String> {
    fn value(c: u8) -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'-' | b'_' => Some(62 + (c == b'_') as u8),
            _ => None,
        }
    }
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buffer: u32 = 0;
    let mut bits = 0;
    for c in input.bytes() {
        if c == b'=' {
            break;
        }
        let v = value(c)?;
        buffer = (buffer << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1u32 << bits) - 1;
        }
    }
    String::from_utf8(out).ok()
}

fn normalize_bing_url(raw: &str) -> Option<String> {
    let mut url = raw.trim().to_string();
    let lower = url.to_ascii_lowercase();
    let bing_redirect = lower.starts_with("https://www.bing.com/ck/a")
        || lower.starts_with("https://cn.bing.com/ck/a")
        || lower.starts_with("http://www.bing.com/ck/a");
    if bing_redirect {
        if let Some(u) = query_value(&url, "u") {
            if let Some(encoded) = u.strip_prefix("a1") {
                if let Some(decoded) = decode_base64_url(encoded) {
                    url = decoded;
                }
            }
        }
    }
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        Some(url)
    } else {
        None
    }
}

fn inner_text(segment: &str, from: usize, closing_tag: &str) -> Option<String> {
    let low = segment.to_ascii_lowercase();
    let end = low[from..].find(closing_tag)? + from;
    Some(html_to_text(&segment[from..end]))
}

fn parse_bing_item(segment: &str) -> Option<SearchHit> {
    let low = segment.to_ascii_lowercase();
    let h2 = low.find("<h2")?;
    let h2_end = low[h2..].find('>')? + h2;
    let a = low[h2_end..].find("<a")? + h2_end;
    let a_end = low[a..].find('>')? + a;
    let href = attr_value(&segment[a..=a_end], "href")?;
    let url = normalize_bing_url(&html_to_text(&href))?;
    let title = inner_text(segment, a_end + 1, "</a>")?;
    if title.is_empty() {
        return None;
    }

    let after_title = low[a_end + 1..].find("</a>")? + a_end + 1 + 4;
    let mut snippet = String::new();
    let mut cursor = after_title;
    let mut first_paragraph: Option<String> = None;
    while let Some(rel) = low[cursor..].find("<p") {
        let p = cursor + rel;
        let Some(p_end_rel) = low[p..].find('>') else { break };
        let p_end = p + p_end_rel;
        let tag = &segment[p..=p_end];
        let text = inner_text(segment, p_end + 1, "</p>").unwrap_or_default();
        if first_paragraph.is_none() && !text.is_empty() {
            first_paragraph = Some(text.clone());
        }
        if has_class(tag, "b_lineclamp2")
            || attr_value(tag, "class")
                .map(|c| c.split_whitespace().any(|x| x.starts_with("b_lineclamp")))
                .unwrap_or(false)
        {
            snippet = text;
            break;
        }
        cursor = p_end + 1;
    }
    if snippet.is_empty() {
        snippet = first_paragraph.unwrap_or_default();
    }
    for tail in ["阅读更多", "Read more", "Read More"] {
        if let Some(stripped) = snippet.strip_suffix(tail) {
            snippet = stripped.trim().to_string();
        }
    }
    Some(SearchHit { title, url, snippet })
}

fn parse_bing_results(html: &str) -> Vec<SearchHit> {
    let low = html.to_ascii_lowercase();
    let mut starts: Vec<(usize, usize)> = Vec::new();
    let mut pos = 0;
    while let Some(rel) = low[pos..].find("<li") {
        let start = pos + rel;
        let Some(close_rel) = low[start..].find('>') else { break };
        let close = start + close_rel;
        if has_class(&html[start..=close], "b_algo") {
            starts.push((start, close + 1));
        }
        pos = close + 1;
    }
    let mut hits = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (i, (_, after_open)) in starts.iter().enumerate() {
        let end = starts.get(i + 1).map(|(s, _)| *s).unwrap_or(html.len());
        if let Some(hit) = parse_bing_item(&html[*after_open..end]) {
            if seen.insert(hit.url.clone()) {
                hits.push(hit);
                if hits.len() >= MAX_RESULTS {
                    break;
                }
            }
        }
    }
    hits
}

async fn search_so360(
    client: &reqwest::Client,
    endpoints: &[String],
    query: &str,
) -> Result<Vec<SearchHit>, String> {
    let mut last_error = "没有可用的 360 搜索端点".to_string();
    let mut any_answered = false;
    for endpoint in endpoints {
        let mut url = endpoint.clone();
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str("q=");
        url.push_str(&url_encode(query));
        let response = client
            .get(&url)
            .header(reqwest::header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8")
            .send()
            .await;
        let response = match response {
            Ok(r) => r,
            Err(e) => {
                last_error = format!("无法请求 {endpoint}：{}", describe_error(&e));
                continue;
            }
        };
        let status = response.status();
        if !status.is_success() {
            last_error = format!("{endpoint} 返回 HTTP {status}");
            continue;
        }
        let html = match response.text().await {
            Ok(html) => html,
            Err(e) => {
                last_error = format!("读取 {endpoint} 响应失败：{}", describe_error(&e));
                continue;
            }
        };
        any_answered = true;
        if html.len() < 20000
            && (html.contains("安全验证") || html.contains("验证码") || html.contains("captcha"))
        {
            last_error = format!("{endpoint} 要求安全验证");
            continue;
        }
        let hits = parse_so360_results(&html);
        if !hits.is_empty() {
            return Ok(hits);
        }
        last_error = format!("{endpoint} 返回的页面里没有找到搜索结果");
    }
    if any_answered {
        Ok(Vec::new())
    } else {
        Err(last_error)
    }
}

fn so360_result_url(open_tag: &str) -> Option<String> {
    let raw = attr_value(open_tag, "data-mdurl")?;
    let url = html_to_text(&raw).trim().to_string();
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        Some(url)
    } else {
        None
    }
}

/// 在 `segment` 里找第一个 class 含 `class_name` 的元素，返回去掉标签后的文本。
fn first_inner_text_by_class(segment: &str, class_name: &str) -> Option<String> {
    let low = segment.to_ascii_lowercase();
    let mut from = 0;
    while let Some(rel) = low[from..].find("class=") {
        let value_start = from + rel + "class=".len();
        let rest = &segment[value_start..];
        let quote = rest.chars().next()?;
        if quote != '"' && quote != '\'' {
            from = value_start;
            continue;
        }
        let Some(end_rel) = rest[1..].find(quote) else { break };
        let value_end = value_start + 1 + end_rel;
        let classes = &segment[value_start + 1..value_end];
        from = value_end + 1;
        if !classes.split_whitespace().any(|c| c == class_name) {
            continue;
        }
        let Some(lt) = segment[..value_start].rfind('<') else { continue };
        let Some(gt_rel) = segment[lt..].find('>') else { continue };
        let gt = lt + gt_rel;
        let name: String = segment[lt + 1..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        if name.is_empty() {
            continue;
        }
        if let Some(text) = inner_text(segment, gt + 1, &format!("</{name}")) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn parse_so360_item(segment: &str) -> Option<SearchHit> {
    let low = segment.to_ascii_lowercase();
    let h3 = low.find("<h3")?;
    let h3_end = low[h3..].find('>')? + h3;
    let heading_tag = &segment[h3..=h3_end];
    if !attr_value(heading_tag, "class")
        .map(|classes| classes.split_whitespace().any(|c| c == "res-title"))
        .unwrap_or(false)
    {
        return None;
    }
    let h3_close = low[h3_end..].find("</h3>")? + h3_end;
    let heading = &segment[h3_end + 1..h3_close];
    let a = heading.find("<a")?;
    let a_end = heading[a..].find('>')? + a;
    let url = so360_result_url(&heading[a..=a_end])?;
    let title = inner_text(heading, a_end + 1, "</a>")?;
    if title.is_empty() {
        return None;
    }
    let snippet = first_inner_text_by_class(segment, "res-desc")
        .or_else(|| first_inner_text_by_class(segment, "res-list-summary"))
        .unwrap_or_default();
    Some(SearchHit { title, url, snippet })
}

fn parse_so360_results(html: &str) -> Vec<SearchHit> {
    let low = html.to_ascii_lowercase();
    let mut starts: Vec<(usize, usize)> = Vec::new();
    let mut pos = 0;
    while let Some(rel) = low[pos..].find("<li") {
        let start = pos + rel;
        let Some(close_rel) = low[start..].find('>') else { break };
        let close = start + close_rel;
        if has_class(&html[start..=close], "res-list") {
            starts.push((start, close + 1));
        }
        pos = close + 1;
    }
    let mut hits = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (i, (_, after_open)) in starts.iter().enumerate() {
        let end = starts.get(i + 1).map(|(s, _)| *s).unwrap_or(html.len());
        if let Some(hit) = parse_so360_item(&html[*after_open..end]) {
            if seen.insert(hit.url.clone()) {
                hits.push(hit);
                if hits.len() >= MAX_RESULTS {
                    break;
                }
            }
        }
    }
    hits
}

/// 输出 gaiacpp `WebTools::parseSearchHtml` 认识的 DuckDuckGo 结果结构。
fn render_search_html(hits: &[SearchHit]) -> String {
    let mut out = String::from(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Search results</title></head><body><div id=\"links\">",
    );
    for hit in hits {
        let url = escape_html(&hit.url);
        out.push_str("<div class=\"result results_links\"><div class=\"result__body\">");
        out.push_str("<h2 class=\"result__title\"><a rel=\"nofollow\" class=\"result__a\" href=\"");
        out.push_str(&url);
        out.push_str("\">");
        out.push_str(&escape_html(&hit.title));
        out.push_str("</a></h2>");
        out.push_str("<a class=\"result__snippet\" href=\"");
        out.push_str(&url);
        out.push_str("\">");
        out.push_str(&escape_html(&hit.snippet));
        out.push_str("</a></div></div>");
    }
    out.push_str("</div></body></html>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;
    use tokio::io::AsyncWriteExt;

    const BING_FIXTURE: &str = "<html><body><ol id=\"b_results\">\
<li class=\"b_algo\"><div class=\"b_tpcn\"><a href=\"https://ignored.example/\">ignored</a></div>\
<h2><a href=\"https://example.com/a?x=1&amp;y=2\"><strong>Result</strong> A &amp; more — bridge test</a></h2>\
<div class=\"b_caption\"><p class=\"b_lineclamp2\">Snippet &quot;one&quot; &amp; two&hellip; bridge test<a class=\"b_algoReadMore\" href=\"https://example.com/a?x=1&amp;y=2\">阅读更多</a></p></div></li>\
<li class=\"b_algo b_vtl_deeplinks\"><h2><a href=\"https://example.com/b\">Result B bridge test</a></h2>\
<p class=\"b_lineclamp3\">Second <em>snippet</em> bridge test</p></li>\
</ol></body></html>";

    #[test]
    fn parses_bing_results_into_title_url_and_snippet() {
        let hits = parse_bing_results(BING_FIXTURE);
        assert_eq!(hits.len(), 2, "expected two results");
        assert_eq!(hits[0].title, "Result A & more — bridge test");
        assert_eq!(hits[0].url, "https://example.com/a?x=1&y=2");
        assert_eq!(hits[0].snippet, "Snippet \"one\" & two… bridge test");
        assert_eq!(hits[1].title, "Result B bridge test");
        assert_eq!(hits[1].url, "https://example.com/b");
        assert_eq!(hits[1].snippet, "Second snippet bridge test");
    }

    #[test]
    fn unwraps_bing_redirect_urls() {
        let encoded = "aHR0cHM6Ly9leGFtcGxlLmNvbS9yZWRpcmVjdA";
        let url = normalize_bing_url(&format!(
            "https://www.bing.com/ck/a?!&&p=abc&u=a1{encoded}&ntb=1"
        ))
        .unwrap();
        assert_eq!(url, "https://example.com/redirect");
        assert!(normalize_bing_url("javascript:alert(1)").is_none());
    }

    const SO360_FIXTURE: &str = "<html><body><ul class=\"result\">\
<li class=\"res-list\"><h3 class=\"g-title\"><a href=\"http://tianqi.so.com/weather/1\">天气卡片</a></h3></li>\
<li class=\"res-list referer-news-flow\" data-result-type=\"normal\"><h3 class=\"res-title \"> <a href=\"https://www.so.com/link?m=x\" data-mdurl=\"https://example.com/weather?x=1&amp;y=2\" rel=\"noopener\"><em>广州天气</em>预报</a></h3><p class=\"res-desc\"><span class=\"gray\">3天前</span><span data-result-summary><em>广州</em>今明两天<em>天气</em>...</span></p></li>\
<li class=\"res-list referer-news-flow\" data-result-type=\"normal\"><h3 class=\"res-title \"><a href=\"https://www.so.com/link?m=y\" data-mdurl=\"https://example.com/other\">Other result</a></h3><p><span class=\"res-list-summary\" data-result-summary>Some summary</span></p></li>\
</ul></body></html>";

    #[test]
    fn parses_so360_organic_results_and_skips_widgets() {
        let hits = parse_so360_results(SO360_FIXTURE);
        assert_eq!(hits.len(), 2, "expected two organic results: {hits:?}");
        assert_eq!(hits[0].title, "广州天气预报");
        assert_eq!(hits[0].url, "https://example.com/weather?x=1&y=2");
        assert!(hits[0].snippet.contains("今明两天天气"), "{:?}", hits[0].snippet);
        assert_eq!(hits[1].title, "Other result");
        assert_eq!(hits[1].url, "https://example.com/other");
        assert_eq!(hits[1].snippet, "Some summary");
    }

    #[test]
    fn relevance_filter_drops_results_unrelated_to_the_query() {
        let hit = |title: &str, snippet: &str, url: &str| SearchHit {
            title: title.to_string(),
            url: url.to_string(),
            snippet: snippet.to_string(),
        };
        // 实际故障：查“广州 天气预报”返回 Twitch 直播页面。
        let twitch = vec![hit(
            "正在 Twitch 上直播",
            "Twitch 是一种交互式直播服务，内容涵盖游戏、娱乐、体育、音乐等。",
            "https://www.twitch.tv/?lang=zh-CN",
        )];
        assert!(relevant_hits("广州 天气预报", twitch).is_empty());
        // 实际故障：查“北京 天气 今天”只返回泛化的北京百科页。
        let generic_beijing = vec![hit(
            "北京市 - 维基百科，自由的百科全书",
            "北京市，简称“京”，旧称幽州、燕京、北平，是中华人民共和国的首都。",
            "https://zh.wikipedia.org/wiki/%E5%8C%97%E4%BA%AC%E5%B8%82",
        )];
        assert!(relevant_hits("北京 天气 今天", generic_beijing).is_empty());

        let weather = vec![hit(
            "广州天气预报,广州7天天气预报",
            "广州今天多云，未来一周天气晴好。",
            "https://www.weather.com.cn/weather/101280101.shtml",
        )];
        assert_eq!(relevant_hits("广州 天气预报", weather.clone()).len(), 1);
        let beijing_weather = vec![hit(
            "北京天气预报_15天",
            "北京今天天气晴，最高气温 2℃，明后天转冷。",
            "https://www.weather.com.cn/weather/101010100.shtml",
        )];
        assert_eq!(relevant_hits("北京 天气 今天", beijing_weather).len(), 1);
        // 连写中文查询没有空白分词，靠二元字组命中。
        assert_eq!(
            relevant_hits(
                "为什么天空是蓝色的",
                vec![hit("天空为什么是蓝色的?", "瑞利散射让蓝光更容易被散射。", "https://example.com/sky")]
            )
            .len(),
            1
        );
    }

    #[tokio::test]
    async fn duckduckgo_gate_cools_down_after_a_challenge() {
        let gate: SearchGate = Arc::new(std::sync::Mutex::new(DdgGate::default()));
        assert!(!is_ddg_cooling_down(&gate));
        assert!(wait_for_ddg_slot(&gate).await);
        ddg_blocked(&gate, None);
        assert!(is_ddg_cooling_down(&gate));
        assert!(!wait_for_ddg_slot(&gate).await);
        ddg_succeeded(&gate);
        assert!(!is_ddg_cooling_down(&gate));
    }

    #[test]
    fn allowed_hosts_env_merges_without_dropping_existing_hosts() {
        assert_eq!(
            allowed_hosts_env(None, "127.66.66.66"),
            "127.66.66.66"
        );
        assert_eq!(
            allowed_hosts_env(Some(" my-host , 127.66.66.66 "), "127.66.66.66"),
            "my-host,127.66.66.66"
        );
        assert_eq!(
            allowed_hosts_env(Some("my-host"), "127.66.66.66"),
            "my-host,127.66.66.66"
        );
    }

    #[test]
    fn parses_proxy_settings_and_rejects_unsupported_schemes() {
        assert_eq!(
            proxy_from_server_setting("127.0.0.1:7897").as_deref(),
            Some("http://127.0.0.1:7897")
        );
        assert_eq!(
            proxy_from_server_setting("http=127.0.0.1:8080;https=127.0.0.1:8443;socks=127.0.0.1:1080")
                .as_deref(),
            Some("http://127.0.0.1:8443")
        );
        assert_eq!(proxy_from_server_setting("socks=127.0.0.1:1080"), None);
        assert_eq!(proxy_from_server_setting(""), None);
        assert_eq!(normalize_proxy_url("socks5://127.0.0.1:1080"), None);
        assert_eq!(
            normalize_proxy_url("127.0.0.1:7897").as_deref(),
            Some("http://127.0.0.1:7897")
        );
        assert!(is_direct_proxy_setting(" Direct "));
    }

    #[test]
    fn parses_proxy_command_values_for_auto_direct_and_urls() {
        assert_eq!(parse_proxy_setting("auto").unwrap(), "");
        assert_eq!(parse_proxy_setting(" RESET ").unwrap(), "");
        assert_eq!(parse_proxy_setting("direct").unwrap(), "direct");
        assert_eq!(parse_proxy_setting("off").unwrap(), "direct");
        assert_eq!(parse_proxy_setting("none").unwrap(), "direct");
        assert_eq!(
            parse_proxy_setting("127.0.0.1:7897").unwrap(),
            "http://127.0.0.1:7897"
        );
        assert_eq!(
            parse_proxy_setting("http://127.0.0.1:7897").unwrap(),
            "http://127.0.0.1:7897"
        );
        assert_eq!(
            parse_proxy_setting("https://proxy.example:8443").unwrap(),
            "https://proxy.example:8443"
        );
        assert!(parse_proxy_setting("").is_err());
        assert!(parse_proxy_setting("socks5://127.0.0.1:1080").is_err());
        assert!(parse_proxy_setting("http://user:pass@127.0.0.1:7897").is_err());
        assert!(parse_proxy_setting("http://127.0.0.1:7897/foo").is_err());
        assert_eq!(proxy_mode(""), "auto");
        assert_eq!(proxy_mode("direct"), "direct");
        assert_eq!(proxy_mode("http://127.0.0.1:7897"), "custom");
    }

    const DDG_FIXTURE: &str = "<html><body><div class=\"result\">\
<a class=\"result__a\" href=\"https://example.com/ddg\">DDG result</a>\
<a class=\"result__snippet\">DDG snippet</a></div></body></html>";

    /// 用本机假 HTTP 代理验证：桥在有代理时向代理发绝对 URL 请求，并原样返回
    /// DuckDuckGo HTML 响应（gaiacpp 会用自己原生解析器读取它）。
    #[tokio::test]
    async fn bridge_uses_proxy_for_duckduckgo() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let proxy_addr = listener.local_addr().unwrap();
        let proxy_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let Ok((method, target, _headers, _body)) =
                        read_http_request(&mut stream).await
                    else {
                        return;
                    };
                    let ok = method == "GET"
                        && target.starts_with("http://ddg.invalid/html/?q=bridge+test");
                    let (status, body) = if ok {
                        ("200 OK", DDG_FIXTURE)
                    } else {
                        ("400 Bad Request", "unexpected proxy request")
                    };
                    let response = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.flush().await;
                });
            }
        });

        let bridge = SearchBridge::start_with_config(
            Upstreams {
                bing: Vec::new(),
                duckduckgo: vec!["http://ddg.invalid/html/".to_string()],
                so360: Vec::new(),
                deepseek: Vec::new(),
            },
            Some(format!("http://{proxy_addr}")),
        )
        .await
        .unwrap();
        assert!(bridge.uses_proxy());
        let host_port = bridge
            .base_url
            .strip_prefix("http://")
            .unwrap()
            .trim_end_matches("/html/")
            .to_string();
        let mut stream = TcpStream::connect(&host_port).await.unwrap();
        let body = "q=bridge+test&b=";
        let request = format!(
            "POST /html/ HTTP/1.1\r\nHost: {host_port}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.unwrap();
        let text = String::from_utf8_lossy(&response);
        assert!(text.starts_with("HTTP/1.1 200 OK"), "response was {text}");
        assert!(
            text.contains("class=\"result__a\" href=\"https://example.com/ddg\""),
            "response was {text}"
        );
        assert!(text.contains("DDG snippet"), "response was {text}");
        proxy_task.abort();
    }

    async fn post_bridge_form(base_url: &str, body: &str) -> String {
        let host_port = base_url
            .strip_prefix("http://")
            .expect("bridge base URL should use http")
            .trim_end_matches("/html/")
            .to_string();
        let mut stream = TcpStream::connect(&host_port).await.unwrap();
        let request = format!(
            "POST /html/ HTTP/1.1\r\nHost: {host_port}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.unwrap();
        String::from_utf8_lossy(&response).into_owned()
    }

    /// DuckDuckGo 被人机验证拦住时，桥要转到 360 搜索；冷却期间不要再次骚扰 DuckDuckGo。
    #[tokio::test]
    async fn bridge_falls_back_to_so360_when_duckduckgo_is_challenged() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        const CHALLENGE: &str = "<html><body>bots use duckduckgo too</body></html>";
        const SO360_BRIDGE: &str = "<html><body><ul class=\"result\">\
<li class=\"res-list\"><h3 class=\"res-title\"><a href=\"https://www.so.com/link?m=x\" data-mdurl=\"https://example.com/bridge\">Bridge test 360 result</a></h3>\
<p class=\"res-desc\">Bridge test answer from 360.</p></li>\
</ul></body></html>";

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let proxy_addr = listener.local_addr().unwrap();
        let ddg_calls = Arc::new(AtomicUsize::new(0));
        let ddg_calls_mock = Arc::clone(&ddg_calls);
        let proxy_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let ddg_calls = Arc::clone(&ddg_calls_mock);
                tokio::spawn(async move {
                    let Ok((method, target, _headers, _body)) =
                        read_http_request(&mut stream).await
                    else {
                        return;
                    };
                    let (status, body): (&str, &str) =
                        if method == "GET" && target.starts_with("http://ddg.invalid/html/") {
                            ddg_calls.fetch_add(1, Ordering::SeqCst);
                            ("202 Accepted", CHALLENGE)
                        } else if method == "GET" && target.starts_with("http://so.invalid/s?") {
                            ("200 OK", SO360_BRIDGE)
                        } else {
                            ("400 Bad Request", "unexpected proxy request")
                        };
                    let response = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.flush().await;
                });
            }
        });

        let bridge = SearchBridge::start_with_config(
            Upstreams {
                bing: Vec::new(),
                duckduckgo: vec!["http://ddg.invalid/html/".to_string()],
                so360: vec!["http://so.invalid/s".to_string()],
                deepseek: Vec::new(),
            },
            Some(format!("http://{proxy_addr}")),
        )
        .await
        .unwrap();

        let text = post_bridge_form(&bridge.base_url, "q=bridge+test&b=").await;
        assert!(text.starts_with("HTTP/1.1 200 OK"), "response was {text}");
        assert!(text.contains("Bridge test 360 result"), "response was {text}");
        assert_eq!(ddg_calls.load(Ordering::SeqCst), 1, "DDG should be tried before the 360 fallback");

        // DDG 还在冷却：第二次查询不应再去撞它。
        let text = post_bridge_form(&bridge.base_url, "q=bridge+test&b=").await;
        assert!(text.starts_with("HTTP/1.1 200 OK"), "response was {text}");
        assert!(text.contains("Bridge test 360 result"), "response was {text}");
        assert_eq!(ddg_calls.load(Ordering::SeqCst), 1, "DDG should stay untouched while cooling down");
        proxy_task.abort();
    }

    /// 已经运行中的搜索桥收到新代理设置后立即生效，不需要重启 gaiacpp。
    #[tokio::test]
    async fn bridge_set_proxy_updates_live_bridge_without_restart() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let proxy_addr = listener.local_addr().unwrap();
        let proxy_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let Ok((method, target, _headers, _body)) =
                        read_http_request(&mut stream).await
                    else {
                        return;
                    };
                    let ok = method == "GET"
                        && target.starts_with("http://ddg.invalid/html/?q=bridge+test");
                    let (status, body) = if ok {
                        ("200 OK", DDG_FIXTURE)
                    } else {
                        ("400 Bad Request", "unexpected proxy request")
                    };
                    let response = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.flush().await;
                });
            }
        });

        let bridge = SearchBridge::start_with_config(
            Upstreams {
                bing: Vec::new(),
                duckduckgo: vec!["http://ddg.invalid/html/".to_string()],
                so360: Vec::new(),
                deepseek: Vec::new(),
            },
            None,
        )
        .await
        .unwrap();
        assert!(!bridge.uses_proxy());
        bridge
            .set_proxy(Some(format!("http://{proxy_addr}")))
            .unwrap();
        assert!(bridge.uses_proxy());
        let text = post_bridge_form(&bridge.base_url, "q=bridge+test&b=").await;
        assert!(text.starts_with("HTTP/1.1 200 OK"), "response was {text}");
        assert!(text.contains("DDG snippet"), "response was {text}");
        bridge.set_proxy(None).unwrap();
        assert!(!bridge.uses_proxy());
        proxy_task.abort();
    }

    async fn mock_bing() -> (String, JoinHandle<()>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let html = BING_FIXTURE.to_string();
                tokio::spawn(async move {
                    let Ok((method, target, _headers, _body)) =
                        read_http_request(&mut stream).await
                    else {
                        return;
                    };
                    assert_eq!(method, "GET");
                    assert!(
                        target.contains("q=bridge+test"),
                        "Bing request target was {target}"
                    );
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        html.len(),
                        html
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.flush().await;
                });
            }
        });
        (format!("http://{addr}/search"), task)
    }

    #[tokio::test]
    async fn bridge_answers_gaiacpp_form_post_with_duckduckgo_html() {
        let (endpoint, mock) = mock_bing().await;
        let bridge = SearchBridge::start_with(vec![endpoint]).await.unwrap();
        let base = bridge.base_url.clone();
        let host_port = base
            .strip_prefix("http://")
            .expect("base URL should use http")
            .trim_end_matches("/html/")
            .to_string();
        let mut stream = TcpStream::connect(&host_port).await.unwrap();
        let body = "q=bridge+test&b=";
        let request = format!(
            "POST /html/ HTTP/1.1\r\nHost: {host_port}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.unwrap();
        let text = String::from_utf8_lossy(&response);
        assert!(text.starts_with("HTTP/1.1 200 OK"), "response was {text}");
        assert!(text.contains("class=\"result__a\""), "response was {text}");
        assert!(
            text.contains("href=\"https://example.com/a?x=1&amp;y=2\""),
            "response was {text}"
        );
        assert!(text.contains("Result A &amp; more — bridge test"), "response was {text}");
        assert!(
            text.contains("class=\"result__snippet\""),
            "response was {text}"
        );
        assert!(text.contains("Snippet &quot;one&quot; &amp; two… bridge test"), "response was {text}");
        assert!(text.contains("Second snippet bridge test"), "response was {text}");
        mock.abort();
    }

    #[tokio::test]
    async fn bridge_rejects_an_empty_query_without_calling_bing() {
        let (endpoint, mock) = mock_bing().await;
        let bridge = SearchBridge::start_with(vec![endpoint]).await.unwrap();
        let base = bridge.base_url.clone();
        let host_port = base
            .strip_prefix("http://")
            .unwrap()
            .trim_end_matches("/html/")
            .to_string();
        let mut stream = TcpStream::connect(&host_port).await.unwrap();
        let body = "q=&b=";
        let request = format!(
            "POST /html/ HTTP/1.1\r\nHost: {host_port}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.unwrap();
        let text = String::from_utf8_lossy(&response);
        assert!(text.starts_with("HTTP/1.1 400"), "response was {text}");
        mock.abort();
    }

    /// 用 `.scratch/bing-sample.html` 这类真实 Bing 页面校验解析器；默认不执行。
    #[test]
    fn parses_a_real_bing_html_file_when_requested() {
        let Ok(path) = std::env::var("JIANPI_WEBSEARCH_HTML_FIXTURE") else {
            return;
        };
        let html = std::fs::read_to_string(path).expect("read Bing HTML fixture");
        let hits = parse_bing_results(&html);
        assert!(!hits.is_empty(), "no hits parsed from the real Bing HTML");
        assert!(hits.iter().any(|h| h.url.starts_with("https://")));
        for hit in &hits {
            assert!(!hit.title.is_empty());
            assert!(!hit.url.is_empty());
        }
        println!("{} real Bing hits, first: {}", hits.len(), hits[0].title);
    }

    /// 真实 Bing 网络冒烟默认不跑：设置 JIANPI_WEBSEARCH_REAL_SMOKE=1。
    #[tokio::test]
    async fn real_bing_search_smoke_is_env_gated() {
        if std::env::var("JIANPI_WEBSEARCH_REAL_SMOKE").as_deref() != Ok("1") {
            return;
        }
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(20))
            .build()
            .expect("build reqwest client");
        let hits = search(
            &client,
            &[BING_SEARCH_URL.to_string(), BING_FALLBACK_SEARCH_URL.to_string()],
            "澳门 天气预报 一周",
        )
        .await
        .expect("real Bing search");
        assert!(!hits.is_empty(), "real Bing search returned no hits");
        println!("{} real Bing hits, first: {}", hits.len(), hits[0].title);
    }

    /// 启一个 gaiacpp `serve --expose-tool-routes` 进程，POST `/v1/tools/web_search` 并返回它。
    #[cfg(windows)]
    async fn run_gaiacpp_tool_route(
        bin: &str,
        bridge: &SearchBridge,
        query: &str,
    ) -> serde_json::Value {
        let root = std::env::temp_dir().join(format!("jianpi-websmoke-{}", uuid::Uuid::new_v4()));
        let workspace = root.join("work");
        let scratch = root.join("tmp");
        let home = root.join("home");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&scratch).unwrap();
        std::fs::create_dir_all(&home).unwrap();

        let mut command = tokio::process::Command::new(bin);
        command
            .args([
                "serve",
                "--host",
                "127.0.0.1",
                "--port",
                "0",
                "--server-key-env",
                "JIANPI_SERVE_KEY",
                "--expose-tool-routes",
                "--cwd",
            ])
            .arg(&workspace)
            .args([
                "--base-url",
                "http://127.0.0.1:9/v1",
                "-m",
                "test-model",
                "--api-key-env",
                "DEEPSEEK_API_KEY",
                "--native-tools",
                "always",
                "--allow-dir",
            ])
            .arg(&scratch)
            .env("JIANPI_SERVE_KEY", "test-serve-key")
            .env("DEEPSEEK_API_KEY", "unused-test-key")
            .env("GAIA_HOME", &home)
            .env("GAIA_WEB_SEARCH_URL", &bridge.base_url)
            .env("GAIA_WEB_ALLOWED_HOSTS", &bridge.host)
            .env("TEMP", &scratch)
            .env("TMP", &scratch)
            .env("TMPDIR", &scratch)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let mut child = command.spawn().expect("spawn gaiacpp serve");
        let stdout = child.stdout.take().expect("gaiacpp serve stdout");
        let mut reader = tokio::io::BufReader::new(stdout);
        let mut line = String::new();
        let read = tokio::time::timeout(
            Duration::from_secs(30),
            tokio::io::AsyncBufReadExt::read_line(&mut reader, &mut line),
        )
        .await
        .expect("gaiacpp serve did not print its ready line in time")
        .expect("read gaiacpp serve ready line");
        assert!(read > 0, "gaiacpp serve closed stdout before ready");
        let ready: serde_json::Value =
            serde_json::from_str(line.trim()).expect("gaiacpp serve ready line is JSON");
        let url = ready["url"].as_str().expect("ready line has url").to_string();

        let client = reqwest::Client::new();
        let body = serde_json::json!({ "query": query, "num_results": 5 }).to_string();
        let response = client
            .post(format!("{url}/v1/tools/web_search"))
            .bearer_auth("test-serve-key")
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await
            .expect("call gaiacpp tool route");
        let status = response.status();
        let text = response.text().await.expect("read gaiacpp tool response");
        assert_eq!(status, 200, "gaiacpp tool response: {text}");
        let payload: serde_json::Value =
            serde_json::from_str(&text).expect("gaiacpp tool response is JSON");

        let _ = child.kill().await;
        let _ = child.wait().await;
        let _ = std::fs::remove_dir_all(&root);
        payload
    }

    /// 用 gaiacpp 的 `serve --expose-tool-routes` 直接调用 `/v1/tools/web_search`，
    /// 验证 gaiacpp 真的能通过 GAIA_WEB_SEARCH_URL 访问搜索桥并解析出结果；默认不跑，
    /// 设置 JIANPI_GAIACPP_BIN 指向 v0.28.0 的 gaiacpp.exe 后执行。
    #[cfg(windows)]
    #[tokio::test]
    async fn gaiacpp_tool_route_uses_the_bridge_when_requested() {
        let Ok(bin) = std::env::var("JIANPI_GAIACPP_BIN") else {
            return;
        };
        if bin.trim().is_empty() {
            return;
        }
        let (endpoint, mock) = mock_bing().await;
        let bridge = SearchBridge::start_with(vec![endpoint]).await.unwrap();
        let payload = run_gaiacpp_tool_route(&bin, &bridge, "bridge test").await;
        assert_eq!(payload["tool"], "web_search");
        assert_eq!(payload["result"]["status"], "success");
        assert_eq!(payload["result"]["count"], 2);
        assert_eq!(
            payload["result"]["results"][0]["url"],
            "https://example.com/a?x=1&y=2"
        );
        assert_eq!(payload["result"]["results"][0]["title"], "Result A & more — bridge test");
        mock.abort();
    }

    /// 把通过系统代理抓到的真实 DuckDuckGo HTML 放进假 HTTP 代理，让 gaiacpp 的
    /// 工具路由走「代理模式 → 搜索桥 → DuckDuckGo HTML」；默认不跑，同时需要
    /// JIANPI_GAIACPP_BIN 与 JIANPI_WEBSEARCH_DDG_FIXTURE（HTML 文件路径）。
    #[cfg(windows)]
    #[tokio::test]
    async fn gaiacpp_tool_route_accepts_real_duckduckgo_html_via_proxy_when_requested() {
        let Ok(bin) = std::env::var("JIANPI_GAIACPP_BIN") else {
            return;
        };
        let Ok(fixture_path) = std::env::var("JIANPI_WEBSEARCH_DDG_FIXTURE") else {
            return;
        };
        if bin.trim().is_empty() {
            return;
        }
        let html = std::fs::read_to_string(fixture_path).expect("read DuckDuckGo HTML fixture");
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let proxy_addr = listener.local_addr().unwrap();
        let proxy_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let html = html.clone();
                tokio::spawn(async move {
                    if let Ok((method, target, _headers, _body)) =
                        read_http_request(&mut stream).await
                    {
                        let ok = method == "GET" && target.starts_with("http://ddg.invalid/html/");
                        let (status, body) = if ok {
                            ("200 OK", html)
                        } else {
                            ("400 Bad Request", "unexpected proxy request".to_string())
                        };
                        let response = format!(
                            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(response.as_bytes()).await;
                        let _ = stream.flush().await;
                    }
                });
            }
        });
        let bridge = SearchBridge::start_with_config(
            Upstreams {
                bing: Vec::new(),
                duckduckgo: vec!["http://ddg.invalid/html/".to_string()],
                so360: Vec::new(),
                deepseek: Vec::new(),
            },
            Some(format!("http://{proxy_addr}")),
        )
        .await
        .unwrap();
        assert!(bridge.uses_proxy());
        let payload = run_gaiacpp_tool_route(&bin, &bridge, "macau weather").await;
        assert_eq!(payload["tool"], "web_search");
        assert_eq!(payload["result"]["status"], "success");
        let count = payload["result"]["count"].as_u64().unwrap_or(0);
        assert!(count >= 3, "gaiacpp parsed only {count} DDG results: {payload}");
        assert_eq!(payload["result"]["provider"], "duckduckgo");
        assert!(payload["result"]["results"][0]["title"]
            .as_str()
            .map(|t| !t.is_empty())
            .unwrap_or(false));
        assert!(payload["result"]["results"][0]["url"]
            .as_str()
            .map(|u| u.starts_with("http"))
            .unwrap_or(false));
        proxy_task.abort();
    }

    const DEEPSEEK_FIXTURE: &str = r#"
{
  "type": "text",
  "results": [
    {"rerank_score": 2.4, "title": "DeepSeek V4 发布", "url": "https://example.com/news", "snippet": "DeepSeek 发布了 V4 模型。", "summary": "长摘要"},
    {"rerank_score": 1.8, "title": "只用摘要的结果", "url": "https://example.com/summary", "snippet": "", "summary": "长摘要作为备选。"},
    {"title": "缺 URL 的结果", "url": "", "snippet": "丢弃"},
    {"title": "", "url": "https://example.com/no-title", "snippet": "丢弃"}
  ]
}"#;

    #[test]
    fn parses_deepseek_search_results() {
        let payload: serde_json::Value = serde_json::from_str(DEEPSEEK_FIXTURE).unwrap();
        let hits = parse_deepseek_results(&payload);
        assert_eq!(hits.len(), 2, "hits: {hits:?}");
        assert_eq!(hits[0].title, "DeepSeek V4 发布");
        assert_eq!(hits[0].url, "https://example.com/news");
        assert_eq!(hits[0].snippet, "DeepSeek 发布了 V4 模型。");
        assert_eq!(hits[1].url, "https://example.com/summary");
        assert_eq!(hits[1].snippet, "长摘要作为备选。");
    }

    async fn mock_deepseek() -> (String, JoinHandle<()>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let Ok((method, target, headers, body)) =
                        read_http_request(&mut stream).await
                    else {
                        return;
                    };
                    assert_eq!(method, "POST");
                    assert_eq!(target, "/v1/tools/search");
                    let auth = headers
                        .iter()
                        .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
                        .map(|(_, value)| value.clone())
                        .unwrap_or_default();
                    assert_eq!(auth, "Bearer test-deepseek-key");
                    let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(payload["query"], "deepseek web search");
                    assert_eq!(payload["count"], MAX_RESULTS);
                    let body = DEEPSEEK_FIXTURE.trim();
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.flush().await;
                });
            }
        });
        (format!("http://{addr}/v1/tools/search"), task)
    }

    #[tokio::test]
    async fn search_deepseek_posts_json_and_parses_results() {
        let (endpoint, mock) = mock_deepseek().await;
        let client = reqwest::Client::builder().build().unwrap();
        let hits = search_deepseek(
            &client,
            &[endpoint],
            "test-deepseek-key",
            "deepseek web search",
        )
        .await
        .unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].title, "DeepSeek V4 发布");
        assert_eq!(hits[1].url, "https://example.com/summary");
        mock.abort();
    }

    #[tokio::test]
    async fn bridge_prefers_deepseek_search_when_a_key_is_set() {
        let (endpoint, mock) = mock_deepseek().await;
        let bridge = SearchBridge::start_with_config(
            Upstreams {
                deepseek: vec![endpoint],
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap();
        std::env::set_var(DEEPSEEK_KEY_ENV, "test-deepseek-key");
        let base = bridge.base_url.clone();
        let host_port = base
            .strip_prefix("http://")
            .expect("base URL should use http")
            .trim_end_matches("/html/")
            .to_string();
        let mut stream = TcpStream::connect(&host_port).await.unwrap();
        let body = "q=deepseek+web+search&b=";
        let request = format!(
            "POST /html/ HTTP/1.1\r\nHost: {host_port}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.unwrap();
        std::env::remove_var(DEEPSEEK_KEY_ENV);
        let text = String::from_utf8_lossy(&response);
        assert!(text.starts_with("HTTP/1.1 200 OK"), "response was {text}");
        assert!(
            text.contains("href=\"https://example.com/news\""),
            "response was {text}"
        );
        assert!(
            text.contains("DeepSeek V4 发布"),
            "response was {text}"
        );
        assert!(
            text.contains("DeepSeek 发布了 V4 模型。"),
            "response was {text}"
        );
        mock.abort();
    }

}
