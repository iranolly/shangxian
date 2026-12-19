//! 运行模式：同一个 `app.exe` 演三种角色（D6 §3.2 / §3.4）。
//!
//! | 模式 | 谁在跑 | 特征 |
//! |---|---|---|
//! | `Embedded` | 桌面壳 + 内嵌看护 | 现在的默认形态：便携版、开发模式、没装核心时都走它 |
//! | `Daemon` | `app.exe --daemon` 常驻核心 | 计划任务在会话 0 拉起：不开窗、不进托盘、不弹框，只跑看护 + 控制通道 |
//! | `Client` | 桌面壳 attach 到核心 | S3 之后启用；S1 只把枚举与判定摆好 |
//!
//! 为什么要有这个枚举：以前只有一个进程，很多事"随便做"；拆成两个进程后必须按身份分叉——
//! 谁能写 `state.json`、谁能删 `ctl.json`、谁能注销电源回调、谁弹通知（D6 §3.7）。

use std::sync::atomic::{AtomicU8, Ordering};

/// 常驻核心开关。
pub(crate) const DAEMON_FLAG: &str = "--daemon";
/// 静默启动：不显示窗口，只留托盘。
pub(crate) const HIDDEN_FLAG: &str = "--hidden";
/// 调试用：只弹一条测试通知。
pub(crate) const TEST_NOTIFY_FLAG: &str = "--test-notify";
/// 建计划任务（提权后跑，跑完就退）。
pub(crate) const INSTALL_TASK_FLAG: &str = "--install-task";
/// 删计划任务（提权后跑，跑完就退）。
pub(crate) const UNINSTALL_TASK_FLAG: &str = "--uninstall-task";
/// 查计划任务，把 JSON 写进数据目录（供界面 / CLI 读）。
pub(crate) const TASK_STATUS_FLAG: &str = "--task-status";
/// 提权后要核对的账号名（防 UAC 框里输了另一个管理员账号）。
pub(crate) const EXPECT_USER_FLAG: &str = "--expect-user";

/// 「干完就退」的计划任务动作（D6 §4.1）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TaskAction {
    Install,
    Uninstall,
    Status,
}

/// 当前进程的身份。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AppMode {
    /// 桌面壳内嵌看护（默认）。
    Embedded,
    /// 常驻核心（会话 0，无窗口）。
    Daemon,
    /// 桌面壳 attach 到已在跑的核心。
    Client,
}

/// 解析出来的启动参数。
///
/// 用结构体收口，而不是散落的 `args.iter().any(...)`：加参数时只有这一处要改，
/// 也能直接写断言测试（D6 §8.1）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StartArgs {
    pub mode: AppMode,
    pub hidden: bool,
    pub test_notify: bool,
    /// 由崩溃自恢复（WER）拉起来的。
    pub recovered: bool,
    /// 有它就干完就退，不进界面。
    pub task_action: Option<TaskAction>,
    /// 提权子进程要核对的「应该是我」的账号名。
    pub expect_user: Option<String>,
}

/// 从命令行参数解析。`--daemon` 与 `--hidden` 同时出现时以 `--daemon` 为准（D6 §4.1）。
pub(crate) fn parse<I: IntoIterator<Item = String>>(args: I) -> StartArgs {
    let list: Vec<String> = args.into_iter().collect();
    let mut daemon = false;
    let mut hidden = false;
    let mut test_notify = false;
    let mut recovered = false;
    let mut task_action = None;
    let mut expect_user = None;
    let mut i = 0usize;
    while i < list.len() {
        let arg = list[i].as_str();
        match arg {
            DAEMON_FLAG => daemon = true,
            HIDDEN_FLAG => hidden = true,
            TEST_NOTIFY_FLAG => test_notify = true,
            INSTALL_TASK_FLAG => task_action = Some(TaskAction::Install),
            UNINSTALL_TASK_FLAG => task_action = Some(TaskAction::Uninstall),
            TASK_STATUS_FLAG => task_action = Some(TaskAction::Status),
            EXPECT_USER_FLAG => {
                // 后面跟一个值（`域\用户名`）；提权后可能带引号，这里顺手去掉
                if let Some(next) = list.get(i + 1) {
                    expect_user = Some(next.trim_matches('"').to_string());
                    i += 1;
                }
            }
            _ => {
                if arg == crate::recovery::RECOVER_FLAG {
                    recovered = true;
                }
            }
        }
        i += 1;
    }
    StartArgs {
        mode: if daemon { AppMode::Daemon } else { AppMode::Embedded },
        hidden,
        test_notify,
        recovered,
        task_action,
        expect_user,
    }
}

/// 进程级「我是谁」。弹框、托盘、通知、崩溃恢复的命令行都要看它：这些在会话 0 里
/// 没人能看见，而阻塞式 `MessageBoxW` 会把守护进程直接挂死（S0 spike 实测，D6 §0.5）。
/// 用无锁原子量，是因为最早的一次判断发生在日志初始化之前，那时还没有任何共享状态。
static MODE: AtomicU8 = AtomicU8::new(0); // 0=Embedded 1=Daemon 2=Client

fn encode(mode: AppMode) -> u8 {
    match mode {
        AppMode::Embedded => 0,
        AppMode::Daemon => 1,
        AppMode::Client => 2,
    }
}

/// 启动时定身份（只定一次）。
pub(crate) fn mark(mode: AppMode) {
    MODE.store(encode(mode), Ordering::SeqCst);
}

/// 当前进程身份。
pub(crate) fn current_mode() -> AppMode {
    match MODE.load(Ordering::SeqCst) {
        1 => AppMode::Daemon,
        2 => AppMode::Client,
        _ => AppMode::Embedded,
    }
}

pub(crate) fn is_daemon() -> bool {
    current_mode() == AppMode::Daemon
}

/// 这种模式下能不能弹对话框。常驻核心一律不能——会话 0 里没人点，一点就挂死。
pub(crate) fn dialogs_allowed(mode: AppMode) -> bool {
    mode != AppMode::Daemon
}

/// 当前进程能不能弹对话框（运行时用）。
pub(crate) fn can_show_dialogs() -> bool {
    dialogs_allowed(current_mode())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> StartArgs {
        parse(list.iter().map(|s| s.to_string()))
    }

    #[test]
    fn daemon_wins_over_hidden() {
        let a = args(&["app.exe", "--hidden", "--daemon"]);
        assert_eq!(a.mode, AppMode::Daemon);
        assert!(a.hidden, "--hidden 仍然记着，日志里要提示这次以谁为准");
    }

    #[test]
    fn plain_start_is_embedded() {
        let a = args(&["app.exe", "--hidden"]);
        assert_eq!(a.mode, AppMode::Embedded);
        assert!(a.hidden);
        assert!(!a.test_notify);
        assert!(!a.recovered);
    }

    #[test]
    fn recovered_flag_is_recognized() {
        let a = args(&["app.exe", "--daemon", crate::recovery::RECOVER_FLAG]);
        assert_eq!(a.mode, AppMode::Daemon);
        assert!(a.recovered);
    }

    #[test]
    fn unknown_args_are_ignored() {
        let a = args(&["app.exe", "--whatever", "tunnel"]);
        assert_eq!(a.mode, AppMode::Embedded);
        assert!(!a.hidden && !a.test_notify && !a.recovered);
        assert!(a.task_action.is_none());
    }

    #[test]
    fn task_actions_are_parsed() {
        assert_eq!(
            args(&["app.exe", "--install-task"]).task_action,
            Some(TaskAction::Install)
        );
        assert_eq!(
            args(&["app.exe", "--uninstall-task"]).task_action,
            Some(TaskAction::Uninstall)
        );
        assert_eq!(
            args(&["app.exe", "--task-status"]).task_action,
            Some(TaskAction::Status)
        );
    }

    #[test]
    fn expect_user_takes_its_value_and_drops_quotes() {
        let a = args(&[
            "app.exe",
            "--install-task",
            "--expect-user",
            "\"DESKTOP-ABC\\cgt\"",
        ]);
        assert_eq!(a.task_action, Some(TaskAction::Install));
        assert_eq!(a.expect_user.as_deref(), Some(r"DESKTOP-ABC\cgt"));
        // 没跟值也不能崩：只是核对不了身份
        let b = args(&["app.exe", "--install-task", "--expect-user"]);
        assert_eq!(b.task_action, Some(TaskAction::Install));
        assert!(b.expect_user.is_none());
    }

    #[test]
    fn daemon_never_shows_dialogs() {
        assert!(!dialogs_allowed(AppMode::Daemon), "会话 0 里弹框 = 挂死");
        assert!(dialogs_allowed(AppMode::Embedded));
        assert!(dialogs_allowed(AppMode::Client));
    }

    #[test]
    fn process_mode_round_trips() {
        assert_eq!(current_mode(), AppMode::Embedded, "默认是桌面壳内嵌形态");
        mark(AppMode::Daemon);
        assert!(is_daemon());
        assert!(!can_show_dialogs(), "核心不许弹框");
        mark(AppMode::Client);
        assert_eq!(current_mode(), AppMode::Client);
        assert!(can_show_dialogs());
        mark(AppMode::Embedded);
    }
}
