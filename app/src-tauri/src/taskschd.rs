//! 计划任务封装（D6 §3.3 / §4.1）：把「开机后自动把常驻核心拉起来」包成
//! 建任务 / 删任务 / 查状态三个动作。
//!
//! 为什么用 COM（`ITaskService`）而不是 `schtasks` 命令行：那个命令行工具会把
//! `<RunLevel>` 丢掉（S0 spike 实测），而我们的硬清单里每一项都必须写死。
//!
//! **任务的硬清单**（少一项就出问题，见 D6 §3.3 表格）：
//!
//! | 项 | 值 | 漏了会怎样 |
//! |---|---|---|
//! | 触发器 | 开机后延迟 15 秒 | 网络还没就绪，白失败一轮（退避能兜，只是难看） |
//! | 身份 | 当前用户 + S4U | 要存 Windows 密码；实测 S4U 能读到密钥、能建隧道 |
//! | 权限 | 普通用户（LUA） | 提权跑没必要（注意：S4U 的令牌本身就是管理员完整性，见 §0.5） |
//! | 用电池时不启动 | **关** | 笔记本没插电 → 核心根本不起来 |
//! | 切到电池时停止 | **关** | 一拔电源 → 核心被系统停掉 |
//! | 运行超时 | **PT0S**（不限） | 默认 72 小时，挂三天后核心被杀 |
//! | 失败重试 | 3 次 × 1 分钟 | 会话 0 里 Windows 的崩溃自恢复不灵（S7 实测），只能靠自己兜 |
//! | 多实例 | IgnoreNew | 重复触发时不许再起一个（虽然核心自己有锁） |

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// 任务文件夹（任务计划程序里显示成一级目录）。
pub const TASK_FOLDER: &str = "Shangxian";
/// 任务名。
pub const TASK_NAME: &str = "Core";
/// 完整路径：`schtasks`、日志、文档、卸载脚本都用它。
pub const TASK_FULL_PATH: &str = r"\Shangxian\Core";
/// 开机后延迟多少秒再拉起核心（等网络就绪）。
pub const BOOT_DELAY_SECS: u64 = 15;
/// 失败后自动重试几次。
pub const RESTART_COUNT: u32 = 3;
/// 重试间隔（分钟）。
pub const RESTART_INTERVAL_MIN: u64 = 1;
/// 拉起核心时带的参数。
pub const DAEMON_ARGS: &str = "--daemon";

/// 建任务要写进去的全部内容。
///
/// 做成纯数据是有意的：COM 那一层只负责把字段搬过去，值本身在这儿能被单测逐个核对
/// （电池两项、超时、重试次数这些"漏了就出事"的项，靠人眼 review 是守不住的）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskPlan {
    pub full_path: String,
    pub exe: PathBuf,
    pub args: String,
    pub work_dir: PathBuf,
    /// `域\用户名`（S4U 用；不存密码）。
    pub user_id: String,
    pub boot_delay_secs: u64,
    /// 两个电池开关：都必须 false（含义见模块头表格）。
    pub disallow_start_on_batteries: bool,
    pub stop_on_batteries: bool,
    /// 不限运行时长（`PT0S`）。
    pub execution_time_limit: String,
    pub restart_count: u32,
    pub restart_interval_min: u64,
}

/// 生成计划。`user_id` 传 `域\用户名`，一般直接从环境变量拼。
pub fn plan(exe: &Path, user_id: &str) -> TaskPlan {
    let work_dir = exe
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    TaskPlan {
        full_path: TASK_FULL_PATH.to_string(),
        exe: exe.to_path_buf(),
        args: DAEMON_ARGS.to_string(),
        work_dir,
        user_id: user_id.to_string(),
        boot_delay_secs: BOOT_DELAY_SECS,
        disallow_start_on_batteries: false,
        stop_on_batteries: false,
        execution_time_limit: "PT0S".to_string(),
        restart_count: RESTART_COUNT,
        restart_interval_min: RESTART_INTERVAL_MIN,
    }
}

/// 当前用户的 `域\用户名`。
pub fn current_user_id() -> String {
    let user = std::env::var("USERNAME").unwrap_or_default();
    let domain = std::env::var("USERDOMAIN").unwrap_or_else(|_| {
        std::env::var("COMPUTERNAME").unwrap_or_else(|_| ".".to_string())
    });
    if domain.is_empty() || domain == "." {
        user
    } else {
        format!("{domain}\\{user}")
    }
}

/// 查到的任务状态（给设置页开关和 `--task-status` 用）。
#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TaskStatus {
    pub installed: bool,
    /// 任务里指向的 exe（换目录重装后会和当前 exe 不一致 → 开关要点一次重装）。
    pub exe: Option<String>,
    pub args: Option<String>,
    pub logon_type: Option<String>,
    pub boot_delay: Option<String>,
    pub disallow_start_on_batteries: Option<bool>,
    pub stop_on_batteries: Option<bool>,
    pub execution_time_limit: Option<String>,
    pub restart_count: Option<i32>,
    /// 任务里的 exe 路径和当前这个 exe 是不是同一个（不一致 = 开关要重开一次）。
    pub path_matches_current: bool,
    /// 查不了时的原因（正常时为 None）。
    pub error: Option<String>,
}

impl TaskStatus {
    fn missing() -> Self {
        Self {
            installed: false,
            exe: None,
            args: None,
            logon_type: None,
            boot_delay: None,
            disallow_start_on_batteries: None,
            stop_on_batteries: None,
            execution_time_limit: None,
            restart_count: None,
            path_matches_current: false,
            error: None,
        }
    }

    /// 装是装了，但指向别的 exe（换目录重装、开发调试最常见）。
    pub fn stale_path(&self) -> bool {
        self.installed && !self.path_matches_current
    }
}

// ============================================================
// 以下是真刀真枪的 COM 部分
// ============================================================

#[cfg(windows)]
mod com {
    use super::*;

    use windows::Win32::Foundation::VARIANT_BOOL;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    use windows::Win32::System::TaskScheduler::{
        IAction, IExecAction, ITaskDefinition, ITaskFolder, ITaskService, TASK_ACTION_EXEC,
        TASK_CREATE_OR_UPDATE, TASK_INSTANCES_IGNORE_NEW, TASK_LOGON_S4U, TASK_RUNLEVEL_LUA,
        TASK_TRIGGER_BOOT, TaskScheduler,
    };
    use windows::Win32::System::Variant::VARIANT;
    use windows::core::{BSTR, Interface};

    fn vbool(v: bool) -> VARIANT_BOOL {
        VARIANT_BOOL::from(v)
    }

    /// 在本线程初始化 COM 并跑 `f`。
    ///
    /// 失败也算数：`RPC_E_CHANGED_MODE` 表示这个线程已经是别的套间模型（GUI 主线程常见），
    /// 那种情况下 COM 照样能用，只有真出错才拦。
    fn with_com<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_err() && hr.0 != 0x8001_0106u32 as i32 {
            return Err(format!("初始化 COM 失败（错误码 {:#x}）", hr.0));
        }
        let ok = hr.is_ok();
        let out = f();
        if ok {
            unsafe { CoUninitialize() };
        }
        out
    }

    /// 连上本机计划任务服务。
    fn service() -> Result<ITaskService, String> {
        let svc: ITaskService = unsafe { CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| format!("打不开计划任务服务：{e}"))?;
        unsafe {
            svc.Connect(
                &VARIANT::default(),
                &VARIANT::default(),
                &VARIANT::default(),
                &VARIANT::default(),
            )
        }
        .map_err(|e| format!("连不上本机计划任务服务：{e}"))?;
        Ok(svc)
    }

    /// 取 `\Shangxian` 文件夹；`create=true` 时不存在就建。
    fn folder(svc: &ITaskService, create: bool) -> Result<ITaskFolder, String> {
        let root = unsafe { svc.GetFolder(&BSTR::from("\\")) }
            .map_err(|e| format!("打不开计划任务根目录：{e}"))?;
        let want = BSTR::from(TASK_FOLDER);
        match unsafe { root.GetFolder(&want) } {
            Ok(f) => Ok(f),
            Err(_) if create => unsafe { root.CreateFolder(&want, &VARIANT::default()) }
                .map_err(|e| format!("建任务文件夹 {TASK_FOLDER} 失败：{e}")),
            Err(e) => Err(format!("任务文件夹 {TASK_FOLDER} 不存在：{e}")),
        }
    }

    /// 建任务（已存在就覆盖）。
    pub fn install(plan: &TaskPlan) -> Result<(), String> {
        with_com(|| {
            let svc = service()?;
            let dir = folder(&svc, true)?;
            let def: ITaskDefinition = unsafe { svc.NewTask(0) }
                .map_err(|e| format!("建任务定义失败：{e}"))?;

            unsafe {
                def.RegistrationInfo()
                    .and_then(|ri| {
                        ri.SetDescription(&BSTR::from(
                            "上线助手常驻核心：开机后自动连接并看护发布隧道（不需要登录 Windows）",
                        ))
                    })
                    .map_err(|e| format!("写任务说明失败：{e}"))?;
            }

            // 身份：当前用户 + S4U（不存密码）+ 普通权限
            let principal = unsafe { def.Principal() }.map_err(|e| format!("取任务身份失败：{e}"))?;
            unsafe {
                principal
                    .SetUserId(&BSTR::from(plan.user_id.as_str()))
                    .and_then(|_| principal.SetLogonType(TASK_LOGON_S4U))
                    .and_then(|_| principal.SetRunLevel(TASK_RUNLEVEL_LUA))
            }
            .map_err(|e| format!("设置任务身份失败（{e}）：这台电脑可能不允许免密运行计划任务"))?;

            // 设置：硬清单里的每一项都在这里
            let settings = unsafe { def.Settings() }.map_err(|e| format!("取任务设置失败：{e}"))?;
            unsafe {
                settings
                    .SetDisallowStartIfOnBatteries(vbool(plan.disallow_start_on_batteries))
                    .and_then(|_| settings.SetStopIfGoingOnBatteries(vbool(plan.stop_on_batteries)))
                    .and_then(|_| {
                        settings.SetExecutionTimeLimit(&BSTR::from(plan.execution_time_limit.as_str()))
                    })
                    .and_then(|_| settings.SetRestartCount(plan.restart_count as i32))
                    .and_then(|_| {
                        settings.SetRestartInterval(&BSTR::from(
                            format!("PT{}M", plan.restart_interval_min).as_str(),
                        ))
                    })
                    .and_then(|_| settings.SetMultipleInstances(TASK_INSTANCES_IGNORE_NEW))
                    .and_then(|_| settings.SetRunOnlyIfIdle(vbool(false)))
                    .and_then(|_| settings.SetStartWhenAvailable(vbool(true)))
                    .and_then(|_| settings.SetEnabled(vbool(true)))
            }
            .map_err(|e| format!("设置任务参数失败：{e}"))?;

            // 触发器：开机后延迟一会儿
            let triggers = unsafe { def.Triggers() }.map_err(|e| format!("取触发器失败：{e}"))?;
            let trigger = unsafe { triggers.Create(TASK_TRIGGER_BOOT) }
                .map_err(|e| format!("建开机触发器失败：{e}"))?;
            let boot: windows::Win32::System::TaskScheduler::IBootTrigger =
                trigger.cast().map_err(|e| format!("开机触发器类型不对：{e}"))?;
            unsafe {
                boot.SetDelay(&BSTR::from(format!("PT{}S", plan.boot_delay_secs).as_str()))
            }
            .map_err(|e| format!("设置开机延迟失败：{e}"))?;

            // 动作：跑 app.exe --daemon
            let actions = unsafe { def.Actions() }.map_err(|e| format!("取动作列表失败：{e}"))?;
            let action: IAction = unsafe { actions.Create(TASK_ACTION_EXEC) }
                .map_err(|e| format!("建启动动作失败：{e}"))?;
            let exec: IExecAction = action.cast().map_err(|e| format!("动作类型不对：{e}"))?;
            unsafe {
                exec.SetPath(&BSTR::from(plan.exe.as_os_str().to_string_lossy().as_ref()))
                    .and_then(|_| exec.SetArguments(&BSTR::from(plan.args.as_str())))
                    .and_then(|_| {
                        exec.SetWorkingDirectory(
                            &BSTR::from(plan.work_dir.as_os_str().to_string_lossy().as_ref()),
                        )
                    })
            }
            .map_err(|e| format!("设置启动命令失败：{e}"))?;

            // 注册（S4U：用户名给对，密码留空）
            let user = VARIANT::from(BSTR::from(plan.user_id.as_str()));
            unsafe {
                dir.RegisterTaskDefinition(
                    &BSTR::from(TASK_NAME),
                    &def,
                    TASK_CREATE_OR_UPDATE.0,
                    &user,
                    &VARIANT::default(),
                    TASK_LOGON_S4U,
                    &VARIANT::default(),
                )
            }
            .map_err(|e| format!("注册计划任务失败（{e}）：请确认这台电脑允许免密运行计划任务"))?;

            Ok(())
        })
    }

    /// 删任务。任务不存在也算成功（幂等，卸载钩子会重复调）。
    pub fn remove() -> Result<(), String> {
        with_com(|| {
            let svc = service()?;
            let dir = match folder(&svc, false) {
                Ok(dir) => dir,
                Err(_) => return Ok(()), // 文件夹都没了 = 本来就没装
            };
            match unsafe { dir.DeleteTask(&BSTR::from(TASK_NAME), 0) } {
                Ok(()) => Ok(()),
                Err(e) if e.code().0 == 0x8007_0002u32 as i32 => Ok(()), // 找不到任务
                Err(e) => Err(format!("删计划任务失败：{e}")),
            }
        })
    }

    /// 查任务。任务不存在返回 `installed = false`（不是错误）。
    pub fn status() -> TaskStatus {
        let mut st = TaskStatus::missing();
        let done = with_com(|| -> Result<(), String> {
            let svc = service()?;
            // 「文件夹/任务不存在」是正常状态（没装过），不是错误：
            // 开关显示为关、`--task-status` 输出 installed=false 就行。
            let dir = match folder(&svc, false) {
                Ok(d) => d,
                Err(_) => return Ok(()),
            };
            let task = match unsafe { dir.GetTask(&BSTR::from(TASK_NAME)) } {
                Ok(t) => t,
                Err(_) => return Ok(()),
            };
            let def = unsafe { task.Definition() }.map_err(|e| format!("读任务定义失败：{e}"))?;
            st.installed = true;

            if let Ok(principal) = unsafe { def.Principal() } {
                let mut user = BSTR::new();
                if unsafe { principal.UserId(&mut user) }.is_ok() {
                    st.logon_type = Some(user.to_string());
                }
            }
            if let Ok(settings) = unsafe { def.Settings() } {
                let mut flag = VARIANT_BOOL::default();
                if unsafe { settings.DisallowStartIfOnBatteries(&mut flag) }.is_ok() {
                    st.disallow_start_on_batteries = Some(flag.as_bool());
                }
                if unsafe { settings.StopIfGoingOnBatteries(&mut flag) }.is_ok() {
                    st.stop_on_batteries = Some(flag.as_bool());
                }
                let mut limit = BSTR::new();
                if unsafe { settings.ExecutionTimeLimit(&mut limit) }.is_ok() {
                    st.execution_time_limit = Some(limit.to_string());
                }
                let mut count = 0i32;
                if unsafe { settings.RestartCount(&mut count) }.is_ok() {
                    st.restart_count = Some(count);
                }
            }
            if let Ok(triggers) = unsafe { def.Triggers() } {
                if let Ok(trigger) = unsafe { triggers.get_Item(1) } {
                    if let Ok(boot) =
                        trigger.cast::<windows::Win32::System::TaskScheduler::IBootTrigger>()
                    {
                        let mut delay = BSTR::new();
                        if unsafe { boot.Delay(&mut delay) }.is_ok() {
                            st.boot_delay = Some(delay.to_string());
                        }
                    }
                }
            }
            if let Ok(actions) = unsafe { def.Actions() } {
                if let Ok(action) = unsafe { actions.get_Item(1) } {
                    if let Ok(exec) = action.cast::<IExecAction>() {
                        let mut path = BSTR::new();
                        if unsafe { exec.Path(&mut path) }.is_ok() {
                            st.exe = Some(path.to_string());
                        }
                        let mut args = BSTR::new();
                        if unsafe { exec.Arguments(&mut args) }.is_ok() {
                            st.args = Some(args.to_string());
                        }
                    }
                }
            }

            let current = std::env::current_exe()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            st.path_matches_current = st
                .exe
                .as_deref()
                .map(|t| t.eq_ignore_ascii_case(&current))
                .unwrap_or(false);
            Ok(())
        });
        if let Err(e) = done {
            st.error = Some(e);
        }
        st
    }
}

#[cfg(not(windows))]
mod com {
    use super::*;

    pub fn install(_plan: &TaskPlan) -> Result<(), String> {
        Err("计划任务只支持 Windows".to_string())
    }
    pub fn remove() -> Result<(), String> {
        Ok(())
    }
    pub fn status() -> TaskStatus {
        let mut st = TaskStatus::missing();
        st.error = Some("计划任务只支持 Windows".to_string());
        st
    }
}

pub use com::{install, remove, status};

// ============================================================
// 提权子进程与界面之间的结果传递
// ============================================================
//
// 为什么用文件而不是管道：提权动作是「点一下开关、等几秒、给一句人话」的短流程，
// 写个 JSON 落在数据目录里最省事，也天然可诊断（出问题直接看这个文件）。

/// 结果文件路径（提权子进程写、界面读）。
pub fn outcome_path(data_dir: &Path) -> PathBuf {
    data_dir.join("task-result.json")
}

/// `--task-status` 的 JSON 落盘路径（release 版的 GUI 程序没有 stdout，只能落文件）。
pub fn status_path(data_dir: &Path) -> PathBuf {
    data_dir.join("task-status.json")
}

/// 一次提权动作的结论。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TaskOutcome {
    /// `install` / `uninstall`。
    pub action: String,
    pub ok: bool,
    /// 给人看的一句话（成功也给）。
    pub message: String,
    pub at_ms: u64,
}

impl TaskOutcome {
    pub fn new(action: &str, ok: bool, message: impl Into<String>) -> Self {
        Self {
            action: action.to_string(),
            ok,
            message: message.into(),
            at_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
        }
    }
}

pub fn write_outcome(data_dir: &Path, outcome: &TaskOutcome) {
    if let Ok(text) = serde_json::to_string_pretty(outcome) {
        let _ = std::fs::create_dir_all(data_dir);
        let _ = std::fs::write(outcome_path(data_dir), text);
    }
}

pub fn read_outcome(data_dir: &Path) -> Option<TaskOutcome> {
    let text = std::fs::read_to_string(outcome_path(data_dir)).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn clear_outcome(data_dir: &Path) {
    let _ = std::fs::remove_file(outcome_path(data_dir));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> TaskPlan {
        plan(
            Path::new(r"D:\AI\SSH_Tunnel_manager\target\release\app.exe"),
            r"DESKTOP-ABC\cgt",
        )
    }

    /// 硬清单逐项核对：这几项错了就是"笔记本一拔电就断""挂三天被杀"这种线上事故。
    #[test]
    fn plan_has_the_hard_list() {
        let p = sample();
        assert_eq!(p.full_path, r"\Shangxian\Core");
        assert_eq!(p.args, "--daemon");
        assert_eq!(p.boot_delay_secs, 15, "开机后要等网络");
        assert!(
            !p.disallow_start_on_batteries,
            "「用电池时不启动」必须关掉，否则没插电就不起来"
        );
        assert!(
            !p.stop_on_batteries,
            "「切到电池时停止」必须关掉，否则一拔电源核心就被停"
        );
        assert_eq!(p.execution_time_limit, "PT0S", "不限运行时长（默认 72 小时会强杀）");
        assert_eq!(p.restart_count, 3, "会话 0 里 WER 不灵，得靠任务重试");
        assert_eq!(p.restart_interval_min, 1);
        assert_eq!(p.user_id, r"DESKTOP-ABC\cgt");
        assert_eq!(
            p.work_dir,
            PathBuf::from(r"D:\AI\SSH_Tunnel_manager\target\release"),
            "工作目录跟着 exe 走（便携模式也靠它）"
        );
    }

    #[test]
    fn plan_is_pure() {
        assert_eq!(sample(), sample(), "同一个 exe 生成同样的计划");
    }

    #[test]
    fn user_id_falls_back_to_computer_name() {
        // 环境变量是这台机器的真相来源；拼不出域也不能给出空串
        let id = current_user_id();
        assert!(id.contains('\\'), "应该是 域\\用户名 的形式：{id}");
        assert!(!id.ends_with('\\'));
    }

    #[test]
    fn stale_path_detection() {
        let mut st = TaskStatus::missing();
        assert!(!st.stale_path(), "没装的时候不算「路径不对」");
        st.installed = true;
        st.exe = Some(r"C:\old\app.exe".to_string());
        assert!(st.stale_path(), "指向别的 exe = 开关要重开一次");
        st.exe = None;
        assert!(st.stale_path());
    }

    #[test]
    fn outcome_round_trip() {
        let dir = std::env::temp_dir().join(format!("sx-task-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        clear_outcome(&dir);
        assert!(read_outcome(&dir).is_none(), "没写过就是没写过");
        let out = TaskOutcome::new("install", true, "计划任务已建好：开机后会自动启动");
        write_outcome(&dir, &out);
        assert_eq!(read_outcome(&dir), Some(out));
        clear_outcome(&dir);
        assert!(read_outcome(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
