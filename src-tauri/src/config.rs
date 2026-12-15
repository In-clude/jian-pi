use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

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
    pub pi: PiConfig,
    pub agent: AgentConfig,
    pub ui: UiConfig,
    pub system: SystemConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: 1,
            pi: PiConfig::default(),
            agent: AgentConfig::default(),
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

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(local) = dirs::data_local_dir() {
        candidates.push(local.join("JianPi"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("JianPiData"));
        }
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
    for sub in ["agent", "sessions", "workspace", "logs"] {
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
        Ok(text) => serde_json::from_str::<AppConfig>(&text).unwrap_or_else(|e| {
            tracing::warn!("failed to parse config: {e}");
            AppConfig::default()
        }),
        Err(_) => AppConfig::default(),
    }
}

pub fn save(root: &Path, cfg: &AppConfig) -> Result<(), String> {
    let path = config_path(root);
    let tmp = root.join("config.json.tmp");
    let text = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    fs::write(&tmp, text).map_err(|e| e.to_string())?;
    if path.exists() {
        fs::remove_file(&path).map_err(|e| e.to_string())?;
    }
    fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

impl AppConfig {
    pub fn resolve_workspace(&self, root: &Path) -> PathBuf {
        if self.agent.workspace.trim().is_empty() {
            root.join("workspace")
        } else {
            PathBuf::from(&self.agent.workspace)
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

        let cfg: AppConfig = serde_json::from_str("{}").expect("empty config should use defaults");
        assert!(!cfg.system.autostart);
    }
}
