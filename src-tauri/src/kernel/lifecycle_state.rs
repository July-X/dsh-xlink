//! 内核实例的启动凭据与预期退出账本。
//!
//! 目标是把「上一次内核是正常停下来的，还是意外没了」变成可判定的磁盘事实：
//!
//! - 每次成功派生后写一份 [`LaunchRecord`]（pid、端口、launch nonce、启动时刻、
//!   系统启动标识）。nonce 是这一次启动的实例身份——同一 pid 被复用给另一次
//!   启动时 nonce 必然不同。
//! - 主动停止、退出应用、重启、启动失败收尾、孤儿回收在确认目标仍是本实例存活
//!   进程后写 [`ExpectedExitReason`]（预期 teardown 标记）；停止失败必须回滚标记。
//! - 下次启动 / 状态检查时由 [`reconcile_previous`] 对账：
//!   * 有预期标记且进程已不在 → 正常清理，不产生崩溃报告；
//!   * 无预期标记且进程已不在 → 真正的意外退出，调用方据此上报崩溃；
//!   * 只有拿到**不依赖墙上时钟**的启动变更证据（Linux/macOS 的 boot uuid，或同一
//!     boot 内不可能回退的单调 uptime——对照启动时与运行期间心跳记录的最近
//!     uptime）才归为系统关机/重启导致的预期退出；无法证明时保守按意外退出
//!     处理，墙上时钟校正不参与判定。
//!
//! MiniMax 与 DSH 共用同一份账本格式。路径按实例隔离，放在
//! `<instance_dir>/runtime/lifecycle.json`。

use std::path::PathBuf;
use std::sync::Mutex;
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
    /// 启动那一刻由墙上时钟推导的系统启动时间（Unix 秒）。只作诊断展示，
    /// **不用于判定是否重启**——墙上时钟校正会让它跳变。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boot_time_secs: Option<u64>,
    /// 系统启动 uuid（Linux `/proc/sys/kernel/random/boot_id`、macOS
    /// `kern.bootsessionuuid`）。不随墙上时钟变化，是最可靠的跨重启标识。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boot_id: Option<String>,
    /// 启动时的系统单调 uptime（毫秒）。Windows 没有便宜的 boot uuid，用它与下次
    /// 启动的 uptime 比较：变小说明发生过重启；墙上时钟不参与这个判定。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boot_uptime_ms: Option<u64>,
    /// 启动时目标的进程创建时刻（身份戳，见 `skills::store_owner::process_start_id`）。
    /// `launch_nonce` 只存在账本里、不与进程绑定；重启复探用创建时刻证明 pid 仍
    /// 属于本次启动，而不是被另一个同端口 dsh 内核复用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_start_id: Option<u64>,
    /// 运行期间最后一次观测到的系统单调 uptime（毫秒）。启动很久之后才关机的
    /// 机器上，单靠 `boot_uptime_ms` 会漏判跨重启（新 boot 的 uptime 可能已经
    /// 超过旧启动时刻的 uptime）；心跳记录贴近关机前的 uptime，比较基准取两者
    /// 更大者。新 boot 的 uptime 已超过最后观测值时仍无法证明重启，保守按意外
    /// 退出上报，不猜关机。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_uptime_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_exit: Option<ExpectedExit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_pid: Option<u32>,
}

fn default_schema() -> u32 {
    LEDGER_SCHEMA
}

/// 当前系统的启动快照，用于与 [`LaunchRecord`] 比较是否发生过重启。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BootSnapshot {
    /// 墙上时钟推导的 boot 时间，只进诊断信息。
    pub wall_secs: Option<u64>,
    pub boot_id: Option<String>,
    pub uptime_ms: Option<u64>,
}

/// 进程存活探测的结论。未知不能当作已退出，也不能当作确认存活。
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

fn ledger_lock() -> &'static Mutex<()> {
    static LOCK: Mutex<()> = Mutex::new(());
    &LOCK
}

fn write_record(family: &str, instance_id: &str, record: &LaunchRecord) -> Result<(), String> {
    let path = ledger_path(family, instance_id);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(record).map_err(|error| error.to_string())?;
    atomic_write(&path, &bytes).map_err(|error| error.to_string())
}

/// 读取持续性账本。损坏 / schema 高于当前实现 / 空 nonce / 归属不符一律当作
/// 没有，不阻塞启动，也不拿损坏记录做崩溃归因。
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

fn boot_fields(snapshot: &BootSnapshot) -> (Option<u64>, Option<String>, Option<u64>) {
    let boot_time = snapshot
        .wall_secs
        .map(|wall| wall.saturating_sub(snapshot.uptime_ms.unwrap_or(0) / 1000));
    (boot_time, snapshot.boot_id.clone(), snapshot.uptime_ms)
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
    let snapshot = current_boot_snapshot();
    let (boot_time_secs, boot_id, boot_uptime_ms) = boot_fields(&snapshot);
    let record = LaunchRecord {
        schema: LEDGER_SCHEMA,
        family: family.to_string(),
        instance_id: instance_id.to_string(),
        pid,
        port,
        launch_nonce: nonce.clone(),
        kernel_version: kernel_version.unwrap_or_default().to_string(),
        started_at_ms: epoch_millis(),
        boot_time_secs,
        boot_id,
        boot_uptime_ms,
        process_start_id: crate::skills::store_owner::process_start_id(pid),
        last_seen_uptime_ms: boot_uptime_ms,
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
///
/// 调用方必须先确认目标仍是**确认存活**的本实例内核；停止失败 / StillAlive /
/// Unknown 时必须调用 [`clear_expected_exit`] 回滚。
pub fn mark_expected_exit(
    family: &str,
    instance_id: &str,
    pid: Option<u32>,
    reason: ExpectedExitReason,
) -> bool {
    let _guard = crate::lock(ledger_lock());
    let Some(mut record) = read_record(family, instance_id) else {
        return false;
    };
    if let Some(pid) = pid {
        if record.pid != pid {
            return false;
        }
    }
    if record.expected_exit.is_some() {
        refresh_last_seen_uptime(&mut record);
        let _ = write_record(family, instance_id, &record);
        return true;
    }
    record.expected_exit = Some(ExpectedExit {
        reason,
        at_ms: epoch_millis(),
    });
    refresh_last_seen_uptime(&mut record);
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

/// 回滚预期退出标记（停止失败 / StillAlive / Unknown）。只清标记，保留启动凭据，
/// 这样随后真正发生的崩溃仍会按 UnexpectedCrash 上报。
pub fn clear_expected_exit(family: &str, instance_id: &str, pid: Option<u32>) -> bool {
    let _guard = crate::lock(ledger_lock());
    let Some(mut record) = read_record(family, instance_id) else {
        return false;
    };
    if let Some(pid) = pid {
        if record.pid != pid {
            return false;
        }
    }
    refresh_last_seen_uptime(&mut record);
    if record.expected_exit.is_none() {
        let _ = write_record(family, instance_id, &record);
        return true;
    }
    record.expected_exit = None;
    match write_record(family, instance_id, &record) {
        Ok(()) => true,
        Err(error) => {
            crate::shell::shell_events::record(
                "kernel-lifecycle",
                &format!(
                    "回滚预期退出标记失败（{family}/{instance_id} pid {}）：{error}；随后崩溃可能被误归为预期退出",
                    record.pid
                ),
            );
            false
        }
    }
}

/// 运行期间心跳写入的最小间隔：让最后一次观测值贴近关机时刻，同时避免看护
/// 每次 1.5 秒轮询都完整改写（含 sync）账本文件——30 秒粒度把双内核写入从
/// 约 2.8 万次/天降到约 5.8 千次/天。
const HEARTBEAT_MIN_DELTA_MS: u64 = 30_000;

/// 把账本里的 `last_seen_uptime_ms` 推进到当前 uptime。只在单调前进时更新，
/// 回退/相等不覆盖（保住跨重启证据）。返回是否发生变化。
fn refresh_last_seen_uptime(record: &mut LaunchRecord) -> bool {
    let Some(uptime) = uptime_ms_impl() else {
        return false;
    };
    if let Some(previous) = record.last_seen_uptime_ms {
        if uptime <= previous {
            return false;
        }
    }
    record.last_seen_uptime_ms = Some(uptime);
    true
}

/// 心跳写入纯判定：nonce 必须匹配；已有 last_seen 时只有单调前进且至少达到
/// `HEARTBEAT_MIN_DELTA_MS` 才更新；回退 / 相等绝不覆盖（保住跨重启证据）。
fn heartbeat_should_update(
    recorded_nonce: &str,
    launch_nonce: &str,
    previous_uptime_ms: Option<u64>,
    current_uptime_ms: u64,
) -> bool {
    if recorded_nonce != launch_nonce {
        return false;
    }
    match previous_uptime_ms {
        None => true,
        Some(previous) => {
            current_uptime_ms > previous
                && current_uptime_ms.saturating_sub(previous) >= HEARTBEAT_MIN_DELTA_MS
        }
    }
}

/// 看护线程周期心跳：存活期间把当前单调 uptime 记进账本（最多约每 30 秒一次）。
/// 只更新 nonce 仍匹配的本次启动记录；写盘失败不影响看护。这样机器随后
/// 关机/重启时，下一次启动仍能用「新 boot uptime 是否小于上次最后观测值」
/// 证明重启，而不是只拿启动时刻那个可能小得多的 uptime 比较。
pub fn touch_heartbeat(family: &str, instance_id: &str, launch_nonce: &str) {
    let _guard = crate::lock(ledger_lock());
    let Some(mut record) = read_record(family, instance_id) else {
        return;
    };
    let Some(uptime) = uptime_ms_impl() else {
        return;
    };
    if !heartbeat_should_update(
        &record.launch_nonce,
        launch_nonce,
        record.last_seen_uptime_ms,
        uptime,
    ) {
        return;
    }
    record.last_seen_uptime_ms = Some(uptime);
    let _ = write_record(family, instance_id, &record);
}

/// 纯判定：是否有**不依赖墙上时钟**的证据表明系统已经重启。
pub fn boot_changed(record: &LaunchRecord, boot: &BootSnapshot) -> bool {
    if let (Some(recorded), Some(current)) = (record.boot_id.as_deref(), boot.boot_id.as_deref()) {
        return recorded != current;
    }
    let recorded_uptime = match (record.boot_uptime_ms, record.last_seen_uptime_ms) {
        (Some(launch), Some(seen)) => Some(launch.max(seen)),
        (Some(launch), None) => Some(launch),
        (None, Some(seen)) => Some(seen),
        (None, None) => None,
    };
    if let (Some(recorded), Some(current)) = (recorded_uptime, boot.uptime_ms) {
        // 同一次启动内 uptime 只增不减；低于启动时或最后一次心跳观测值才证明
        // 发生过重启。Fast Startup 保留内核会话时 uptime 不回退，无法证明时
        // 保守按意外退出上报（残余假阳性方向：干净关机后可能报一次崩溃）。
        return current < recorded;
    }
    // 没有足够的单调证据时不猜「关机」，宁可如实报告意外退出，避免墙上时钟
    // 校正造成真实崩溃漏报。
    false
}

/// 写入预期退出标记前的存活判定，优先相信自有 `Child` 句柄：
/// - `try_wait` 返回 `Ok(Some(_))`：子进程已退出（并已回收），绝不能再写标记；
/// - `Ok(None)`：自有子进程明确仍在跑；
/// - 只有查询失败才回退外部 pid 存活探测，且要求明确返回 `Alive`。
///
/// 旧写法 `liveness == Alive || try_wait() == Ok(None)` 存在竞态：liveness 查询
/// 之后、try_wait 之前进程刚退出，OR 仍会写预期标记，把真实崩溃吞掉。
pub fn stop_target_alive(
    child: &mut std::process::Child,
    fallback: impl FnOnce() -> Liveness,
) -> bool {
    match child.try_wait() {
        Ok(Some(_)) => false,
        Ok(None) => true,
        Err(_) => fallback() == Liveness::Alive,
    }
}

/// 纯判定：结合上一份记录、进程存活结论、当前启动快照给出结论。
pub fn classify_previous(
    record: &LaunchRecord,
    liveness: Liveness,
    boot: &BootSnapshot,
) -> PreviousOutcome {
    if let Some(expected) = &record.expected_exit {
        return match liveness {
            Liveness::Alive => PreviousOutcome::StillRunning,
            Liveness::Gone => PreviousOutcome::Expected(expected.reason),
            Liveness::Unknown => PreviousOutcome::Unknown,
        };
    }
    if boot_changed(record, boot) {
        return PreviousOutcome::Expected(ExpectedExitReason::SystemShutdown);
    }
    match liveness {
        Liveness::Alive => PreviousOutcome::StillRunning,
        Liveness::Gone => PreviousOutcome::UnexpectedCrash,
        Liveness::Unknown => PreviousOutcome::Unknown,
    }
}

/// 对账上一份启动记录。退出早于进程时清理 pid 文件；意外退出清理账本让调用方
/// 能在本次启动期间上报一次，之后不会重复上报。
///
/// 与实时看护共用同一把进程内 claim 锁，保证「看护线程删账本上报」与「启动对账」
/// 二者只有一个能认领同一次崩溃。
pub fn reconcile_previous<F>(family: &str, instance_id: &str, liveness: F) -> ReconcileOutcome
where
    F: FnOnce(u32, u16) -> Liveness,
{
    reconcile_previous_with_boot(family, instance_id, liveness, &current_boot_snapshot())
}

pub fn reconcile_previous_with_boot<F>(
    family: &str,
    instance_id: &str,
    liveness: F,
    boot: &BootSnapshot,
) -> ReconcileOutcome
where
    F: FnOnce(u32, u16) -> Liveness,
{
    let _guard = crate::lock(ledger_lock());
    let Some(record) = read_record(family, instance_id) else {
        return ReconcileOutcome::None;
    };
    let state = liveness(record.pid, record.port);
    let outcome = classify_previous(&record, state, boot);
    match outcome {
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
            ReconcileOutcome::Expected { record, reason }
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
    boot: &BootSnapshot,
) -> WatchAction {
    let Some(record) = current else {
        return WatchAction::Stop;
    };
    if record.launch_nonce != my_nonce {
        return WatchAction::Stop;
    }
    if record.expected_exit.is_some() {
        // 停止流程可能先写预期标记再发终止信号；此时进程仍活着/状态未知，看护
        // 必须继续盯着。只有确认 Gone 才算合法退出；若停止失败并回滚标记，看护
        // 会继续运行并在随后真实崩溃时上报。
        return match liveness {
            Liveness::Gone => WatchAction::Stop,
            Liveness::Alive | Liveness::Unknown => WatchAction::Continue,
        };
    }
    if boot_changed(record, boot) {
        return WatchAction::Stop;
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

/// 系统启动以来的等待计时器：只有达到静默窗口才算挂死，持续有进度就继续等；
/// 但总等待时间与最大延长次数都有上限，避免错误循环无限续命。
#[derive(Debug, Clone)]
pub struct ActivityWait {
    silence: Duration,
    max_total: Option<Duration>,
    max_extensions: u32,
    started_ms: u64,
    last_activity_ms: u64,
}

impl ActivityWait {
    /// 无限延长版本（只受静默窗口约束），供纯逻辑测试/调用方自行决定上限。
    #[allow(dead_code, reason = "测试与需要自行控制上限的调用方使用的基础构造器")]
    pub fn new(silence: Duration, now_ms: u64) -> Self {
        Self::with_limits(silence, None, u32::MAX, now_ms)
    }

    pub fn with_limits(
        silence: Duration,
        max_total: Option<Duration>,
        max_extensions: u32,
        now_ms: u64,
    ) -> Self {
        Self {
            silence,
            max_total,
            max_extensions,
            started_ms: now_ms,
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
        let silence_ms = self.silence.as_millis() as u64;
        if now_ms.saturating_sub(self.last_activity_ms) >= silence_ms {
            return true;
        }
        let total_ms = now_ms.saturating_sub(self.started_ms);
        if let Some(max_total) = self.max_total {
            if total_ms >= max_total.as_millis() as u64 {
                return true;
            }
        }
        if self.max_extensions != u32::MAX {
            let cap = silence_ms.saturating_mul(self.max_extensions as u64 + 1);
            if total_ms >= cap {
                return true;
            }
        }
        false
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
            if state == Liveness::Alive {
                touch_heartbeat(&family, &instance_id, &launch_nonce);
            }
            match watch_decision(
                current.as_ref(),
                &launch_nonce,
                state,
                &current_boot_snapshot(),
            ) {
                WatchAction::Stop => return,
                WatchAction::Continue => std::thread::sleep(WATCH_POLL),
                WatchAction::Crash => {
                    let claimed = {
                        let _guard = crate::lock(ledger_lock());
                        let Some(record) = read_record(&family, &instance_id) else {
                            return;
                        };
                        if record.launch_nonce != launch_nonce {
                            return;
                        }
                        if record.expected_exit.is_some() {
                            // 停止流程刚写了预期标记：回到循环按 expected 规则继续看护。
                            None
                        } else {
                            // 先删账本再回调：只有成功删掉的那一个看护 / 对账负责上报。
                            match std::fs::remove_file(ledger_path(&family, &instance_id)) {
                                Ok(()) => Some(record),
                                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                                Err(_) => Some(record),
                            }
                        }
                    };
                    let Some(record) = claimed else {
                        std::thread::sleep(WATCH_POLL);
                        continue;
                    };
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

/// 当前系统启动快照。尽力而为：取不到启动标识时返回空字段，对账退回仅看进程
/// 存活与预期退出标记，不会用墙上时钟猜测关机。
pub fn current_boot_snapshot() -> BootSnapshot {
    let wall_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_secs());
    BootSnapshot {
        wall_secs,
        boot_id: boot_id_impl(),
        uptime_ms: uptime_ms_impl(),
    }
}

/// 当前系统启动时间（Unix 秒，墙上时钟推导），仅用于诊断展示。
#[allow(dead_code, reason = "诊断字段：启动时间展示")]
pub fn boot_time_secs() -> Option<u64> {
    let snapshot = current_boot_snapshot();
    snapshot
        .wall_secs
        .map(|wall| wall.saturating_sub(snapshot.uptime_ms.unwrap_or(0) / 1000))
}

#[cfg(unix)]
fn uptime_ms_impl() -> Option<u64> {
    let mut ts = std::mem::MaybeUninit::<libc::timespec>::zeroed();
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, ts.as_mut_ptr()) };
    if rc != 0 {
        return None;
    }
    let ts = unsafe { ts.assume_init() };
    if ts.tv_sec < 0 || ts.tv_nsec < 0 {
        return None;
    }
    Some((ts.tv_sec as u64).saturating_mul(1000) + (ts.tv_nsec as u64) / 1_000_000)
}

#[cfg(windows)]
fn uptime_ms_impl() -> Option<u64> {
    Some(unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() })
}

#[cfg(not(any(unix, windows)))]
fn uptime_ms_impl() -> Option<u64> {
    None
}

/// 同一次系统启动内 boot uuid 不变，进程内缓存一次即可。内核把 watcher 每
/// 1.5 秒轮询一次 `current_boot_snapshot()`，macOS 不缓存会持续派生 `sysctl`。
#[cfg(target_os = "linux")]
fn boot_id_impl() -> Option<String> {
    static BOOT_ID: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    BOOT_ID
        .get_or_init(|| {
            let value = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
                .ok()
                .map(|text| text.trim().to_string())
                .filter(|value| !value.is_empty());
            if value.is_none() {
                crate::shell::shell_events::record(
                    "kernel-lifecycle",
                    "读取系统 boot_id 失败，进程内缓存 None：本次进程按单调 uptime 回退判定重启",
                );
            }
            value
        })
        .clone()
}

#[cfg(target_os = "macos")]
fn boot_id_impl() -> Option<String> {
    static BOOT_ID: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    BOOT_ID
        .get_or_init(|| {
            let value = std::process::Command::new("/usr/sbin/sysctl")
                .args(["-n", "kern.bootsessionuuid"])
                .output()
                .ok()
                .filter(|output| output.status.success())
                .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
                .filter(|value| !value.is_empty());
            if value.is_none() {
                crate::shell::shell_events::record(
                    "kernel-lifecycle",
                    "读取系统 boot_id 失败，进程内缓存 None：本次进程按单调 uptime 回退判定重启",
                );
            }
            value
        })
        .clone()
}

#[cfg(all(not(target_os = "linux"), not(target_os = "macos")))]
fn boot_id_impl() -> Option<String> {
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

    fn sample_boot() -> BootSnapshot {
        BootSnapshot {
            wall_secs: Some(100_000),
            boot_id: Some("boot-a".into()),
            uptime_ms: Some(500_000),
        }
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
            boot_id: Some("boot-a".into()),
            boot_uptime_ms: Some(500_000),
            process_start_id: Some(123_456),
            last_seen_uptime_ms: Some(500_000),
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
        assert!(
            record.boot_uptime_ms.is_some() || record.boot_id.is_some(),
            "新账本应尽量记录不随墙上时钟跳变的启动标识"
        );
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
        // 回滚只清标记、保留凭据，随后崩溃仍能归因。
        assert!(clear_expected_exit("dsh", "default-dev", Some(4242)));
        assert!(read_record("dsh", "default-dev")
            .expect("凭据仍在")
            .expected_exit
            .is_none());
        drop(_guard);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn ledger_rejects_corrupt_high_schema_and_empty_nonce_records() {
        let home = temp_home("bad-ledger");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let path = ledger_path("dsh", "default-dev");
        std::fs::create_dir_all(path.parent().unwrap()).expect("runtime dir");
        std::fs::write(&path, b"{not json").expect("corrupt ledger");
        assert!(read_record("dsh", "default-dev").is_none());

        let mut high = sample_record();
        high.schema = LEDGER_SCHEMA + 1;
        std::fs::write(&path, serde_json::to_vec(&high).unwrap()).expect("high schema");
        assert!(read_record("dsh", "default-dev").is_none());

        let mut empty = sample_record();
        empty.launch_nonce = "   ".into();
        std::fs::write(&path, serde_json::to_vec(&empty).unwrap()).expect("empty nonce");
        assert!(read_record("dsh", "default-dev").is_none());
        drop(_guard);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn expected_exit_is_not_a_crash_unless_process_still_alive() {
        let boot = sample_boot();
        let mut record = sample_record();
        assert_eq!(
            classify_previous(&record, Liveness::Gone, &boot),
            PreviousOutcome::UnexpectedCrash
        );
        assert_eq!(
            classify_previous(&record, Liveness::Alive, &boot),
            PreviousOutcome::StillRunning
        );
        assert_eq!(
            classify_previous(&record, Liveness::Unknown, &boot),
            PreviousOutcome::Unknown
        );
        record.expected_exit = Some(ExpectedExit {
            reason: ExpectedExitReason::UserStop,
            at_ms: 2_000,
        });
        assert_eq!(
            classify_previous(&record, Liveness::Gone, &boot),
            PreviousOutcome::Expected(ExpectedExitReason::UserStop)
        );
        assert_eq!(
            classify_previous(&record, Liveness::Alive, &boot),
            PreviousOutcome::StillRunning,
            "标了预期退出但进程还活着：停止尚未成功，不能当成干净退出"
        );
        // 停止失败回滚标记后，同一次启动的进程随后崩溃必须回到 UnexpectedCrash。
        record.expected_exit = None;
        assert_eq!(
            classify_previous(&record, Liveness::Gone, &boot),
            PreviousOutcome::UnexpectedCrash
        );
    }

    #[test]
    fn reboot_detection_uses_monotonic_identity_not_wall_clock() {
        let record = sample_record();
        let rebooted = BootSnapshot {
            wall_secs: Some(900_000),
            boot_id: Some("boot-b".into()),
            uptime_ms: Some(10_000),
        };
        assert_eq!(
            classify_previous(&record, Liveness::Gone, &rebooted),
            PreviousOutcome::Expected(ExpectedExitReason::SystemShutdown),
            "boot uuid 变了：属于关机/重启后的预期退出"
        );
        // 墙上时钟校正是同一 boot uuid + uptime 继续增长，不能误判为关机而漏报崩溃。
        let clock_jump = BootSnapshot {
            wall_secs: Some(500_000),
            boot_id: Some("boot-a".into()),
            uptime_ms: Some(600_000),
        };
        assert_eq!(
            classify_previous(&record, Liveness::Gone, &clock_jump),
            PreviousOutcome::UnexpectedCrash,
            "墙上时钟跳变不能把真实崩溃改成 SystemShutdown"
        );
        // Windows：无 boot uuid 时只用 uptime 回退；变小才是重启。
        let mut windows_record = record.clone();
        windows_record.boot_id = None;
        windows_record.boot_uptime_ms = Some(800_000);
        let windows_clock_jump = BootSnapshot {
            wall_secs: Some(500_000),
            boot_id: None,
            uptime_ms: Some(900_000),
        };
        assert_eq!(
            classify_previous(&windows_record, Liveness::Gone, &windows_clock_jump),
            PreviousOutcome::UnexpectedCrash
        );
        let windows_reboot = BootSnapshot {
            wall_secs: None,
            boot_id: None,
            uptime_ms: Some(5_000),
        };
        assert_eq!(
            classify_previous(&windows_record, Liveness::Gone, &windows_reboot),
            PreviousOutcome::Expected(ExpectedExitReason::SystemShutdown)
        );
        // 没有任何单调证据时不猜关机。
        let mut legacy = sample_record();
        legacy.boot_id = None;
        legacy.boot_uptime_ms = None;
        legacy.last_seen_uptime_ms = None;
        assert_eq!(
            classify_previous(&legacy, Liveness::Gone, &BootSnapshot::default()),
            PreviousOutcome::UnexpectedCrash
        );
    }

    #[test]
    fn windows_heartbeat_detects_reboot_when_new_uptime_exceeds_launch_uptime() {
        let minutes = |value: u64| value * 60_000;
        let mut record = sample_record();
        record.boot_id = None;
        record.boot_uptime_ms = Some(minutes(5));
        // 启动后又运行了 2 小时：关机前心跳记录贴近真实旧 boot uptime。
        record.last_seen_uptime_ms = Some(minutes(125));
        // 重启后 30 分钟才再次启动：新 boot uptime 已超过旧「启动时刻」的
        // 5 分钟，但低于最后观测到的 125 分钟 → 仍能证明发生过重启。
        let rebooted = BootSnapshot {
            wall_secs: None,
            boot_id: None,
            uptime_ms: Some(minutes(30)),
        };
        assert!(record.boot_uptime_ms.unwrap() < rebooted.uptime_ms.unwrap());
        assert_eq!(
            classify_previous(&record, Liveness::Gone, &rebooted),
            PreviousOutcome::Expected(ExpectedExitReason::SystemShutdown),
            "跨启动新 uptime 超过旧启动 uptime 时，心跳仍能证明重启"
        );
        // 新 boot 已经运行得比旧 boot 最后一次观测更久：无法证明重启，不猜，
        // 按意外退出保守上报（残余假阳性方向）。
        let later = BootSnapshot {
            uptime_ms: Some(minutes(180)),
            ..rebooted.clone()
        };
        assert_eq!(
            classify_previous(&record, Liveness::Gone, &later),
            PreviousOutcome::UnexpectedCrash
        );
        // 旧版本账本没有心跳字段时同样是无法证明的方向。
        let legacy = LaunchRecord {
            last_seen_uptime_ms: None,
            ..record.clone()
        };
        assert_eq!(
            classify_previous(&legacy, Liveness::Gone, &rebooted),
            PreviousOutcome::UnexpectedCrash
        );
        // 心跳记录也支持跨启动前仍活着的看护判断。
        assert_eq!(
            watch_decision(Some(&record), &"a".repeat(32), Liveness::Gone, &rebooted),
            WatchAction::Stop
        );
    }

    #[test]
    fn heartbeat_requires_matching_nonce_and_never_moves_backwards_or_spams_writes() {
        assert!(!heartbeat_should_update("a", "b", Some(100_000), 200_000));
        assert!(
            !heartbeat_should_update("a", "a", Some(100_000), 99_999),
            "回退不能覆盖已记录的最后观测值"
        );
        assert!(!heartbeat_should_update("a", "a", Some(100_000), 100_000));
        assert!(
            !heartbeat_should_update("a", "a", Some(100_000), 129_999),
            "不足最小间隔不写账本，避免 1.5s 轮询写放大"
        );
        assert!(heartbeat_should_update("a", "a", Some(100_000), 130_000));
        assert!(heartbeat_should_update("a", "a", None, 5));

        let home = temp_home("heartbeat");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let nonce = record_launch(
            "dsh",
            "default-dev",
            std::process::id(),
            3091,
            Some("0.8.10"),
        );
        let mut record = read_record("dsh", "default-dev").expect("record");
        let baseline = record.last_seen_uptime_ms.expect("记录启动时心跳");
        record.last_seen_uptime_ms = Some(baseline.saturating_sub(60_000));
        let lowered = record.last_seen_uptime_ms;
        write_record("dsh", "default-dev", &record).expect("write lowered heartbeat");
        let wrong = "b".repeat(32);
        touch_heartbeat("dsh", "default-dev", &wrong);
        assert_eq!(
            read_record("dsh", "default-dev")
                .expect("record")
                .last_seen_uptime_ms,
            lowered,
            "nonce 不匹配的心跳不得改写账本"
        );
        touch_heartbeat("dsh", "default-dev", &nonce);
        let advanced = read_record("dsh", "default-dev")
            .expect("record")
            .last_seen_uptime_ms
            .expect("updated");
        assert!(
            advanced >= baseline,
            "匹配 nonce 且超过最小间隔时应推进心跳：{advanced} < {baseline}"
        );
        let future = advanced.saturating_add(10_000_000);
        record.last_seen_uptime_ms = Some(future);
        write_record("dsh", "default-dev", &record).expect("write future heartbeat");
        touch_heartbeat("dsh", "default-dev", &nonce);
        assert_eq!(
            read_record("dsh", "default-dev")
                .expect("record")
                .last_seen_uptime_ms,
            Some(future),
            "当前 uptime 小于记录值（回退）时不得覆盖"
        );
        drop(_guard);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn stop_target_alive_prefers_own_child_over_race_prone_liveness() {
        let mut exited = crate::skills::store_owner::spawn_exiting();
        assert!(
            !stop_target_alive(&mut exited, || Liveness::Alive),
            "自有 Child 已退出时，即使外部 liveness 说 Alive 也不能写预期退出标记"
        );
        let mut running = crate::skills::store_owner::spawn_sleeper();
        assert!(
            stop_target_alive(&mut running, || Liveness::Gone),
            "自有 Child try_wait=Ok(None) 即确认仍在跑，不依赖外部探测"
        );
        let _ = running.kill();
        let _ = running.wait();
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
    fn rollback_after_failed_stop_still_reports_later_crash() {
        let home = temp_home("rollback-stop");
        let _guard = crate::tests::scoped_xlink_home(&home);
        record_launch("dsh", "default-dev", 4242, 3091, Some("0.8.10"));
        assert!(mark_expected_exit(
            "dsh",
            "default-dev",
            Some(4242),
            ExpectedExitReason::UserStop
        ));
        // 模拟停止 StillAlive/Unknown：回滚预期标记。
        assert!(clear_expected_exit("dsh", "default-dev", Some(4242)));
        // 进程随后真的崩溃：必须回到意外崩溃而不是静默 Expected。
        let outcome = reconcile_previous("dsh", "default-dev", |_, _| Liveness::Gone);
        assert!(matches!(outcome, ReconcileOutcome::UnexpectedCrash { .. }));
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
        let boot = sample_boot();
        assert_eq!(
            watch_decision(Some(&record), &"a".repeat(32), Liveness::Alive, &boot),
            WatchAction::Continue
        );
        assert_eq!(
            watch_decision(Some(&record), &"a".repeat(32), Liveness::Gone, &boot),
            WatchAction::Crash
        );
        assert_eq!(
            watch_decision(Some(&record), &"a".repeat(32), Liveness::Unknown, &boot),
            WatchAction::Continue
        );
        assert_eq!(
            watch_decision(Some(&record), &"b".repeat(32), Liveness::Gone, &boot),
            WatchAction::Stop,
            "nonce 不匹配说明已被新一次启动替换，不是本实例崩溃"
        );
        let mut expected = record.clone();
        expected.expected_exit = Some(ExpectedExit {
            reason: ExpectedExitReason::Restart,
            at_ms: 2_000,
        });
        assert_eq!(
            watch_decision(Some(&expected), &"a".repeat(32), Liveness::Gone, &boot),
            WatchAction::Stop
        );
        assert_eq!(
            watch_decision(Some(&expected), &"a".repeat(32), Liveness::Alive, &boot),
            WatchAction::Continue,
            "预期标记写入后进程还活着（停止进行中或失败）：看护不能提前退出"
        );
        assert_eq!(
            watch_decision(Some(&expected), &"a".repeat(32), Liveness::Unknown, &boot),
            WatchAction::Continue
        );
        let rebooted = BootSnapshot {
            wall_secs: Some(900_000),
            boot_id: Some("boot-b".into()),
            uptime_ms: Some(1_000),
        };
        assert_eq!(
            watch_decision(Some(&record), &"a".repeat(32), Liveness::Gone, &rebooted),
            WatchAction::Stop,
            "系统重启后不能报崩溃"
        );
        let clock_jump = BootSnapshot {
            wall_secs: Some(900_000),
            boot_id: Some("boot-a".into()),
            uptime_ms: Some(600_000),
        };
        assert_eq!(
            watch_decision(Some(&record), &"a".repeat(32), Liveness::Gone, &clock_jump),
            WatchAction::Crash,
            "墙上时钟跳变不能让看护漏报真实崩溃"
        );
        assert_eq!(
            watch_decision(None, &"a".repeat(32), Liveness::Gone, &boot),
            WatchAction::Stop
        );
    }

    #[test]
    fn watcher_and_reconcile_claim_the_same_crash_only_once() {
        let home = temp_home("watcher-claim");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let nonce = record_launch("dsh", "default-dev", 4242, 3091, Some("0.8.10"));
        let (tx, rx) = std::sync::mpsc::channel();
        spawn_watcher(
            "dsh",
            "default-dev",
            &nonce,
            4242,
            3091,
            |_, _| Liveness::Gone,
            move |_| {
                let _ = tx.send(());
            },
        );
        let reconciled = matches!(
            reconcile_previous("dsh", "default-dev", |_, _| Liveness::Gone),
            ReconcileOutcome::UnexpectedCrash { .. }
        );
        let watched = rx.recv_timeout(Duration::from_secs(2)).is_ok();
        assert_eq!(
            u8::from(reconciled) + u8::from(watched),
            1,
            "看护与启动对账只能认领一次崩溃（reconciled={reconciled}, watched={watched}）"
        );
        assert!(read_record("dsh", "default-dev").is_none());
        drop(_guard);
        let _ = std::fs::remove_dir_all(&home);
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

    #[test]
    fn activity_wait_has_total_and_extension_caps_even_with_constant_progress() {
        let mut wait = ActivityWait::with_limits(
            Duration::from_secs(120),
            Some(Duration::from_secs(900)),
            2,
            0,
        );
        // 每 100 秒写一次进度：最大延长 2 次 ⇒ 最多 3 个 120 秒窗口 = 360 秒。
        for step in 1..=3 {
            let now = step * 100_000;
            wait.observe(now, true);
            assert!(!wait.stalled(now));
        }
        wait.observe(359_000, true);
        assert!(wait.stalled(360_000), "超过最大延长次数后必须超时");
        let mut total_capped = ActivityWait::with_limits(
            Duration::from_secs(120),
            Some(Duration::from_secs(900)),
            100,
            0,
        );
        for now in (100_000..=900_000).step_by(100_000) {
            total_capped.observe(now, true);
        }
        assert!(
            total_capped.stalled(900_000),
            "总等待上限必须独立生效，即使持续有进度"
        );
    }
}
