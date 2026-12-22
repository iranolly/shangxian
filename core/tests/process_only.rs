//! 无端口常驻进程的看护集成测试（黑盒流程）：
//! 经 Guardian 保存 → 启动 → poll，丢弃管理器后用新 Guardian 重认领同一进程（不重复拉起）→
//! 手动停止后看护不反弹，并核对界面快照/健康状态。
//!
//! 运行：cargo test -p shangxian-core --test process_only

#![cfg(windows)]

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use shangxian_core::config::{AppConfig, Settings, CONFIG_VERSION};
use shangxian_core::guardian::{Guardian, ServiceInput, StopOutcome};
use shangxian_core::log::NullReporter;
use shangxian_core::notify::HealthKind;

/// 无害辅助进程：把 PID/启动次数写到测试指定文件，等信号文件退出；自带 60 秒上限。
#[test]
#[ignore = "辅助进程，由同文件的集成测试拉起"]
fn process_helper() {
    if std::env::var("SX_PROCESS_HELPER").ok().as_deref() != Some("1") {
        return;
    }
    let pid_file = PathBuf::from(std::env::var("SX_PROCESS_PID_FILE").expect("缺少 PID 文件路径"));
    let start_log =
        PathBuf::from(std::env::var("SX_PROCESS_START_LOG").expect("缺少启动记录路径"));
    let signal_file =
        PathBuf::from(std::env::var("SX_PROCESS_SIGNAL_FILE").expect("缺少退出信号路径"));

    // 每次启动追加一行 PID，用来发现是否被重复拉起。
    {
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&start_log)
            .expect("写启动记录失败");
        writeln!(f, "{}", std::process::id()).expect("写启动记录失败");
        f.flush().ok();
    }
    // 先写临时文件再改名，父测试不会读到半截 PID。
    let tmp = pid_file.with_extension("tmp");
    fs::write(&tmp, std::process::id().to_string()).expect("写 PID 临时文件失败");
    fs::rename(&tmp, &pid_file).expect("提交 PID 文件失败");

    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        if signal_file.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// 测试失败/提前退出时写信号文件，让辅助进程自己退出（不杀任何别的进程）。
struct SignalOnDrop(PathBuf);

impl Drop for SignalOnDrop {
    fn drop(&mut self) {
        let _ = fs::write(&self.0, "exit");
    }
}

fn unique_dir() -> PathBuf {
    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "sx-process-only-{}-{ns}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("创建临时目录失败");
    dir
}

fn make_guardian(dir: &Path, config_path: &Path, config: AppConfig) -> Guardian {
    Guardian::new(
        config,
        config_path.to_path_buf(),
        dir.join("logs"),
        Arc::new(NullReporter),
    )
}

fn empty_config() -> AppConfig {
    AppConfig {
        version: CONFIG_VERSION,
        servers: Vec::new(),
        services: Vec::new(),
        tunnels: Vec::new(),
        notify_enabled: true,
        settings: Settings::default(),
    }
}

fn pid_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(handle, &mut code);
        let _ = CloseHandle(handle);
        ok != 0 && code == STILL_ACTIVE as u32
    }
}

fn wait_pid_gone(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if !pid_alive(pid) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn read_started_pids(path: &Path) -> Vec<u32> {
    let text = fs::read_to_string(path).unwrap_or_default();
    text.lines()
        .filter_map(|line| line.trim().parse::<u32>().ok())
        .collect()
}

fn wait_helper_pid(pid_file: &Path, timeout: Duration) -> Option<u32> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(text) = fs::read_to_string(pid_file) {
            if let Ok(pid) = text.trim().parse::<u32>() {
                return Some(pid);
            }
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn process_only_guardian_save_start_reclaim_and_manual_stop() {
    let dir = unique_dir();
    let pid_file = dir.join("helper.pid");
    let start_log = dir.join("helper.starts");
    let signal_file = dir.join("helper.exit");
    // 只让本测试拉起的辅助进程继承这些路径；辅助进程仍受 60 秒自退出上限保护。
    std::env::set_var("SX_PROCESS_HELPER", "1");
    std::env::set_var("SX_PROCESS_PID_FILE", &pid_file);
    std::env::set_var("SX_PROCESS_START_LOG", &start_log);
    std::env::set_var("SX_PROCESS_SIGNAL_FILE", &signal_file);
    let _signal_guard = SignalOnDrop(signal_file.clone());

    let exe = std::env::current_exe().expect("拿不到当前测试可执行文件");
    let config_path = dir.join("config.json");
    let args = "--exact process_helper --ignored --nocapture";

    // 1) 用户保存一台无端口常驻进程：localPort=0、processOnly=true、launch.exe 非空。
    let mut g = make_guardian(&dir, &config_path, empty_config());
    let id = g
        .save_service(ServiceInput {
            id: None,
            name: "无端口测试进程".into(),
            local_port: 0,
            process_only: true,
            launch_exe: Some(exe.display().to_string()),
            launch_args: Some(args.to_string()),
            launch_workdir: Some(dir.display().to_string()),
            watch: true,
            autostart: false,
            note: None,
        })
        .expect("保存无端口常驻进程应该成功");

    // 配置落盘必须是 probe_kind="process" + localPort=0。
    let saved = AppConfig::load(&config_path).expect("读回配置失败");
    let svc = saved.service(&id).expect("配置里应该有这台服务");
    assert_eq!(svc.local_port, 0, "无端口进程本机端口应为 0");
    assert_eq!(svc.probe_kind, "process", "探测方式应持久化为 process");
    assert!(svc.has_launch_exe(), "启动程序不应为空");

    // 2) 启动并 poll：真实辅助进程被拉起，状态 running / health up。
    g.start_service(&id).expect("启动服务应该成功");
    let pid = wait_helper_pid(&pid_file, Duration::from_secs(15)).expect("辅助进程应该写出 PID");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        g.poll();
        let view = g
            .snapshot()
            .into_iter()
            .find(|v| v.id == id)
            .expect("快照里应该有这台服务");
        if view.status == "running" && view.health == "up" {
            assert_eq!(view.local_port, 0);
            assert!(view.reason.is_none(), "正常运行不该有原因提示：{:?}", view.reason);
            assert!(view.last_failure.is_none(), "正常运行不该挂上次失败");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "服务未能进入运行状态：status={} health={} reason={:?}",
            view.status,
            view.health,
            view.reason
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(g.service_pid(&id) == Some(pid), "管理器应握着自己拉起的进程 PID");
    assert!(pid_alive(pid), "辅助进程应该真实存活");
    assert_eq!(
        read_started_pids(&start_log),
        vec![pid],
        "第一次启动只应拉起一个进程"
    );
    let health = g
        .health_snapshot()
        .into_iter()
        .find(|h| h.kind == HealthKind::Service && h.id == id)
        .expect("健康快照里应该有这台服务");
    assert!(health.healthy, "运行中健康快照应为 healthy");
    assert!(health.should_notify, "已配置启动程序且未手动停止，应参与监测通知");

    // 3) 丢弃旧 Guardian（模拟应用退出）：进程保活，PID 不变。
    drop(g);
    std::thread::sleep(Duration::from_millis(400));
    assert!(pid_alive(pid), "Guardian 丢弃后常驻进程应继续运行");

    // 4) 新 Guardian 从同一配置/数据目录启动：重认领同一进程，不重复拉起。
    let reloaded = AppConfig::load(&config_path).expect("重新读配置失败");
    let mut g2 = make_guardian(&dir, &config_path, reloaded);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        g2.poll();
        let view = g2
            .snapshot()
            .into_iter()
            .find(|v| v.id == id)
            .expect("新 Guardian 快照里应该有这台服务");
        if view.status == "running" && view.health == "up" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "新 Guardian 未能重认领现有进程：status={} health={} reason={:?}",
            view.status,
            view.health,
            view.reason
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    for _ in 0..6 {
        g2.poll();
        std::thread::sleep(Duration::from_millis(150));
    }
    assert_eq!(g2.service_pid(&id), Some(pid), "应重认领同一个进程 PID");
    assert!(pid_alive(pid), "重认领后原进程应仍然活着");
    assert_eq!(
        read_started_pids(&start_log),
        vec![pid],
        "新 Guardian 不得重复拉起第二个常驻进程"
    );
    let view = g2
        .snapshot()
        .into_iter()
        .find(|v| v.id == id)
        .unwrap();
    assert_eq!(view.status, "running");
    assert_eq!(view.health, "up");
    assert!(view.reason.is_none());

    // 5) 手动停止：进程真正退出，看护保持停止不反弹。
    match g2.stop_service(&id, false, None).expect("手动停止应该成功") {
        StopOutcome::Stopped { pid: stopped } => assert_eq!(stopped, Some(pid)),
        other => panic!("期望 Stopped，实际 {other:?}"),
    }
    assert!(wait_pid_gone(pid, Duration::from_secs(10)), "手动停止后进程应退出");

    // watch=true 且退避基准 2 秒：持续 poll 观察一段时间，确认不会自动重启。
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        g2.poll();
        assert!(!pid_alive(pid), "手动停止后进程不应被看护重新拉起");
        assert_eq!(
            read_started_pids(&start_log),
            vec![pid],
            "手动停止后不得出现新的启动记录"
        );
        std::thread::sleep(Duration::from_millis(150));
    }
    let view = g2
        .snapshot()
        .into_iter()
        .find(|v| v.id == id)
        .unwrap();
    assert_eq!(view.status, "stopped", "手动停止后界面状态应为 stopped");
    assert_eq!(view.health, "down", "手动停止后健康状态应为 down");
    assert!(view.reason.is_none(), "手动停止不是失败，不该有原因提示");
    assert!(view.last_failure.is_none(), "手动停止不该记上次失败");
    assert!(g2.service_pid(&id).is_none(), "停止后不应再持有进程");
}
