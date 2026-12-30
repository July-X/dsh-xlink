//! 内核实例的启动凭据与预期退出账本。
//!
//! 目标是把「上一次内核是正常停下来的，还是意外没了」变成可判定的磁盘事实：
//!
//! - 每次成功派生后写一份 [`LaunchRecord`]（pid、端口、launch nonce、启动时刻、
//!   当时的系统启动时间）。nonce 是这一次启动的实例身份——同一 pid 被复用给另一次
//!   启动时 nonce 必然不同。
//! - 主动停止、退出应用、重启、启动失败收尾、孤儿回收都在动手前写
//!   [`ExpectedExitReason`]（预期 teardown 标记）。
//! - 下次启动 / 状态检查时由 [`reconcile_previous`] 对账：
//!   * 有预期标记且进程已不在 → 正常清理，不产生崩溃报告；
//!   * 无预期标记且进程已不在，且系统启动时间未变 → 真正的意外退出，调用方据此
//!     上报崩溃；
//!   * 系统启动时间变了（重启 / 关机后）→ 视为系统关机导致的预期退出，不误报崩溃。
//!
//! MiniMax 与 DSH 共用同一份账本格式。路径按实例隔离，放在
//! `<instance_dir>/runtime/lifecycle.json`。

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::shell::paths;
use crate::shell::process::{atomic_write, epoch_millis};

const LEDGER_SCHEMA: u32 = 1;

/// 预期退出的原因。字符串值写进账本与日志，属于稳定契约。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExpectedExitReason {
    UserStop,
    AppExit,
    Restart,
    SystemShutdown,
    StartupFailure,
    OrphanRecovery,
}

impl ExpectedExitReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UserStop => "user_stop",
            Self::AppExit => "app_exit",
            Self::Restart => "restart",
            Self::SystemShutdown => "system_shutdown",
            Self::StartupFailure => "startup_failure",
            Self::OrphanRecovery => "orphan_recovery",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpectedExit {
    pub reason: ExpectedExitReason,
    pub at_ms: u64,
}

/// 一次内核启动的持久化凭据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchRecord {
    #[serde(default = "default_schema")]
    pub schema: u32,
    pub family: String,
    pub instance_id: String,
    pub pid: u32,
    pub port: u16,
    pub launch_nonce: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kernel_version: String,
    pub started_at_ms: u64,
    /// 启动那一刻推导出的系统启动时间（Unix 秒）。用于区分「系统关机后重启」
    /// 与「同一会话里外壳/内核崩溃」。取不到时为 `None`，此时不据此推断。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boot_time_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_exit: Option<ExpectedExit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_pid: Option<u32>,
}

fn default_schema() -> u32 {
    LEDGER_SCHEMA
}

/// 进程存活探测的结论。未知不能当作已退出。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Liveness {
    Alive,
    Gone,
    Unknown,
}

impl Liveness {
    #[allow(
        dead_code,
        reason = "三态存活结论的语义辅助方法（测试与后续调用方共用）"
    )]
    pub const fn went_gone(self) -> bool {
        matches!(self, Self::Gone)
    }
}

/// 对上一份启动记录的对账结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviousOutcome {
    Expected(ExpectedExitReason),
    UnexpectedCrash,
    StillRunning,
    Unknown,
}

/// [`reconcile_previous`] 的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReconcileOutcome {
    None,
    Expected {
        record: LaunchRecord,
        reason: ExpectedExitReason,
    },
    UnexpectedCrash {
        record: LaunchRecord,
    },
    StillRunning {
        record: LaunchRecord,
    },
    Unknown {
        record: LaunchRecord,
    },
}

impl ReconcileOutcome {
    pub fn crashed_record(&self) -> Option<&LaunchRecord> {
        match self {
            Self::UnexpectedCrash { record } => Some(record),
            _ => None,
        }
    }
}

/// 账本文件路径：`<instance_dir>/runtime/lifecycle.json`。
pub fn ledger_path(family: &str, instance_id: &str) -> PathBuf {
    paths::instance_lifecycle_file(family, instance_id)
}

fn write_record(family: &str, instance_id: &str, record: &LaunchRecord) -> Result<(), String> {
    let path = ledger_path(family, instance_id);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(record).map_err(|error| error.to_string())?;
    atomic_write(&path, &bytes).map_err(|error| error.to_string())
}

/// 读取持续性账本。损坏 / schema 高于当前实现一律当作没有，不阻塞启动。
pub fn read_record(family: &str, instance_id: &str) -> Option<LaunchRecord> {
    let text = std::fs::read_to_string(ledger_path(family, instance_id)).ok()?;
    let record: LaunchRecord = serde_json::from_str(&text).ok()?;
    (record.schema <= LEDGER_SCHEMA
        && record.family == family
        && record.instance_id == instance_id
        && !record.launch_nonce.trim().is_empty())
    .then_some(record)
}

/// 清掉当前启动凭据。
pub fn clear_record(family: &str, instance_id: &str) {
    let _ = std::fs::remove_file(ledger_path(family, instance_id));
}

/// 记录一次新的启动，返回本次的 launch nonce。
///
/// 写盘失败不阻断启动（账本丢失只会少一次崩溃归因，不能反过来让健康内核起不来），
/// 但会落一条 `kernel-lifecycle` 事件日志。
pub fn record_launch(
    family: &str,
    instance_id: &str,
    pid: u32,
    port: u16,
    kernel_version: Option<&str>,
) -> String {
    let nonce = format!("{:032x}", rand::random::<u128>());
    let record = LaunchRecord {
        schema: LEDGER_SCHEMA,
        family: family.to_string(),
        instance_id: instance_id.to_string(),
        pid,
        port,
        launch_nonce: nonce.clone(),
        kernel_version: kernel_version.unwrap_or_default().to_string(),
        started_at_ms: epoch_millis(),
        boot_time_secs: boot_time_secs(),
        expected_exit: None,
        shell_pid: Some(std::process::id()),
    };
    if let Err(error) = write_record(family, instance_id, &record) {
        crate::shell::shell_events::record(
            "kernel-lifecycle",
            &format!(
                "记录启动凭据失败（{family}/{instance_id} pid {pid}）：{error}；本次启动继续，但崩溃归因可能缺失"
            ),
        );
    }
    nonce
}

/// 在动手停止前写下预期退出标记。`pid` 给定时只标记对应那一次启动，
/// 避免前一进程的迟来停止动作误标新进程为「预期退出」。
pub fn mark_expected_exit(
    family: &str,
    instance_id: &str,
    pid: Option<u32>,
    reason: ExpectedExitReason,
) -> bool {
    let Some(mut record) = read_record(family, instance_id) else {
        return false;
    };
    if let Some(pid) = pid {
        if record.pid != pid {
            return false;
        }
    }
    if record.expected_exit.is_some() {
        return true;
    }
    record.expected_exit = Some(ExpectedExit {
        reason,
        at_ms: epoch_millis(),
    });
    match write_record(family, instance_id, &record) {
        Ok(()) => true,
        Err(error) => {
            crate::shell::shell_events::record(
                "kernel-lifecycle",
                &format!(
                    "写入预期退出标记失败（{family}/{instance_id} pid {}）：{error}",
                    record.pid
                ),
            );
            false
        }
    }
}

/// 纯判定：结合上一份记录、进程存活结论、当前系统启动时间给出结论。
pub fn classify_previous(
    record: &LaunchRecord,
    liveness: Liveness,
    boot_now: Option<u64>,
) -> PreviousOutcome {
    if let Some(expected) = &record.expected_exit {
        return match liveness {
            Liveness::Alive => PreviousOutcome::StillRunning,
            Liveness::Gone => PreviousOutcome::Expected(expected.reason),
            Liveness::Unknown => PreviousOutcome::Unknown,
        };
    }
    if let (Some(recorded), Some(now)) = (record.boot_time_secs, boot_now) {
        // 系统重启过：旧进程不可能还活着，关机 / 重启导致的退出不是内核崩溃。
        if recorded.abs_diff(now) > 120 {
            return PreviousOutcome::Expected(ExpectedExitReason::SystemShutdown);
        }
    }
    match liveness {
        Liveness::Alive => PreviousOutcome::StillRunning,
        Liveness::Gone => PreviousOutcome::UnexpectedCrash,
        Liveness::Unknown => PreviousOutcome::Unknown,
    }
}

/// 对账上一份启动记录。退出早于进程时清理 pid 文件；意外退出清理账本让调用方
/// 能在本次启动期间上报一次，之后不会重复上报。
pub fn reconcile_previous<F>(family: &str, instance_id: &str, liveness: F) -> ReconcileOutcome
where
    F: FnOnce(u32, u16) -> Liveness,
{
    let Some(record) = read_record(family, instance_id) else {
        return ReconcileOutcome::None;
    };
    let state = liveness(record.pid, record.port);
    let outcome = classify_previous(&record, state, boot_time_secs());
    match &outcome {
        PreviousOutcome::Expected(reason) => {
            clear_record(family, instance_id);
            remove_matching_pid_file(family, instance_id, record.pid);
            crate::shell::shell_events::record(
                "kernel-lifecycle",
                &format!(
                    "识别到预期退出（{family}/{instance_id} pid {}，原因 {}，nonce {}），已清理启动凭据",
                    record.pid,
                    reason.as_str(),
                    record.launch_nonce
                ),
            );
            ReconcileOutcome::Expected {
                record,
                reason: *reason,
            }
        }
        PreviousOutcome::UnexpectedCrash => {
            clear_record(family, instance_id);
            remove_matching_pid_file(family, instance_id, record.pid);
            crate::shell::shell_events::record(
                "kernel-exit",
                &format!(
                    "检测到内核意外退出（{family}/{instance_id} pid {}，nonce {}，端口 {}）",
                    record.pid, record.launch_nonce, record.port
                ),
            );
            ReconcileOutcome::UnexpectedCrash { record }
        }
        PreviousOutcome::StillRunning => ReconcileOutcome::StillRunning { record },
        PreviousOutcome::Unknown => ReconcileOutcome::Unknown { record },
    }
}

fn remove_matching_pid_file(family: &str, instance_id: &str, pid: u32) {
    if let Some(record) = crate::shell::instance::read_pid(family, instance_id) {
        if record.pid == pid {
            let _ = std::fs::remove_file(paths::instance_pid_file(family, instance_id));
        }
    }
}

/// 实时退出看护的单步判定。纯函数，便于测试各种退出组合。
pub fn watch_decision(
    current: Option<&LaunchRecord>,
    my_nonce: &str,
    liveness: Liveness,
    boot_now: Option<u64>,
) -> WatchAction {
    let Some(record) = current else {
        return WatchAction::Stop;
    };
    if record.launch_nonce != my_nonce || record.expected_exit.is_some() {
        return WatchAction::Stop;
    }
    if let (Some(recorded), Some(now)) = (record.boot_time_secs, boot_now) {
        if recorded.abs_diff(now) > 120 {
            return WatchAction::Stop;
        }
    }
    match liveness {
        Liveness::Alive => WatchAction::Continue,
        Liveness::Gone => WatchAction::Crash,
        Liveness::Unknown => WatchAction::Continue,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchAction {
    Continue,
    Crash,
    Stop,
}

/// 系统启动以来的等待计时器：只有达到静默窗口才算挂死，持续有进度就继续等。
#[derive(Debug, Clone)]
pub struct ActivityWait {
    silence: Duration,
    last_activity_ms: u64,
}

impl ActivityWait {
    pub fn new(silence: Duration, now_ms: u64) -> Self {
        Self {
            silence,
            last_activity_ms: now_ms,
        }
    }

    /// 观察一次活动。`progress` 为真时把最近活动时间推进到 `now_ms`。
    pub fn observe(&mut self, now_ms: u64, progress: bool) -> bool {
        if progress {
            self.last_activity_ms = now_ms;
        }
        progress
    }

    pub fn stalled(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.last_activity_ms) >= self.silence.as_millis() as u64
    }

    #[allow(dead_code, reason = "供调用方与测试读取当前静默窗口")]
    pub fn last_activity_ms(&self) -> u64 {
        self.last_activity_ms
    }

    #[allow(dead_code, reason = "供调用方与测试读取当前静默窗口")]
    pub fn silence(&self) -> Duration {
        self.silence
    }
}

/// 实时看护循环的轮询间隔。
const WATCH_POLL: Duration = Duration::from_millis(1500);

/// 启动一个后台退出看护线程。进程意外消失且账本没有预期退出标记时调用
/// `on_crash`；主动停止 / 退出 / 重启标记写入后线程自行退出。
///
/// `liveness` 是函数指针而不是闭包，避免把调用方的重型状态带进线程；两族的
/// 存活判据见 `lifecycle::pid_identity` 与 `lifecycle::process_presence`。
pub fn spawn_watcher(
    family: &str,
    instance_id: &str,
    launch_nonce: &str,
    pid: u32,
    port: u16,
    liveness: fn(u32, u16) -> Liveness,
    on_crash: impl FnOnce(LaunchRecord) + Send + 'static,
) {
    let family = family.to_string();
    let instance_id = instance_id.to_string();
    let launch_nonce = launch_nonce.to_string();
    std::thread::spawn(move || {
        let mut on_crash = Some(on_crash);
        loop {
            if crate::shell::shutdown::is_shutting_down() {
                return;
            }
            let current = read_record(&family, &instance_id);
            let state = liveness(pid, port);
            match watch_decision(current.as_ref(), &launch_nonce, state, boot_time_secs()) {
                WatchAction::Stop => return,
                WatchAction::Continue => std::thread::sleep(WATCH_POLL),
                WatchAction::Crash => {
                    // 复读一次：停止流程可能刚好在这几毫秒里写下了预期退出标记。
                    let Some(record) = read_record(&family, &instance_id) else {
                        return;
                    };
                    if record.launch_nonce != launch_nonce || record.expected_exit.is_some() {
                        return;
                    }
                    // 先删账本再回调：只有成功删掉的那一个看护负责上报，避免重复
                    // 线程 / 切换窗口里同一非预期退出被报两次，也避免下次启动重复归因。
                    match std::fs::remove_file(ledger_path(&family, &instance_id)) {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
                        Err(_) => {}
                    }
                    let Some(callback) = on_crash.take() else {
                        return;
                    };
                    callback(record);
                    return;
                }
            }
        }
    });
}

/// 当前系统启动时间（Unix 秒）。只能尽力而为：取不到时返回 `None`，
/// 对账退回「仅看预期退出标记 + 进程存活」，不会据此乱判。
pub fn boot_time_secs() -> Option<u64> {
    boot_time_secs_impl()
}

#[cfg(windows)]
fn boot_time_secs_impl() -> Option<u64> {
    let uptime_ms = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
    let now_secs = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(now_secs.saturating_sub(uptime_ms / 1000))
}

#[cfg(target_os = "linux")]
fn boot_time_secs_impl() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/stat").ok()?;
    text.lines().find_map(|line| {
        line.strip_prefix("btime ")
            .and_then(|value| value.trim().parse::<u64>().ok())
    })
}

#[cfg(target_os = "macos")]
fn boot_time_secs_impl() -> Option<u64> {
    let mut boot = std::mem::MaybeUninit::<libc::timeval>::zeroed();
    let mut len = std::mem::size_of::<libc::timeval>();
    let mut mib = [libc::CTL_KERN, libc::KERN_BOOTTIME];
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as u32,
            boot.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return None;
    }
    let boot = unsafe { boot.assume_init() };
    (boot.tv_sec > 0).then_some(boot.tv_sec as u64)
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn boot_time_secs_impl() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_home(tag: &str) -> PathBuf {
        let home = std::env::temp_dir().join(format!(
            "dsh-lifecycle-state-{tag}-{}-{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::create_dir_all(&home).expect("temp home");
        home
    }

    fn sample_record() -> LaunchRecord {
        LaunchRecord {
            schema: LEDGER_SCHEMA,
            family: "dsh".into(),
            instance_id: "default-dev".into(),
            pid: 4242,
            port: 3091,
            launch_nonce: "a".repeat(32),
            kernel_version: "0.8.10".into(),
            started_at_ms: 1_000,
            boot_time_secs: Some(100_000),
            expected_exit: None,
            shell_pid: Some(7),
        }
    }

    #[test]
    fn ledger_round_trip_and_expected_mark_guard_pid() {
        let home = temp_home("roundtrip");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let nonce = record_launch("dsh", "default-dev", 4242, 3091, Some("0.8.10"));
        assert_eq!(nonce.len(), 32, "nonce 固定 32 位十六进制");
        let record = read_record("dsh", "default-dev").expect("记录可读");
        assert_eq!(record.pid, 4242);
        assert_eq!(record.port, 3091);
        assert_eq!(record.launch_nonce, nonce);
        assert!(record.boot_time_secs.is_some(), "启动时间应尽量记录");
        // 旧 pid 的停止动作不能把新进程标记成预期退出。
        assert!(!mark_expected_exit(
            "dsh",
            "default-dev",
            Some(1111),
            ExpectedExitReason::UserStop
        ));
        assert!(read_record("dsh", "default-dev")
            .expect("记录仍在")
            .expected_exit
            .is_none());
        assert!(mark_expected_exit(
            "dsh",
            "default-dev",
            Some(4242),
            ExpectedExitReason::UserStop
        ));
        let record = read_record("dsh", "default-dev").expect("记录可读");
        assert_eq!(
            record.expected_exit.map(|exit| exit.reason),
            Some(ExpectedExitReason::UserStop)
        );
        // 二次标记不覆盖最早的原因。
        assert!(mark_expected_exit(
            "dsh",
            "default-dev",
            Some(4242),
            ExpectedExitReason::AppExit
        ));
        assert_eq!(
            read_record("dsh", "default-dev")
                .and_then(|record| record.expected_exit)
                .map(|exit| exit.reason),
            Some(ExpectedExitReason::UserStop)
        );
        drop(_guard);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn expected_exit_is_not_a_crash_unless_process_still_alive() {
        let mut record = sample_record();
        assert_eq!(
            classify_previous(&record, Liveness::Gone, Some(100_000)),
            PreviousOutcome::UnexpectedCrash
        );
        assert_eq!(
            classify_previous(&record, Liveness::Alive, Some(100_000)),
            PreviousOutcome::StillRunning
        );
        assert_eq!(
            classify_previous(&record, Liveness::Unknown, Some(100_000)),
            PreviousOutcome::Unknown
        );
        record.expected_exit = Some(ExpectedExit {
            reason: ExpectedExitReason::UserStop,
            at_ms: 2_000,
        });
        assert_eq!(
            classify_previous(&record, Liveness::Gone, Some(100_000)),
            PreviousOutcome::Expected(ExpectedExitReason::UserStop)
        );
        assert_eq!(
            classify_previous(&record, Liveness::Alive, Some(100_000)),
            PreviousOutcome::StillRunning,
            "标了预期退出但进程还活着：停止尚未成功，不能当成干净退出"
        );
    }

    #[test]
    fn reboot_turns_unmarked_exit_into_system_shutdown_not_crash() {
        let record = sample_record();
        assert_eq!(
            classify_previous(&record, Liveness::Gone, Some(500_000)),
            PreviousOutcome::Expected(ExpectedExitReason::SystemShutdown),
            "系统已重启：上次会话的内核消失属于关机 / 重启的预期 teardown"
        );
        // 启动时间取不到时不猜，仍按普通意外退出处理。
        assert_eq!(
            classify_previous(&record, Liveness::Gone, None),
            PreviousOutcome::UnexpectedCrash
        );
    }

    #[test]
    fn reconcile_cleans_expected_record_and_pid_file_without_crash() {
        let home = temp_home("reconcile-expected");
        let _guard = crate::tests::scoped_xlink_home(&home);
        record_launch("dsh", "default-dev", 4242, 3091, Some("0.8.10"));
        crate::shell::instance::write_pid("dsh", "default-dev", 4242, 3091).expect("pid");
        mark_expected_exit(
            "dsh",
            "default-dev",
            Some(4242),
            ExpectedExitReason::AppExit,
        );
        let outcome = reconcile_previous("dsh", "default-dev", |_, _| Liveness::Gone);
        assert!(matches!(
            outcome,
            ReconcileOutcome::Expected {
                reason: ExpectedExitReason::AppExit,
                ..
            }
        ));
        assert!(
            read_record("dsh", "default-dev").is_none(),
            "对账后清理账本"
        );
        assert!(
            crate::shell::instance::read_pid("dsh", "default-dev").is_none(),
            "同一 pid 的陈旧 pid 文件一并清理"
        );
        // 第二次对账没有记录可处理，不会重复产生事件。
        assert_eq!(
            reconcile_previous("dsh", "default-dev", |_, _| Liveness::Gone),
            ReconcileOutcome::None
        );
        drop(_guard);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn reconcile_reports_unexpected_crash_when_same_boot_and_unmarked() {
        let home = temp_home("reconcile-crash");
        let _guard = crate::tests::scoped_xlink_home(&home);
        record_launch("dsh", "default-dev", 4242, 3091, Some("0.8.10"));
        let outcome = reconcile_previous("dsh", "default-dev", |_, _| Liveness::Gone);
        let record = outcome.crashed_record().expect("应判为意外崩溃").clone();
        assert_eq!(record.pid, 4242);
        assert_eq!(record.launch_nonce.len(), 32);
        assert!(read_record("dsh", "default-dev").is_none());
        drop(_guard);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn reconcile_keeps_record_when_process_still_alive_or_unknown() {
        let home = temp_home("reconcile-alive");
        let _guard = crate::tests::scoped_xlink_home(&home);
        record_launch("dsh", "default-dev", 4242, 3091, Some("0.8.10"));
        assert!(matches!(
            reconcile_previous("dsh", "default-dev", |_, _| Liveness::Alive),
            ReconcileOutcome::StillRunning { .. }
        ));
        assert!(read_record("dsh", "default-dev").is_some());
        assert!(matches!(
            reconcile_previous("dsh", "default-dev", |_, _| Liveness::Unknown),
            ReconcileOutcome::Unknown { .. }
        ));
        assert!(read_record("dsh", "default-dev").is_some());
        drop(_guard);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn watcher_decision_distinguishes_expected_replaced_and_crashed() {
        let record = sample_record();
        assert_eq!(
            watch_decision(
                Some(&record),
                &"a".repeat(32),
                Liveness::Alive,
                Some(100_000)
            ),
            WatchAction::Continue
        );
        assert_eq!(
            watch_decision(
                Some(&record),
                &"a".repeat(32),
                Liveness::Gone,
                Some(100_000)
            ),
            WatchAction::Crash
        );
        assert_eq!(
            watch_decision(
                Some(&record),
                &"a".repeat(32),
                Liveness::Unknown,
                Some(100_000)
            ),
            WatchAction::Continue
        );
        assert_eq!(
            watch_decision(
                Some(&record),
                &"b".repeat(32),
                Liveness::Gone,
                Some(100_000)
            ),
            WatchAction::Stop,
            "nonce 不匹配说明已被新一次启动替换，不是本实例崩溃"
        );
        let mut expected = record.clone();
        expected.expected_exit = Some(ExpectedExit {
            reason: ExpectedExitReason::Restart,
            at_ms: 2_000,
        });
        assert_eq!(
            watch_decision(
                Some(&expected),
                &"a".repeat(32),
                Liveness::Gone,
                Some(100_000)
            ),
            WatchAction::Stop
        );
        assert_eq!(
            watch_decision(
                Some(&record),
                &"a".repeat(32),
                Liveness::Gone,
                Some(500_000)
            ),
            WatchAction::Stop,
            "系统重启后不能报崩溃"
        );
        assert_eq!(
            watch_decision(None, &"a".repeat(32), Liveness::Gone, Some(100_000)),
            WatchAction::Stop
        );
    }

    #[test]
    fn activity_wait_extends_while_progress_continues_and_times_out_when_silent() {
        let mut wait = ActivityWait::new(Duration::from_secs(120), 0);
        assert!(!wait.stalled(119_999));
        assert!(wait.stalled(120_000), "完全没有进度时初始窗口到期即挂死");
        wait.observe(100_000, true);
        assert!(
            !wait.stalled(219_999),
            "100 秒时仍有进度，窗口顺延到 220 秒"
        );
        wait.observe(200_000, true);
        // 总耗时 300 秒已超过固定 120 秒上限两倍多，但最后一次进度在 200 秒，
        // 静默窗口到 320 秒才到期。
        assert!(!wait.stalled(300_000), "持续有进度时不能因固定时长判挂死");
        assert!(!wait.stalled(319_999));
        assert!(wait.stalled(320_000));
        wait.observe(300_000, true);
        assert!(!wait.stalled(419_999));
        assert!(wait.stalled(420_000));
        // 没有新进度时 observe(false) 不重置计时。
        wait.observe(430_000, false);
        assert!(wait.stalled(430_000));
    }
}
