//! 本机服务：启动、停止、看护、端口探测。
//!
//! 纪律（对齐 DESIGN.md §9.4 与 D1 §4/§5）：
//! - 应用退出/重启/崩溃不结束本机服务（保活）：启动进保活作业，下次启动按端口认领；
//!   只有显式停止/删除（看护以外的路径）才结束整棵树。
//! - 只停「我们自己启动的」进程：握着子进程句柄去结束，不存在 pid 复用误杀；
//!   用户自己手动开的进程绝不碰。
//! - 用户手动点了停止，看护不再拉起（除非用户再点启动）。
//! - 端口探测出锁：每台服务一条轻量探测线程写 [`ProbeSlot`]，看护 tick 只读，
//!   连续 3 次失败才判 down / 假死（D1 §5）。
//! - 服务日志封顶：**只在 spawn 前轮转**（此刻没有子进程持有文件句柄）；运行中超限只标记 +
//!   提醒 + 给一个手动轮转入口（D1 §4）。
//! - 连续失败到上限就停下报信，不无限重试刷屏。

use std::io;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::config::LaunchSpec;
use crate::job::Job;
use crate::log::{LogLevel, Reporter, TAG_SERVICE};
use crate::logfile::{rotate_if_needed, size_of, SERVICE_LOG_BACKUPS, SERVICE_LOG_MAX_BYTES};
use crate::probe::{spawn_probe, ProbeHandle, ProbeKind, ProbeOutcome, ProbeSlot, PROBE_INTERVAL};
use crate::reason::ReasonCode;

mod process;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// 启动后多久还没探测到端口，就从「正在启动」变成「进程在但端口不通」。
/// 2 分钟为限：ComfyUI 这类要预加载的应用启动就要 20~60 秒，宽限期内看护
/// 不碰它（不记失败、不杀进程），超过才算假死。
const STARTUP_GRACE: Duration = Duration::from_secs(120);
/// 连续失败这么多次就停下（不再自动重试）
const MAX_FAILS: u32 = 5;
/// 认领窗口：应用刚启动时端口还没在听，可能是服务正在启动。
/// 这段时间里先等着、接着探，探到就认领，别让 autostart 再拉一个。
const CLAIM_RETRY_WINDOW: Duration = Duration::from_secs(8);
/// 重试退避：2 秒 → 30 秒
const BACKOFF_BASE: Duration = Duration::from_secs(2);
const BACKOFF_MAX: Duration = Duration::from_secs(30);
/// 日志大小检查间隔（探测线程每 2 秒一轮，这个跟着走）。
const LOG_CHECK_EVERY: Duration = Duration::from_secs(2);
/// 进程模式：连续稳定运行这么久才算真正恢复，才清零失败计数与退避。
/// 避免“每次跑几秒就崩、靠 3 秒门槛无限重试”的长期崩溃循环。
const PROCESS_STABLE_UPTIME: Duration = Duration::from_secs(60);
/// 进程模式：结束自建子进程时最多等这么久，超时就保留身份并报失败。
const PROCESS_STOP_WAIT: Duration = Duration::from_secs(5);

/// 进程模式：一次存活核对的结果。
enum ProcStateCheck {
    /// 当前没有任何已记录的进程句柄。
    NoProcess,
    Alive,
    /// 进程已退出（退出码，已运行时长）。
    Exited(Option<u32>, Duration),
    /// 查不清状态，保守按不能重复启动处理。
    Error(String),
}

#[derive(Debug, Clone)]
pub enum Phase {
    /// 没启动（用户没启动过，或用户手动停了）
    Stopped,
    /// 正在启动（进程已拉起，或正在等下一次重试）
    Starting,
    /// 在跑（进程活着且端口探测通过）
    Running,
    /// 进程在，但端口一直不通
    NotListening,
    /// 起不来，已经停止重试（连续失败到上限）
    Failed,
}

/// 最近一次失败（给界面看；重启不失忆，health 变 up 时清空）。
/// `code` 用 D2 §7.2 的服务码（startFail / exited / hung / crashLoop）。
#[derive(Debug, Clone)]
pub struct ServiceFailure {
    /// 给人看的墙钟（epoch ms）。
    pub ts_ms: u64,
    pub code: ReasonCode,
    pub reason: String,
}

fn now_wall_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 一台本机服务的运行时信息。
#[derive(Debug, Clone)]
pub struct LocalSpec {
    pub name: String,
    pub local_port: u16,
    /// 探测方式：tcp 只看能不能连上，http 要一个响应（D1 §5）
    pub probe_kind: ProbeKind,
    /// None = 只监控不启动
    pub launch: Option<LaunchSpec>,
    pub watch: bool,
}

pub struct LocalRunner {
    spec: LocalSpec,
    child: Option<Child>,
    job: Option<Job>,
    phase: Phase,
    /// 探测结果槽（探测线程写、本对象只读）
    probe: Arc<ProbeSlot>,
    /// 探测线程句柄（Drop 只置停止位，不等它退）
    probe_handle: Option<ProbeHandle>,
    /// 本次启动的时刻（判断是否还在「正在启动」宽限期）
    started_at: Option<Instant>,
    /// 用户手动停过：看护不拉起
    user_stopped: bool,
    /// 连续失败次数（进程活不过 3 秒、启动失败、假死都算）
    fail_streak: u32,
    backoff: Duration,
    retry_at: Option<Instant>,
    reason: Option<String>,
    log_path: PathBuf,
    log_dir: PathBuf,
    /// 日志文件名用的稳定标识（服务 id）；空 = 没传，用本机端口兜底。
    /// 两种都跟服务名无关，改名不换日志文件。
    log_key: String,
    /// 运行中日志是否已超上限（只标记，不轮转，见 D1 §4）
    log_overflowed: bool,
    /// 下次查日志大小的时刻（2 秒一次，开销可忽略）
    log_check_at: Option<Instant>,
    /// 最近一次失败（health 变 up 时清空）
    last_failure: Option<ServiceFailure>,
    /// 认领窗口截止时间（见 CLAIM_RETRY_WINDOW）。
    claim_deadline: Option<Instant>,
    /// 本次启动的「假死」是否已经处理过，避免每轮 poll 重复报警/连环重启。
    hang_handled: bool,
    /// app.log 接收器（作业分配失败、日志超限等降级点往里写）。
    reporter: Arc<dyn Reporter>,
    /// 进程模式：恢复认领的现有进程（没有 std::process::Child）。
    recovered: Option<process::LiveProcess>,
    /// 进程模式：当前自己启动或恢复认领的进程身份。
    proc_identity: Option<process::ProcessRecord>,
    /// 进程模式：当前进程是否存活（驱动 listening() 与探测槽）。
    proc_alive: bool,
    /// 进程模式：状态文件路径（set_id 后才有，位于数据目录的日志目录下）。
    proc_state_path: Option<PathBuf>,
    /// 进程模式：上次手动停止标记，重启管理器后仍保持停止、不随 autostart 拉起。
    manual_stop_kept: bool,
    /// 进程模式：状态文件存在但身份无法确认，禁止自动拉起。
    identity_unknown: bool,
    /// 进程模式：身份无法确认时读到的记录（供后续重新核对）。
    unknown_record: Option<process::ProcessRecord>,
    /// 进程模式：结束进程失败/超时后保留的失败态，防止误认为健康或重复拉起。
    stop_failed: bool,
    /// 进程模式：身份未知期间收到的一次未执行 autostart 信号。
    autostart_pending: bool,
    /// 测试专用：模拟结束进程失败，验证保留身份/句柄与失败状态。
    #[cfg(test)]
    force_stop_failure: bool,
}

impl LocalRunner {
    pub fn new(spec: LocalSpec, log_dir: &Path, reporter: Arc<dyn Reporter>) -> Self {
        let probe = ProbeSlot::new();
        let is_process_mode = spec.local_port == 0 && spec.launch.is_some();
        let mut runner = Self::new_with_probe(spec, log_dir, reporter, probe);
        // 进程模式不监听端口，不需要端口探测线程。
        if !is_process_mode {
            runner.start_probe();
        }
        runner
    }

    /// 注入现成的探测槽（测试用：不跑探测线程，手动 `feed` 结果）。
    pub fn new_with_probe(
        spec: LocalSpec,
        log_dir: &Path,
        reporter: Arc<dyn Reporter>,
        probe: Arc<ProbeSlot>,
    ) -> Self {
        let _ = std::fs::create_dir_all(log_dir);
        // 默认用本机端口当稳定标识（guardian 里端口本来就唯一）；
        // guardian 拿到服务 id 后可以再 set_id 换成 id。
        let log_key = format!("port-{}", spec.local_port);
        let log_path = log_path_for(log_dir, &log_key);
        Self {
            spec,
            child: None,
            job: None,
            phase: Phase::Stopped,
            probe,
            probe_handle: None,
            started_at: None,
            user_stopped: true, // 应用启动时不会自动拉起；开机自启由 guardian 统一触发
            fail_streak: 0,
            backoff: BACKOFF_BASE,
            retry_at: None,
            reason: None,
            log_path,
            log_dir: log_dir.to_path_buf(),
            log_key,
            log_overflowed: false,
            log_check_at: None,
            last_failure: None,
            claim_deadline: None,
            hang_handled: false,
            reporter,
            recovered: None,
            proc_identity: None,
            proc_alive: false,
            proc_state_path: None,
            manual_stop_kept: false,
            identity_unknown: false,
            unknown_record: None,
            stop_failed: false,
            autostart_pending: false,
            #[cfg(test)]
            force_stop_failure: false,
        }
    }

    /// 进程模式：local_port == 0 且配置了启动方式（由 guardian 校验后传入）。
    /// 不做任何 TCP 探测，也不做假死判断，只看这个前台常驻子进程是否存活。
    fn is_process_mode(&self) -> bool {
        self.spec.local_port == 0 && self.spec.launch.is_some()
    }

    /// 起探测线程（端口/探测方式变了要重起）。
    fn start_probe(&mut self) {
        if self.is_process_mode() {
            self.probe_handle = None;
            return;
        }
        self.probe_handle = Some(spawn_probe(
            self.spec.local_port,
            self.spec.probe_kind,
            PROBE_INTERVAL,
            Arc::clone(&self.probe),
        ));
    }

    pub fn spec(&self) -> &LocalSpec {
        &self.spec
    }

    pub fn set_spec(&mut self, spec: LocalSpec) {
        let probe_changed =
            self.spec.local_port != spec.local_port || self.spec.probe_kind != spec.probe_kind;
        let was_process_mode = self.is_process_mode();
        self.spec = spec;
        let now_process_mode = self.is_process_mode();
        if probe_changed || was_process_mode != now_process_mode {
            // 换端口/换探测方式：旧结果没意义了，换一个槽重起探测线程。
            self.probe_handle = None;
            self.probe = ProbeSlot::new();
            self.fail_streak = 0;
            self.backoff = BACKOFF_BASE;
            self.retry_at = None;
            if now_process_mode {
                // 进程模式不建探测线程，槽里只反映进程存活。
                if self.proc_alive {
                    self.probe.feed(ProbeOutcome::TcpOpen);
                } else {
                    self.probe.force_down("进程尚未运行");
                }
            } else {
                self.start_probe();
            }
        }
    }

    /// 指定服务 id：日志文件按 id 命名。创建后立刻调用；
    /// 之后改名、换端口都不换日志文件。
    pub fn set_id(&mut self, id: impl Into<String>) {
        let id = id.into();
        if id.is_empty() {
            return;
        }
        self.log_key = id;
        self.log_path = log_path_for(&self.log_dir, &self.log_key);
        if self.is_process_mode() {
            self.proc_state_path = Some(process::record_path(&self.log_dir, &self.log_key));
            // 持久化恢复必须在拿到服务 id 之后做：状态文件按 id 区分。
            if self.child.is_none() && self.recovered.is_none() && !self.identity_unknown {
                self.recover_process_from_disk();
            }
        }
    }

    /// 清掉旧的进程手动停止记录（供 guardian 在确认服务已停止且被删除或切换模式时调用）。
    /// 仍活着、身份未知、结束失败或仍有已记录身份的进程，一律不动状态文件。
    pub fn clear_process_record(&self) {
        if self.proc_alive
            || self.child.is_some()
            || self.recovered.is_some()
            || self.proc_identity.is_some()
            || self.identity_unknown
            || self.stop_failed
        {
            return;
        }
        let Some(path) = self.proc_state_path.as_ref() else {
            return;
        };
        match process::load(path) {
            process::LoadResult::Record(rec)
                if rec.manual_stop && rec.service_id == self.log_key =>
            {
                if let Err(e) = process::remove(path) {
                    self.log_line(&format!("[看护] 清理进程状态文件失败：{e}"));
                }
            }
            // 运行记录/损坏记录不在这里动：只有确认无主的手动停止文件才清理。
            _ => {}
        }
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// 端口探测现在通不通（读探测线程的结果，不再同步连）。
    /// 进程模式没有端口，按被看护进程是否存活返回。
    pub fn listening(&self) -> bool {
        if self.is_process_mode() {
            return self.proc_alive;
        }
        self.probe.alive()
    }

    /// 探测结果槽（guardian 算 health / fail_streak 用）。
    pub fn probe(&self) -> &ProbeSlot {
        &self.probe
    }

    /// 运行中日志是否已超上限（界面显示提示 + 手动轮转按钮）。
    pub fn log_overflowed(&self) -> bool {
        self.log_overflowed
    }

    /// 最近一次失败（health 变 up 时清空）。
    pub fn last_failure(&self) -> Option<&ServiceFailure> {
        self.last_failure.as_ref()
    }

    /// 用户手动停过（看护不拉起；通知也不报）。
    pub fn is_user_stopped(&self) -> bool {
        self.user_stopped
    }

    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }

    /// 当前进程号（没有在跑就是 None）。
    pub fn pid(&self) -> Option<u32> {
        self.child
            .as_ref()
            .map(|c| c.id())
            .or_else(|| self.recovered.as_ref().map(|p| p.pid()))
    }

    pub fn log_path(&self) -> &Path {
        &self.log_path
    }

    /// 给界面看的状态词。
    pub fn status_word(&self) -> &'static str {
        if self.is_process_mode() {
            return match self.phase {
                Phase::Failed => "failed",
                Phase::Stopped => "stopped",
                Phase::Running | Phase::NotListening => {
                    if self.proc_alive {
                        "running"
                    } else {
                        "stopped"
                    }
                }
                Phase::Starting => {
                    if self.proc_alive {
                        "running"
                    } else {
                        "starting"
                    }
                }
            };
        }
        match self.phase {
            Phase::Failed => "failed",
            Phase::Running | Phase::NotListening => {
                if self.listening() {
                    "running"
                } else if self
                    .started_at
                    .map(|t| t.elapsed() < STARTUP_GRACE)
                    .unwrap_or(false)
                {
                    "starting"
                } else {
                    "not_listening"
                }
            }
            Phase::Starting => "starting",
            Phase::Stopped => "stopped",
        }
    }

    /// 用户点「启动」。
    pub fn start_now(&mut self) {
        if self.is_process_mode() {
            self.start_now_process();
            return;
        }
        self.user_stopped = false;
        self.fail_streak = 0;
        self.backoff = BACKOFF_BASE;
        self.retry_at = None;
        self.reason = None;
        self.phase = Phase::Starting;
        self.claim_deadline = None; // 用户明确要启动，不再等认领
        self.hang_handled = false;
        if self.child.is_none() {
            self.retry_at = Some(Instant::now()); // 下一轮 poll 立刻拉起
        }
    }

    /// 用户点「停止」：只停我们自己启动的那个进程。
    pub fn stop_now(&mut self) {
        if self.is_process_mode() {
            self.stop_now_process();
            return;
        }
        self.user_stopped = true;
        self.kill_child();
        self.phase = Phase::Stopped;
        self.retry_at = None;
        self.reason = None;
        self.claim_deadline = None; // 用户停了就别再认领
        self.hang_handled = false;
        // 停止后端口通常马上释放：立即定论，别让探测防抖（约 6 秒）把旧「在听」
        // 在界面上闪成「端口被占用」；真被残留/外部进程占着会随下一次探测恢复。
        self.probe.force_down("已按用户要求停止");
        // 用户主动停止不是失败：不发原因码、不记 lastFailure（D0 裁决）。
        self.log_line("[服务] 已按要求停止");
    }

    /// 界面「重启服务并轮转日志」：先按用户要求停，再立刻启动（下次 spawn 时轮转）。
    /// 复用内部顺序 `stop_now()` → `start_now()` → `poll()`；
    /// 没配启动方式的服务不可用（界面也不该显示这个按钮）。
    pub fn restart_and_rotate(&mut self) {
        self.stop_now();
        self.start_now();
        self.poll();
    }

    /// 开机自启：由应用启动时统一触发。
    /// 认领窗口还开着的话要留着——先等它启动完，别抢着再拉一个。
    pub fn start_for_autostart(&mut self) {
        if self.is_process_mode() {
            // 手动停止记录跨重启保持停止；身份不确定时先记下一次未执行的自启动信号。
            if self.manual_stop_kept {
                return;
            }
            if self.identity_unknown {
                if !self.user_stopped {
                    self.autostart_pending = true;
                }
                return;
            }
            if self.stop_failed {
                return;
            }
            // 已经恢复认领到现有进程：绝不重复启动。
            if self.proc_alive {
                self.autostart_pending = false;
                self.phase = Phase::Running;
                self.user_stopped = false;
                self.retry_at = None;
                self.probe.feed(ProbeOutcome::TcpOpen);
                return;
            }
        }
        let claim_deadline = self.claim_deadline;
        self.start_now();
        self.claim_deadline = claim_deadline;
    }

    /// 应用启动后的认领：端口已经在监听、本会话又没有自己的子进程时，把它认成
    /// 「在跑」（可能是上个会话留下的，也可能是用户自己开的），绝不重复启动。
    ///
    /// 认领后 `user_stopped = false`：勾了看护的服务以后掉了，watch 会照常拉起。
    /// 返回是否认领成功。
    pub fn claim_if_listening(&mut self) -> bool {
        if self.is_process_mode() {
            // 进程模式不探端口：只有已凭持久化身份认领到的现有进程才算“在跑”。
            if !self.proc_alive || self.stop_failed {
                return false;
            }
            let was_running = matches!(self.phase, Phase::Running);
            self.phase = Phase::Running;
            self.user_stopped = false;
            self.retry_at = None;
            self.claim_deadline = None;
            if !was_running {
                self.log_line("[服务] 进程已在运行，已认领（不会重复启动）");
            }
            self.probe.feed(ProbeOutcome::TcpOpen);
            return true;
        }
        if self.child.is_some() {
            return false; // 本会话自己起的，不需要认领
        }
        // 同步探一次（最多 100ms）——认领只在启动/用户操作时发生。
        if !self.probe.check_now(self.spec.local_port, self.spec.probe_kind) {
            // 端口还没在听：可能服务正在启动。开一个认领窗口，
            // 窗口里由 poll() 接着读探测结果；探到就认领，避免 autostart 再拉一个。
            if self.claim_deadline.is_none() {
                self.claim_deadline = Some(Instant::now() + CLAIM_RETRY_WINDOW);
                self.log_line("[服务] 端口尚未监听，请稍候再认领");
            }
            return false;
        }
        self.claim_ok();
        true
    }

    /// 认领成功：把它当成「在跑」，看护继续生效。
    fn claim_ok(&mut self) {
        self.phase = Phase::Running;
        self.user_stopped = false;
        self.retry_at = None;
        self.fail_streak = 0;
        self.backoff = BACKOFF_BASE;
        self.claim_deadline = None;
        self.note_healthy();
        self.log_line("[服务] 端口已在监听，已认领（不会重复启动）");
    }

    /// 周期调用：推进状态机。
    pub fn poll(&mut self) {
        self.check_log_overflow();
        if self.is_process_mode() {
            self.poll_process();
            return;
        }

        // 探测出锁：结果由探测线程写，这里只读，绝不在看护 tick 里连端口。
        let listening = self.probe.alive();

        // 只监控的服务（没配启动方式）：状态完全看端口通不通——
        // 用户自己手动开的服务也要能看出“在跑”。
        if self.spec.launch.is_none() {
            self.phase = if listening {
                Phase::Running
            } else {
                Phase::Stopped
            };
            if listening {
                self.note_healthy();
            }
            return;
        }

        // 0.5) 认领窗口：应用刚启动时端口还没在听，可能是服务正在启动。
        // 窗口里只读探测结果、不抢跑；探到就认领，窗口过了才走正常启动。
        if self.child.is_none() {
            if let Some(deadline) = self.claim_deadline {
                if listening {
                    self.claim_ok();
                    return;
                }
                if Instant::now() < deadline {
                    if !self.user_stopped || matches!(self.phase, Phase::Starting) {
                        self.phase = Phase::Starting;
                    }
                    return; // 还在窗口里：先不启动
                }
                self.claim_deadline = None;
                self.log_line("[服务] 认领等待结束，端口仍未监听");
            }
        }

        // 1) 有子进程：看它还在不在（端口探测结果已经由线程写好了）
        let mut hang_now = false;
        if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(Some(status)) => {
                    let uptime = self.started_at.map(|t| t.elapsed()).unwrap_or_default();
                    let exit_code = status.code();
                    self.child = None;
                    self.job = None; // 进程已退出，作业里没有活物
                    let code_text = exit_code
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| "未知".into());
                    self.log_line(&format!(
                        "[看护] 进程已退出（退出码 {code_text}，运行 {} 秒）",
                        uptime.as_secs()
                    ));
                    self.note_failure_text(
                        ReasonCode::Exited,
                        format!("程序已退出（退出码 {code_text}）：已开启看护时会自动重新启动"),
                    );

                    // 活不到 3 秒算失败（启动就崩），连续失败到上限就停手
                    if uptime < Duration::from_secs(3) {
                        self.fail_streak += 1;
                        if self.fail_streak >= MAX_FAILS {
                            self.give_up_service("连续启动失败，已停止自动重试");
                            return;
                        }
                    } else {
                        self.fail_streak = 0;
                        self.backoff = BACKOFF_BASE;
                    }

                    if self.spec.watch && !self.user_stopped {
                        let wait = self.backoff;
                        self.retry_at = Some(Instant::now() + wait);
                        self.phase = Phase::Starting;
                        self.log_line(&format!("[看护] {} 秒后自动重启", wait.as_secs()));
                        self.backoff = std::cmp::min(self.backoff * 2, BACKOFF_MAX);
                    } else {
                        self.phase = Phase::Stopped;
                        self.retry_at = None;
                    }
                }
                Ok(None) => {
                    // 进程活着：探测结果说了算（连续 3 次失败才算不通）
                    if listening {
                        self.phase = Phase::Running;
                        self.note_healthy();
                    } else {
                        // 防抖：没到 3 次失败时保持上一次的状态词，别吓唬用户；
                        // 「在线但 fail_streak>0」由 guardian 映射成 health=degraded。
                        if self.probe.is_down() {
                            self.phase = Phase::NotListening;
                        }
                        self.note_probe_failure();
                        // 端口不通、连续 3 次探测失败、且过了启动宽限期：进程活着却不干活（假死）。
                        let hung = self
                            .started_at
                            .map(|t| t.elapsed() >= STARTUP_GRACE)
                            .unwrap_or(false)
                            && self.probe.is_down();
                        if hung && !self.hang_handled {
                            hang_now = true;
                        }
                    }
                }
                Err(err) => {
                    self.reason = Some(format!("查看进程状态失败：{err}"));
                }
            }
            if hang_now {
                self.hang_handled = true;
                self.handle_hang();
            }
            return;
        }

        // 2) 没子进程：先看端口（可能是用户自己开的，也可能我们起的进程已经退出了）
        if listening {
            // 它在跑（不管是用户自己开的还是我们起的）：状态对齐，清掉重试计划
            self.phase = Phase::Running;
            self.retry_at = None;
            self.note_healthy();
        } else {
            let was_listening = matches!(self.phase, Phase::Running);
            if was_listening && self.spec.watch && !self.user_stopped {
                // 刚刚从“在听”变成“没在听”：它掉了 → 看护负责拉起来
                self.log_line("[看护] 端口不通（服务已断开），即将自动重新启动");
                self.retry_at = Some(Instant::now());
                self.phase = Phase::Starting;
            } else if was_listening {
                // 之前在跑、看护没开（或用户停的）：它掉了，如实显示
                // （没进程时不记 lastFailure；退出那条已经记过 exited 了）
                self.phase = Phase::NotListening;
            }
        }

        // 3) 到点就拉起（看护 或 用户刚点了启动）
        let due = match self.retry_at {
            Some(at) => Instant::now() >= at,
            None => false,
        };
        let should_run =
            !self.user_stopped && (self.spec.watch || matches!(self.phase, Phase::Starting));
        if due && should_run && self.spec.launch.is_some() {
            // 先同步探一次（最多 100ms）：已经在听说明它早就在跑了（比如用户自己开的，
            // 或者上次留下的），这时千万别再起一个（两个进程抢同一个端口）。
            if self.probe.check_now(self.spec.local_port, self.spec.probe_kind) {
                self.retry_at = None;
                self.phase = Phase::Running;
                self.note_healthy();
                self.log_line("[看护] 端口已在监听，说明服务已运行，不重复启动");
                return;
            }
            self.retry_at = None;
            match self.spawn() {
                Ok(pid) => {
                    self.log_line(&format!("[服务] 已启动，进程号 {pid}"));
                }
                Err(err) => {
                    self.fail_streak += 1;
                    self.reason = Some(format!("启动失败：{err}"));
                    self.log_line(&format!("[服务] 启动失败：{err}"));
                    self.note_failure_text(
                        ReasonCode::StartFail,
                        format!("本机服务启动失败：{err}"),
                    );
                    self.reporter.report(
                        LogLevel::Warn,
                        TAG_SERVICE,
                        &format!("服务「{}」启动失败：{err}", self.spec.name),
                    );
                    if self.fail_streak >= MAX_FAILS {
                        self.give_up_service("连续启动失败，已停止自动重试");
                    } else {
                        let wait = self.backoff;
                        self.retry_at = Some(Instant::now() + wait);
                        self.backoff = std::cmp::min(self.backoff * 2, BACKOFF_MAX);
                        self.phase = Phase::Starting;
                    }
                }
            }
        }
    }

    /// 进程模式：核对当前句柄对应进程的存活/退出状态。
    fn check_process_state(&mut self) -> ProcStateCheck {
        let started_at = self.started_at;
        if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(Some(status)) => ProcStateCheck::Exited(
                    status.code().map(|c| c as u32),
                    started_at.map(|t| t.elapsed()).unwrap_or_default(),
                ),
                Ok(None) => ProcStateCheck::Alive,
                Err(e) => ProcStateCheck::Error(format!("查看进程状态失败：{e}")),
            }
        } else if let Some(live) = self.recovered.as_ref() {
            match live.observe() {
                Ok(Some(code)) => ProcStateCheck::Exited(
                    Some(code),
                    started_at.map(|t| t.elapsed()).unwrap_or_default(),
                ),
                Ok(None) => ProcStateCheck::Alive,
                Err(e) => ProcStateCheck::Error(e),
            }
        } else {
            ProcStateCheck::NoProcess
        }
    }

    /// 进程模式：用户点「启动」。
    fn start_now_process(&mut self) {
        // 这是用户明确的一次启动，之前挂起的 autostart 信号不再另行补发。
        self.autostart_pending = false;
        // 先重核“还活着”是不是真的，避免进程刚退出但 proc_alive 未刷新时吞掉明确启动。
        if self.proc_alive || self.child.is_some() || self.recovered.is_some() {
            match self.check_process_state() {
                ProcStateCheck::Alive => {
                    if self.stop_failed {
                        // 之前结束/清理失败，进程还在：不把它当健康，也绝不重复拉起。
                        self.phase = Phase::Failed;
                        return;
                    }
                    self.user_stopped = false;
                    self.manual_stop_kept = false;
                    self.phase = Phase::Running;
                    self.retry_at = None;
                    self.reason = None;
                    self.last_failure = None;
                    self.probe.feed(ProbeOutcome::TcpOpen);
                    return;
                }
                ProcStateCheck::Exited(code, uptime) => {
                    self.stop_failed = false;
                    self.handle_process_exit(code, uptime);
                    // 用户明确点了启动：下面按显式启动立刻重试，不等退避。
                }
                ProcStateCheck::Error(err) => {
                    self.reason = Some(format!("{err}，未启动以免重复"));
                    self.phase = Phase::Failed;
                    self.retry_at = None;
                    return;
                }
                ProcStateCheck::NoProcess => {
                    self.proc_alive = false;
                }
            }
        }
        // 身份不确定时先核对：认领到原进程就不启动；仍无法核对就拒绝启动。
        if self.identity_unknown {
            if !self.resolve_unknown_identity() {
                self.user_stopped = false;
                self.phase = Phase::Failed;
                self.retry_at = None;
                return;
            }
            if self.proc_alive {
                self.user_stopped = false;
                self.manual_stop_kept = false;
                self.phase = Phase::Running;
                self.retry_at = None;
                self.reason = None;
                return;
            }
        }
        self.user_stopped = false;
        self.manual_stop_kept = false;
        self.stop_failed = false;
        self.fail_streak = 0;
        self.backoff = BACKOFF_BASE;
        self.retry_at = Some(Instant::now());
        self.reason = None;
        self.phase = Phase::Starting;
        self.claim_deadline = None;
        self.hang_handled = false;
        // 明确启动后，上次的手动停止标记作废。
        self.remove_persisted_file();
    }

    /// 进程模式：用户点「停止」。结束前一定先核对身份，只有确认进程退出才算成功。
    fn stop_now_process(&mut self) {
        // 用户要求停止：挂起的 autostart 信号作废。
        self.autostart_pending = false;
        if self.identity_unknown {
            if !self.resolve_unknown_identity() && self.identity_unknown {
                // 仍无法确认身份：不猜着杀，也不覆盖原状态文件。
                self.user_stopped = true;
                self.phase = Phase::Failed;
                self.retry_at = None;
                self.reason = Some("无法确认进程身份，未结束该进程，也未自动启动".into());
                self.probe.force_down("进程身份无法确认");
                self.log_line("[服务] 无法确认上次进程身份，未执行结束操作");
                return;
            }
        }
        self.user_stopped = true;
        match self.kill_process_mode() {
            Ok(()) => {
                self.stop_failed = false;
                self.phase = Phase::Stopped;
                self.retry_at = None;
                self.claim_deadline = None;
                self.hang_handled = false;
                self.identity_unknown = false;
                self.unknown_record = None;
                self.probe.force_down("已按用户要求停止");
                match self.persist_manual_stop() {
                    Ok(()) => {
                        self.manual_stop_kept = true;
                        self.reason = None;
                        self.log_line("[服务] 已按要求停止");
                    }
                    Err(e) => {
                        // 进程确认已停，但状态文件没写成：不能报成功。
                        self.manual_stop_kept = true; // 本会话仍保持停止
                        self.phase = Phase::Failed;
                        self.reason = Some(format!(
                            "进程已停止，但写入手动停止状态失败：{e}"
                        ));
                        self.log_line(&format!(
                            "[服务] 进程已停止，但写入手动停止状态失败：{e}"
                        ));
                    }
                }
            }
            Err(e) => {
                // 结束失败/超时：保留身份、句柄和运行记录，绝不写 manual_stop，绝不新拉起。
                self.stop_failed = true;
                self.phase = Phase::Failed;
                self.retry_at = None;
                self.claim_deadline = None;
                self.hang_handled = false;
                self.reason = Some(format!(
                    "停止失败：{e}（已保留进程身份，不会重复启动）"
                ));
                self.probe.force_down("停止进程失败");
                self.log_line(&format!(
                    "[服务] 停止失败：{e}（保留进程身份，不会重复启动）"
                ));
            }
        }
    }

    /// 结束进程模式下自己启动或已核对身份认领的进程；失败时保留句柄与身份。
    fn kill_process_mode(&mut self) -> Result<(), String> {
        #[cfg(test)]
        if self.force_stop_failure {
            return Err("测试模拟结束失败".into());
        }
        if self.child.is_some() {
            // 先让保活作业结束整棵树，再杀直接子进程；最终以是否真的退出为准。
            if let Some(job) = self.job.as_ref() {
                job.terminate();
            }
            let mut kill_err: Option<String> = None;
            if let Some(child) = self.child.as_mut() {
                if let Err(e) = child.kill() {
                    kill_err = Some(e.to_string());
                }
            }
            // 有界等待，绝不用无超时的 child.wait() 卡死主线程。
            let deadline = Instant::now() + PROCESS_STOP_WAIT;
            loop {
                let exited = match self.child.as_mut() {
                    Some(child) => match child.try_wait() {
                        Ok(Some(_)) => true,
                        Ok(None) => false,
                        Err(e) => {
                            return Err(format!(
                                "查看待停止进程状态失败：{e}（已保留进程身份）"
                            ));
                        }
                    },
                    None => true,
                };
                if exited {
                    break;
                }
                if Instant::now() >= deadline {
                    let detail = kill_err
                        .map(|e| format!("：{e}"))
                        .unwrap_or_default();
                    return Err(format!(
                        "等待进程退出超时（{} 秒）{detail}",
                        PROCESS_STOP_WAIT.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            // 确认退出后才清句柄/作业。
            self.child = None;
            self.job = None;
        }
        if let Some(live) = self.recovered.as_ref() {
            live.terminate()?;
        }
        self.recovered = None;
        self.proc_identity = None;
        self.proc_alive = false;
        self.stop_failed = false;
        self.probe.force_down("进程已停止");
        Ok(())
    }

    /// 进程模式：拿到服务 id 后读取数据目录里的状态文件并恢复。
    fn recover_process_from_disk(&mut self) {
        let Some(path) = self.proc_state_path.clone() else {
            return;
        };
        match process::load(&path) {
            process::LoadResult::Missing => {}
            process::LoadResult::Corrupt(msg) => {
                // 记录坏了不能证明旧进程不在：宁停不乱拉。
                self.identity_unknown = true;
                self.unknown_record = None;
                self.user_stopped = false;
                self.phase = Phase::Failed;
                self.reason = Some(format!("上次进程状态记录无法确认（{msg}），已停止自动启动"));
                self.probe.force_down("进程身份无法确认");
                self.log_line(&format!(
                    "[看护] 进程状态记录无法读取（{msg}），不自动启动也不碰任何进程"
                ));
            }
            process::LoadResult::Record(rec) => {
                if rec.service_id != self.log_key {
                    self.identity_unknown = true;
                    self.unknown_record = None;
                    self.user_stopped = false;
                    self.phase = Phase::Failed;
                    self.reason = Some("上次进程状态记录与服务不匹配，已停止自动启动".into());
                    self.probe.force_down("进程身份无法确认");
                    self.log_line("[看护] 进程状态记录的服务 id 不匹配，不自动启动也不碰任何进程");
                    return;
                }
                if rec.manual_stop {
                    // 上次是手动停止：重启管理器后仍保持停止，不随 autostart 拉起。
                    self.manual_stop_kept = true;
                    self.user_stopped = true;
                    self.phase = Phase::Stopped;
                    self.reason = None;
                    self.probe.force_down("已按用户要求停止");
                    self.log_line("[服务] 读取到上次手动停止记录，保持停止");
                    return;
                }
                let (Some(pid), Some(created)) = (rec.pid, rec.creation_time) else {
                    self.identity_unknown = true;
                    self.unknown_record = None;
                    self.user_stopped = false;
                    self.phase = Phase::Failed;
                    self.reason = Some("上次进程状态记录缺少身份信息，已停止自动启动".into());
                    self.probe.force_down("进程身份无法确认");
                    return;
                };
                match process::verify(pid, created) {
                    process::VerifyResult::Alive(live) => {
                        let uptime = live.uptime();
                        self.started_at = Instant::now()
                            .checked_sub(uptime)
                            .or(Some(Instant::now()));
                        self.recovered = Some(live);
                        self.proc_identity = Some(rec);
                        self.proc_alive = true;
                        self.phase = Phase::Running;
                        self.user_stopped = false;
                        self.manual_stop_kept = false;
                        self.identity_unknown = false;
                        self.unknown_record = None;
                        self.retry_at = None;
                        self.fail_streak = 0;
                        self.backoff = BACKOFF_BASE;
                        self.reason = None;
                        self.last_failure = None;
                        self.probe.feed(ProbeOutcome::TcpOpen);
                        self.log_line(&format!(
                            "[服务] 已恢复认领现有进程（PID {pid}），不会重复启动"
                        ));
                    }
                    process::VerifyResult::Gone => {
                        // 原进程确实已退出：清掉旧记录，不碰任何现进程。
                        self.remove_persisted_file();
                        self.log_line("[看护] 上次运行的进程已退出，未重复启动也未碰其他进程");
                    }
                    process::VerifyResult::Mismatch => {
                        // PID 被其他进程复用：只清旧记录，绝不接管/结束那个进程。
                        self.remove_persisted_file();
                        self.log_line(&format!(
                            "[看护] 上次记录的 PID {pid} 已被其他进程复用（创建时间不符），未接管也未结束该进程"
                        ));
                    }
                    process::VerifyResult::Unknown(err) => {
                        self.identity_unknown = true;
                        self.unknown_record = Some(rec);
                        self.user_stopped = false;
                        self.phase = Phase::Failed;
                        self.reason = Some(format!(
                            "无法确认上次运行的进程身份（{err}），已停止自动启动"
                        ));
                        self.probe.force_down("进程身份无法确认");
                        self.log_line(&format!(
                            "[看护] 无法确认上次进程身份（{err}），宁停不乱拉"
                        ));
                    }
                }
            }
        }
    }

    /// 重新核对身份不确定的记录。返回 true 表示已安全（认领到原进程或确认旧进程已不在），
    /// 可以继续启动流程；false 表示仍不确定，即使点启动也保守拒绝。
    fn resolve_unknown_identity(&mut self) -> bool {
        let Some(rec) = self.unknown_record.clone() else {
            // 记录损坏/读不出来：不能删旧记录后直接重拉，可能重复启动仍在跑的旧进程。
            self.identity_unknown = true;
            self.phase = Phase::Failed;
            self.reason = Some(
                "上次进程状态记录损坏或无法读取，无法确认旧进程是否仍在运行，已拒绝启动；请先确认该服务未运行，再清理状态文件"
                    .into(),
            );
            self.probe.force_down("进程身份无法确认");
            return false;
        };
        let (Some(pid), Some(created)) = (rec.pid, rec.creation_time) else {
            self.identity_unknown = true;
            self.unknown_record = Some(rec);
            self.phase = Phase::Failed;
            self.reason = Some(
                "上次进程状态记录缺少完整身份，无法确认旧进程是否仍在运行，已拒绝启动"
                    .into(),
            );
            self.probe.force_down("进程身份无法确认");
            return false;
        };
        match process::verify(pid, created) {
            process::VerifyResult::Alive(live) => {
                let uptime = live.uptime();
                self.started_at = Instant::now()
                    .checked_sub(uptime)
                    .or(Some(Instant::now()));
                self.recovered = Some(live);
                self.proc_identity = Some(rec);
                self.proc_alive = true;
                self.phase = Phase::Running;
                self.user_stopped = false;
                self.manual_stop_kept = false;
                self.identity_unknown = false;
                self.unknown_record = None;
                self.autostart_pending = false;
                self.retry_at = None;
                self.reason = None;
                self.last_failure = None;
                self.probe.feed(ProbeOutcome::TcpOpen);
                self.log_line(&format!(
                    "[服务] 已确认现有进程（PID {pid}）身份，已认领（不会重复启动）"
                ));
                true
            }
            process::VerifyResult::Gone => {
                self.identity_unknown = false;
                self.unknown_record = None;
                self.remove_persisted_file();
                self.reason = None;
                if matches!(self.phase, Phase::Failed) {
                    self.phase = Phase::Stopped;
                }
                true
            }
            process::VerifyResult::Mismatch => {
                self.identity_unknown = false;
                self.unknown_record = None;
                self.remove_persisted_file();
                self.reason = None;
                self.log_line(&format!(
                    "[看护] PID {pid} 已被其他进程复用（创建时间不符），未接管也未结束该进程"
                ));
                if matches!(self.phase, Phase::Failed) {
                    self.phase = Phase::Stopped;
                }
                true
            }
            process::VerifyResult::Unknown(err) => {
                self.identity_unknown = true;
                self.unknown_record = Some(rec);
                self.phase = Phase::Failed;
                self.reason = Some(format!(
                    "无法确认上次运行的进程身份（{err}），已停止自动启动"
                ));
                self.probe.force_down("进程身份无法确认");
                false
            }
        }
    }

    /// 进程模式的看护 tick：只看进程存活，不做 TCP 探测、不做假死判断。
    fn poll_process(&mut self) {
        // 0) 身份不确定：每次 tick 重新核对。只有核实旧进程已退出、有未执行的
        //    一次 autostart 信号且没有手动停止时，才允许恢复拉起一次。
        if self.identity_unknown {
            let resolved = self.resolve_unknown_identity();
            if !resolved || self.identity_unknown {
                self.phase = Phase::Failed;
                return;
            }
            if !self.proc_alive {
                let may_resume_autostart = self.autostart_pending
                    && !self.manual_stop_kept
                    && !self.user_stopped;
                if may_resume_autostart {
                    self.autostart_pending = false;
                    self.fail_streak = 0;
                    self.backoff = BACKOFF_BASE;
                    self.phase = Phase::Starting;
                    self.retry_at = Some(Instant::now());
                } else {
                    if matches!(self.phase, Phase::Failed) {
                        self.phase = Phase::Stopped;
                    }
                    return;
                }
            }
        }
        // 之前结束失败/清理失败：保留失败态，绝不把还活着的进程当健康或再拉一个。
        if self.stop_failed {
            match self.check_process_state() {
                ProcStateCheck::Alive => {
                    self.proc_alive = true;
                    self.phase = Phase::Failed;
                    self.probe.force_down("停止进程失败");
                    return;
                }
                ProcStateCheck::Exited(code, uptime) => {
                    self.stop_failed = false;
                    self.handle_process_exit(code, uptime);
                    return;
                }
                ProcStateCheck::Error(err) => {
                    self.phase = Phase::Failed;
                    self.reason = Some(err);
                    return;
                }
                ProcStateCheck::NoProcess => {
                    self.stop_failed = false;
                    self.proc_alive = false;
                    if matches!(self.phase, Phase::Failed) {
                        self.phase = Phase::Stopped;
                    }
                    return;
                }
            }
        }
        // 手动停止（含跨重启保持）或从未启动：不自动拉起。
        if self.user_stopped && !self.proc_alive {
            return;
        }
        if self.manual_stop_kept && !self.proc_alive && self.retry_at.is_none() {
            return;
        }

        // 1) 有进程：按进程存活更新状态
        let mut alive_now = false;
        let mut exited: Option<(Option<u32>, Duration)> = None;
        match self.check_process_state() {
            ProcStateCheck::Alive => alive_now = true,
            ProcStateCheck::Exited(code, uptime) => exited = Some((code, uptime)),
            ProcStateCheck::Error(err) => {
                // 查不到状态时保守当还活着，不能因此重复启动。
                self.reason = Some(err);
                return;
            }
            ProcStateCheck::NoProcess => {}
        }

        if alive_now {
            self.proc_alive = true;
            self.phase = Phase::Running;
            self.probe.feed(ProbeOutcome::TcpOpen);
            let uptime = self.started_at.map(|t| t.elapsed()).unwrap_or_default();
            // 只有持续稳定运行够久，才清零失败计数与退避（长期运行后反复崩溃也要有界）。
            if uptime >= PROCESS_STABLE_UPTIME {
                self.fail_streak = 0;
                self.backoff = BACKOFF_BASE;
            }
            self.reason = None;
            self.last_failure = None;
            self.hang_handled = false;
            return;
        }

        if let Some((code, uptime)) = exited {
            self.handle_process_exit(code, uptime);
            return;
        }

        // 2) 没进程：到点且允许才拉起（只由看护或用户刚点的启动驱动）
        if self.user_stopped || self.manual_stop_kept || self.identity_unknown {
            return;
        }
        let due = self
            .retry_at
            .map(|at| Instant::now() >= at)
            .unwrap_or(false);
        let should_run = !matches!(self.phase, Phase::Failed)
            && (self.spec.watch || matches!(self.phase, Phase::Starting));
        if due && should_run && self.spec.launch.is_some() {
            self.retry_at = None;
            match self.spawn_process() {
                Ok(pid) => {
                    self.log_line(&format!("[服务] 已启动，进程号 {pid}"));
                }
                Err(err) => {
                    // 已经启动但收尾失败（例如持久化失败且回收失败）时，
                    // 状态里还留着进程身份：保持失败态，绝不能再算一次启动失败去重拉。
                    if self.stop_failed
                        || self.proc_alive
                        || self.child.is_some()
                        || self.recovered.is_some()
                        || self.proc_identity.is_some()
                    {
                        return;
                    }
                    self.fail_streak += 1;
                    self.reason = Some(format!("启动失败：{err}"));
                    self.log_line(&format!("[服务] 启动失败：{err}"));
                    self.note_failure_text(
                        ReasonCode::StartFail,
                        format!("本机服务启动失败：{err}"),
                    );
                    self.reporter.report(
                        LogLevel::Warn,
                        TAG_SERVICE,
                        &format!("服务「{}」启动失败：{err}", self.spec.name),
                    );
                    if self.fail_streak >= MAX_FAILS {
                        self.give_up_service("连续启动失败，已停止自动重试");
                    } else {
                        let wait = self.backoff;
                        self.retry_at = Some(Instant::now() + wait);
                        self.backoff = std::cmp::min(self.backoff * 2, BACKOFF_MAX);
                        self.phase = Phase::Starting;
                    }
                }
            }
        }
    }

    /// 进程意外退出：有界退避重试；稳定运行够久才重置计数。
    fn handle_process_exit(&mut self, exit_code: Option<u32>, uptime: Duration) {
        let pid = self.pid();
        self.child = None;
        self.job = None;
        self.recovered = None;
        self.proc_identity = None;
        self.proc_alive = false;
        self.stop_failed = false;
        // 进程已退出，清掉运行记录（不回写手动停止标记）。
        self.remove_persisted_file();
        self.probe.force_down("进程已退出");
        let code_text = exit_code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "未知".into());
        self.log_line(&format!(
            "[看护] 进程已退出（PID {}，退出码 {code_text}，运行 {} 秒）",
            pid.unwrap_or(0),
            uptime.as_secs()
        ));
        self.note_failure_text(
            ReasonCode::Exited,
            format!("程序已退出（退出码 {code_text}）：已开启看护时会自动重新启动"),
        );
        if uptime >= PROCESS_STABLE_UPTIME {
            self.fail_streak = 0;
            self.backoff = BACKOFF_BASE;
        } else {
            self.fail_streak += 1;
        }
        if self.fail_streak >= MAX_FAILS {
            self.give_up_service("连续启动失败，已停止自动重试");
            return;
        }
        if self.spec.watch && !self.user_stopped {
            let wait = self.backoff;
            self.retry_at = Some(Instant::now() + wait);
            self.phase = Phase::Starting;
            self.log_line(&format!("[看护] {} 秒后自动重启", wait.as_secs()));
            self.backoff = std::cmp::min(self.backoff * 2, BACKOFF_MAX);
        } else {
            self.phase = Phase::Stopped;
            self.retry_at = None;
        }
    }

    /// 进程模式：真实启动前台常驻子进程，记录 PID + 创建时间并落盘（不存参数）。
    fn spawn_process(&mut self) -> io::Result<u32> {
        let spec = self
            .spec
            .launch
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::Other, "这台服务未配置启动方式"))?;
        if spec.exe.trim().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::Other,
                "这台服务未填写启动程序",
            ));
        }
        let (program, args) = build_command(spec);
        let _ = rotate_if_needed(&self.log_path, SERVICE_LOG_MAX_BYTES, SERVICE_LOG_BACKUPS);
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path)?;
        let mut cmd = Command::new(&program);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone()?))
            .stderr(Stdio::from(log))
            .creation_flags(CREATE_NO_WINDOW);
        if let Some(dir) = spec
            .workdir
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
        {
            cmd.current_dir(dir);
        }
        let job = Job::new_keep_alive()?;
        let child = cmd
            .spawn()
            .map_err(|e| io::Error::new(e.kind(), format!("启动 {program} 失败：{e}")))?;
        if let Err(e) = job.assign_process(child.as_raw_handle()) {
            self.reporter.report(
                LogLevel::Warn,
                TAG_SERVICE,
                &format!(
                    "服务「{}」加入保活作业失败：停止时可能无法彻底清理（{e}）",
                    self.spec.name
                ),
            );
        }
        // 创建时间直接从子进程句柄读，确保身份可靠；读不到就不留一个无法追踪的进程。
        let creation_time = match process::creation_time_from_raw(child.as_raw_handle()) {
            Ok(value) => value,
            Err(e) => {
                job.terminate();
                let mut child = child;
                let _ = child.kill();
                let deadline = Instant::now() + PROCESS_STOP_WAIT;
                while Instant::now() < deadline {
                    match child.try_wait() {
                        Ok(Some(_)) => break,
                        Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                        Err(_) => break,
                    }
                }
                return Err(io::Error::new(
                    io::ErrorKind::Other,
                    format!("读取子进程创建时间失败：{e}"),
                ));
            }
        };
        let pid = child.id();
        self.started_at = Some(Instant::now());
        self.phase = Phase::Starting;
        self.claim_deadline = None;
        self.hang_handled = false;
        self.reason = None;
        self.log_overflowed = false;
        self.log_check_at = None;
        self.child = Some(child);
        self.job = Some(job);
        self.recovered = None;
        self.proc_identity = Some(process::ProcessRecord::running(
            self.log_key.clone(),
            pid,
            creation_time,
        ));
        self.proc_alive = true;
        self.manual_stop_kept = false;
        self.identity_unknown = false;
        self.unknown_record = None;
        self.stop_failed = false;
        self.autostart_pending = false;
        self.probe.feed(ProbeOutcome::TcpOpen);
        if let Err(e) = self.persist_running() {
            // 新进程已经真实启动，但身份没写进数据目录：不能放任它无记录活着。
            let msg = format!("写入进程状态失败：{e}");
            self.log_line(&format!("[服务] 启动后{msg}，立即回收新进程"));
            match self.kill_process_mode() {
                Ok(()) => {
                    // 已确认回收，交给 poll 按启动失败有界重试。
                    return Err(io::Error::new(io::ErrorKind::Other, msg));
                }
                Err(kill_err) => {
                    // 回收也失败：保留身份/句柄，标记失败且绝不安排自动重试。
                    self.user_stopped = true;
                    self.stop_failed = true;
                    self.phase = Phase::Failed;
                    self.reason = Some(format!(
                        "{msg}；且回收新进程失败：{kill_err}（已保留进程身份，不会重复启动）"
                    ));
                    self.probe.force_down("进程状态持久化失败");
                    self.log_line(&format!(
                        "[服务] {msg}；且回收新进程失败：{kill_err}（保留进程身份）"
                    ));
                    return Err(io::Error::new(io::ErrorKind::Other, msg));
                }
            }
        }
        Ok(pid)
    }

    /// 落盘当前运行进程身份（只在 set_id 后、数据目录内；不含任何参数）。
    fn persist_running(&mut self) -> io::Result<()> {
        let (Some(path), Some(rec)) = (self.proc_state_path.clone(), self.proc_identity.clone())
        else {
            return Ok(());
        };
        process::save(&path, &rec)
    }

    /// 落盘手动停止标记（不含进程身份/参数），让管理器重启后仍保持停止。
    fn persist_manual_stop(&mut self) -> Result<(), String> {
        let Some(path) = self.proc_state_path.clone() else {
            return Ok(());
        };
        let rec = process::ProcessRecord::manual_stop(self.log_key.clone());
        process::save(&path, &rec).map_err(|e| e.to_string())
    }

    fn remove_persisted_file(&mut self) {
        let Some(path) = self.proc_state_path.clone() else {
            return;
        };
        if let Err(e) = process::remove(&path) {
            self.log_line(&format!("[看护] 清理进程状态文件失败：{e}"));
        }
    }

    /// 日志超上限就标记 + 写 app.log（只报一次；文件变小/轮转后自动清）。
    fn check_log_overflow(&mut self) {
        let due = self
            .log_check_at
            .map(|t| t.elapsed() >= LOG_CHECK_EVERY)
            .unwrap_or(true);
        if !due {
            return;
        }
        self.log_check_at = Some(Instant::now());
        if check_log_overflow(&self.log_path) {
            if !self.log_overflowed {
                self.log_overflowed = true;
                self.reporter.report(
                    LogLevel::Warn,
                    TAG_SERVICE,
                    &format!(
                        "服务「{}」的日志超过 5MB：界面会提示「重启服务并轮转日志」",
                        self.spec.name
                    ),
                );
            }
        } else if self.log_overflowed {
            self.log_overflowed = false; // 用户手动删了或轮转过了
        }
    }

    /// 端口通了：失败计数、退避、上次原因全部清零。
    fn note_healthy(&mut self) {
        self.fail_streak = 0;
        self.backoff = BACKOFF_BASE;
        self.reason = None;
        self.last_failure = None;
        self.hang_handled = false;
    }

    /// 连续 3 次探不到端口、且**进程还活着**才记一次「端口不通」（D2 的 `hung`）。
    /// 没进程的时候（自己退过或根本没启动）不记失败：退出那条已经记过 `exited` 了。
    fn note_probe_failure(&mut self) {
        // 还在启动宽限期内：端口没通是正常的（应用可能还在加载），不算失败，
        // 免得慢启动时卡片上挂一行假的「上次失败」。
        let past_grace = self
            .started_at
            .map(|t| t.elapsed() >= STARTUP_GRACE)
            .unwrap_or(false);
        if self.child.is_some() && self.probe.is_down() && past_grace {
            self.note_failure_text(ReasonCode::Hung, "进程存活但连续 3 次未探测到端口".into());
        }
    }

    fn note_failure_text(&mut self, code: ReasonCode, reason: String) {
        self.last_failure = Some(ServiceFailure {
            ts_ms: now_wall_ms(),
            code,
            reason,
        });
    }

    /// 连续失败到上限：停下报信（不再自动重试）。
    fn give_up_service(&mut self, reason: &str) {
        self.phase = Phase::Failed;
        self.reason = Some(reason.to_string());
        self.retry_at = None;
        self.note_failure_text(
            ReasonCode::CrashLoop,
            "连续失败，已停止自动重试；点击启动可再试一次".into(),
        );
        self.log_line("[看护] 连续失败，已停止自动重试（点击启动可再试一次）");
        self.reporter.report(
            LogLevel::Warn,
            TAG_SERVICE,
            &format!("服务「{}」连续失败，已停止自动重试", self.spec.name),
        );
    }

    fn spawn(&mut self) -> io::Result<u32> {
        let spec = self
            .spec
            .launch
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::Other, "这台服务未配置启动方式"))?;
        if spec.exe.trim().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::Other,
                "这台服务未填写启动程序",
            ));
        }

        let (program, args) = build_command(spec);
        // 服务日志封顶的唯一安全窗口：此刻没有子进程持有文件句柄，轮转才真的有效。
        // （运行中改名，旧写句柄还指着同一个文件对象；截断则形成稀疏空洞文件——都不能做。）
        let _ = rotate_if_needed(&self.log_path, SERVICE_LOG_MAX_BYTES, SERVICE_LOG_BACKUPS);
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path)?;

        let mut cmd = Command::new(&program);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone()?))
            .stderr(Stdio::from(log))
            .creation_flags(CREATE_NO_WINDOW);
        if let Some(dir) = spec.workdir.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
            cmd.current_dir(dir);
        }

        // 先建好保活作业对象再启动进程：作业创建失败就直接返回，不启动、不泄漏子进程。
        // （放进保活作业后，应用退出/崩溃不会连带结束本机服务；显式停止时靠
        //   job.terminate() 结束整棵树，含 .bat/.ps1 的子孙进程。）
        let job = Job::new_keep_alive()?;

        let child = cmd
            .spawn()
            .map_err(|e| io::Error::new(e.kind(), format!("启动 {program} 失败：{e}")))?;

        if let Err(e) = job.assign_process(child.as_raw_handle()) {
            self.reporter.report(
                LogLevel::Warn,
                TAG_SERVICE,
                &format!(
                    "服务「{}」加入保活作业失败：停止时可能无法彻底清理（{e}）",
                    self.spec.name
                ),
            );
        }

        let pid = child.id();
        self.started_at = Some(Instant::now());
        self.phase = Phase::Starting;
        self.claim_deadline = None;
        self.hang_handled = false;
        self.reason = None;
        // 刚才在 spawn 前轮转过：文件已经从头开始，超限标记清掉。
        self.log_overflowed = false;
        self.log_check_at = None;
        self.child = Some(child);
        self.job = Some(job);
        Ok(pid)
    }

    /// 假死处理：进程活着但端口一直不通（连续 3 次探测失败 + 过了启动宽限期）。
    /// - 勾了看护：算一次失败，先停掉它再按退避重启；失败到上限就停下报信。
    /// - 没勾看护：只报警（写 reason + 日志），不自动动它。
    fn handle_hang(&mut self) {
        self.fail_streak += 1;
        let secs = self.started_at.map(|t| t.elapsed().as_secs()).unwrap_or(0);
        self.log_line(&format!(
            "[看护] 进程存活但端口持续不通（无响应，已 {} 秒），连续第 {} 次",
            secs, self.fail_streak
        ));
        self.note_failure_text(
            ReasonCode::Hung,
            "进程存活但端口不通（无响应）".into(),
        );

        if self.spec.watch && !self.user_stopped {
            self.kill_child();
            if self.fail_streak >= MAX_FAILS {
                self.give_up_service("连续无响应，已停止自动重试（点击启动可再试一次）");
            } else {
                let wait = self.backoff;
                self.retry_at = Some(Instant::now() + wait);
                self.phase = Phase::Starting;
                self.log_line(&format!("[看护] 无响应，先停止该进程，{} 秒后重新启动", wait.as_secs()));
                self.backoff = std::cmp::min(self.backoff * 2, BACKOFF_MAX);
            }
        } else {
            // 看护没开：报警，但不自动动用户/我们起的进程
            self.phase = Phase::NotListening;
            self.reason = Some("进程存活但端口不通（无响应）；未开启看护，可点击启动重试".into());
        }
    }

    /// 只结束我们自己启动的那个进程树。
    ///
    /// 先 `job.terminate()` 把作业内整棵树（包装脚本的子孙进程也在内）结束，
    /// 再 `child.kill + wait` 兜底（作业分配失败或刚退出的情况）。
    fn kill_child(&mut self) {
        if let Some(job) = self.job.take() {
            job.terminate();
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn log_line(&self, text: &str) {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path)
        {
            // 程序自己写的行带 `[<epoch-ms>] ` 前缀（D0 第 14 条 / D2 §5.4）；
            // 服务进程原文由 Stdio 直接写文件，一个字节都不动。
            let _ = writeln!(f, "{}{text}", crate::log::epoch_prefix());
        }
    }
}

impl Drop for LocalRunner {
    fn drop(&mut self) {
        // 应用退出/重启不杀本机服务（保活）：只释放句柄，进程继续跑。
        // 显式停止（stop_now）/删除服务（guardian 先 stop）走 kill_child()。
    }
}

/// 服务日志是不是超了上限（抽成纯函数方便单测）。
fn check_log_overflow(path: &Path) -> bool {
    size_of(path) > SERVICE_LOG_MAX_BYTES
}

/// 按文件类型决定怎么启动：.bat/.cmd 走 cmd，.ps1 走 powershell，.sh 走 bash。
fn build_command(spec: &LaunchSpec) -> (String, Vec<String>) {
    let exe = spec.exe.trim().to_string();
    let args = split_args(&spec.args);
    let lower = exe.to_ascii_lowercase();

    if lower.ends_with(".bat") || lower.ends_with(".cmd") {
        let mut all = vec!["/C".to_string(), exe];
        all.extend(args);
        ("cmd.exe".to_string(), all)
    } else if lower.ends_with(".ps1") {
        let mut all = vec![
            "-NoProfile".to_string(),
            "-ExecutionPolicy".to_string(),
            "Bypass".to_string(),
            "-File".to_string(),
            exe,
        ];
        all.extend(args);
        ("powershell.exe".to_string(), all)
    } else if lower.ends_with(".sh") {
        let mut all = vec![exe];
        all.extend(args);
        (bash_path(), all)
    } else {
        (exe, args)
    }
}

/// 给人看的「实际会执行的命令行」预览：走和启动完全一样的分支（.bat/.cmd → cmd /C、
/// .ps1 → powershell、.sh → bash、其余直接执行），参数按 MSVCRT 规则引号化。
///
/// **仅供显示**：这里返回的字符串不参与启动，真正启动仍走 `build_command` + `Command`。
pub fn preview_launch(exe: &str, args: &str) -> String {
    let spec = LaunchSpec {
        exe: exe.trim().to_string(),
        args: args.to_string(),
        workdir: None,
    };
    let (program, argv) = build_command(&spec);
    let mut parts = vec![quote_arg(&program)];
    parts.extend(argv.iter().map(|arg| quote_arg(arg)));
    parts.join(" ")
}

/// Git Bash 的位置（找不到就让系统自己找 bash）。
fn bash_path() -> String {
    for p in [
        r"C:\Program Files\Git\bin\bash.exe",
        r"C:\Program Files (x86)\Git\bin\bash.exe",
    ] {
        if Path::new(p).exists() {
            return p.to_string();
        }
    }
    "bash".to_string()
}

/// 把一行参数拆成数组：按 MSVCRT（CommandLineToArgvW / VC++ 启动代码）的规则解析。
///
/// 覆盖：双引号包空格、空参数 `""`、反斜杠转义 `\"`、尾部反斜杠、连续引号、中文路径。
/// 引号里的空白不当分隔符；只有空格和制表符算分隔符（和 MSVCRT 一致）。
pub fn split_args(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        // 参数之间的空白
        while i < chars.len() && (chars[i] == ' ' || chars[i] == '\t') {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }

        let mut current = String::new();
        let mut in_quotes = false;
        while i < chars.len() {
            let ch = chars[i];
            if ch == '\\' {
                // 数连续反斜杠，看后面是不是引号
                let mut backslashes = 0usize;
                while i < chars.len() && chars[i] == '\\' {
                    backslashes += 1;
                    i += 1;
                }
                if i < chars.len() && chars[i] == '"' {
                    for _ in 0..backslashes / 2 {
                        current.push('\\');
                    }
                    if backslashes % 2 == 1 {
                        // 奇数个反斜杠 + 引号 = 字面引号
                        current.push('"');
                    } else {
                        in_quotes = !in_quotes;
                    }
                    i += 1;
                } else {
                    for _ in 0..backslashes {
                        current.push('\\');
                    }
                }
            } else if ch == '"' {
                if in_quotes && i + 1 < chars.len() && chars[i + 1] == '"' {
                    // 引号里的连续两个引号 = 一个字面引号
                    current.push('"');
                    i += 2;
                } else {
                    in_quotes = !in_quotes;
                    i += 1;
                }
            } else if (ch == ' ' || ch == '\t') && !in_quotes {
                break;
            } else {
                current.push(ch);
                i += 1;
            }
        }
        out.push(current);
    }
    out
}

/// 把参数数组按 MSVCRT 规则拼回一行（`split_args` 的逆运算），空格分隔。
pub fn quote_args(args: &[String]) -> String {
    args.iter()
        .map(|arg| quote_arg(arg))
        .collect::<Vec<_>>()
        .join(" ")
}

/// 单个参数引号化：只在必要时加引号，按 MSVCRT 规则转义反斜杠/引号，
/// 保证再经 [`split_args`] 解析能还原。
fn quote_arg(arg: &str) -> String {
    let needs_quotes = arg.is_empty()
        || arg
            .chars()
            .any(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '"'));
    if !needs_quotes {
        return arg.to_string();
    }

    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..backslashes * 2 + 1 {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    // 结尾的反斜杠要加倍，否则会把“收尾引号”转义掉
    for _ in 0..backslashes * 2 {
        out.push('\\');
    }
    out.push('"');
    out
}

/// runner 日志文件路径：key 用服务 id（没传就用本机端口兜底）。
/// 跟服务名无关，所以改名不换日志文件。
fn log_path_for(log_dir: &Path, key: &str) -> PathBuf {
    log_dir.join(format!("service-{}.log", safe_name(key)))
}

fn safe_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::NullReporter;
    use crate::probe::{ProbeOutcome, PROBE_FAILS_BEFORE_DOWN};

    fn null_reporter() -> Arc<dyn Reporter> {
        Arc::new(NullReporter)
    }

    /// 喂 n 次探测失败（模拟连续 3 次探不到端口）。
    fn feed_down(probe: &ProbeSlot, n: u32) {
        for i in 0..n {
            probe.feed(ProbeOutcome::Down {
                error: format!("第 {} 次", i + 1),
            });
        }
    }

    #[test]
    fn args_split_respects_quotes() {
        assert_eq!(
            split_args(r#"--port 8188 --dir "D:\my app\data""#),
            vec!["--port", "8188", "--dir", r"D:\my app\data"]
        );
        assert_eq!(split_args(""), Vec::<String>::new());
        assert_eq!(split_args("a  b"), vec!["a", "b"]);
    }

    #[test]
    fn args_split_msvcrt_edge_cases() {
        // 空参数
        assert_eq!(split_args(r#"--name """#), vec!["--name", ""]);
        // 内嵌引号（反斜杠转义）
        assert_eq!(split_args(r#"a\"b"#), vec!["a\"b"]);
        // 尾部反斜杠路径（偶数个反斜杠 + 收尾引号）
        assert_eq!(split_args(r#""D:\a b\\""#), vec![r"D:\a b\"]);
        // 中文路径（空格在引号里）
        assert_eq!(
            split_args(r#"--dir "C:\中文 目录\x.txt""#),
            vec!["--dir", r"C:\中文 目录\x.txt"]
        );
        // 纯空格 = 没有参数
        assert_eq!(split_args("   "), Vec::<String>::new());
        assert_eq!(split_args(" \t "), Vec::<String>::new());
        // 未闭合的引号：宽松处理，不报错
        assert_eq!(split_args(r#"unclosed "quote here"#), vec!["unclosed", "quote here"]);
        // 引号内的连续两个引号 = 字面引号
        assert_eq!(split_args(r#""a""b""#), vec!["a\"b"]);
    }

    #[test]
    fn args_quote_round_trips() {
        let cases: Vec<Vec<&str>> = vec![
            vec!["--port", "8188", "--dir", r"D:\my app\data"],
            vec!["--name", ""],
            vec!["a\"b"],
            vec![r"D:\a b\"],
            vec![r"C:\中文 目录\x.txt"],
            vec!["a\"b\\c\"", "--x", "y\\"],
            vec!["plain"],
            vec!["two words", "\ttab\t"],
        ];
        for case in cases {
            let owned: Vec<String> = case.iter().map(|s| s.to_string()).collect();
            let line = quote_args(&owned);
            assert_eq!(split_args(&line), owned, "line={line:?}");
        }
    }

    #[test]
    fn preview_launch_shows_effective_command() {
        assert_eq!(
            preview_launch(r"D:\x\start.bat", "--fast"),
            r"cmd.exe /C D:\x\start.bat --fast"
        );
        assert_eq!(
            preview_launch(r"D:\x\run.ps1", ""),
            r"powershell.exe -NoProfile -ExecutionPolicy Bypass -File D:\x\run.ps1"
        );
        assert_eq!(
            preview_launch(r"D:\my app\comfy.exe", r#"--port 8188 --dir "D:\my app\data""#),
            r#""D:\my app\comfy.exe" --port 8188 --dir "D:\my app\data""#
        );
        let sh = preview_launch(r"D:\x\run.sh", "--fast");
        assert!(sh.ends_with(r"run.sh --fast"), "sh={sh}");
        assert!(sh.contains("bash"), "sh={sh}");
    }

    #[test]
    fn handwritten_legacy_dir_arg_keeps_trailing_literal_quote() {
        // 手写老配置 `--dir "D:\data\"`：尾随反斜杠把收尾引号转义成字面引号，
        // 解析结果末尾是字面引号而不是目录分隔符——这是既有语义，用测试锁住。
        assert_eq!(
            split_args(r#"--dir "D:\data\""#),
            vec!["--dir", r#"D:\data""#]
        );
        // 规范写法（quote_args 生成）再经 split_args 必须还原成 D:\data\，往返一致。
        let args = vec![r"D:\data\".to_string()];
        let canonical = quote_args(&args);
        assert_eq!(split_args(&canonical), args, "canonical={canonical:?}");
        // 带空格的路径：quote_args 会把尾部反斜杠加倍保住收尾引号
        let spaced = vec![r"D:\my data\".to_string()];
        let canonical = quote_args(&spaced);
        assert_eq!(canonical, r#""D:\my data\\""#);
        assert_eq!(split_args(&canonical), spaced);
    }

    #[test]
    fn command_by_file_type() {
        let bat = LaunchSpec {
            exe: r"D:\x\start.bat".into(),
            args: "--fast".into(),
            workdir: None,
        };
        let (p, a) = build_command(&bat);
        assert_eq!(p, "cmd.exe");
        assert_eq!(a, vec!["/C", r"D:\x\start.bat", "--fast"]);

        let exe = LaunchSpec {
            exe: r"D:\x\comfy.exe".into(),
            args: String::new(),
            workdir: None,
        };
        let (p, a) = build_command(&exe);
        assert_eq!(p, r"D:\x\comfy.exe");
        assert!(a.is_empty());
    }

    #[test]
    fn status_words_are_ui_friendly() {
        let spec = LocalSpec {
            name: "t".into(),
            local_port: 1,
            probe_kind: ProbeKind::Tcp,
            launch: None,
            watch: false,
        };
        let mut r = LocalRunner::new(spec, &std::env::temp_dir(), null_reporter());
        assert_eq!(r.status_word(), "stopped");
        r.user_stopped = false;
        r.phase = Phase::Running;
        r.probe.feed(ProbeOutcome::TcpOpen);
        assert_eq!(r.status_word(), "running");
        feed_down(&r.probe, PROBE_FAILS_BEFORE_DOWN);
        r.started_at = Some(Instant::now());
        assert_eq!(r.status_word(), "starting");
        r.started_at = Some(Instant::now() - STARTUP_GRACE - Duration::from_secs(1));
        assert_eq!(r.status_word(), "not_listening");
        r.phase = Phase::Failed;
        assert_eq!(r.status_word(), "failed");
    }

    #[test]
    fn claim_recognizes_existing_listener() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let spec = LocalSpec {
            name: "claim".into(),
            local_port: port,
            probe_kind: ProbeKind::Tcp,
            launch: Some(LaunchSpec {
                exe: r"D:\x\start.bat".into(),
                args: String::new(),
                workdir: None,
            }),
            watch: true,
        };
        let mut r = LocalRunner::new(spec, &std::env::temp_dir(), null_reporter());

        assert!(r.claim_if_listening(), "端口在监听时应该认领");
        assert_eq!(r.status_word(), "running");
        assert!(r.pid().is_none(), "认领的进程不是本会话自己起的");
        assert!(!r.user_stopped, "认领后看护必须继续生效");

        // 认领后 poll 不能再拉一个进程（launch 是假路径，真拉会起进程/失败）
        r.poll();
        assert!(r.pid().is_none(), "认领后绝不能重复启动");
    }

    #[test]
    fn claim_reports_false_when_port_free() {
        let probe = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let spec = LocalSpec {
            name: "claim-none".into(),
            local_port: port,
            probe_kind: ProbeKind::Tcp,
            launch: Some(LaunchSpec {
                exe: "x.exe".into(),
                args: String::new(),
                workdir: None,
            }),
            watch: true,
        };
        let mut r = LocalRunner::new(spec, &std::env::temp_dir(), null_reporter());

        assert!(!r.claim_if_listening());
        assert_eq!(r.status_word(), "stopped");
        assert!(r.user_stopped, "没认领时保持“用户没启动过”的状态");
    }

    /// 测试用的“长时间不退出”的假进程。
    fn dummy_child() -> Child {
        Command::new("cmd.exe")
            .args(["/C", "ping", "-n", "20", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .expect("起测试进程")
    }

    fn free_port() -> u16 {
        let probe = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        port
    }

    fn launchable(port: u16, watch: bool) -> LocalSpec {
        LocalSpec {
            name: "t".into(),
            local_port: port,
            probe_kind: ProbeKind::Tcp,
            launch: Some(LaunchSpec {
                exe: "x.exe".into(),
                args: String::new(),
                workdir: None,
            }),
            watch,
        }
    }

    #[test]
    fn claim_window_waits_for_starting_service() {
        let port = free_port();
        // 测试里不跑探测线程，手动喂结果
        let slot = ProbeSlot::new();
        let mut r = LocalRunner::new_with_probe(
            launchable(port, true),
            &std::env::temp_dir(),
            null_reporter(),
            Arc::clone(&slot),
        );
        assert!(!r.claim_if_listening(), "端口没在听，第一次认不到");
        assert!(r.claim_deadline.is_some(), "要开认领窗口接着等");

        // 服务启动完了，端口通了：窗口内下一次 poll 应该认领，而不是再拉一个
        slot.feed(ProbeOutcome::TcpOpen);
        r.poll();
        assert!(r.pid().is_none(), "认领后不能重复启动");
        assert!(r.listening());
        assert_eq!(r.status_word(), "running");
    }

    #[test]
    fn autostart_waits_out_claim_window() {
        let port = free_port();
        let slot = ProbeSlot::new();
        let mut r = LocalRunner::new_with_probe(
            launchable(port, true),
            &std::env::temp_dir(),
            null_reporter(),
            Arc::clone(&slot),
        );
        assert!(!r.claim_if_listening());
        r.start_for_autostart();
        assert!(r.claim_deadline.is_some(), "autostart 不能把认领窗口清掉");
        r.poll();
        assert_eq!(r.fail_streak, 0, "认领窗口里不能抢跑启动（假 exe 也不许被执行）");
        assert!(r.pid().is_none());

        // 窗口过了才走正常启动逻辑（假 exe 会启动失败，算一次失败）
        r.claim_deadline = Some(Instant::now() - Duration::from_millis(1));
        r.poll();
        assert_eq!(r.fail_streak, 1, "窗口结束后要正常尝试启动");
        assert_eq!(
            r.last_failure().map(|f| f.code),
            Some(ReasonCode::StartFail)
        );
    }

    #[test]
    fn hang_requires_three_fails() {
        let port = free_port();
        let slot = ProbeSlot::new();
        let mut r = LocalRunner::new_with_probe(
            launchable(port, true),
            &std::env::temp_dir(),
            null_reporter(),
            Arc::clone(&slot),
        );
        r.user_stopped = false;
        r.phase = Phase::Starting;
        r.child = Some(dummy_child());
        r.started_at = Some(Instant::now() - STARTUP_GRACE - Duration::from_secs(1));

        // 只失败 1、2 次：不能当假死，更不能杀进程
        feed_down(&slot, 1);
        r.poll();
        assert_eq!(r.fail_streak, 0, "1 次失败还不算无响应");
        assert!(r.pid().is_some(), "防抖期间不能杀进程");
        feed_down(&slot, 1); // 累计 2 次
        r.poll();
        assert_eq!(r.fail_streak, 0, "2 次失败还不算无响应");
        assert!(r.pid().is_some());

        // 第 3 次：判假死，看护先停掉它再安排重启
        feed_down(&slot, 1); // 累计 3 次
        r.poll();
        assert_eq!(r.fail_streak, 1, "无响应要算一次失败");
        assert!(r.pid().is_none(), "看护应该先停掉无响应的进程");
        assert!(r.retry_at.is_some(), "看护应该安排重启");
        assert!(matches!(r.phase, Phase::Starting));
        assert_eq!(
            r.last_failure().map(|f| f.code),
            Some(ReasonCode::Hung)
        );
    }

    #[test]
    fn hang_without_watch_only_alarms() {
        let port = free_port();
        let slot = ProbeSlot::new();
        let mut r = LocalRunner::new_with_probe(
            launchable(port, false),
            &std::env::temp_dir(),
            null_reporter(),
            Arc::clone(&slot),
        );
        r.user_stopped = false;
        r.phase = Phase::Starting;
        r.child = Some(dummy_child());
        r.started_at = Some(Instant::now() - STARTUP_GRACE - Duration::from_secs(1));

        feed_down(&slot, 3);
        r.poll();
        assert_eq!(r.fail_streak, 1, "无响应要算一次失败");
        assert!(r.pid().is_some(), "没勾看护不能自动杀它");
        assert_eq!(r.status_word(), "not_listening");
        assert!(r.reason().unwrap().contains("无响应"), "至少要有报警");
        r.kill_child(); // 清理测试进程
    }

    #[test]
    fn probe_down_recorded_after_debounce() {
        let port = free_port();
        let slot = ProbeSlot::new();
        let mut r = LocalRunner::new_with_probe(
            launchable(port, true),
            &std::env::temp_dir(),
            null_reporter(),
            Arc::clone(&slot),
        );
        r.user_stopped = false;
        r.phase = Phase::Starting;
        r.child = Some(dummy_child());
        r.started_at = Some(Instant::now() - STARTUP_GRACE - Duration::from_secs(1));

        feed_down(&slot, 2);
        r.poll();
        assert!(r.last_failure().is_none(), "不到 3 次不记失败");

        feed_down(&slot, 1); // 累计 3 次
        r.poll();
        assert_eq!(
            r.last_failure().map(|f| f.code),
            Some(ReasonCode::Hung)
        );
        r.kill_child();
    }

    /// 慢启动回归：启动 20 秒、端口还没通、开着看护——
    /// 还在 2 分钟宽限期内，不许杀进程、不许安排重启、不许记假失败。
    #[test]
    fn slow_start_within_grace_is_not_hung() {
        let port = free_port();
        let slot = ProbeSlot::new();
        let mut r = LocalRunner::new_with_probe(
            launchable(port, true),
            &std::env::temp_dir(),
            null_reporter(),
            Arc::clone(&slot),
        );
        r.user_stopped = false;
        r.phase = Phase::Starting;
        r.child = Some(dummy_child());
        r.started_at = Some(Instant::now() - Duration::from_secs(20));

        feed_down(&slot, 3); // 连续 3 次探不到端口（宽限期内）
        r.poll();

        assert!(r.pid().is_some(), "宽限期内不能杀进程");
        assert!(r.retry_at.is_none(), "宽限期内不该安排重启");
        assert_eq!(r.fail_streak, 0, "宽限期内不算失败");
        assert!(r.last_failure().is_none(), "宽限期内不记假失败");
        assert_eq!(r.status_word(), "starting", "界面应显示「启动中」");
        r.kill_child(); // 清理测试进程
    }

    #[test]
    fn healthy_clears_last_failure() {
        let port = free_port();
        let slot = ProbeSlot::new();
        let mut r = LocalRunner::new_with_probe(
            launchable(port, false),
            &std::env::temp_dir(),
            null_reporter(),
            Arc::clone(&slot),
        );
        r.note_failure_text(ReasonCode::Exited, "程序退出了".into());
        assert!(r.last_failure().is_some());

        slot.feed(ProbeOutcome::TcpOpen);
        r.poll();
        assert!(r.last_failure().is_none(), "端口通了要清掉上次失败");
        assert!(r.listening());
    }

    #[test]
    fn stop_now_marks_user_stopped_without_failure() {
        let port = free_port();
        let mut r = LocalRunner::new(launchable(port, true), &std::env::temp_dir(), null_reporter());
        r.start_now();
        r.stop_now();
        assert!(r.is_user_stopped());
        assert!(
            r.last_failure().is_none(),
            "用户主动停不是失败，不发原因码也不记 lastFailure"
        );
        assert_eq!(r.status_word(), "stopped");
    }

    #[test]
    fn overflow_flag_set_once() {
        let dir = std::env::temp_dir().join(format!("sx-svc-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // 纯函数：临时文件超限 → true
        let path = dir.join("service-x.log");
        assert!(!check_log_overflow(&path), "文件不存在不算超限");
        std::fs::write(&path, vec![b'a'; (SERVICE_LOG_MAX_BYTES + 1) as usize]).unwrap();
        assert!(check_log_overflow(&path), "超上限要报 true");

        // runner 侧：只置位一次，第二次不重复上报
        let port = free_port();
        let mut r = LocalRunner::new(launchable(port, false), &dir, null_reporter());
        r.set_id("x");
        assert_eq!(r.log_path(), path);
        r.log_check_at = None;
        r.check_log_overflow();
        assert!(r.log_overflowed(), "超限后要置位");
        // 第二次调用（内部靠标志去重，不会重复写 app.log）
        r.log_check_at = None;
        r.check_log_overflow();
        assert!(r.log_overflowed());

        // 文件变小（轮转/手删）后自动清
        std::fs::write(r.log_path(), b"small").unwrap();
        r.log_check_at = None;
        r.check_log_overflow();
        assert!(!r.log_overflowed(), "文件小了要自动清标记");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn restart_and_rotate_needs_launch_spec() {
        let port = free_port();
        let mut spec = launchable(port, true);
        spec.launch = None; // 只监控的服务没有「重启」可言
        let mut r = LocalRunner::new(spec, &std::env::temp_dir(), null_reporter());
        r.restart_and_rotate();
        assert!(matches!(r.phase(), Phase::Stopped));
        assert!(r.pid().is_none());
    }

    #[test]
    fn set_spec_swaps_probe_on_port_change() {
        let a = free_port();
        let b = free_port();
        let slot = ProbeSlot::new();
        let mut r = LocalRunner::new_with_probe(
            launchable(a, true),
            &std::env::temp_dir(),
            null_reporter(),
            Arc::clone(&slot),
        );
        let mut next = r.spec().clone();
        next.local_port = b;
        next.probe_kind = ProbeKind::Http;
        r.set_spec(next);
        assert!(!std::ptr::eq(r.probe(), slot.as_ref()), "换端口要换探测槽");

        // 旧槽的探测结果不能影响新端口
        slot.feed(ProbeOutcome::TcpOpen);
        assert!(!r.probe().alive());
        assert_eq!(r.probe().fail_streak(), 0);
    }

    #[test]
    fn log_path_does_not_follow_rename() {
        let mut spec = launchable(65531, false);
        spec.launch = None;
        spec.name = "旧名字".into();
        let mut r = LocalRunner::new(spec, &std::env::temp_dir(), null_reporter());
        let before = r.log_path().to_path_buf();

        let mut renamed = r.spec().clone();
        renamed.name = "新名字".into();
        r.set_spec(renamed);
        assert_eq!(r.log_path(), before, "改名不能换日志文件");

        r.set_id("svc-abc123");
        let id_path = r.log_path().to_path_buf();
        assert!(
            id_path.ends_with("service-svc-abc123.log"),
            "有服务 id 时日志名用 id：{id_path:?}"
        );
        let mut renamed2 = r.spec().clone();
        renamed2.name = "又改名".into();
        r.set_spec(renamed2);
        assert_eq!(r.log_path(), id_path, "按 id 命名后改名同样不换文件");
    }

    #[test]
    fn log_line_gets_epoch_prefix() {
        let dir = std::env::temp_dir().join(format!("sx-epoch-svc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut r = LocalRunner::new_with_probe(
            launchable(free_port(), false),
            &dir,
            null_reporter(),
            ProbeSlot::new(),
        );
        r.set_id("epoch-test");
        r.log_line("[服务] 测试一行");

        // 落盘格式必须是 `[<epoch-ms>] ` + 原行，正文一个字节不改。
        let text = std::fs::read_to_string(r.log_path()).unwrap();
        let line = text.lines().next().expect("应该有日志行");
        let close = line.find("] ").expect("前缀要有 `] ` 收尾");
        let digits = &line[1..close];
        assert!(!digits.is_empty(), "前缀要有数字：{line:?}");
        assert!(
            digits.bytes().all(|b| b.is_ascii_digit()),
            "前缀应该是 epoch 毫秒：{line:?}"
        );
        let ts: i64 = digits.parse().expect("前缀要能解析成整数");
        assert!(ts > 1_500_000_000_000, "epoch 毫秒看着不对：{line:?}");
        assert_eq!(&line[close + 2..], "[服务] 测试一行", "正文不能被改：{line:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---------- 进程模式（不监听端口的常驻程序）回归 ----------

    fn proc_tmp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "sx-localservice-{}-{}-{}",
            tag,
            std::process::id(),
            nanos
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建测试临时目录");
        dir
    }

    fn process_spec(exe: &str, args: &str, watch: bool) -> LocalSpec {
        LocalSpec {
            name: "进程模式测试".into(),
            local_port: 0,
            probe_kind: ProbeKind::Tcp,
            launch: Some(LaunchSpec {
                exe: exe.into(),
                args: args.into(),
                workdir: None,
            }),
            watch,
        }
    }

    fn long_running_cmd() -> (&'static str, &'static str) {
        ("cmd.exe", "/C ping -n 60 127.0.0.1 >NUL")
    }

    /// 等待测试进程退出被 poll 发现（自带无害测试进程）。
    fn poll_until_exit(r: &mut LocalRunner, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while r.pid().is_some() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
            r.poll();
        }
        assert!(r.pid().is_none(), "测试进程应该已经退出并被发现");
    }

    #[test]
    fn process_mode_liveness_and_manual_stop() {
        let dir = proc_tmp_dir("proc-live");
        let id = "svc-proc-live";
        let (exe, args) = long_running_cmd();
        let slot = ProbeSlot::new();
        let mut r = LocalRunner::new_with_probe(
            process_spec(exe, args, true),
            &dir,
            null_reporter(),
            Arc::clone(&slot),
        );
        r.set_id(id);
        r.start_now();
        r.poll();
        let pid = r.pid().expect("进程应该已启动");
        assert!(r.listening(), "进程活着 listening() 要为真");
        r.poll();
        assert_eq!(r.status_word(), "running");
        assert!(r.probe().alive(), "探测槽也要反映进程存活");
        assert_eq!(r.probe().fail_streak(), 0);

        // 持久化只存身份，不泄露启动参数。
        let path = process::record_path(&dir, id);
        let text = std::fs::read_to_string(&path).expect("应该有进程状态文件");
        assert!(text.contains(&pid.to_string()));
        assert!(!text.contains("127.0.0.1"), "状态文件不能包含参数");
        assert!(!text.contains("ping"), "状态文件不能包含启动命令");
        match process::load(&path) {
            process::LoadResult::Record(rec) => {
                assert_eq!(rec.pid, Some(pid));
                assert!(rec.creation_time.unwrap_or(0) > 0);
                assert!(!rec.manual_stop);
                assert_eq!(rec.service_id, id);
            }
            _ => panic!("状态文件应该能读出运行记录"),
        }

        // 手动停止：进程结束、状态停止、看护不再拉起。
        r.stop_now();
        assert!(r.pid().is_none());
        assert!(!r.listening());
        assert!(matches!(r.phase(), Phase::Stopped));
        assert!(r.is_user_stopped());
        r.retry_at = Some(Instant::now());
        r.poll();
        assert!(r.pid().is_none(), "手动停止后不能反弹");
        match process::load(&path) {
            process::LoadResult::Record(rec) => {
                assert!(rec.manual_stop);
                assert!(rec.pid.is_none());
                assert!(rec.creation_time.is_none());
            }
            _ => panic!("应该留下手动停止标记"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn process_mode_unexpected_exit_retries_then_manual_stop_cancels() {
        let dir = proc_tmp_dir("proc-exit");
        let id = "svc-proc-exit";
        let mut r = LocalRunner::new_with_probe(
            process_spec("cmd.exe", "/C exit 7", true),
            &dir,
            null_reporter(),
            ProbeSlot::new(),
        );
        r.set_id(id);
        r.start_now();
        r.poll();
        assert!(r.pid().is_some(), "进程应该已启动");
        poll_until_exit(&mut r, Duration::from_secs(3));
        assert_eq!(r.fail_streak, 1, "意外退出要记一次失败");
        assert!(matches!(r.phase(), Phase::Starting));
        assert!(r.retry_at.is_some(), "开启看护时要安排重试");
        assert_eq!(r.last_failure().map(|f| f.code), Some(ReasonCode::Exited));
        assert!(
            !process::record_path(&dir, id).exists(),
            "进程退出后应清掉运行记录"
        );

        r.stop_now();
        assert!(matches!(r.phase(), Phase::Stopped));
        assert!(r.retry_at.is_none());
        r.retry_at = Some(Instant::now());
        r.poll();
        assert!(r.pid().is_none(), "手动停止要取消已经安排的重试");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn process_mode_crash_loop_is_bounded_until_stable() {
        let dir = proc_tmp_dir("proc-loop");
        let id = "svc-proc-loop";
        let mut r = LocalRunner::new_with_probe(
            process_spec("cmd.exe", "/C exit 1", true),
            &dir,
            null_reporter(),
            ProbeSlot::new(),
        );
        r.set_id(id);
        r.start_now();
        for i in 1..=MAX_FAILS {
            r.retry_at = Some(Instant::now());
            r.poll();
            assert!(r.pid().is_some(), "第 {i} 次应该能拉起测试进程");
            // 模拟已经跑了 10 秒：超过旧的 3 秒门槛，但没到稳定门槛，不能重置。
            r.started_at = Some(Instant::now() - Duration::from_secs(10));
            poll_until_exit(&mut r, Duration::from_secs(3));
            assert_eq!(r.fail_streak, i, "第 {i} 次退出后失败计数应为 {i}");
            if i < MAX_FAILS {
                assert!(matches!(r.phase(), Phase::Starting));
                assert!(r.retry_at.is_some());
            } else {
                assert!(matches!(r.phase(), Phase::Failed), "到上限要停下");
                assert!(r.retry_at.is_none(), "到上限不能再安排重试");
            }
        }
        r.retry_at = Some(Instant::now());
        r.poll();
        assert!(r.pid().is_none(), "停止重试后不能再拉起");

        // 稳定运行够久才重置失败计数与退避。
        let (exe, args) = long_running_cmd();
        let mut ok = LocalRunner::new_with_probe(
            process_spec(exe, args, true),
            &dir,
            null_reporter(),
            ProbeSlot::new(),
        );
        ok.set_id("svc-proc-stable");
        ok.start_now();
        ok.poll();
        ok.poll();
        assert!(ok.pid().is_some());
        ok.fail_streak = 3;
        ok.backoff = Duration::from_secs(16);
        ok.started_at = Some(Instant::now() - Duration::from_secs(10));
        ok.poll();
        assert_eq!(ok.fail_streak, 3, "跑 10 秒还不算稳定，不能马上重置");
        assert_eq!(ok.backoff, Duration::from_secs(16));
        ok.started_at = Some(Instant::now() - PROCESS_STABLE_UPTIME - Duration::from_secs(1));
        ok.poll();
        assert_eq!(ok.fail_streak, 0, "稳定运行后应重置失败计数");
        assert_eq!(ok.backoff, BACKOFF_BASE, "稳定运行后应重置退避");
        ok.stop_now();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn process_mode_restart_manager_recovers_without_duplicate_spawn() {
        let dir = proc_tmp_dir("proc-recover");
        let id = "svc-proc-recover";
        let (exe, args) = long_running_cmd();
        let spec = process_spec(exe, args, true);
        let mut first = LocalRunner::new_with_probe(
            spec.clone(),
            &dir,
            null_reporter(),
            ProbeSlot::new(),
        );
        first.set_id(id);
        first.start_now();
        first.poll();
        let pid = first.pid().expect("首个管理器应启动测试进程");
        first.poll();
        drop(first); // 模拟管理器退出：Drop 保留服务进程

        let mut second = LocalRunner::new_with_probe(
            spec,
            &dir,
            null_reporter(),
            ProbeSlot::new(),
        );
        second.set_id(id);
        assert_eq!(second.pid(), Some(pid), "重开管理器应按身份认领原进程");
        assert!(second.listening());
        assert!(matches!(second.phase(), Phase::Running));
        assert!(!second.is_user_stopped());
        assert!(second.claim_if_listening());
        second.start_for_autostart();
        second.poll();
        assert_eq!(second.pid(), Some(pid), "不能重复启动第二个进程");

        second.stop_now();
        assert!(second.pid().is_none());
        assert!(!second.listening());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn process_mode_pid_reuse_does_not_kill_or_adopt() {
        let dir = proc_tmp_dir("proc-mismatch");
        let id = "svc-proc-mismatch";
        let mut sleeper = Command::new("cmd.exe")
            .args(["/C", "ping", "-n", "60", "127.0.0.1", ">NUL"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .expect("起无害测试进程");
        let pid = sleeper.id();
        let created = process::creation_time_from_raw(sleeper.as_raw_handle())
            .expect("读测试进程创建时间");
        let path = process::record_path(&dir, id);
        process::save(
            &path,
            &process::ProcessRecord::running(id.into(), pid, created.wrapping_add(1)),
        )
        .expect("写模拟旧记录");

        let (exe, args) = long_running_cmd();
        let mut r = LocalRunner::new_with_probe(
            process_spec(exe, args, true),
            &dir,
            null_reporter(),
            ProbeSlot::new(),
        );
        r.set_id(id);
        assert!(r.pid().is_none(), "创建时间不符不能认领");
        assert!(!r.listening());
        assert!(matches!(r.phase(), Phase::Stopped));
        assert!(
            matches!(sleeper.try_wait(), Ok(None)),
            "绝不能结束不是自己的进程"
        );
        assert!(!path.exists(), "不匹配的旧记录应被清理");
        r.poll();
        assert!(r.pid().is_none(), "没启动过不能自己拉起");

        let _ = sleeper.kill();
        let _ = sleeper.wait();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn process_mode_manual_stop_persists_across_manager_restart() {
        let dir = proc_tmp_dir("proc-stopped");
        let id = "svc-proc-stopped";
        let (exe, args) = long_running_cmd();
        let spec = process_spec(exe, args, true);
        let mut first = LocalRunner::new_with_probe(
            spec.clone(),
            &dir,
            null_reporter(),
            ProbeSlot::new(),
        );
        first.set_id(id);
        first.start_now();
        first.poll();
        assert!(first.pid().is_some());
        first.stop_now();
        drop(first);

        let mut second = LocalRunner::new_with_probe(
            spec,
            &dir,
            null_reporter(),
            ProbeSlot::new(),
        );
        second.set_id(id);
        assert!(matches!(second.phase(), Phase::Stopped));
        assert!(second.is_user_stopped(), "手动停止记录要跨重启生效");
        assert!(second.pid().is_none());
        second.start_for_autostart();
        second.poll();
        assert!(
            second.pid().is_none(),
            "上次手动停止后，管理器重启的 autostart 不能拉起"
        );
        // 用户明确点启动后仍可重新开始。
        second.start_now();
        second.poll();
        assert!(second.pid().is_some(), "用户明确启动应能正常拉起");
        second.stop_now();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn process_mode_corrupt_state_blocks_autostart_and_explicit_start() {
        let dir = proc_tmp_dir("proc-corrupt");
        let id = "svc-proc-corrupt";
        let path = process::record_path(&dir, id);
        std::fs::write(&path, b"{ not json").expect("写坏记录");
        let (exe, args) = long_running_cmd();
        let mut r = LocalRunner::new_with_probe(
            process_spec(exe, args, true),
            &dir,
            null_reporter(),
            ProbeSlot::new(),
        );
        r.set_id(id);
        assert!(r.pid().is_none());
        assert!(matches!(r.phase(), Phase::Failed));
        assert!(r.reason().is_some());
        r.start_for_autostart();
        r.poll();
        assert!(r.pid().is_none(), "记录坏了宁停不乱拉");

        // 即使明确点启动也不能删记录硬拉，可能重复启动仍在跑的旧进程。
        r.start_now();
        r.poll();
        assert!(r.pid().is_none(), "损坏记录点启动也必须保守拒绝");
        assert!(matches!(r.phase(), Phase::Failed));
        assert!(r.reason().is_some());
        assert!(path.exists(), "损坏记录不能被删掉");
        assert_eq!(std::fs::read(&path).unwrap(), b"{ not json");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn process_mode_stop_failure_keeps_recovered_identity_and_no_retry() {
        let dir = proc_tmp_dir("proc-stop-fail-fixed");
        let id = "svc-proc-stop-fail-fixed";
        let (exe, args) = long_running_cmd();
        let spec = process_spec(exe, args, true);
        let mut first = LocalRunner::new_with_probe(
            spec.clone(),
            &dir,
            null_reporter(),
            ProbeSlot::new(),
        );
        first.set_id(id);
        first.start_now();
        first.poll();
        let pid = first.pid().expect("先启动测试进程");
        first.poll();
        drop(first);

        let mut second = LocalRunner::new_with_probe(
            spec,
            &dir,
            null_reporter(),
            ProbeSlot::new(),
        );
        second.set_id(id);
        assert_eq!(second.pid(), Some(pid), "恢复认领原进程");
        second.force_stop_failure = true;
        second.stop_now();

        // 结束失败：必须保留身份/句柄，状态 failed，不写 manual_stop，不安排重试。
        assert!(matches!(second.phase(), Phase::Failed));
        assert_eq!(second.status_word(), "failed");
        assert_eq!(second.pid(), Some(pid));
        assert!(second.proc_identity.is_some());
        assert!(!second.manual_stop_kept);
        assert!(second.retry_at.is_none());
        assert!(second.reason().is_some());
        match process::load(&process::record_path(&dir, id)) {
            process::LoadResult::Record(rec) => assert!(!rec.manual_stop),
            _ => panic!("失败时不应覆盖运行记录"),
        }
        second.retry_at = Some(Instant::now());
        second.poll();
        assert_eq!(second.pid(), Some(pid), "停止失败后绝不能新拉起");
        assert!(matches!(second.phase(), Phase::Failed));
        assert!(second.proc_identity.is_some());

        // 重试停止成功后才清身份、写 manual_stop。
        second.force_stop_failure = false;
        second.stop_now();
        assert!(matches!(second.phase(), Phase::Stopped));
        assert!(second.pid().is_none());
        assert!(second.proc_identity.is_none());
        match process::load(&process::record_path(&dir, id)) {
            process::LoadResult::Record(rec) => assert!(rec.manual_stop),
            _ => panic!("停止成功后应写 manual_stop"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn process_mode_stop_failure_keeps_spawned_child_identity() {
        let dir = proc_tmp_dir("proc-stop-fail-child");
        let id = "svc-proc-stop-fail-child";
        let (exe, args) = long_running_cmd();
        let mut r = LocalRunner::new_with_probe(
            process_spec(exe, args, true),
            &dir,
            null_reporter(),
            ProbeSlot::new(),
        );
        r.set_id(id);
        r.start_now();
        r.poll();
        let pid = r.pid().expect("自建测试进程");
        r.force_stop_failure = true;
        r.stop_now();
        assert!(matches!(r.phase(), Phase::Failed));
        assert_eq!(r.status_word(), "failed");
        assert_eq!(r.pid(), Some(pid));
        assert!(r.child.is_some());
        assert!(r.proc_identity.is_some());
        assert!(!r.manual_stop_kept);
        r.poll();
        assert_eq!(r.pid(), Some(pid), "失败后不能重新拉起");
        assert!(matches!(r.phase(), Phase::Failed));

        r.force_stop_failure = false;
        r.stop_now();
        assert!(r.pid().is_none());
        assert!(matches!(r.phase(), Phase::Stopped));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn process_mode_persist_running_failure_reclaims_new_process() {
        let dir = proc_tmp_dir("proc-persist-run");
        let id = "svc-proc-persist-run";
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, b"x").unwrap();
        let (exe, args) = long_running_cmd();
        let mut r = LocalRunner::new_with_probe(
            process_spec(exe, args, true),
            &dir,
            null_reporter(),
            ProbeSlot::new(),
        );
        r.set_id(id);
        // 让状态文件父路径是普通文件，写盘必定失败。
        r.proc_state_path = Some(blocker.join("process.json"));
        r.start_now();
        r.poll();
        assert!(r.pid().is_none(), "写盘失败的新进程必须被回收");
        assert!(!r.listening());
        assert!(r.proc_identity.is_none());
        assert!(r.reason().is_some());
        assert!(r
            .reason()
            .unwrap_or("")
            .contains("写入进程状态失败"));
        assert_eq!(r.fail_streak, 1, "回收成功后按一次启动失败有界重试");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn process_mode_manual_stop_persist_failure_is_not_success() {
        let dir = proc_tmp_dir("proc-persist-stop");
        let id = "svc-proc-persist-stop";
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, b"x").unwrap();
        let (exe, args) = long_running_cmd();
        let mut r = LocalRunner::new_with_probe(
            process_spec(exe, args, true),
            &dir,
            null_reporter(),
            ProbeSlot::new(),
        );
        r.set_id(id);
        r.start_now();
        r.poll();
        assert!(r.pid().is_some());
        r.proc_state_path = Some(blocker.join("process.json"));
        r.stop_now();
        assert!(r.pid().is_none(), "进程本身应已停止");
        assert!(matches!(r.phase(), Phase::Failed), "写盘失败不能报成功");
        assert_eq!(r.status_word(), "failed");
        assert!(r
            .reason()
            .unwrap_or("")
            .contains("写入手动停止状态失败"));
        assert!(r.manual_stop_kept, "本会话仍保持停止");
        r.retry_at = Some(Instant::now());
        r.poll();
        assert!(r.pid().is_none(), "写盘失败也不能反弹拉起");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn process_mode_start_now_rechecks_exited_process() {
        let dir = proc_tmp_dir("proc-start-recheck");
        let id = "svc-proc-start-recheck";
        let mut r = LocalRunner::new_with_probe(
            process_spec("cmd.exe", "/C exit 7", true),
            &dir,
            null_reporter(),
            ProbeSlot::new(),
        );
        r.set_id(id);
        r.start_now();
        r.poll();
        assert!(r.pid().is_some());
        // 等测试进程自然退出，但不 poll：模拟 proc_alive 还停留在 true。
        std::thread::sleep(Duration::from_millis(200));
        assert!(r.proc_alive);
        r.start_now();
        assert!(r.pid().is_none(), "点启动先重核并清理已退出的旧进程");
        assert!(matches!(r.phase(), Phase::Starting));
        assert!(r.retry_at.is_some());
        r.poll();
        assert!(r.pid().is_some(), "明确启动不能被已退出的旧状态吞掉");
        assert_eq!(r.fail_streak, 0);
        r.stop_now();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn process_mode_autostart_signal_resumes_once_after_unknown_verified_gone() {
        let dir = proc_tmp_dir("proc-autostart-pending");
        let id = "svc-proc-autostart-pending";
        let (exe, args) = long_running_cmd();
        let mut r = LocalRunner::new_with_probe(
            process_spec(exe, args, false),
            &dir,
            null_reporter(),
            ProbeSlot::new(),
        );
        r.set_id(id);
        r.identity_unknown = true;
        r.unknown_record = Some(process::ProcessRecord::running(id.into(), 0xFFFF_FFFE, 123));
        r.phase = Phase::Failed;
        r.user_stopped = false;
        r.start_for_autostart();
        assert!(r.autostart_pending, "身份未知时先记下未执行的 autostart 信号");
        r.poll();
        assert!(r.pid().is_some(), "核实旧进程已退出且有 autostart 信号后才恢复");
        assert!(!r.autostart_pending);
        r.stop_now();

        // 同样身份未知，但用户手动停止会取消挂起的 autostart，不恢复。
        let mut r2 = LocalRunner::new_with_probe(
            process_spec(exe, args, false),
            &dir,
            null_reporter(),
            ProbeSlot::new(),
        );
        let id2 = "svc-proc-autostart-pending-2";
        r2.set_id(id2);
        r2.identity_unknown = true;
        r2.unknown_record = Some(process::ProcessRecord::running(id2.into(), 0xFFFF_FFFE, 123));
        r2.phase = Phase::Failed;
        r2.user_stopped = false;
        r2.start_for_autostart();
        assert!(r2.autostart_pending);
        r2.stop_now();
        assert!(!r2.autostart_pending);
        r2.poll();
        assert!(r2.pid().is_none(), "手动停止后不能借挂起的 autostart 恢复");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn process_mode_clear_record_only_removes_safe_manual_stop() {
        let dir = proc_tmp_dir("proc-clear-record");
        let id = "svc-proc-clear-record";
        let (exe, args) = long_running_cmd();
        let mut r = LocalRunner::new_with_probe(
            process_spec(exe, args, true),
            &dir,
            null_reporter(),
            ProbeSlot::new(),
        );
        r.set_id(id);
        let path = process::record_path(&dir, id);
        r.start_now();
        r.poll();
        assert!(r.pid().is_some());
        r.clear_process_record();
        assert!(path.exists(), "运行中的记录不能清");
        assert!(r.pid().is_some());

        r.stop_now();
        assert!(path.exists(), "手动停止后应有 manual_stop 文件");
        r.clear_process_record();
        assert!(!path.exists(), "确认停止且无主后可以清 manual_stop");

        process::save(&path, &process::ProcessRecord::manual_stop(id.into())).unwrap();
        r.identity_unknown = true;
        r.clear_process_record();
        assert!(path.exists(), "身份未知时绝不能清状态文件");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
