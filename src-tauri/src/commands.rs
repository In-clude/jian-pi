use std::sync::Arc;

use serde_json::{json, Value};
use tauri::{AppHandle, Manager, State};

use crate::config::{self, AppConfig};
use crate::runtime::{locate, ImageInput, Runtime};
use crate::secrets;

type Rt<'a> = State<'a, Arc<Runtime>>;

#[tauri::command]
pub async fn get_bootstrap_state(rt: Rt<'_>, app: AppHandle) -> Result<Value, String> {
    let cfg = rt.config().await;
    let root = config::data_dir();
    let pi_location = match locate(&cfg, &root).await {
        Ok(loc) => json!({
            "found": true,
            "program": loc.program,
            "display": loc.display,
            "version": loc.version,
        }),
        Err(e) => json!({ "found": false, "error": e }),
    };
    let gaiacpp_location = match crate::gaiacpp::locate(&cfg, &root).await {
        Ok(loc) => json!({
            "found": true,
            "program": loc.program,
            "display": loc.display,
            "version": loc.version,
            "expectedVersion": loc.expected_version,
        }),
        Err(e) => json!({ "found": false, "error": e }),
    };
    Ok(json!({
        "appVersion": app.package_info().version.to_string(),
        "dataDir": root,
        "core": if cfg.is_gaiacpp() { "gaiacpp" } else { "pi" },
        "config": cfg,
        "pi": pi_location,
        "gaiacpp": gaiacpp_location,
        "integrity": {
            "current": crate::integrity::current_rid().map(crate::integrity::label),
            "shell": crate::integrity::shell_rid().map(crate::integrity::label),
            "low": crate::integrity::current_is_low(),
        },
        "runtime": rt.snapshot().await,
    }))
}

#[tauri::command]
pub async fn agent_start(rt: Rt<'_>) -> Result<Value, String> {
    rt.inner().clone().start().await
}

#[tauri::command]
pub async fn agent_stop(rt: Rt<'_>) -> Result<Value, String> {
    rt.stop().await
}

#[tauri::command]
pub async fn agent_restart(rt: Rt<'_>) -> Result<Value, String> {
    let runtime = rt.inner().clone();
    runtime.stop().await?;
    runtime.start().await
}

#[tauri::command]
pub async fn agent_switch_core(rt: Rt<'_>, core: String) -> Result<Value, String> {
    rt.switch_core(&core).await
}

#[tauri::command]
pub async fn agent_submit(
    rt: Rt<'_>,
    text: String,
    mode: Option<String>,
    context: Option<Vec<Value>>,
    images: Option<Vec<ImageInput>>,
) -> Result<Value, String> {
    rt.submit(
        &text,
        mode.as_deref(),
        context.as_deref().unwrap_or(&[]),
        images.as_deref().unwrap_or(&[]),
    )
    .await
}

#[tauri::command]
pub async fn agent_abort(rt: Rt<'_>) -> Result<Value, String> {
    rt.abort().await
}

#[tauri::command]
pub async fn agent_new_session(rt: Rt<'_>) -> Result<Value, String> {
    rt.new_session().await
}

#[tauri::command]
pub async fn agent_get_state(rt: Rt<'_>) -> Result<Value, String> {
    rt.get_state().await
}

#[tauri::command]
pub async fn agent_get_messages(rt: Rt<'_>) -> Result<Value, String> {
    rt.get_messages().await
}

#[tauri::command]
pub async fn agent_set_model(
    rt: Rt<'_>,
    provider: String,
    model_id: String,
) -> Result<Value, String> {
    rt.set_model(&provider, &model_id).await
}

#[tauri::command]
pub async fn agent_get_models(rt: Rt<'_>) -> Result<Value, String> {
    rt.get_models().await
}

#[tauri::command]
pub async fn agent_set_thinking(rt: Rt<'_>, level: String) -> Result<Value, String> {
    rt.set_thinking(&level).await
}

#[tauri::command]
pub async fn agent_get_commands(rt: Rt<'_>) -> Result<Value, String> {
    rt.get_commands().await
}

#[tauri::command]
pub async fn pi_rpc(rt: Rt<'_>, cmd: Value) -> Result<Value, String> {
    rt.pi_rpc(cmd).await
}

#[tauri::command]
pub async fn pi_sessions(rt: Rt<'_>) -> Result<Value, String> {
    rt.pi_sessions().await
}

#[tauri::command]
pub async fn agent_bash(rt: Rt<'_>, command: String) -> Result<Value, String> {
    rt.bash(&command).await
}

#[tauri::command]
pub async fn agent_ui_send(rt: Rt<'_>, value: Value) -> Result<(), String> {
    rt.send_raw(value).await
}

#[tauri::command]
pub async fn agent_tool_decision(
    rt: Rt<'_>,
    confirm_id: String,
    decision: String,
) -> Result<Value, String> {
    rt.tool_decision(&confirm_id, &decision).await
}

#[tauri::command]
pub async fn agent_set_approval_mode(rt: Rt<'_>, mode: String) -> Result<Value, String> {
    rt.set_approval_mode(&mode).await
}

#[tauri::command]
pub async fn agent_gaiacpp_set_provider(
    rt: Rt<'_>,
    provider: String,
    model: Option<String>,
) -> Result<Value, String> {
    rt.gaiacpp_set_provider(&provider, model.as_deref()).await
}

#[tauri::command]
pub async fn agent_compact(rt: Rt<'_>) -> Result<Value, String> {
    rt.compact().await
}

#[tauri::command]
pub async fn voice_status(rt: Rt<'_>) -> Result<Value, String> {
    let cfg = rt.config().await;
    Ok(crate::voice::status(&cfg.voice))
}

#[tauri::command]
pub async fn voice_transcribe(rt: Rt<'_>, audio_base64: String) -> Result<Value, String> {
    let cfg = rt.config().await;
    let audio = crate::voice::decode_base64(&audio_base64)?;
    let key = crate::voice::api_key()?;
    let result =
        crate::voice::transcribe(&cfg.voice.effective_base_url(), &key, &audio).await?;
    Ok(json!({
        "text": result.text,
        "durationMs": result.duration_ms,
    }))
}

#[tauri::command]
pub async fn voice_tts(
    rt: Rt<'_>,
    text: String,
    voice: Option<String>,
) -> Result<tauri::ipc::Response, String> {
    let cfg = rt.config().await;
    let key = crate::voice::api_key()?;
    let voice = voice.unwrap_or_else(|| cfg.voice.effective_voice().to_string());
    let bytes = crate::voice::synthesize(
        &cfg.voice.effective_base_url(),
        &key,
        &text,
        &voice,
    )
    .await?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
pub async fn voice_probe(rt: Rt<'_>, live: Option<bool>) -> Result<Value, String> {
    let cfg = rt.config().await;
    crate::voice::probe(&cfg.voice, live.unwrap_or(false)).await
}

#[tauri::command]
pub async fn config_get(rt: Rt<'_>) -> Result<AppConfig, String> {
    Ok(rt.config().await)
}

#[tauri::command]
pub async fn config_set(app: AppHandle, rt: Rt<'_>, config: Value) -> Result<AppConfig, String> {
    let cfg: AppConfig =
        serde_json::from_value(config).map_err(|e| format!("配置格式错误：{e}"))?;
    rt.replace_config(cfg.clone()).await?;
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.set_always_on_top(cfg.ui.always_on_top);
    }
    Ok(cfg)
}

#[tauri::command]
pub async fn websearch_proxy_get(rt: Rt<'_>) -> Result<Value, String> {
    Ok(rt.websearch_proxy_status().await)
}

#[tauri::command]
pub async fn websearch_proxy_set(rt: Rt<'_>, proxy: String) -> Result<Value, String> {
    rt.set_websearch_proxy(&proxy).await
}

#[tauri::command]
pub async fn secret_set(name: String, value: String) -> Result<(), String> {
    secrets::set(&name, &value)
}

#[tauri::command]
pub async fn secret_has(name: String) -> Result<bool, String> {
    Ok(secrets::has(&name))
}

#[tauri::command]
pub async fn secret_delete(name: String) -> Result<(), String> {
    secrets::delete(&name)
}

#[tauri::command]
pub async fn autostart_get(rt: Rt<'_>) -> Result<Value, String> {
    let cfg = rt.config().await;
    Ok(json!({
        "enabled": crate::autostart::is_enabled(),
        "configured": cfg.system.autostart,
    }))
}

#[tauri::command]
pub async fn autostart_set(rt: Rt<'_>, enabled: bool) -> Result<Value, String> {
    if enabled {
        crate::autostart::enable()?;
    } else {
        crate::autostart::disable()?;
    }
    let mut cfg = rt.config().await;
    cfg.system.autostart = enabled;
    rt.replace_config(cfg).await?;
    Ok(json!({ "enabled": crate::autostart::is_enabled(), "configured": enabled }))
}

#[tauri::command]
pub fn tray_status() -> Value {
    json!({
        "available": crate::TRAY_READY.load(std::sync::atomic::Ordering::SeqCst),
        "reason": crate::tray::reason(),
        "appIntegrity": crate::integrity::current_rid().map(crate::integrity::label),
        "shellIntegrity": crate::integrity::shell_rid().map(crate::integrity::label),
    })
}

#[tauri::command]
pub async fn app_minimize(app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("main") {
        win.minimize().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub async fn app_hide(app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("main") {
        if crate::TRAY_READY.load(std::sync::atomic::Ordering::SeqCst) {
            win.hide().map_err(|e| e.to_string())?;
        } else {
            win.minimize().map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn ui_set_scale(app: AppHandle, dpr: f64) -> Result<(), String> {
    let dpr = if dpr.is_finite() { dpr.clamp(0.75, 4.0) } else { 1.0 };
    if let Some(win) = app.get_webview_window("main") {
        #[cfg(windows)]
        if let Ok(hwnd) = win.hwnd() {
            let w = (500.0 * dpr).round() as u32 + 13;
            let h = (620.0 * dpr).round() as u32 + 8;
            unsafe { crate::win_api::set_outer_size(hwnd.0 as isize, w, h) };
        }
        let _ = win.center();
    }
    Ok(())
}

#[tauri::command]
pub async fn pi_cli_run(
    rt: Rt<'_>,
    args: Vec<String>,
    timeout_secs: Option<u64>,
) -> Result<Value, String> {
    let cfg = rt.config().await;
    if cfg.is_gaiacpp() {
        return Err("gaiacpp 内核不支持 Pi CLI 命令".into());
    }
    let root = config::data_dir();
    let loc = locate(&cfg, &root).await?;

    let mut cmd = tokio::process::Command::new(&loc.program);
    cmd.args(&loc.prefix_args)
        .arg("--agent-dir")
        .arg(root.join("agent"))
        .args(&args)
        .current_dir(cfg.resolve_workspace(&root))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);

    let timeout = std::time::Duration::from_secs(timeout_secs.unwrap_or(120));
    match tokio::time::timeout(timeout, cmd.output()).await {
        Ok(Ok(out)) => Ok(json!({
            "code": out.status.code(),
            "stdout": String::from_utf8_lossy(&out.stdout),
            "stderr": String::from_utf8_lossy(&out.stderr),
        })),
        Ok(Err(e)) => Err(format!("Pi 命令启动失败：{e}")),
        Err(_) => Err("Pi 命令超时".into()),
    }
}

#[tauri::command]
pub fn shell_open(url: String) -> Result<(), String> {
    let url = url.trim();
    let lower = url.to_ascii_lowercase();
    let allowed = ["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme));
    if !allowed || url.len() > 4096 || url.chars().any(char::is_control) {
        return Err("只允许打开 http/https/mailto 链接".into());
    }

    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let operation = crate::win_api::wide("open");
        let target = crate::win_api::wide(url);
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                operation.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if result as isize <= 32 {
            return Err("系统未能打开这个链接".into());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = url;
        Err("当前平台不支持打开链接".into())
    }
}

#[tauri::command]
pub async fn app_quit(app: AppHandle, rt: Rt<'_>) -> Result<(), String> {
    rt.stop().await.ok();
    app.exit(0);
    Ok(())
}
