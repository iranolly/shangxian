//! 进程模式（不监听端口的常驻程序）底层：
//! - 进程身份 = PID + Windows 进程创建时间（FILETIME），绝不只凭 PID 或名字判断；
//! - 状态持久化只在数据目录里，只存服务 id、PID、创建时间/手动停止标记，不存启动参数；
//! - 恢复时先核对身份：一致才认领，不一致只清旧记录、绝不碰现进程；无法核对时宁停不乱拉。

use std::fs;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{
    GetLastError, FILETIME, HANDLE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessTimes, OpenProcess, TerminateProcess, WaitForSingleObject,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};

/// 状态文件格式版本。
const RECORD_VERSION: u32 = 1;
/// `ERROR_INVALID_PARAMETER` / `ERROR_NOT_FOUND`：进程已经不存在时 OpenProcess 的常见错误码。
const ERROR_INVALID_PARAMETER: i32 = 87;
const ERROR_NOT_FOUND: i32 = 1168;

/// 持久化的进程状态。不包含任何命令行/参数/工作目录等信息。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProcessRecord {
    pub version: u32,
    pub service_id: String,
    /// 运行中记录有值；手动停止记录为 None。
    #[serde(default)]
    pub pid: Option<u32>,
    /// 进程创建时间（Windows FILETIME，100ns）。
    #[serde(default)]
    pub creation_time: Option<u64>,
    /// 用户手动停止标记：管理器重启后也保持停止，不随 autostart 拉起。
    #[serde(default)]
    pub manual_stop: bool,
}

impl ProcessRecord {
    pub fn running(service_id: String, pid: u32, creation_time: u64) -> Self {
        Self {
            version: RECORD_VERSION,
            service_id,
            pid: Some(pid),
            creation_time: Some(creation_time),
            manual_stop: false,
        }
    }

    pub fn manual_stop(service_id: String) -> Self {
        Self {
            version: RECORD_VERSION,
            service_id,
            pid: None,
            creation_time: None,
            manual_stop: true,
        }
    }
}

/// 读状态文件的结果。
pub enum LoadResult {
    Missing,
    Record(ProcessRecord),
    Corrupt(String),
}

/// 状态文件放在数据目录（传入的日志目录位于数据目录内），按服务 id 区分。
pub fn record_path(log_dir: &Path, id: &str) -> PathBuf {
    log_dir.join(format!("process-{}.json", super::safe_name(id)))
}

/// 读状态文件。损坏、版本不认识、字段不完整都归 Corrupt（调用方按身份不确定处理）。
pub fn load(path: &Path) -> LoadResult {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return LoadResult::Missing,
        Err(e) => return LoadResult::Corrupt(format!("读取失败：{e}")),
    };
    let record: ProcessRecord = match serde_json::from_str(&text) {
        Ok(record) => record,
        Err(e) => return LoadResult::Corrupt(format!("格式错误：{e}")),
    };
    if record.version != RECORD_VERSION {
        return LoadResult::Corrupt(format!("版本不支持：{}", record.version));
    }
    if record.service_id.is_empty() {
        return LoadResult::Corrupt("缺少服务 id".into());
    }
    if record.manual_stop {
        if record.pid.is_some() || record.creation_time.is_some() {
            return LoadResult::Corrupt("手动停止记录不应带进程身份".into());
        }
    } else {
        match (record.pid, record.creation_time) {
            (Some(pid), Some(created)) if pid != 0 && created != 0 => {}
            _ => return LoadResult::Corrupt("运行记录缺少完整进程身份".into()),
        }
    }
    LoadResult::Record(record)
}

/// 原子写状态文件：先写临时文件再改名覆盖。
pub fn save(path: &Path, record: &ProcessRecord) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(record)
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text)?;
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// 删除状态文件（不存在不算错）。
pub fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// 两个 32 位部分拼成 64 位 FILETIME。
fn combine(ft: &FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64
}

/// 当前系统墙钟 FILETIME。
fn now_filetime() -> u64 {
    unsafe {
        let mut ft: FILETIME = std::mem::zeroed();
        GetSystemTimeAsFileTime(&mut ft);
        combine(&ft)
    }
}

/// 从已打开的进程句柄读创建时间。
pub fn creation_time_from_raw(raw: RawHandle) -> io::Result<u64> {
    unsafe {
        let mut creation: FILETIME = std::mem::zeroed();
        let mut exit: FILETIME = std::mem::zeroed();
        let mut kernel: FILETIME = std::mem::zeroed();
        let mut user: FILETIME = std::mem::zeroed();
        let ok = GetProcessTimes(
            raw as HANDLE,
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        );
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let value = combine(&creation);
        if value == 0 {
            return Err(io::Error::new(io::ErrorKind::Other, "进程创建时间为 0"));
        }
        Ok(value)
    }
}

/// 一个经过身份核对的现有进程句柄。句柄打开后即使 PID 被系统复用，
/// 它仍指向原来的进程对象；结束前还会再次核对创建时间。
pub struct LiveProcess {
    pid: u32,
    creation_time: u64,
    handle: OwnedHandle,
}

/// 核对持久化身份的结果。
pub enum VerifyResult {
    Alive(LiveProcess),
    /// 原进程已经退出（PID 不存在或句柄已 signaled）。
    Gone,
    /// PID 现在是另一个进程（创建时间不符），绝不能碰它。
    Mismatch,
    /// 打不开/读不到创建时间，无法确认身份。
    Unknown(String),
}

/// 按 PID + 预期创建时间核对进程身份。只打开查询/同步权限，
/// 不在这里结束或修改任何进程。
pub fn verify(pid: u32, expected_creation_time: u64) -> VerifyResult {
    let raw = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    };
    if raw.is_null() {
        let err = io::Error::last_os_error();
        return match err.raw_os_error() {
            Some(ERROR_INVALID_PARAMETER) | Some(ERROR_NOT_FOUND) => VerifyResult::Gone,
            _ => VerifyResult::Unknown(format!("打开进程失败：{err}")),
        };
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(raw as RawHandle) };
    let actual = match creation_time_from_raw(handle.as_raw_handle()) {
        Ok(value) => value,
        Err(e) => return VerifyResult::Unknown(format!("读取进程创建时间失败：{e}")),
    };
    if actual != expected_creation_time {
        return VerifyResult::Mismatch;
    }
    let live = LiveProcess {
        pid,
        creation_time: expected_creation_time,
        handle,
    };
    match live.observe() {
        Ok(None) => VerifyResult::Alive(live),
        Ok(Some(_)) => VerifyResult::Gone,
        Err(e) => VerifyResult::Unknown(e),
    }
}

impl LiveProcess {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// 进程还在返回 Ok(None)，已退出返回 Ok(Some(退出码))，查询失败返回 Err。
    /// 查询失败按「不能证明已退出」处理，调用方不能因此重复启动。
    pub fn observe(&self) -> Result<Option<u32>, String> {
        let rc = unsafe { WaitForSingleObject(self.handle.as_raw_handle() as HANDLE, 0) };
        match rc {
            WAIT_OBJECT_0 => {
                let mut code: u32 = 0;
                let ok = unsafe {
                    GetExitCodeProcess(self.handle.as_raw_handle() as HANDLE, &mut code)
                };
                if ok == 0 {
                    // 句柄已 signaled 说明进程已退出；退出码读不到时用 0 兜底。
                    Ok(Some(0))
                } else {
                    Ok(Some(code))
                }
            }
            WAIT_TIMEOUT => Ok(None),
            WAIT_FAILED => Err(format!(
                "查看进程状态失败：{}",
                unsafe { GetLastError() }
            )),
            other => Err(format!("查看进程状态返回未知结果：{other}")),
        }
    }

    /// 进程已运行时长（按创建时间与当前墙钟估算）。
    pub fn uptime(&self) -> Duration {
        let now = now_filetime();
        let diff = now.saturating_sub(self.creation_time);
        Duration::from_nanos(diff.saturating_mul(100))
    }

    /// 结束这个已经核对过身份的进程：重新打开终止句柄并再次核对创建时间，
    /// 完全一致才 TerminateProcess；已退出则直接返回成功。
    pub fn terminate(&self) -> Result<(), String> {
        let raw = unsafe {
            OpenProcess(
                PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                self.pid,
            )
        };
        if raw.is_null() {
            let err = io::Error::last_os_error();
            return match self.observe() {
                Ok(Some(_)) => Ok(()),
                _ => Err(format!("无法打开进程以结束它：{err}")),
            };
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(raw as RawHandle) };
        let actual = creation_time_from_raw(handle.as_raw_handle())
            .map_err(|e| format!("读取进程创建时间失败：{e}"))?;
        if actual != self.creation_time {
            return Err("进程身份已变化（创建时间不符），未结束该进程".into());
        }
        let ok = unsafe { TerminateProcess(handle.as_raw_handle() as HANDLE, 1) };
        if ok == 0 {
            let err = io::Error::last_os_error();
            // 退出竞争：刚退出也算已经停了。
            if matches!(self.observe(), Ok(Some(_))) {
                return Ok(());
            }
            return Err(format!("结束进程失败：{err}"));
        }
        let rc = unsafe { WaitForSingleObject(self.handle.as_raw_handle() as HANDLE, 5000) };
        if rc == WAIT_TIMEOUT {
            return Err("等待进程退出超时".into());
        }
        Ok(())
    }
}
