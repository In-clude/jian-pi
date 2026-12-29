use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PiConfig {
    pub mode: String,
    pub binary: String,
    pub managed_version: String,
}

impl Default for PiConfig {
    fn default() -> Self {
        Self {
            mode: "auto".into(),
            binary: String::new(),
            managed_version: "1.9.1".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GaiaCppConfig {
    pub binary: String,
    pub managed_version: String,
    pub provider: String,
    pub model: String,
    pub base_url: String,
    /// gaiacpp 的 workspace 与 Pi 的 `agent.workspace` 独立，避免两个内核互相覆盖。
    pub workspace: String,
    pub ctx_size: u32,
    pub max_tokens: u32,
    /// 默认 high；显式清空时不传 `--effort`；修改后需重启内核。
    pub effort: String,
    /// "manual"（默认，逐次审批）或 "auto"（宿主自动允许 gaiacpp 的审批请求）。
    pub approval_mode: String,
}

impl Default for GaiaCppConfig {
    fn default() -> Self {
        Self {
            binary: String::new(),
            managed_version: "0.28.2".into(),
            provider: "deepseek".into(),
            model: "deepseek-flash".into(),
            base_url: "https://api.deepseek.com/v1".into(),
            workspace: String::new(),
            ctx_size: 131072,
            max_tokens: 8192,
            effort: "high".into(),
            approval_mode: "manual".into(),
        }
    }
}

pub const DEEPSEEK_BASE_URL: &str = "https://api.deepseek.com/v1";
pub const DEEPSEEK_API_BASE_URL: &str = "https://api.deepseek.com";
pub const OPENCODE_GO_BASE_URL: &str = "https://opencode.ai/inference/go/openai/v1";
pub const OPENCODE_BASE_URL: &str = "https://opencode.ai/inference/openai/v1";
pub const DEEPSEEK_DEFAULT_MODEL: &str = "deepseek-flash";
pub const OPENCODE_DEFAULT_MODEL: &str = "deepseek-v4.1-flash";

/// 支持端点/默认模型预设的 provider（其余 provider 仍可手动填写 baseUrl/model）。
pub fn provider_preset(provider: &str) -> Option<(&'static str, &'static str)> {
    match provider.trim().to_ascii_lowercase().as_str() {
        "deepseek" => Some((DEEPSEEK_BASE_URL, DEEPSEEK_DEFAULT_MODEL)),
        "opencode-go" => Some((OPENCODE_GO_BASE_URL, OPENCODE_DEFAULT_MODEL)),
        "opencode" => Some((OPENCODE_BASE_URL, OPENCODE_DEFAULT_MODEL)),
        _ => None,
    }
}

impl GaiaCppConfig {
    pub fn is_auto_approval(&self) -> bool {
        self.approval_mode.trim().eq_ignore_ascii_case("auto")
    }

    pub fn normalize_approval_mode(&mut self) {
        self.approval_mode = if self.is_auto_approval() {
            "auto".into()
        } else {
            "manual".into()
        };
    }

    /// 返回 (`--api-key-env` 使用的环境变量名, Windows 凭据管理器里的 secret 名)。
    pub fn key_env(&self) -> Result<(&'static str, &'static str), String> {
        match self.provider.trim().to_ascii_lowercase().as_str() {
            "deepseek" => Ok(("DEEPSEEK_API_KEY", "provider/deepseek")),
            "openai" => Ok(("OPENAI_API_KEY", "provider/openai")),
            "anthropic" => Ok(("ANTHROPIC_API_KEY", "provider/anthropic")),
            "openrouter" => Ok(("OPENROUTER_API_KEY", "provider/openrouter")),
            "gemini" => Ok(("GEMINI_API_KEY", "provider/gemini")),
            "opencode" | "opencode-go" => Ok(("OPENCODE_API_KEY", "provider/opencode")),
            other => Err(format!(
                "不支持的 gaiacpp provider：{other}（可用：deepseek、openai、anthropic、openrouter、gemini、opencode、opencode-go）"
            )),
        }
    }

    /// 兼容旧配置里残留的 DeepSeek 默认 baseUrl：切到 OpenCode provider 时自动使用对应端点，
    /// 但保留用户显式填写的自定义端点。
    pub fn effective_base_url(&self) -> String {
        let provider = self.provider.trim().to_ascii_lowercase();
        let raw = self.base_url.trim();
        if let Some((preset, _)) = provider_preset(&provider) {
            let is_legacy_default = raw.trim_end_matches('/') == DEEPSEEK_BASE_URL;
            if raw.is_empty() || (provider != "deepseek" && is_legacy_default) {
                return preset.to_string();
            }
        }
        if raw.is_empty() {
            DEEPSEEK_BASE_URL.to_string()
        } else {
            raw.to_string()
        }
    }

    pub fn effective_model(&self) -> String {
        let provider = self.provider.trim().to_ascii_lowercase();
        let model = self.model.trim();
        if let Some((_, preset_model)) = provider_preset(&provider) {
            if model.is_empty()
                || (provider != "deepseek" && model == DEEPSEEK_DEFAULT_MODEL)
            {
                return preset_model.to_string();
            }
        }
        if model.is_empty() {
            DEEPSEEK_DEFAULT_MODEL.to_string()
        } else {
            model.to_string()
        }
    }

    /// OpenCode（Go / Zen）的 OpenAI 兼容端点要求带 `x-opencode-session`；gaiacpp 没有自定义
    /// header 参数，因此由宿主本地代理转发并注入该 header。
    pub fn needs_opencode_session_proxy(&self) -> bool {
        matches!(
            self.provider.trim().to_ascii_lowercase().as_str(),
            "opencode-go" | "opencode"
        )
    }
}

/// Phase 2 语音：只走 DeepSeek 在线 ASR/TTS（`/v1/tools/asr`、`/v1/tools/tts`），
/// 不回退到本地或系统 TTS。Key 复用 `provider/deepseek`，不写入配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VoiceConfig {
    /// 语音总开关：开启后麦克风按钮可用，助手回复自动朗读。
    pub enabled: bool,
    /// 开启语音时是否自动朗读助手回复。
    pub auto_speak: bool,
    /// TTS 音色：stella（女声，默认）或 tide（男声）。
    pub voice: String,
    /// 语音接口基地址；ASR/TTS 路径固定为 /v1/tools/asr、/v1/tools/tts。
    pub base_url: String,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_speak: true,
            voice: "stella".into(),
            base_url: DEEPSEEK_API_BASE_URL.into(),
        }
    }
}

impl VoiceConfig {
    pub fn effective_voice(&self) -> &'static str {
        if self.voice.trim().eq_ignore_ascii_case("tide") {
            "tide"
        } else {
            "stella"
        }
    }

    pub fn effective_base_url(&self) -> String {
        let raw = self.base_url.trim().trim_end_matches('/');
        if raw.is_empty() {
            DEEPSEEK_API_BASE_URL.to_string()
        } else {
            raw.to_string()
        }
    }
}

/// gaiacpp `web_search` 宿主搜索桥的代理设置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WebSearchConfig {
    /// 空：自动检测（`JIANPI_WEBSEARCH_PROXY` → 标准代理环境变量 → Windows 系统代理）；
    /// `direct`：强制直连；其余为显式的 HTTP(S) 代理地址。
    pub proxy: String,
}

impl Default for WebSearchConfig {
    fn default() -> Self {
        Self {
            proxy: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AgentConfig {
    pub workspace: String,
    pub session_id: String,
    pub default_provider: String,
    pub default_model: String,
    pub thinking: String,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            workspace: String::new(),
            session_id: String::new(),
            default_provider: String::new(),
            default_model: String::new(),
            thinking: "medium".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UiConfig {
    pub theme: String,
    pub always_on_top: bool,
    pub thinking_default_expanded: bool,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: "default".into(),
            always_on_top: false,
            thinking_default_expanded: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SystemConfig {
    pub autostart: bool,
    pub close_to_tray: bool,
    pub start_hidden: bool,
}

impl Default for SystemConfig {
    fn default() -> Self {
        Self {
            autostart: false,
            close_to_tray: true,
            start_hidden: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AppConfig {
    pub version: u32,
    /// "pi"（默认）或 "gaiacpp"；切换后必须重启进程，不能在同一会话混用。
    pub core: String,
    pub pi: PiConfig,
    pub gaiacpp: GaiaCppConfig,
    pub agent: AgentConfig,
    pub voice: VoiceConfig,
    pub web_search: WebSearchConfig,
    pub ui: UiConfig,
    pub system: SystemConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: 4,
            core: "gaiacpp".into(),
            pi: PiConfig::default(),
            gaiacpp: GaiaCppConfig::default(),
            agent: AgentConfig::default(),
            voice: VoiceConfig::default(),
            web_search: WebSearchConfig::default(),
            ui: UiConfig::default(),
            system: SystemConfig::default(),
        }
    }
}

pub fn data_dir() -> PathBuf {
    static DATA_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DATA_DIR.get_or_init(resolve_data_dir).clone()
}

fn resolve_data_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("JIANPI_HOME") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom);
        }
    }

    let portable = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("JianPiData")));
    if let Some(portable) = &portable {
        // 已存在的绿色版数据应继续使用，即使用户账户此时也能写 LocalAppData。
        if portable.join("config.json").is_file() && is_writable(portable) {
            return portable.clone();
        }
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(local) = dirs::data_local_dir() {
        candidates.push(local.join("JianPi"));
    }
    if let Some(portable) = portable {
        candidates.push(portable);
    }
    candidates.push(std::env::temp_dir().join("JianPi"));

    for candidate in candidates {
        if fs::create_dir_all(&candidate).is_ok() && is_writable(&candidate) {
            return candidate;
        }
        tracing::warn!("data dir is not writable, trying next: {}", candidate.display());
    }
    PathBuf::from(".")
}

/// `create_dir_all` succeeds on an existing directory even when the process may
/// not write inside it, so probe with a real file: a sandboxed launch otherwise
/// picks `%LOCALAPPDATA%\JianPi`, keeps it unwritable, and WebView2 aborts.
pub fn is_writable(dir: &Path) -> bool {
    let probe = dir.join(".jianpi-write-probe");
    match fs::write(&probe, b"ok") {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

pub fn ensure_dirs(root: &Path) -> std::io::Result<()> {
    for sub in ["agent", "sessions", "workspace", "logs", "gaiacpp"] {
        fs::create_dir_all(root.join(sub))?;
    }
    Ok(())
}

pub fn config_path(root: &Path) -> PathBuf {
    root.join("config.json")
}

pub fn load(root: &Path) -> AppConfig {
    let path = config_path(root);
    match fs::read_to_string(&path) {
        Ok(text) => {
            let mut cfg = serde_json::from_str::<AppConfig>(&text).unwrap_or_else(|e| {
                tracing::warn!("failed to parse config: {e}");
                AppConfig::default()
            });
            // v1 保存时总把旧默认值 "pi" 写进配置；升级到 v2 时一次性迁移到新的默认 gaiacpp。
            if cfg.version < 2 {
                cfg.version = 2;
                if cfg.core.trim() == "pi" || cfg.core.trim().is_empty() {
                    cfg.core = "gaiacpp".into();
                }
            }
            // v2 及以前的默认 effort 是空；v3 起默认 high。
            if cfg.version < 3 {
                cfg.version = 3;
                if cfg.gaiacpp.effort.trim().is_empty() {
                    cfg.gaiacpp.effort = "high".into();
                }
            }
            // v3 及以前内置 gaiacpp 默认 0.28.0；v4 起内置 0.28.2（官方构建，sidecar 已支持 --native-tools）。
            // 只迁移仍在使用内置默认版本的配置，不覆盖自定义 binary 或显式指定的其它版本。
            if cfg.version < 4 {
                cfg.version = 4;
                if cfg.gaiacpp.binary.trim().is_empty()
                    && cfg.gaiacpp.managed_version.trim() == "0.28.0"
                {
                    cfg.gaiacpp.managed_version = "0.28.2".into();
                }
            }
            cfg.gaiacpp.normalize_approval_mode();
            if cfg.core.trim() != "pi" && cfg.core.trim() != "gaiacpp" {
                tracing::warn!(
                    "unknown core {:?} in config; falling back to gaiacpp",
                    cfg.core
                );
                cfg.core = "gaiacpp".into();
            } else {
                cfg.core = cfg.core.trim().to_string();
            }
            cfg
        }
        Err(_) => AppConfig::default(),
    }
}

pub fn save(root: &Path, cfg: &AppConfig) -> Result<(), String> {
    static SAVE_COUNTER: AtomicU64 = AtomicU64::new(0);

    let path = config_path(root);
    let text = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    // 唯一临时名避免并发保存互相踩踏；rename 直接覆盖旧文件，
    // 不再先删旧配置，这样写入或替换失败时旧配置仍然完整。
    let seq = SAVE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = root.join(format!("config.json.{}.{}.tmp", std::process::id(), seq));
    if let Err(e) = fs::write(&tmp, text) {
        let _ = fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    if let Err(e) = fs::rename(&tmp, &path) {
        let _ = fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(())
}

impl AppConfig {
    pub fn is_gaiacpp(&self) -> bool {
        self.core.trim() == "gaiacpp"
    }

    pub fn normalize_core(&mut self) -> Result<(), String> {
        let core = self.core.trim();
        if core != "pi" && core != "gaiacpp" {
            return Err(format!(
                "未知内核 core={:?}，只能是 \"pi\" 或 \"gaiacpp\"",
                self.core
            ));
        }
        self.core = core.to_string();
        Ok(())
    }

    pub fn resolve_workspace(&self, root: &Path) -> PathBuf {
        if self.agent.workspace.trim().is_empty() {
            root.join("workspace")
        } else {
            PathBuf::from(&self.agent.workspace)
        }
    }

    pub fn resolve_gaiacpp_workspace(&self, root: &Path) -> PathBuf {
        if self.gaiacpp.workspace.trim().is_empty() {
            root.join("workspace")
        } else {
            PathBuf::from(&self.gaiacpp.workspace)
        }
    }

    pub fn resolve_session_id(&mut self) -> String {
        if self.agent.session_id.trim().is_empty() {
            self.agent.session_id = uuid::Uuid::new_v4().to_string();
        }
        self.agent.session_id.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_defaults_to_disabled() {
        assert!(!SystemConfig::default().autostart);
        assert!(!AppConfig::default().system.autostart);
        assert_eq!(AppConfig::default().core, "gaiacpp");

        let cfg: AppConfig = serde_json::from_str("{}").expect("empty config should use defaults");
        assert!(!cfg.system.autostart);
        assert_eq!(cfg.core, "gaiacpp");
        assert_eq!(cfg.version, 4);
        assert_eq!(cfg.gaiacpp.effort, "high");
        assert_eq!(cfg.gaiacpp.managed_version, "0.28.2");
    }

    #[test]
    fn voice_defaults_are_disabled_and_use_deepseek_online_only() {
        let cfg = AppConfig::default();
        assert!(!cfg.voice.enabled);
        assert!(cfg.voice.auto_speak);
        assert_eq!(cfg.voice.effective_voice(), "stella");
        assert_eq!(cfg.voice.effective_base_url(), "https://api.deepseek.com");
        let parsed: AppConfig = serde_json::from_str(
            r#"{"voice":{"enabled":true,"voice":"tide","baseUrl":"https://example.test/v1/"}}"#,
        )
        .expect("voice config should parse");
        assert!(parsed.voice.enabled);
        assert_eq!(parsed.voice.effective_voice(), "tide");
        assert_eq!(parsed.voice.effective_base_url(), "https://example.test/v1");
        let mut unknown = VoiceConfig::default();
        unknown.voice = "unknown".into();
        assert_eq!(unknown.effective_voice(), "stella");
    }

    #[test]
    fn core_defaults_to_gaiacpp_and_fields_are_independent() {
        let cfg: AppConfig = serde_json::from_str(
            r#"{"core":"gaiacpp","agent":{"sessionId":"pi-session","workspace":"pi-work","defaultModel":"pi-model"},"gaiacpp":{"model":"deepseek-chat","workspace":"gaia-work"}}"#,
        )
        .expect("config should parse");
        assert!(cfg.is_gaiacpp());
        assert_eq!(cfg.agent.session_id, "pi-session");
        assert_eq!(cfg.agent.default_model, "pi-model");
        assert_eq!(cfg.gaiacpp.model, "deepseek-chat");
        assert_eq!(cfg.gaiacpp.managed_version, "0.28.2");
        assert_eq!(cfg.gaiacpp.base_url, "https://api.deepseek.com/v1");
        assert_eq!(cfg.resolve_workspace(Path::new("root")), PathBuf::from("pi-work"));
        assert_eq!(
            cfg.resolve_gaiacpp_workspace(Path::new("root")),
            PathBuf::from("gaia-work")
        );

        let mut bad = AppConfig::default();
        bad.core = "unknown".into();
        assert!(bad.normalize_core().is_err());
    }

    #[test]
    fn web_search_proxy_defaults_to_auto_and_parses_custom_value() {
        assert_eq!(AppConfig::default().web_search.proxy, "");
        let parsed: AppConfig =
            serde_json::from_str(r#"{"webSearch":{"proxy":"http://127.0.0.1:7897"}}"#)
                .expect("webSearch config should parse");
        assert_eq!(parsed.web_search.proxy, "http://127.0.0.1:7897");
    }

    #[test]
    fn v1_pi_config_migrates_once_to_new_default_core() {
        struct TempDir(PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let dir = TempDir(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!("jianpi-config-migrate-{}", uuid::Uuid::new_v4())),
        );
        fs::create_dir_all(&dir.0).expect("create temp config dir");
        fs::write(
            config_path(&dir.0),
            r#"{"version":1,"core":"pi","agent":{"sessionId":"keep-me"}}"#,
        )
        .expect("write v1 config");
        let loaded = load(&dir.0);
        assert_eq!(loaded.version, 4);
        assert_eq!(loaded.core, "gaiacpp");
        assert_eq!(loaded.agent.session_id, "keep-me");
        assert_eq!(loaded.gaiacpp.effort, "high");
        assert_eq!(loaded.gaiacpp.managed_version, "0.28.2");

        // v2 中显式选择 pi 不再被迁移覆盖。
        fs::write(
            config_path(&dir.0),
            r#"{"version":2,"core":"pi","agent":{"sessionId":"keep-me"},"gaiacpp":{"effort":""}}"#,
        )
        .expect("write v2 config");
        let loaded_v2 = load(&dir.0);
        assert_eq!(loaded_v2.core, "pi");
        assert_eq!(loaded_v2.version, 4);
        assert_eq!(loaded_v2.gaiacpp.effort, "high");
        assert_eq!(loaded_v2.gaiacpp.managed_version, "0.28.2");

        // v3 里显式清空 effort 仍可用于关闭 --effort。
        fs::write(
            config_path(&dir.0),
            r#"{"version":3,"core":"gaiacpp","gaiacpp":{"effort":""}}"#,
        )
        .expect("write v3 config");
        let loaded_v3 = load(&dir.0);
        assert_eq!(loaded_v3.gaiacpp.effort, "");
        assert_eq!(loaded_v3.version, 4);
        assert_eq!(loaded_v3.gaiacpp.managed_version, "0.28.2");

        // v3 仍在使用内置默认 0.28.0 时一次性升级到内置 0.28.2。
        fs::write(
            config_path(&dir.0),
            r#"{"version":3,"core":"gaiacpp","gaiacpp":{"managedVersion":"0.28.0","effort":"high"}}"#,
        )
        .expect("write v3 default-version config");
        let loaded_v3_default = load(&dir.0);
        assert_eq!(loaded_v3_default.version, 4);
        assert_eq!(loaded_v3_default.gaiacpp.managed_version, "0.28.2");

        // 指定了自定义 binary 的 v3 配置不改写它期望的版本。
        fs::write(
            config_path(&dir.0),
            r#"{"version":3,"core":"gaiacpp","gaiacpp":{"binary":"C:\\custom\\gaiacpp.exe","managedVersion":"0.28.0"}}"#,
        )
        .expect("write v3 custom-binary config");
        let loaded_v3_custom = load(&dir.0);
        assert_eq!(loaded_v3_custom.version, 4);
        assert_eq!(loaded_v3_custom.gaiacpp.managed_version, "0.28.0");

        // v4 中显式固定 0.28.0 不再被迁移覆盖。
        fs::write(
            config_path(&dir.0),
            r#"{"version":4,"core":"gaiacpp","gaiacpp":{"managedVersion":"0.28.0"}}"#,
        )
        .expect("write v4 pinned-version config");
        let loaded_v4_pinned = load(&dir.0);
        assert_eq!(loaded_v4_pinned.version, 4);
        assert_eq!(loaded_v4_pinned.gaiacpp.managed_version, "0.28.0");
    }

    #[test]
    fn approval_mode_defaults_to_manual_and_accepts_only_auto() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.gaiacpp.approval_mode, "manual");
        assert!(!cfg.gaiacpp.is_auto_approval());

        let parsed: AppConfig =
            serde_json::from_str(r#"{"gaiacpp":{"approvalMode":"auto"}}"#).expect("parse auto mode");
        assert!(parsed.gaiacpp.is_auto_approval());

        let mut unknown = GaiaCppConfig::default();
        unknown.approval_mode = "unexpected".into();
        assert!(!unknown.is_auto_approval());
        unknown.normalize_approval_mode();
        assert_eq!(unknown.approval_mode, "manual");
    }

    #[test]
    fn opencode_go_provider_uses_go_endpoint_session_proxy_and_shared_secret() {
        let mut cfg = GaiaCppConfig::default();
        cfg.provider = "opencode-go".into();
        // 旧配置残留的 DeepSeek 默认端点/模型在切到 OpenCode Go 后自动换成对应预设。
        assert_eq!(cfg.effective_base_url(), OPENCODE_GO_BASE_URL);
        assert_eq!(cfg.effective_model(), OPENCODE_DEFAULT_MODEL);
        assert_eq!(
            cfg.key_env().unwrap(),
            ("OPENCODE_API_KEY", "provider/opencode")
        );
        assert!(cfg.needs_opencode_session_proxy());

        cfg.model = "deepseek-v4-pro".into();
        assert_eq!(cfg.effective_model(), "deepseek-v4-pro");
        cfg.base_url = "https://gateway.example/v1".into();
        assert_eq!(cfg.effective_base_url(), "https://gateway.example/v1");

        cfg.provider = "opencode".into();
        cfg.model = "deepseek-flash".into();
        cfg.base_url = DEEPSEEK_BASE_URL.into();
        assert_eq!(cfg.effective_base_url(), OPENCODE_BASE_URL);
        assert_eq!(cfg.effective_model(), OPENCODE_DEFAULT_MODEL);
        assert!(cfg.needs_opencode_session_proxy());

        cfg.provider = "deepseek".into();
        assert!(!cfg.needs_opencode_session_proxy());
        assert_eq!(cfg.effective_base_url(), DEEPSEEK_BASE_URL);
    }

    #[test]
    fn gaiacpp_key_env_maps_opencode_go_to_shared_secret() {
        let mut cfg = GaiaCppConfig::default();
        assert_eq!(cfg.key_env().unwrap(), ("DEEPSEEK_API_KEY", "provider/deepseek"));
        cfg.provider = "opencode-go".into();
        assert_eq!(cfg.key_env().unwrap(), ("OPENCODE_API_KEY", "provider/opencode"));
        cfg.provider = "unknown".into();
        assert!(cfg.key_env().is_err());
    }

    #[test]
    fn save_replaces_content_and_leaves_no_temp_files() {
        struct TempDir(PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        fn unique_dir(base: &Path) -> PathBuf {
            base.join(format!("jianpi-config-test-{}", uuid::Uuid::new_v4()))
        }

        let mut dir = TempDir(unique_dir(&std::env::temp_dir()));
        if let Err(e) = fs::create_dir_all(&dir.0) {
            // DSH 的受控子进程可能写不了 %TEMP%；退回本 crate 的 target/（已被忽略）。
            eprintln!("cannot create temp test dir ({e}); falling back to target/");
            dir = TempDir(unique_dir(
                &PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target"),
            ));
            fs::create_dir_all(&dir.0)
                .unwrap_or_else(|e| panic!("create test dir {}: {e}", dir.0.display()));
        }

        let mut cfg = AppConfig::default();
        cfg.agent.thinking = "low".into();
        save(&dir.0, &cfg).expect("first save");
        cfg.agent.thinking = "high".into();
        cfg.agent.session_id = "newest".into();
        save(&dir.0, &cfg).expect("second save");

        let loaded = load(&dir.0);
        assert_eq!(loaded.agent.thinking, "high");
        assert_eq!(loaded.agent.session_id, "newest");

        let names: Vec<String> = fs::read_dir(&dir.0)
            .expect("read test dir")
            .map(|entry| entry.expect("dir entry").file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["config.json".to_string()], "unexpected files: {names:?}");
    }
}
