mod autostart;
mod commands;
mod config;
mod gaiacpp;
mod integrity;
mod runtime;
mod secrets;
mod tray;
mod voice;
mod websearch;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tauri::Manager;

pub(crate) static TRAY_READY: AtomicBool = AtomicBool::new(false);

fn startup_log(msg: impl AsRef<str>) {
    use std::io::Write;
    let path = std::env::temp_dir().join("jianpi-startup.log");
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{}", msg.as_ref());
    }
}

fn default_webview_dir(root: &std::path::Path) -> std::path::PathBuf {
    if root.to_string_lossy().is_ascii() {
        return root.join("webview");
    }
    #[cfg(windows)]
    {
        if let Some(short) = win_api::short_path(root) {
            if short.to_string_lossy().is_ascii() {
                return short.join("webview");
            }
        }
        std::path::PathBuf::from(r"C:\Users\Public\JianPi\WebView")
    }
    #[cfg(not(windows))]
    {
        root.join("webview")
    }
}

/// WebView2 aborts with a browser-process crash when its user data folder is not
/// writable, which shows up as a white window followed by an exit. Never hand it
/// a directory this process cannot actually write.
fn prepare_webview_dir(dir: &std::path::Path) -> bool {
    std::fs::create_dir_all(dir).is_ok() && config::is_writable(dir)
}

#[cfg(windows)]
mod win_api {
    #[link(name = "user32")]
    extern "system" {
        fn SetProcessDpiAwarenessContext(context: isize) -> i32;
        fn SetWindowPos(
            hwnd: isize,
            after: isize,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetShortPathNameW(
            long_path: *const u16,
            short_path: *mut u16,
            buffer_len: u32,
        ) -> u32;
    }

    /// 8.3 short path, used to keep the WebView2 data path ASCII on Chinese profiles.
    pub fn short_path(path: &std::path::Path) -> Option<std::path::PathBuf> {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut buffer = vec![0u16; 1024];
        let len = unsafe { GetShortPathNameW(wide.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) };
        if len == 0 || len as usize >= buffer.len() {
            return None;
        }
        buffer.truncate(len as usize);
        Some(std::path::PathBuf::from(std::ffi::OsString::from_wide(&buffer)))
    }

    pub unsafe fn enable_per_monitor_v2() {
        const DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2: isize = -4;
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    pub unsafe fn set_outer_size(hwnd: isize, width: u32, height: u32) {
        const SWP_NOMOVE: u32 = 0x0002;
        const SWP_NOZORDER: u32 = 0x0004;
        const SWP_NOACTIVATE: u32 = 0x0010;
        SetWindowPos(
            hwnd,
            0,
            0,
            0,
            width as i32,
            height as i32,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }

    /// UTF-16 with a trailing NUL for Win32 APIs.
    pub fn wide(value: &str) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        std::ffi::OsStr::new(value).encode_wide().chain(Some(0)).collect()
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {    std::panic::set_hook(Box::new(|info| {
        startup_log(format!("PANIC: {info}"));
    }));
    startup_log(format!(
        "start: exe={:?} user={:?} localappdata={:?} temp={:?}",
        std::env::current_exe(),
        std::env::var("USERNAME"),
        std::env::var("LOCALAPPDATA"),
        std::env::temp_dir()
    ));
    #[cfg(windows)]
    unsafe {
        win_api::enable_per_monitor_v2();
    }
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();

    #[cfg(windows)]
    if integrity::current_is_low() {
        tracing::warn!(
            "当前进程以 Low 完整性级别运行；gaiacpp 拉起的 Git Bash 会启动失败（NtCreateDirectoryObject）。请改用 release\\jian-pi.exe，或在标准权限终端运行 npm run tauri dev。"
        );
    }
    let root = config::data_dir();
    startup_log(format!("data root: {}", root.display()));
    tracing::info!("data root: {}", root.display());
    if let Err(e) = config::ensure_dirs(&root) {
        startup_log(format!("ensure_dirs failed: {e}"));
        tracing::error!("failed to create data dirs at {}: {e}", root.display());
    }
    let cfg = config::load(&root);

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .setup(move |app| {
            let default_webview = default_webview_dir(&root);
            let mut webview_dir = std::env::var("JIANPI_WEBVIEW_DIR")
                .map(std::path::PathBuf::from)
                .unwrap_or(default_webview);
            if !prepare_webview_dir(&webview_dir) {
                tracing::warn!(
                    "webview dir {} is not writable; falling back to the data dir",
                    webview_dir.display()
                );
                webview_dir = root.join("webview");
                if !prepare_webview_dir(&webview_dir) {
                    tracing::error!(
                        "webview dir {} is not writable either",
                        webview_dir.display()
                    );
                    return Err("WebView2 数据目录不可写".into());
                }
            }
            tracing::info!("webview dir ready: {}", webview_dir.display());
            // The data dir is created before the webview; keep a marker for diagnostics.
            let _ = std::fs::write(
                root.join("logs").join("webview-dir.txt"),
                webview_dir.display().to_string(),
            );
            #[allow(unused_mut)]
            let mut builder = tauri::WebviewWindowBuilder::new(
                app,
                "main",
                tauri::WebviewUrl::App("index.html".into()),
            )
            .title("JianPi")
            .inner_size(500.0, 620.0)
            .min_inner_size(320.0, 360.0)
            .resizable(true)
            .decorations(false)
            .center()
            .data_directory(webview_dir);
            #[cfg(debug_assertions)]
            {
                builder = builder.additional_browser_args("--remote-debugging-port=9222");
            }
            match builder.build()
            {
                Ok(_win) => {
                    tracing::info!("main window built");
                }
                Err(e) => {
                    tracing::error!("failed to build main window: {e}");
                    return Err(e.into());
                }
            }

            let runtime = Arc::new(runtime::Runtime::new(
                app.handle().clone(),
                root.clone(),
                cfg.clone(),
            ));
            app.manage(runtime);

            if cfg.system.autostart {
                if let Err(e) = autostart::enable() {
                    tracing::warn!("failed to enable autostart: {e}");
                }
            } else if autostart::is_enabled() {
                if let Err(e) = autostart::disable() {
                    tracing::warn!("failed to disable autostart: {e}");
                }
            }

            if tray::create(app.handle()) {
                TRAY_READY.store(true, Ordering::SeqCst);
                tracing::info!("tray icon ready");
            } else {
                tracing::error!("failed to create tray icon");
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if TRAY_READY.load(Ordering::SeqCst) {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_bootstrap_state,
            commands::agent_start,
            commands::agent_stop,
            commands::agent_restart,
            commands::agent_switch_core,
            commands::agent_submit,
            commands::agent_abort,
            commands::agent_new_session,
            commands::agent_get_state,
            commands::agent_get_messages,
            commands::agent_set_model,
            commands::agent_get_models,
            commands::agent_set_thinking,
            commands::agent_get_commands,
            commands::pi_rpc,
            commands::pi_sessions,
            commands::agent_bash,
            commands::agent_ui_send,
            commands::agent_tool_decision,
            commands::agent_set_approval_mode,
            commands::agent_gaiacpp_set_provider,
            commands::agent_compact,
            commands::voice_status,
            commands::voice_transcribe,
            commands::voice_tts,
            commands::voice_probe,
            commands::config_get,
            commands::config_set,
            commands::websearch_proxy_get,
            commands::websearch_proxy_set,
            commands::secret_set,
            commands::secret_has,
            commands::secret_delete,
            commands::autostart_get,
            commands::autostart_set,
            commands::tray_status,
            commands::app_minimize,
            commands::app_hide,
            commands::ui_set_scale,
            commands::pi_cli_run,
            commands::shell_open,
            commands::app_quit,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
