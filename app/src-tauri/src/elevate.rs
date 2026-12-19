//! 一次性提权（D6 §3.3）：建 / 删计划任务需要管理员，所以设置页点开关时用
//! `ShellExecuteExW(verb = "runas")` 把 `app.exe --install-task` 拉起来跑一遍，
//! 等它退出，再从结果文件里读结论（[`taskschd::read_outcome`]）。
//!
//! 为什么不让应用整体以管理员身份跑：没必要，也没人愿意每次开机都吃一个 UAC。
//! 这里只要"点开关那一下"有管理员授权即可。
//!
//! 防一手（D6 §3.3）：UAC 框里如果输的是**另一个管理员账号**（家用机很常见），提权进程
//! 的身份就不是当前用户——那种情况下绝不能按"当前用户"去建计划任务。所以命令行里带上
//! `--expect-user`，子进程自己核对，不一致就中止；真出现这种情况时，父进程读不到结果文件，
//! 给用户的提示是"授权时换成了别的账号，或者你取消了"。

use std::path::Path;
use std::time::Duration;

use crate::taskschd;

/// 等提权进程的最长时间（UAC 框没人点的时候别把界面永远挂在那里）。
const WAIT_TIMEOUT: Duration = Duration::from_secs(120);

/// 提权跑一个内置动作并等它结束。`args` 会原样拼成命令行（值里有空格要自己加引号）。
pub fn run_elevated(args: &[String], data_dir: &Path) -> Result<taskschd::TaskOutcome, String> {
    // 先把上次的结论清掉：否则读到的可能是上一回的
    taskschd::clear_outcome(data_dir);

    let exe = std::env::current_exe().map_err(|e| format!("找不到程序自己的路径：{e}"))?;
    let spawned = spawn_runas(&exe, &args.join(" "))?;

    // 等它退出（UAC 取消在上面就返回了；这里是"授权了但里面还在跑"）
    let waited = unsafe {
        windows_sys::Win32::System::Threading::WaitForSingleObject(
            spawned,
            WAIT_TIMEOUT.as_millis() as u32,
        )
    };
    // WAIT_OBJECT_0 = 0；WAIT_TIMEOUT = 0x102
    let timed_out = waited == 0x102;
    unsafe { windows_sys::Win32::Foundation::CloseHandle(spawned) };
    if timed_out {
        return Err("等管理员那一步太久了（超过 2 分钟），没有完成。可以再点一次开关。".to_string());
    }

    match taskschd::read_outcome(data_dir) {
        Some(outcome) => Ok(outcome),
        None => Err(
            "没拿到管理员那一步的结果：多半是授权时换成了别的账号，或者你取消了。可以再点一次开关。"
                .to_string(),
        ),
    }
}

/// `ShellExecuteExW(runas)`；返回进程句柄（失败时给人话）。
fn spawn_runas(exe: &Path, params: &str) -> Result<windows_sys::Win32::Foundation::HANDLE, String> {
    use windows_sys::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let verb = wide("runas");
    let file = wide(&exe.to_string_lossy());
    let params_w = wide(params);

    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = params_w.as_ptr();
    info.nShow = SW_HIDE;

    // SAFETY：结构体已按文档填好，字符串缓冲活到调用结束。
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let err = std::io::Error::last_os_error();
        // 1223 = ERROR_CANCELLED：用户在 UAC 框里点了"否"
        return Err(if err.raw_os_error() == Some(1223) {
            "你取消了管理员授权，没有改动任何设置。".to_string()
        } else {
            format!("申请管理员权限失败：{err}")
        });
    }
    Ok(info.hProcess)
}
