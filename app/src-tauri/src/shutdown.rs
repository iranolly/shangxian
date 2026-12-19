//! 关机 / 注销前先把隧道断开（D6 配套，2026-10-18）。
//!
//! 为什么要它：隧道是 `ssh.exe` 建的 TCP 长连接，占着服务器上的远端端口（比如 13041）。
//! 系统关机时如果只是把进程硬杀掉，那条 TCP 来不及正常关闭，服务器上的 sshd 就不知道
//! 客户端没了——它会一直挂着一个「死会话」，继续占着远端端口。下次开机新隧道绑不上，
//! 只能等旧会话自己超时（真机实测：挂了两天半）。
//!
//! 做法：自己建一个**不可见的顶层窗口**，接 `WM_QUERYENDSESSION`（系统问「要关机了，
//! 行不行」）。这个时机网络还在，把隧道停掉就能把连接正常关掉，服务器立刻回收端口。
//! 之所以要自己建窗：tao 明确不处理 `WM_QUERYENDSESSION`（它的注释写着等 Tauri 出对应
//! 机制），只在 `WM_ENDSESSION` 里直接 `process::exit(0)`——那条路走到时已经没机会了。
//! 窗口是顶层但不可见，广播消息才送得到；message-only 窗口收不到广播，所以不能用。
//!
//! 只停隧道、不动 `enabled`、不碰本机服务：万一这次关机被别的程序取消，就把隧道按配置
//! 原样拉回来（关机没成，用户不该发现隧道少了）。

use std::sync::OnceLock;
use std::time::Duration;

use shangxian_core::log::{TAG_START, log_info, log_warn};
use tauri::{AppHandle, Manager};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetSystemMetrics, RegisterClassExW, SM_SHUTTINGDOWN,
    WNDCLASSEXW, WM_QUERYENDSESSION, WS_OVERLAPPED,
};

use crate::AppState;

/// 关机被取消后，等这么久再把隧道拉回来（给「取消」这件事一点时间落地）。
const REVIVE_AFTER: Duration = Duration::from_secs(3);

/// 窗口过程要拿到 AppHandle，只能走静态。
static APP: OnceLock<AppHandle> = OnceLock::new();

/// 装上关机钩子。**必须在有消息循环的线程上调用**（`setup()` 就是），否则窗口收不到消息。
pub(crate) fn install(app: &AppHandle) {
    let _ = APP.set(app.clone());

    // SAFETY：调用点就在 Tauri 的主线程（有消息循环），窗口过程是 static fn，
    // 注册用的字符串一直活在静态内存里。
    unsafe {
        let hinstance = GetModuleHandleW(std::ptr::null());
        let class_name: Vec<u16> = "ShangxianShutdownHook\0".encode_utf16().collect();

        let mut wc: WNDCLASSEXW = std::mem::zeroed();
        wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinstance;
        wc.lpszClassName = class_name.as_ptr();

        if RegisterClassExW(&wc) == 0 {
            log_warn(TAG_START, "注册关机钩子窗口失败：关机时不会提前断开隧道");
            return;
        }

        // 不可见的顶层窗口：不写 WS_VISIBLE，也不 ShowWindow。
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            class_name.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null_mut(),
        );
        if hwnd.is_null() {
            log_warn(TAG_START, "创建关机钩子窗口失败：关机时不会提前断开隧道");
            return;
        }
        log_info(TAG_START, "已接上关机钩子：关机前会先断开隧道");
    }
}

/// 窗口过程：只关心「要关机了吗」这一个问题。
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_QUERYENDSESSION {
        on_shutdown_requested();
        return 1; // TRUE = 同意关机，别拦着系统
    }
    // SAFETY：其余消息原样交给系统默认处理。
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// 系统说要关机了：先断隧道（让服务器回收远端端口），再安排一次「关机被取消」的补救。
fn on_shutdown_requested() {
    let Some(app) = APP.get() else {
        return;
    };

    let stopped = match app.try_state::<AppState>() {
        Some(state) => match state.ctx.lock_guardian() {
            Ok(mut g) => g.stop_tunnels_for_shutdown(),
            Err(_) => 0,
        },
        None => 0,
    };
    log_info(
        TAG_START,
        &format!("系统要关机了：已先断开 {stopped} 条隧道（让服务器尽快回收远端端口）"),
    );

    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(REVIVE_AFTER);
        // 还在关机就别乱动（进程通常也活不到这里）。
        // SAFETY：只读一个系统指标。
        if unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } != 0 {
            return;
        }
        let revived = match app.try_state::<AppState>() {
            Some(state) => match state.ctx.lock_guardian() {
                Ok(mut g) => g.revive_enabled_tunnels(),
                Err(_) => 0,
            },
            None => 0,
        };
        log_info(
            TAG_START,
            &format!("关机被取消了，已把 {revived} 条隧道按配置重新拉起来"),
        );
    });
}
