use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, OnceLock};

use tauri::{AppHandle, Manager};
use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, GetCursorPos,
    LoadIconW, PostMessageW, RegisterClassW, SetForegroundWindow, TrackPopupMenu, IDI_APPLICATION,
    MF_STRING, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_LBUTTONDBLCLK, WM_LBUTTONUP,
    WM_RBUTTONUP, WNDCLASSW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
};

use crate::runtime::Runtime;

const WM_TRAYICON: u32 = WM_APP + 1;
static APP: OnceLock<AppHandle> = OnceLock::new();
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
static TRAY_REASON: OnceLock<String> = OnceLock::new();

pub fn reason() -> Option<String> {
    TRAY_REASON.get().cloned()
}

fn mark_failure(message: String) {
    let _ = TRAY_REASON.set(message);
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

pub fn create(app: &AppHandle) -> bool {
    let _ = APP.set(app.clone());
    unsafe {
        let hinstance = GetModuleHandleW(std::ptr::null());
        let class_name = wide("JianPiTrayHost");
        let window_name = wide("JianPiTray");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        if RegisterClassW(&wc) == 0 {
            tracing::warn!("tray RegisterClassW failed err={}", GetLastError());
        }

        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class_name.as_ptr(),
            window_name.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        );
        if hwnd == std::ptr::null_mut() {
            let message = format!("托盘窗口创建失败（错误 {}）", GetLastError());
            mark_failure(message.clone());
            tracing::error!("{message}");
            return false;
        }

        let hicon = {
            let app_icon = LoadIconW(hinstance, 32512u32 as *const u16);
            if app_icon.is_null() {
                LoadIconW(std::ptr::null_mut(), IDI_APPLICATION)
            } else {
                app_icon
            }
        };
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        nid.uCallbackMessage = WM_TRAYICON;
        nid.hIcon = hicon;
        for (index, unit) in wide("简 Pi").iter().take(127).enumerate() {
            nid.szTip[index] = *unit;
        }

        let ok = Shell_NotifyIconW(NIM_ADD, &nid) != 0;
        if ok {
            TRAY_HWND.store(hwnd as isize, Ordering::SeqCst);
        } else {
            let error = GetLastError();
            let message = match (
                crate::integrity::current_rid(),
                crate::integrity::shell_rid(),
            ) {
                (Some(app), Some(shell)) if shell > app => {
                    let advice = if app < crate::integrity::MEDIUM_RID {
                        "当前进程为 Low 完整性（常见于 DSH 工作区里的 dev 版 jian-pi.exe），gaiacpp 的 Git Bash 也会启动失败；请改用 release\\jian-pi.exe，或在标准权限终端重新运行 npm run tauri dev。"
                    } else {
                        "请以管理员运行简 Pi，或把 Explorer 重启为标准用户后重试。"
                    };
                    format!(
                        "托盘注册被 Windows UIPI 拒绝：当前进程 {} 完整性，系统托盘 {} 完整性。{advice}",
                        crate::integrity::label(app),
                        crate::integrity::label(shell)
                    )
                }
                _ => format!("Shell_NotifyIcon 注册失败（错误 {error}）"),
            };
            mark_failure(message.clone());
            tracing::warn!("{message} (hwnd={hwnd:?}, hicon={hicon:?}, cbSize={})", nid.cbSize);
        }
        ok
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_TRAYICON {
        match lparam as u32 {
            WM_LBUTTONUP | WM_LBUTTONDBLCLK => show_main(),
            WM_RBUTTONUP => show_menu(hwnd),
            _ => {}
        }
        return 0;
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn show_menu(hwnd: HWND) {
    let menu = CreatePopupMenu();
    let show = wide("显示简 Pi");
    let quit = wide("退出");
    AppendMenuW(menu, MF_STRING, 1, show.as_ptr());
    AppendMenuW(menu, MF_STRING, 2, quit.as_ptr());
    let mut point = POINT { x: 0, y: 0 };
    GetCursorPos(&mut point);
    SetForegroundWindow(hwnd);
    let command = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON,
        point.x,
        point.y,
        0,
        hwnd,
        std::ptr::null(),
    );
    DestroyMenu(menu);
    PostMessageW(hwnd, 0, 0, 0);
    match command {
        1 => show_main(),
        2 => quit_app(),
        _ => {}
    }
}

fn show_main() {
    if let Some(app) = APP.get() {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.show();
            let _ = window.set_focus();
        }
    }
}

fn quit_app() {
    if let Some(app) = APP.get().cloned() {
        tauri::async_runtime::spawn(async move {
            if let Some(rt) = app.try_state::<Arc<Runtime>>() {
                rt.inner().clone().stop().await.ok();
            }
            app.exit(0);
        });
    }
}
