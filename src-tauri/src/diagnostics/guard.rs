//! 工作台启动容错：看门狗、归因、渐进式插件停用以及故障上报。
//!
//! [`guarded_start`] 把内核启动封装在看门狗中。派生出的子进程必须在
//! [`READY_TIMEOUT_SECS`] 内应答端口，或者自行退出；任一未就绪的结果
//! 都会触发对内核日志末尾的归因分析，然后最多进行三次启动尝试，逐步
//! 切到更保守的接线状态：
//!
//! 1. 按原接线启动（防护之前的行为）；
//! 2. 通过隔离注册表停用日志中指出的可疑插件；
//! 3. 安全模式——停用所有第三方插件。
//!
//! 即便安全模式仍无法启动，流程也会把恢复前的接线和隔离状态复原，并
//! 上报一个不可恢复的 [`Incident`]，附带可操作的下一步提示。每一次已
//! 恢复的结果都会持久化其隔离记录，这样管理面板能为每个可疑项提供
//! 「保持禁用 / 重新启用 / 移除」的决策，而不是留下一个无法启动的工
//! 作台。
use crate::kernel;
use crate::kernel::kernel_evidence::is_ambiguous_combo_line;
use crate::kernel::lifecycle_state::{self, ExpectedExitReason, LaunchRecord};
use crate::kernel::start_failure::{StartFailure, StartFailureCode, StartStage};
use crate::plugins;
use crate::plugins::quarantine::QuarantineItem;
use crate::shell::process::read_tail;
use crate::shell::shutdown;
use crate::{kernel::kernel_evidence, shell::settings};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};
/// 看门狗在判定启动挂起并杀掉进程前，会等待派生内核应答端口的最长时
/// 间。热缓存下通常只需几秒，但 Windows 上同一份健康内核冷启动实测
/// 需要 50 秒，且监听前可能没有任何日志。不能在 30 秒时把它当作挂起
/// 杀掉；保留两分钟的硬上限，进程提前退出时仍立即报告失败。
const READY_TIMEOUT_SECS: u64 = 120;
/// 连续有进度时的总等待上限（15 分钟），防止错误循环无限续命。
const READY_TOTAL_LIMIT_SECS: u64 = 15 * 60;
/// 允许的最大延长次数：每次进度可把窗口顺延，但不得超过总上限。
const READY_MAX_EXTENSIONS: u32 = 12;
/// 监听正在启动的子进程时的轮询间隔。
const WATCH_POLL_MILLIS: u64 = 500;
/// 壳开始退出、本次启动被取消时对外的统一文案。启动报告的 warning 与
/// 失败轨迹共用一份，避免两处各写一句、改一处漏一处。
const ABORTED_WARNING: &str = "壳正在退出，已取消启动";
/// 归因时从 `kernel.log` 读取的尾部长度。堆栈信息加 Loader 输出已经
/// 足够完整，完整日志无论如何都保留在磁盘上。
const LOG_TAIL_BYTES: u64 = 32 * 1024;
/// 一次故障上报中报告的可疑项数量上限。启动失败通常牵涉不到几个以
/// 上的插件；这一上限保证故障面板的可读性。
const MAX_SUSPECTS: usize = 8;
/// 单个可疑项的证据摘录上限，按字符计。
const EVIDENCE_MAX_CHARS: usize = 480;
/// 一条日志证据指向的插件或内核组件。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Suspect {
    /// `plugin` 或 `kernel`。
    pub kind: String,
    /// 插件为商店 id，内核则为内核版本号。
    pub id: String,
    /// 在 UI 中按原样显示的展示名。
    pub name: String,
    /// 归因依据的日志摘录，按需在 UI 中展示。
    pub evidence: String,
}
/// 一次防护式启动的结果，持久化到数据目录中，使故障信息在 Shell 重
/// 启后仍能保留，并被后续消息引用。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Incident {
    /// 停用某些插件后的重试是否成功启动了工作台。
    pub recovered: bool,
    /// 工作台当前是否在没有部分第三方插件的状态下运行（仅对已恢复的
    /// 故障有效）。
    pub safe_mode: bool,
    /// 作为面板标题的一小段摘要（简体中文）。
    pub message: String,
    pub suspects: Vec<Suspect>,
    /// 防护模块依次尝试过的操作的可读记录。
    pub attempts: Vec<String>,
    /// 归因时刻的 `kernel.log` 末尾片段。
    pub log_tail: String,
    /// `kernel.log` 的完整路径，供「打开日志」动作使用。
    pub log_path: String,
    /// 未恢复时给出的可操作下一步（简体中文）。
    pub hint: Option<String>,
    /// 自纪元以来的秒数，用于显示。
    pub at: u64,
    /// 用于在面板中选择处理动作的高层归因。
    #[serde(default)]
    pub cause: String,
    /// 当故障来自一个已加载但不健康的页面时，由 Shell 注入的探针捕
    /// 获的前端健康证据。
    #[serde(default)]
    pub health: Option<HealthReport>,
    /// 写下这份事故的那次启动的运行记录 id（`run.rs`）。
    ///
    /// 事故面板的「查看启动诊断」靠它跳到那条运行记录；运行记录的裁剪
    /// 也靠它做引用保护——删掉一条正被事故面板展示的记录，会让用户在
    /// 处置故障的路上点进一个空页面。
    ///
    /// **线上名是 `runId`**：前端（`store.js` / 事故面板 / 概览横幅）按
    /// camelCase 读它，而本结构体刻意**不走 `rename_all`**——`last-incident.json`
    /// 跨版本存活，其余字段的 snake_case 名字（`log_path` / `log_tail`）是既有
    /// 落盘契约。`run_id` 只作为旧版文件的读入别名（改名不能把升级用户手上
    /// 那份事故记录变成读不出来的坏文件）。
    #[serde(
        rename = "runId",
        alias = "run_id",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub run_id: Option<String>,
    /// 稳定原因代码（`kernel/start_failure.rs` 的 `StartFailureCode`）。旧的
    /// `last-incident.json` 没有这两个字段，读入按 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<String>,
    /// 失败发生阶段（`StartStage` 的稳定字符串）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_stage: Option<String>,
    /// 本次启动前对账到的上一次内核意外退出摘要。即使本次启动失败覆盖了
    /// `last-incident.json`，也能在同一个事故面板里看到崩溃信息；只附加一次。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior_crash: Option<PriorCrash>,
    /// 该崩溃事故是否已在崩溃发生时实时提示过（看护线程的 `harness-fault`）。
    /// 已在运行时提示过的事故在下次启动成功时只清理、不再重复弹出。
    #[serde(default, skip_serializing_if = "is_false")]
    pub crash_notified: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// 附加在启动事故里的上一轮崩溃摘要（只在当次事故里出现一次）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PriorCrash {
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_stage: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub log_path: String,
    pub at: u64,
}
/// 由注入的 Shell 探针发送的前端健康信号。命令层会在该结构被写入故
/// 障文件前对每一段字符串做校验并加上长度上限，避免坏页面无限增长故
/// 障文件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct HealthReport {
    pub kind: String,
    pub message: String,
    pub stack: String,
    pub page_url: String,
}
/// 防护过的 `start_kernel` 命令的结果负载。
#[derive(Debug, Clone, Serialize)]
pub struct StartReport {
    pub port: u16,
    /// 命令返回时工作台是否正在提供服务。
    pub running: bool,
    /// 反映「隔离注册表非空」的便利标志位。
    pub safe_mode: bool,
    pub incident: Option<Incident>,
    /// 启动过程中的非致命异常（例如同一数据目录下还有上一个内核进程存活）。
    ///
    /// 这些情况不该把启动判成失败——内核确实起来了、会话能用——但也不能只写
    /// stderr：用户看不到，两个内核同时占着同一个数据目录这件事就没人处理。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// 本次启动的运行记录 id（`run.rs`）。
    ///
    /// **前端靠它确认「我拿到的是不是事件里那条」**（设计 §4.3 最后一条）。
    /// 没有它，前端只能靠「最近一条」去猜——两次启动挨得近时就会读到
    /// 上一条的时间线，而那份记录描述的是上一次的事。
    ///
    /// **线上名是 `runId`**（前端按 camelCase 读；本结构体不走 `rename_all`
    /// 是因为 `Incident` 里那些字段另有落盘兼容约束，见上）。
    #[serde(rename = "runId", skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
}
/// 防护模块启动子进程、重新接线以及回滚所需的一切信息。
pub struct GuardDeps<'a> {
    pub data_dir: &'a Path,
    pub settings: &'a settings::Settings,
    /// 已校验的 node 可执行文件，用于派生内核子进程。
    pub node_path: &'a Path,
    /// 接线或恢复确实需要安装依赖时才请求 pnpm。
    pub resolve_pnpm: &'a plugins::center::ResolvePnpm<'a>,
    /// 内核族（dev plan §4 release threshold 多实例日志区分）。
    pub family: &'a str,
    /// 实例 id。
    pub instance_id: &'a str,
    /// 启动诊断的阶段观察者；`None` = 本次启动不落记录（测试与不关心诊断
    /// 的调用方）。
    pub observer: Option<&'a mut dyn StageObserver>,
}

/// 看护的阶段观察者。实现见 [`crate::diagnostics::startup_run::WatchObserver`]。
///
/// 阶段枚举 [`WatchPhase`] 定义在模型层（`run`）而不是这里：看护只负责说
/// 「发生了什么」，而「怎么说、在哪落盘」是诊断层的事。枚举若留在本文件，
/// `startup_run` 就要反过来引用看护，形成环。
pub use super::run::WatchPhase;

/// 事故持久化住在 `startup_run`：那才是「事故文件属于哪条诊断链」的答案所在，
/// 而看护只负责产生事故。
use super::startup_run::{load_incident, peek_or_migrate_crash, save_incident, save_pending_crash};

pub trait StageObserver {
    /// 一个阶段推进了。`attempt` 只在看护重试时给。
    fn on_stage(&mut self, phase: WatchPhase, attempt: Option<u32>);
}

/// 事故归因的读时改判（见 `startup_run::load_incident`）。
pub(crate) fn reclassify(incident: &mut Incident) {
    reclassify_frontend_bundle_incident(incident);
}

/// 事故文本脱敏：复用诊断运行记录的 `sanitize`（home 折叠为 ~、令牌形状剥离）。
/// 事故会进 UI 与日志，绝对路径/令牌不应原样外露。`log_tail` 与前端健康
/// 证据（message/stack/page_url）保留完整长度，只脱敏不截断，避免 480 字符
/// 上限把堆栈尾部和诊断线索切掉。
pub(crate) fn sanitize_incident(incident: &mut Incident) {
    let sanitize = crate::diagnostics::run::sanitize;
    let preserve = crate::diagnostics::run::sanitize_preserving_length;
    incident.message = sanitize(&incident.message);
    if let Some(hint) = incident.hint.as_mut() {
        *hint = sanitize(hint);
    }
    incident.log_path = sanitize(&incident.log_path);
    incident.log_tail = preserve(&incident.log_tail);
    for attempt in incident.attempts.iter_mut() {
        *attempt = sanitize(attempt);
    }
    for suspect in incident.suspects.iter_mut() {
        suspect.evidence = sanitize(&suspect.evidence);
    }
    if let Some(health) = incident.health.as_mut() {
        sanitize_health(health);
    }
    if let Some(prior) = incident.prior_crash.as_mut() {
        prior.message = sanitize(&prior.message);
        prior.log_path = sanitize(&prior.log_path);
    }
}

/// 前端健康报告的脱敏口径：只脱敏、不截断（保留堆栈尾部证据）。
/// 落盘与运行时事故去重共用它，两边必须比较同一份文本。
fn sanitize_health(health: &mut HealthReport) {
    let preserve = crate::diagnostics::run::sanitize_preserving_length;
    health.message = preserve(&health.message);
    health.stack = preserve(&health.stack);
    health.page_url = preserve(&health.page_url);
}

/// 把 pending 的上一轮崩溃事故折成摘要挂到当前事故上。**只读取、不消费**：
/// pending 独立保留到成功启动 `consume_crash_on_success`，这样连续多次失败
/// 每次都能看到同一崩溃摘要，不会被第二次失败覆盖丢失。
pub(crate) fn attach_prior_crash(data_dir: &Path, incident: &mut Incident) {
    if incident.prior_crash.is_some() {
        return;
    }
    let Some(crash) = peek_or_migrate_crash(data_dir) else {
        return;
    };
    incident.prior_crash = Some(PriorCrash {
        message: crash.message,
        reason_code: crash.reason_code,
        failure_stage: crash.failure_stage,
        log_path: crash.log_path,
        at: crash.at,
    });
}

/// 已有事故落盘前的统一收尾：挂上 pending 崩溃摘要、脱敏，再写入。
pub(crate) fn publish_incident(data_dir: &Path, incident: &mut Incident, pending_crash: bool) {
    if pending_crash {
        attach_prior_crash(data_dir, incident);
    }
    sanitize_incident(incident);
    save_incident(data_dir, incident);
}

/// recovered 成功事故已经把 pending 崩溃摘要展示进 `prior_crash` 后，静默消费
/// pending：下一次干净成功不得再次弹出同一崩溃；recovered `last-incident` 保留
/// 给面板与概览横幅展示。失败事故不走这里（pending 要留到成功或重复失败展示）。
pub(crate) fn consume_attached_prior_crash(data_dir: &Path, incident: &Incident) {
    if incident.prior_crash.is_some() {
        let _ = crate::diagnostics::startup_run::take_pending_crash(data_dir);
    }
}

/// 事故文件路径。本模块的测试要断言它落过盘，而事故持久化本体已经搬到
/// `startup_run`。
#[cfg(test)]
fn incident_path(data_dir: &Path) -> PathBuf {
    super::startup_run::incident_path(data_dir)
}
impl GuardDeps<'_> {
    /// 报一个阶段（第 1 次尝试不带 attempt）。
    fn observe(&mut self, phase: WatchPhase) {
        self.observe_attempt(phase, None);
    }

    /// 报一个阶段，并标明这是第几次尝试。
    fn observe_attempt(&mut self, phase: WatchPhase, attempt: Option<u32>) {
        if let Some(observer) = self.observer.as_deref_mut() {
            observer.on_stage(phase, attempt);
        }
    }
}
fn kernel_log_path(deps: &GuardDeps<'_>) -> PathBuf {
    // 取当天的轮转内核日志的末尾；更早日期的文件仍然可以通过
    // `read_log_file` 拿来进行更深入的分析，但启动失败归因总是希望拿
    // 到最新的证据。
    kernel::lifecycle::current_kernel_log_path(deps.data_dir, deps.family, deps.instance_id)
}
// --- 看门狗 ---------------------------------------------------------------
#[derive(Debug)]
enum WatchVerdict {
    Ready,
    Exited(std::process::ExitStatus),
    /// 静默窗口 / 总上限到期：带上停止子进程的真实结论，调用方据此决定能否
    /// 写 `startup_failure` 预期标记。
    Hung(kernel::lifecycle::StopOutcome),
    /// 壳开始退出：看门狗尝试终止子进程并带回 `StopOutcome`，调用方不要再
    /// 重试或隔离插件；只有确认停止才写预期标记。
    Aborted(kernel::lifecycle::StopOutcome),
}
/// 监听一个刚刚派生的内核，直至端口应答、进程退出、壳退出或达到截止时间。
/// 被判为挂起或取消的子进程会在此处被终止（整体进程组，与「关闭工作台」
/// 拆解内核时的方式一致），这样半启动的实例不会残留并稍后冒充一个正在
/// 运行的工作台。
fn watch_child(
    child: &mut Child,
    port: u16,
    log_path: &Path,
    cancelled: &dyn Fn() -> bool,
    on_extended: &mut dyn FnMut(Duration),
) -> WatchVerdict {
    watch_child_with_activity(
        child,
        port,
        Duration::from_secs(READY_TIMEOUT_SECS),
        cancelled,
        &|| kernel_log_activity(log_path),
        on_extended,
    )
}

#[cfg(test)]
fn watch_child_for(
    child: &mut Child,
    port: u16,
    timeout: Duration,
    cancelled: &dyn Fn() -> bool,
) -> WatchVerdict {
    watch_child_with_activity(child, port, timeout, cancelled, &|| None, &mut |_| {})
}

/// 同前缀内核日志（含跨午夜的新日期文件与轮转备份）最近一次写入时刻；
/// 没有日志返回 None。写入时刻变化视为「内核仍在产出进度」——慢启动的
/// 插件加载 / 编译阶段往往持续写日志，跨午夜后写入会落到新日期文件。
fn kernel_log_activity(path: &Path) -> Option<u64> {
    kernel::lifecycle::latest_log_write_epoch_ms(path)
}

/// 启动等待计时器：静默窗口 + 总上限（15 分钟）+ 最大延长次数（12）。
/// 抽成函数让测试能验证与生产完全一致的上限配置。
fn start_wait(timeout: Duration) -> lifecycle_state::ActivityWait {
    lifecycle_state::ActivityWait::with_limits(
        timeout,
        Some(Duration::from_secs(READY_TOTAL_LIMIT_SECS)),
        READY_MAX_EXTENSIONS,
        0,
    )
}

/// 等待内核就绪的核心循环。
///
/// 初始静默窗口仍是 `timeout`，但**只有连续静默满这个窗口才会判挂死并终止**：
/// 日志持续增长（或端口已监听——循环开头直接 Ready）时窗口随每次进度顺延，
/// 不因总耗时超过固定时长就杀掉仍在工作的内核。没有任何进度时行为与以前一致。
fn watch_child_with_activity(
    child: &mut Child,
    port: u16,
    timeout: Duration,
    cancelled: &dyn Fn() -> bool,
    activity: &dyn Fn() -> Option<u64>,
    on_extended: &mut dyn FnMut(Duration),
) -> WatchVerdict {
    watch_child_with_stop(
        child,
        port,
        timeout,
        cancelled,
        activity,
        on_extended,
        &mut |child| kernel::lifecycle::stop(child),
    )
}

/// 看门狗停止子进程这一步可注入（测试模拟 `StillAlive` / `Unknown` 免依赖
/// 系统权限），返回值原样带回给 `boot_once` 做预期退出标记决策。
fn watch_child_with_stop(
    child: &mut Child,
    port: u16,
    timeout: Duration,
    cancelled: &dyn Fn() -> bool,
    activity: &dyn Fn() -> Option<u64>,
    on_extended: &mut dyn FnMut(Duration),
    stop_child: &mut dyn FnMut(&mut Child) -> kernel::lifecycle::StopOutcome,
) -> WatchVerdict {
    let started = Instant::now();
    let timeout_ms = timeout.as_millis() as u64;
    let mut wait = start_wait(timeout);
    let mut last_activity = activity();
    let mut extended = false;
    loop {
        if cancelled() {
            let outcome = stop_child(child);
            return WatchVerdict::Aborted(outcome);
        }
        if kernel::lifecycle::port_open(port) {
            return WatchVerdict::Ready;
        }
        if let Ok(Some(status)) = child.try_wait() {
            return WatchVerdict::Exited(status);
        }
        // OS 级 wait 出错（`Err` 分支）意味着无法获知子进程状态；继续轮询
        // 端口，以便健康的启动仍然能在竞速中胜出。
        let elapsed = started.elapsed();
        let now_ms = elapsed.as_millis() as u64;
        let current = activity();
        let progressed = match (last_activity, current) {
            (Some(previous), Some(current)) => current != previous,
            (None, Some(_)) => true,
            _ => false,
        };
        if progressed {
            last_activity = current;
        }
        wait.observe(now_ms, progressed);
        if wait.stalled(now_ms) {
            let outcome = stop_child(child);
            return WatchVerdict::Hung(outcome);
        }
        if !extended && now_ms >= timeout_ms {
            extended = true;
            on_extended(elapsed);
        }
        std::thread::sleep(Duration::from_millis(WATCH_POLL_MILLIS));
    }
}

/// 停止未确认后做最后一次有界等待的时间上限，避免在启动/退出路径上拖长，
/// 也绝不对未确认退出的子进程调用无界 `child.wait()`。
const WATCHDOG_STOP_CONFIRM_TIMEOUT: Duration = Duration::from_secs(2);

/// 看门狗判定 Hung / Aborted 后对子进程的收尾。只有确认停止才写
/// `startup_failure` 预期标记；停止结果仍是 `StillAlive` / `Unknown` 时**不写
/// 预期标记**（保留账本让残留进程随后真实崩溃仍可按意外退出上报），并如实
/// 返回清理失败说明。`confirm_exit` 只在未确认停止时做有界复查，测试可注入。
fn settle_watchdog_stop_with(
    child: &mut Child,
    port: u16,
    outcome: kernel::lifecycle::StopOutcome,
    family: &str,
    instance_id: &str,
    confirm_exit: &dyn Fn(u32, Option<u16>, Duration) -> bool,
) -> Result<(), String> {
    let pid = child.id();
    let stopped = outcome == kernel::lifecycle::StopOutcome::Stopped
        || confirm_exit(pid, Some(port), WATCHDOG_STOP_CONFIRM_TIMEOUT);
    let marked = if stopped {
        // 已确认退出/回收：短暂 `try_wait` 只做非阻塞收尸，不调用无界 wait。
        let _ = child.try_wait();
        lifecycle_state::mark_expected_exit(
            family,
            instance_id,
            Some(pid),
            ExpectedExitReason::StartupFailure,
        )
    } else {
        false
    };
    let result = if stopped {
        Ok(())
    } else {
        Err(outcome
            .failure(pid)
            .unwrap_or_else(|| format!("无法确认内核进程 {pid} 是否已停止；清理结果未确认")))
    };
    kernel::lifecycle::stop_with_expected_exit(family, instance_id, pid, marked, || result)
}

fn settle_watchdog_stop(
    child: &mut Child,
    port: u16,
    outcome: kernel::lifecycle::StopOutcome,
    family: &str,
    instance_id: &str,
) -> Result<(), String> {
    settle_watchdog_stop_with(
        child,
        port,
        outcome,
        family,
        instance_id,
        &|pid, port, timeout| {
            matches!(
                kernel::lifecycle::wait_pid_identity(pid, port, timeout),
                kernel::lifecycle::PidIdentity::Gone | kernel::lifecycle::PidIdentity::NotOurs
            )
        },
    )
}

/// 收尾 Hung/Aborted 的已停进程并生成可拼进 detail/日志的清理说明。
fn settle_watchdog_stop_note(
    child: &mut Child,
    port: u16,
    outcome: kernel::lifecycle::StopOutcome,
    family: &str,
    instance_id: &str,
) -> (Option<String>, String) {
    let cleanup_failure = settle_watchdog_stop(child, port, outcome, family, instance_id).err();
    let note = cleanup_failure
        .as_deref()
        .map(|message| format!("；清理失败：{message}"))
        .unwrap_or_default();
    (cleanup_failure, note)
}

/// 构造并落盘一次 recovered（停用可疑插件 / 安全模式）启动成功事故：挂上
/// pending 崩溃摘要后静默消费 pending，避免下一次干净成功重复弹同一崩溃。
fn publish_recovered_incident(
    deps: &GuardDeps<'_>,
    verdict: &BootVerdict,
    message: String,
    suspects: Vec<Suspect>,
    attempts: Vec<String>,
    log_tail: String,
) -> Incident {
    let recovered_code = verdict.failure_fields().map(|(code, _)| code.as_str());
    let recovered_stage = verdict.failure_fields().map(|(_, stage)| stage.as_str());
    let mut incident = Incident {
        recovered: true,
        safe_mode: true,
        message,
        suspects,
        attempts,
        log_tail,
        log_path: kernel_log_path(deps).display().to_string(),
        hint: None,
        at: crate::shell::process::epoch_secs(),
        cause: String::from("plugin"),
        health: None,
        run_id: None,
        reason_code: recovered_code.map(str::to_string),
        failure_stage: recovered_stage.map(str::to_string),
        prior_crash: None,
        crash_notified: false,
    };
    publish_incident(deps.data_dir, &mut incident, true);
    consume_attached_prior_crash(deps.data_dir, &incident);
    incident
}

enum BootVerdict {
    Ready,
    /// 进程被拉起来了，但没能在就绪前提供服务（崩溃 / 端口竞态 / 挂起）——
    /// 这时内核日志里可能有归因证据。
    Failed {
        detail: String,
        code: StartFailureCode,
        stage: StartStage,
    },
    /// 内核**根本没有被派生出来**：端口被无关进程占用、激活版本未安装、
    /// 日志目录不可写……这类失败与第三方插件无关，日志里也不会有任何插件
    /// 证据，因此绝不能用来触发"停用插件"。
    SpawnFailed {
        detail: String,
        code: StartFailureCode,
        stage: StartStage,
    },
    Hung {
        cleanup_failure: Option<String>,
    },
    /// 壳开始退出，本次启动已取消。不得再重试、隔离插件或写事故。
    Aborted {
        cleanup_failure: Option<String>,
    },
}
impl BootVerdict {
    fn reason(&self) -> String {
        match self {
            BootVerdict::Ready => String::from("启动成功"),
            BootVerdict::Failed { detail, .. } => detail.clone(),
            BootVerdict::SpawnFailed { detail, .. } => detail.clone(),
            BootVerdict::Hung { cleanup_failure } => {
                let base = format!(
                    "等待内核就绪超时（静默窗口 {READY_TIMEOUT_SECS} 秒或总等待上限 {READY_TOTAL_LIMIT_SECS} 秒内没有有效进度）"
                );
                match cleanup_failure {
                    Some(message) => format!("{base}；{message}"),
                    None => base,
                }
            }
            BootVerdict::Aborted { cleanup_failure } => match cleanup_failure {
                Some(message) => format!("{ABORTED_WARNING}；{message}"),
                None => String::from(ABORTED_WARNING),
            },
        }
    }

    fn failure_fields(&self) -> Option<(StartFailureCode, StartStage)> {
        match self {
            BootVerdict::Failed { code, stage, .. }
            | BootVerdict::SpawnFailed { code, stage, .. } => Some((*code, *stage)),
            BootVerdict::Hung { .. } => {
                Some((StartFailureCode::ReadyTimeout, StartStage::WaitReady))
            }
            BootVerdict::Aborted { .. } => {
                Some((StartFailureCode::StartupAborted, StartStage::WaitReady))
            }
            BootVerdict::Ready => None,
        }
    }
}

/// 退出期间取消启动时返回给调用方的报告。`running: false` 是此刻的事实；
/// warning 让事件日志留下可查的原因（含取消时未能确认停止的清理失败）。
fn aborted_report(port: u16) -> StartReport {
    aborted_report_with_cleanup(port, None)
}

fn aborted_report_with_cleanup(port: u16, cleanup_failure: Option<String>) -> StartReport {
    let warning = match cleanup_failure {
        Some(message) => format!("{ABORTED_WARNING}；{message}"),
        None => String::from(ABORTED_WARNING),
    };
    StartReport {
        port,
        running: false,
        safe_mode: false,
        incident: None,
        warning: Some(warning),
        run_id: None,
    }
}
/// 一次受防护的启动尝试：通过常规路径派生进程，再进行监听。返回判定
/// 结果，以及在 `Ready` 路径上的存活子进程（调用方将其注册到应用状
/// 态）；失败路径会消费掉子进程。
fn boot_once(
    deps: &mut GuardDeps<'_>,
    on_progress: &mut dyn FnMut(&str),
    attempt: Option<u32>,
    cancelled: &dyn Fn() -> bool,
) -> (BootVerdict, Option<Child>) {
    if cancelled() {
        return (
            BootVerdict::Aborted {
                cleanup_failure: None,
            },
            None,
        );
    }
    deps.observe_attempt(WatchPhase::Spawning, attempt);
    // 唯一拉起路径走实例适配器：`start_instance` 内部同步壳侧权威状态
    // （settings 端口 / profile、active.txt 版本）进实例记录，并由适配器
    // 注入 `DSH_HOME` / `DSH_PROFILE`——漏注入会让内核回退默认 `~/.dsh`，
    // 接线与用户数据全部落空。
    //
    // 派生闸门只包住这一次调用：退出路径在标记置位后拿同一把闸门，因此
    // 要么这里的实例 pid 已经写出、要么退出先拿到闸门而这里在派生之前
    // 看到标记。等待端口就绪不在闸门内，退出不会被等待就绪的看门狗拖住。
    let started = {
        let _spawn_gate = shutdown::spawn_gate();
        if cancelled() {
            return (
                BootVerdict::Aborted {
                    cleanup_failure: None,
                },
                None,
            );
        }
        kernel::lifecycle::start_instance_detailed(
            deps.family,
            deps.instance_id,
            deps.data_dir,
            deps.node_path,
            deps.settings,
        )
    };
    match started {
        Ok(None) => {
            if cancelled() {
                return (
                    BootVerdict::Aborted {
                        cleanup_failure: None,
                    },
                    None,
                );
            }
            deps.observe_attempt(WatchPhase::AlreadyServing, attempt);
            (
                // 端口在流程中途已经开始应答（另一个 Shell 实例或残留的孤
                // 儿进程抢到了这个端口）。这里视为已就绪；孤儿进程的回收
                // 由 Shell 启动时的 reap_orphans 负责。
                BootVerdict::Ready,
                None,
            )
        }
        Ok(Some(mut child)) => {
            let started = Instant::now();
            let log_path = kernel_log_path(deps);
            crate::shell::shell_events::record(
                "kernel-startup",
                &format!(
                    "实例 {}/{}：已派生 pid {}，端口 {}，初始就绪等待上限 {READY_TIMEOUT_SECS} 秒（持续有日志进度会顺延）",
                    deps.family,
                    deps.instance_id,
                    child.id(),
                    deps.settings.port
                ),
            );
            deps.observe_attempt(WatchPhase::WaitingReady, attempt);
            let mut announced_slow_start = false;
            let family = deps.family;
            let instance_id = deps.instance_id;
            let port = deps.settings.port;
            let child_pid = child.id();
            let activity_path = log_path.clone();
            let mut on_extended = |elapsed: Duration| {
                if !announced_slow_start {
                    announced_slow_start = true;
                    deps.observe_attempt(WatchPhase::SlowStart, attempt);
                }
                crate::shell::shell_events::record(
                    "kernel-startup",
                    &format!(
                        "实例 {family}/{instance_id}：等待 {:.0} 秒仍未就绪，但日志仍有新增，保留慢启动中的 pid {child_pid}（端口 {port}）",
                        elapsed.as_secs_f64()
                    ),
                );
            };
            let verdict = watch_child(
                &mut child,
                port,
                &activity_path,
                cancelled,
                &mut on_extended,
            );
            drop(on_extended);
            match verdict {
                WatchVerdict::Ready => {
                    crate::shell::shell_events::record(
                        "kernel-startup",
                        &format!(
                            "实例 {}/{}：端口 {} 已监听，等待 {:.1} 秒",
                            deps.family,
                            deps.instance_id,
                            deps.settings.port,
                            started.elapsed().as_secs_f64()
                        ),
                    );
                    deps.observe_attempt(WatchPhase::PortReady, attempt);
                    (BootVerdict::Ready, Some(child))
                }
                WatchVerdict::Exited(status) => {
                    let _ = child.wait();
                    let _ = lifecycle_state::mark_expected_exit(
                        deps.family,
                        deps.instance_id,
                        Some(child.id()),
                        ExpectedExitReason::StartupFailure,
                    );
                    let detail = format!("内核进程在就绪前退出（{status}）");
                    on_progress(&detail);
                    deps.observe_attempt(WatchPhase::Exited, attempt);
                    let failure = StartFailure::new(
                        StartStage::WaitReady,
                        StartFailureCode::ChildExitedEarly,
                        &detail,
                    )
                    .with_context(
                        deps.family,
                        deps.instance_id,
                        kernel::lifecycle::read_active(deps.data_dir).as_deref(),
                    );
                    failure.record();
                    (
                        BootVerdict::Failed {
                            detail,
                            code: StartFailureCode::ChildExitedEarly,
                            stage: StartStage::WaitReady,
                        },
                        None,
                    )
                }
                WatchVerdict::Hung(outcome) => {
                    let (cleanup_failure, cleanup_note) = settle_watchdog_stop_note(
                        &mut child,
                        deps.settings.port,
                        outcome,
                        deps.family,
                        deps.instance_id,
                    );
                    crate::shell::shell_events::record(
                        "kernel-startup",
                        &format!(
                            "实例 {}/{}：端口 {} 等待内核就绪超时（静默窗口 {READY_TIMEOUT_SECS} 秒或总上限 {READY_TOTAL_LIMIT_SECS} 秒），已终止 pid {}{}；内核日志：{}",
                            deps.family,
                            deps.instance_id,
                            deps.settings.port,
                            child.id(),
                            cleanup_note,
                            kernel_log_path(deps).display()
                        ),
                    );
                    deps.observe_attempt(WatchPhase::TimedOut, attempt);
                    let failure = StartFailure::new(
                        StartStage::WaitReady,
                        StartFailureCode::ReadyTimeout,
                        format!(
                            "等待内核就绪超时（静默窗口 {READY_TIMEOUT_SECS} 秒或总上限 {READY_TOTAL_LIMIT_SECS} 秒内没有有效进度），已终止 pid {}{}",
                            child.id(),
                            cleanup_note
                        ),
                    )
                    .with_context(
                        deps.family,
                        deps.instance_id,
                        kernel::lifecycle::read_active(deps.data_dir).as_deref(),
                    );
                    failure.record();
                    (BootVerdict::Hung { cleanup_failure }, None)
                }
                WatchVerdict::Aborted(outcome) => {
                    let (cleanup_failure, cleanup_note) = settle_watchdog_stop_note(
                        &mut child,
                        deps.settings.port,
                        outcome,
                        deps.family,
                        deps.instance_id,
                    );
                    crate::shell::shell_events::record(
                        "kernel-startup",
                        &format!(
                            "实例 {}/{}：壳开始退出，已终止尚未就绪的 pid {}{}",
                            deps.family,
                            deps.instance_id,
                            child.id(),
                            cleanup_note
                        ),
                    );
                    (BootVerdict::Aborted { cleanup_failure }, None)
                }
            }
        }
        Err(failure) => {
            // `start_instance_detailed` 已带好准确阶段/原因码，只在这里统一落
            // 一次结构化失败日志，不再由 lifecycle 与 guard 各写一条。
            failure.record();
            let detail = failure.detail.clone();
            let code = failure.code;
            let stage = failure.stage;
            on_progress(&format!("无法拉起内核进程：{detail}"));
            // 这是"根本没起来"，不是"起来又崩了"：日志里没有任何可归因的插件
            // 证据，把它当成普通失败会让看护去停用一批无辜插件。
            {
                deps.observe_attempt(WatchPhase::SpawnFailed, attempt);
                (
                    BootVerdict::SpawnFailed {
                        detail,
                        code,
                        stage,
                    },
                    None,
                )
            }
        }
    }
}
// --- 归因 --------------------------------------------------------------------
/// 可能携带失败原因的行。启动日志把 Loader 的输出（形如 «loading
/// plugin …»）与真正错误混合在一起；只匹配错误形态的行，才能把那些
/// 看起来热闹但无关的插件排除在可疑列表之外，这正是自动停用可以无人
/// 值守运行的安全前提。
fn is_error_line(line: &str) -> bool {
    const MARKERS: [&str; 12] = [
        "Error",
        "error",
        "ERR_",
        "Cannot",
        "cannot",
        "throw",
        "Throw",
        "Failed",
        "failed",
        "Uncaught",
        "uncaught",
        "TypeError",
    ];
    if MARKERS.iter().any(|marker| line.contains(marker)) {
        return true;
    }
    // HTTP 4xx / 5xx 访问行同样属于错误形态：前端无法加载自己打包的文
    // 件，效果上等同于模块缺失。
    let lower = line.to_ascii_lowercase();
    (lower.contains(" 4") || lower.contains(" 5"))
        && (lower.contains("http")
            || lower.contains("get ")
            || lower.contains("post ")
            || lower.contains("put ")
            || lower.contains("delete "))
}
/// 把命中的行与其前后各一行的上下文拼接起来，并对长度设上限。
fn excerpt(lines: &[&str], idx: usize) -> String {
    let start = idx.saturating_sub(1);
    let end = (idx + 2).min(lines.len());
    let joined = lines[start..end].join("\n");
    if joined.chars().count() <= EVIDENCE_MAX_CHARS {
        return joined;
    }
    let truncated: String = joined.chars().take(EVIDENCE_MAX_CHARS).collect();
    format!("{truncated}…")
}
/// 一行日志是否把某条错误**锚定地**指向这个商店条目。
///
/// 四种锚定形态：
/// 1. `plugins/<id>`：link 模式下内核插件目录里的物化路径段；
/// 2. `node_modules/<name>`：copy 模式下 profile 里的包路径；
/// 3. 带引号的包名：`Cannot find package 'x'` / `Cannot find module "x"`；
/// 4. 前端 bundle 成员：内核的 client-modules 用
///    `/plugins/??<包名>/client.js,…&rev=…` 组合路由服务全部客户端模块，前端堆栈
///    里的包名只出现在这个查询串里。
///
/// 1、2、4 都要求标识之后紧跟**路径段边界** —— 否则 `main` 会命中
/// `node_modules/main-utils`、`plugins/main__extra`，等于又退回前缀匹配。
///
/// 形态 4 只在**单成员**组合路由（以及 source map 里的 `/plugins/<包名>/client.js`
/// 形态）下成立：多成员组合是若干插件拼成的同一个脚本，帧落在哪一段无法从 URL
/// 判定，按成员逐个匹配会把同一批里的旁观者一起写进隔离清单。
///
/// 这里曾经还有一条裸的 `/<name>` 子串规则，命中的是路径段*前缀*：插件名短
/// （`main`/`ui`/`x`）时，一行 `GET /assets/main.js 500` 就足以把它写进
/// quarantine 并停用。URL 路径不是包路径，那条规则已删除。
fn is_anchored_plugin_hit(line: &str, item: &plugins::center::StoreItem) -> bool {
    if line.contains(&format!("'{0}'", item.name)) || line.contains(&format!("\"{0}\"", item.name))
    {
        return true;
    }
    // Windows 的日志里路径是反斜杠形态（`...\node_modules\main\index.js`、
    // `...\kernels\0.1.5\plugins\main\...`），段落锚定必须在归一化后的文本上
    // 做，否则同一份证据在 Windows 上会退化成"未归因"或全量安全模式（P2-5）。
    let normalized = line.replace('\\', "/");
    if has_segment_path(&normalized, "plugins/", &item.id)
        || has_segment_path(&normalized, "node_modules/", &item.name)
    {
        return true;
    }
    !is_ambiguous_combo_line(&normalized) && bundle_member(&normalized, &item.name)
}
/// `line` 里是否出现 bundle 路径或组合路由中的 `<name>/client.js`，且名字前是
/// 路由/查询分隔符、名字后是 URL 边界。
///
/// 前导字符这一条是必须的：只有 `??<name>/client.js`、`,<name>/client.js`、
/// `/plugins/<name>/client.js` 这种**整段成员**才算数，否则名为 `main` 的插件
/// 会被 `GET /assets/main/client.js` 这类无关请求误判。
fn bundle_member(line: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let needle = format!("{name}/client.js");
    let mut from = 0;
    while let Some(offset) = line[from..].find(&needle) {
        let start = from + offset;
        let end = start + needle.len();
        let before_ok = match line[..start].chars().next_back() {
            None => true,
            // 组合路由的分隔符：`/plugins/??<包名>/client.js,…`。
            Some('?' | ',') => true,
            // 只认插件路由段里的 `/plugins/<包名>/client.js`（source map 里的来源
            // 名就是这个形态）；`/assets/main/client.js` 这类无关静态资源路径不算。
            Some('/') => line[..start - 1].ends_with("/plugins"),
            Some(_) => false,
        };
        let after_ok = line[end..]
            .chars()
            .next()
            .map(|c| !is_path_segment_char(c))
            .unwrap_or(true);
        if before_ok && after_ok {
            return true;
        }
        from = end;
    }
    false
}
/// `line` 中是否出现 `<anchor><name>`，且 `<name>` 之后是路径段边界（或行尾）。
///
/// 与 `has_kernel_package_ref` 的边界规则**故意不同**，不要合并：那里锚定的是包
/// 命名空间 `@deepseek-ai/dsh`，其后跟 `-` 仍属同一命名空间
/// （`dsh-client-ui-theme`）；这里锚定的是**路径段**，`-` 是段内字符，因此
/// `main` 不会命中 `main-utils`。
fn has_segment_path(line: &str, anchor: &str, name: &str) -> bool {
    let needle = format!("{anchor}{name}");
    let mut from = 0;
    while let Some(offset) = line[from..].find(&needle) {
        let end = from + offset + needle.len();
        let boundary_ok = line[end..]
            .chars()
            .next()
            .map(|c| !is_path_segment_char(c))
            .unwrap_or(true);
        if boundary_ok {
            return true;
        }
        from = end;
    }
    false
}
/// 路径段内允许出现的字符。`/`、空白、引号、括号、冒号、行尾等都是段边界。
fn is_path_segment_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@')
}
/// 根据日志末尾将一次启动失败归因到已安装的插件（或内核自身）。插件
/// 候选只匹配锚定的形态（见 [`is_anchored_plugin_hit`]），因为纯子串匹配
/// 会让任何短包名只要碰巧出现在堆栈里的任何位置就被当成可疑项。
///
/// 设计上保持保守：没有任何候选命中时返回空列表，空列表会路由到安
/// 全模式，而不是胡乱指认某个插件。
pub fn attribute(
    log_tail: &str,
    store_items: &[plugins::center::StoreItem],
    kernel_label: &str,
) -> Vec<Suspect> {
    let lines: Vec<&str> = log_tail.lines().collect();
    let mut suspects: Vec<Suspect> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for item in store_items {
        if suspects.len() >= MAX_SUSPECTS {
            return suspects;
        }
        let Some(idx) = lines
            .iter()
            .position(|line| is_error_line(line) && is_anchored_plugin_hit(line, item))
        else {
            continue;
        };
        if seen.insert(item.id.clone()) {
            suspects.push(Suspect {
                kind: String::from("plugin"),
                id: item.id.clone(),
                name: item.name.clone(),
                evidence: excerpt(&lines, idx),
            });
        }
    }
    if suspects.is_empty() {
        // 内核安装损坏信号：任何指向 `@deepseek-ai/dsh-*` 包，或者内核自有
        // loader / 渲染器输出的固定文案的错误行（判据见 `kernel_evidence`——
        // 命名空间锚定、多成员组合路由的拒绝规则、两组内核短语都在那边）。
        let Some(idx) = lines
            .iter()
            .position(|line| is_error_line(line) && kernel_evidence::is_kernel_evidence(line))
        else {
            return suspects;
        };
        suspects.push(Suspect {
            kind: String::from("kernel"),
            id: kernel_label.to_string(),
            name: format!("dsh 内核 {kernel_label}"),
            evidence: excerpt(&lines, idx),
        });
    }
    suspects
}
/// 明确的「环境类」启动失败特征。
///
/// 这类失败里内核进程**起来过**（因此不会被判成 `SpawnFailed`），但失败原因与
/// 插件无关：端口被占、目录不可写、磁盘满、原生模块与 Node ABI 不匹配……
/// 把"停用全部插件"施加在它们身上，只会在下一次重试恰好成功时（占用端口的进程
/// 退出了）把功劳记到"插件有问题"头上，并在 `quarantine.json` 里留下无辜插件的
/// 记录（P2-4）。
const ENV_FAILURE_MARKERS: [&str; 10] = [
    "eaddrinuse",
    "address already in use",
    "eacces",
    "eperm",
    "permission denied",
    "enospc",
    "no space left on device",
    "node_module_version",
    "was compiled against a different node.js version",
    "cannot find module './build/release",
];
/// 日志里是否出现了环境类失败特征；命中时返回命中的那一条（用于文案）。
fn environment_failure(log_tail: &str) -> Option<EnvFailure> {
    // 预加载类失败要先判：它的文案与下一步跟其它环境类失败**完全不同**
    // （重装内核对它毫无帮助），不能落进下面那张通用特征表。
    if let Some(failure) = preload_failure(log_tail) {
        return Some(failure);
    }
    let lower = log_tail.to_ascii_lowercase();
    ENV_FAILURE_MARKERS
        .iter()
        .find(|marker| lower.contains(*marker))
        .map(|marker| EnvFailure {
            marker: (*marker).to_string(),
            hint: None,
        })
}

/// 一条环境类失败特征。
///
/// `marker` 是特征本身（进事故文案与 trail），`hint` 是**这一类**失败的真实
/// 下一步。`hint` 为空时用通用文案（换端口 / 查权限 / 看日志）。
#[derive(Debug, Clone, PartialEq, Eq)]
struct EnvFailure {
    marker: String,
    hint: Option<String>,
}

/// Node 预加载失败：内核进程在**加载任何内核代码之前**就退出了。
///
/// 形态是 Node 自己的预加载报错：
///
/// ```text
/// Error: Cannot find module 'C:/Users/me/AppData/Local/x/bootstrap.cjs'
/// Require stack:
/// - internal/preload
/// ```
///
/// 典型来源是用户级 `NODE_OPTIONS=--require=<某个已被删除的文件>`——那个工具
/// 卸载了而变量没跟着清，于是**每个** Node 进程都在启动阶段崩掉。
///
/// 这一类必须归成"环境"：它与插件无关，与内核版本也无关，**重装内核不会解决**
/// （预加载失败发生在内核代码加载之前）。当成"未知"的话，事故面板会说出
/// "删除当前版本后重新安装"这种把人引向更远地方的建议（2026-10-20 实测）。
fn preload_failure(log_tail: &str) -> Option<EnvFailure> {
    let lower = log_tail.to_ascii_lowercase();
    if !lower.contains("internal/preload") {
        return None;
    }
    if !lower.contains("cannot find module") && !lower.contains("module_not_found") {
        return None;
    }
    let path = log_tail
        .lines()
        .find_map(extract_missing_module)
        .unwrap_or_default();
    let marker = if path.is_empty() {
        String::from("Node 预加载失败：NODE_OPTIONS 指向的文件不存在")
    } else {
        format!("Node 预加载失败：NODE_OPTIONS 指向的文件不存在（{path}）")
    };
    Some(EnvFailure {
        marker,
        hint: Some(String::from(
            "这与插件和内核版本都无关：内核在加载任何代码之前就因为 Node 预加载失败退出了。\n\
             请检查系统环境变量 NODE_OPTIONS（Windows：系统属性 → 环境变量；macOS：shell 配置文件），\
             把它里面 --require / --import 指向的、已经不存在的文件删掉，或把那个文件装回去；\
             改完后重启本应用（它读的是自己启动时继承的环境变量），再重新启动工作台。",
        )),
    })
}

/// 从 `Error: Cannot find module 'xxx'` 这一行里取出那个路径。
fn extract_missing_module(line: &str) -> Option<String> {
    const PREFIX: &str = "Cannot find module '";
    let start = line.find(PREFIX)? + PREFIX.len();
    let end = line[start..].find('\'')? + start;
    Some(line[start..end].to_string())
}
fn suspect_records(suspects: &[Suspect], reason: String) -> Vec<QuarantineItem> {
    suspects
        .iter()
        .filter(|s| s.kind == "plugin")
        .map(|s| QuarantineItem {
            id: s.id.clone(),
            name: s.name.clone(),
            reason: reason.clone(),
            evidence: s.evidence.clone(),
            at: crate::shell::process::epoch_secs(),
        })
        .collect()
}
// --- 接线辅助 -----------------------------------------------------------------
/// 首次尝试的接线修复，思路与防护之前的静默通过一致：失败落到插件
/// 商店告警中，而不是阻塞启动。
///
/// 没有活动内核时直接跳过：接线装的是内核要加载的插件，空 home 上跑一次
/// pnpm 只会白等网络（冷缓存实测可达数分钟），而启动失败本身不需要它。
fn sync_wiring_record_warning(deps: &GuardDeps<'_>, on_progress: &mut dyn FnMut(&str)) {
    if kernel::lifecycle::read_active(deps.data_dir)
        .unwrap_or_default()
        .is_empty()
    {
        return;
    }
    match plugins::center::ensure_wiring_with_pnpm(
        deps.family,
        deps.instance_id,
        deps.data_dir,
        deps.settings,
        deps.resolve_pnpm,
        on_progress,
    ) {
        Ok(_) => plugins::center::set_store_warning(deps.data_dir, None),
        Err(e) => plugins::center::set_store_warning(deps.data_dir, Some(e.to_string())),
    }
}
/// 在两次尝试之间重新同步 profile，无论结果如何都会把过程追加到故
/// 障轨迹中。
fn refresh_wiring(
    deps: &GuardDeps<'_>,
    on_progress: &mut dyn FnMut(&str),
    trail: &mut Vec<String>,
) {
    match plugins::center::ensure_wiring_with_pnpm(
        deps.family,
        deps.instance_id,
        deps.data_dir,
        deps.settings,
        deps.resolve_pnpm,
        on_progress,
    ) {
        Ok((count, changed)) => trail.push(format!(
            "已按屏蔽清单重新接线（{count} 个插件接入，清单变更：{changed}）"
        )),
        Err(e) => trail.push(format!("重新接线失败：{e}")),
    }
}
fn log_tail(deps: &GuardDeps<'_>) -> String {
    read_tail(&kernel_log_path(deps), LOG_TAIL_BYTES)
}

/// 启动前记下的内核日志位置。除字节位置外还记文件开头的一小段：日志按大小
/// 轮转时路径不变，新文件可能很快又长过旧 offset，只比长度认不出来。
struct KernelLogCursor {
    path: PathBuf,
    offset: u64,
    head: Vec<u8>,
}

impl KernelLogCursor {
    fn now(path: PathBuf) -> Self {
        let (offset, head) = std::fs::read(&path)
            .map(|bytes| {
                let head = bytes[..bytes.len().min(256)].to_vec();
                (bytes.len() as u64, head)
            })
            .unwrap_or((0, Vec::new()));
        Self { path, offset, head }
    }

    /// 启动后新增的文本。同路径换了文件（轮转 / 截断）或文件变短时从头读；
    /// 跨午夜会写进新一天的日志，两份文件里新增的部分都要算上。
    fn new_text(&self, after: &Path) -> String {
        let mut text = self.text_at(&self.path);
        if after != self.path {
            text.push_str(&log_since(after, 0, &[]).0);
        }
        text
    }

    /// 启动前的文件里 offset 之后的新内容。文件在启动中途被大小轮转时，
    /// 启动早期写的行已经在 .1 备份里；备份的开头还是启动前那段才算它。
    fn text_at(&self, path: &Path) -> String {
        let (mut text, replaced) = log_since(path, self.offset, &self.head);
        if replaced && self.offset > 0 {
            let backup = crate::shell::process::rotated_log_path(path, 1);
            if let Ok(bytes) = std::fs::read(&backup) {
                if bytes.starts_with(&self.head) {
                    let start = usize::try_from(self.offset)
                        .unwrap_or(usize::MAX)
                        .min(bytes.len());
                    let mut earlier = String::from_utf8_lossy(&bytes[start..]).into_owned();
                    earlier.push_str(&text);
                    text = earlier;
                }
            }
        }
        text
    }
}

/// 读取 `offset` 之后的文本，并返回文件是否已不是启动前那份（开头已变）。
fn log_since(path: &Path, offset: u64, head: &[u8]) -> (String, bool) {
    let Ok(bytes) = std::fs::read(path) else {
        return (String::new(), false);
    };
    let offset = usize::try_from(offset).unwrap_or(usize::MAX);
    let shortened = offset > bytes.len();
    let replaced = !head.is_empty() && !bytes.starts_with(head);
    let start = if shortened || replaced { 0 } else { offset };
    (
        String::from_utf8_lossy(&bytes[start..]).into_owned(),
        replaced,
    )
}

/// 从本次启动的内核日志里取出「因版本不兼容被跳过的 profile bundle」和内核版本。
///
/// 内核只把这类包从 `dsh.profile.bundles` 里跳过、照常起服务；stderr 进日志文件，
/// 用户看不到，壳在启动成功后用一条 warning 提醒去工作台「插件」页手动升级。
fn skipped_incompatible_bundles(log: &str) -> (Vec<String>, Option<String>) {
    const MARK: &str = "skipping profile bundle \"";
    const INCOMPATIBLE: &str = " is incompatible with dsh ";
    let mut names: Vec<String> = Vec::new();
    let mut kernel_version: Option<String> = None;
    for line in log.lines() {
        if !line.contains(MARK) || !line.contains(INCOMPATIBLE) {
            continue;
        }
        let Some((_, rest)) = line.split_once(MARK) else {
            continue;
        };
        let Some((name, _)) = rest.split_once('"') else {
            continue;
        };
        if name.is_empty() || names.iter().any(|seen| seen == name) {
            continue;
        }
        names.push(name.to_string());
        if kernel_version.is_none() {
            kernel_version = line.split_once(INCOMPATIBLE).and_then(|(_, after)| {
                after
                    .split(':')
                    .next()
                    .map(str::trim)
                    .filter(|version| !version.is_empty())
                    .map(str::to_string)
            });
        }
    }
    (names, kernel_version)
}

/// 面向面板的升级提醒；没有跳过的包时返回 `None`。
fn incompatible_bundles_warning(names: &[String], kernel_version: Option<&str>) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    const MAX_LISTED: usize = 4;
    let listed = names
        .iter()
        .take(MAX_LISTED)
        .cloned()
        .collect::<Vec<_>>()
        .join("、");
    let more = if names.len() > MAX_LISTED { " 等" } else { "" };
    let kernel = kernel_version
        .map(|version| format!("当前内核 {version}"))
        .unwrap_or_else(|| String::from("当前内核"));
    Some(format!(
        "检测到 {} 个用户安装的插件与{kernel}不兼容，内核已跳过它们：{listed}{more}。请在 DeepSeek 工作台左侧「插件」页手动升级这些插件，重启工作台后生效。",
        names.len()
    ))
}

/// 本次启动新增日志里的兼容性提醒。`current_log` 是此刻解析出的日志路径，
/// 跨午夜时它和 cursor 里记的文件不是同一个。
fn startup_warning_from_log(cursor: &KernelLogCursor, current_log: &Path) -> Option<String> {
    let (names, kernel_version) = skipped_incompatible_bundles(&cursor.new_text(current_log));
    incompatible_bundles_warning(&names, kernel_version.as_deref())
}
// --- 编排 --------------------------------------------------------------------
/// 在启动防护下启动当前活动的内核。向 UI 返回报告，并在成功路径上
/// 一起返回存活中的子进程（调用方把它注册到应用状态并记录其 pid）。
pub fn guarded_start(
    deps: &mut GuardDeps<'_>,
    on_progress: &mut dyn FnMut(&str),
) -> (StartReport, Option<Child>) {
    guarded_start_with_cancel(deps, on_progress, &shutdown::is_shutting_down)
}

/// [`guarded_start`] 的实现。取消判据作为参数注入：生产传
/// [`shutdown::is_shutting_down`]，测试也可以传闭包模拟「壳正在退出」，
/// 不必置位进程级的单向标记（那会污染同进程并行跑的其它用例）。
fn guarded_start_with_cancel(
    deps: &mut GuardDeps<'_>,
    on_progress: &mut dyn FnMut(&str),
    cancelled: &dyn Fn() -> bool,
) -> (StartReport, Option<Child>) {
    let port = deps.settings.port;
    if cancelled() {
        return (aborted_report(port), None);
    }
    // 上一轮启动账本已由启动入口（commands::start_kernel_blocking）在 Node 探测
    // 前对账；这里不再重复对账，否则账本已被第一次对账清掉，第二次恒为空。
    // 幂等启动：本 data dir 的内核已经在跑就什么都不做。判据走
    // `kernel::workbench_pid`（pid 文件 + 内核身份校验），而不是"配置端口上
    // 有东西在监听"——后者一是会把用户改端口之前启动的内核读成"没在跑"、
    // 从而在同一 data dir 上拉起第二个内核（会话日志损坏），二是会把恰好
    // 占用该端口的无关进程误报成"工作台已在运行"。
    if kernel::lifecycle::workbench_running(deps.data_dir, deps.settings) {
        // 幂等启动也留一条记录：概览的「最近操作」要能说清「工作台本来
        // 就在跑」，而不是什么都不显示。
        deps.observe(WatchPhase::AlreadyRunning);
        return (
            StartReport {
                port,
                running: true,
                safe_mode: false,
                incident: None,
                warning: None,
                run_id: None,
            },
            None,
        );
    }
    deps.observe(WatchPhase::Wiring);
    sync_wiring_record_warning(deps, on_progress);
    deps.observe(WatchPhase::WiringReady);
    let store_items = plugins::center::load_store(deps.data_dir).items;
    let kernel_label = kernel::lifecycle::read_active(deps.data_dir).unwrap_or_default();
    let prior_quarantine = plugins::quarantine::load(deps.data_dir);
    let manifest_snapshot =
        plugins::center::snapshot_profile_manifest_text(deps.data_dir, &deps.settings.profile);
    let mut trail: Vec<String> = Vec::new();
    // 本次防护是否真的改过隔离 / 接线。没改过就不必用一次完整的 pnpm install
    // 去"恢复"（P2-3）。
    let mut quarantined_this_run = false;
    // 本轮启动前记下内核日志的位置：就绪后只看这次新增的日志。同一天的日志
    // 跨多次启动累积，拿尾部去猜会把已经升级好的旧记录反复提醒。
    let log_cursor = KernelLogCursor::now(kernel_log_path(deps));
    // 第 1 次尝试：完全按既有接线启动。
    on_progress("正在启动工作台…");
    let (verdict, child) = boot_once(deps, on_progress, None, cancelled);
    if let BootVerdict::Aborted { cleanup_failure } = &verdict {
        return (
            aborted_report_with_cleanup(port, cleanup_failure.clone()),
            None,
        );
    }
    // 没有子进程但得到 `Ready` 判定，意味着流程中途已有别的东西开始
    // 应答端口；这也属于一个正在运行的工作台。
    if matches!(verdict, BootVerdict::Ready) {
        // 成功启动的 last-incident 清理与 pending crash 一次性消费统一由调用方
        // （`startup_run::consume_crash_on_success`）完成，这里不提前清掉，
        // 否则调用方拿不到本轮要提示给用户的崩溃事故。
        let warning = startup_warning_from_log(&log_cursor, &kernel_log_path(deps));
        return (
            StartReport {
                port,
                running: true,
                safe_mode: !prior_quarantine.items.is_empty(),
                incident: None,
                warning,
                run_id: None,
            },
            child,
        );
    }
    // 内核是否**真的跑起来过**。没有的话，下面所有"插件归因 → 停用 → 重试"
    // 的阶梯都失去事实基础：那只会改写 quarantine.json 与 profile 接线，把无辜
    // 插件标成故障源（用户按提示逐个处置，可能真的把它们删掉），而真实原因
    // （端口被占、版本未安装、目录不可写）自始至终没被触及。
    let kernel_started = !matches!(verdict, BootVerdict::SpawnFailed { .. });
    trail.push(format!("常规启动失败：{}", verdict.reason()));
    if let Some((code, stage)) = verdict.failure_fields() {
        trail.push(format!(
            "失败原因代码：{}（阶段：{}）",
            code.as_str(),
            stage.as_str()
        ));
    }
    // 日志写入本身失败时，下面的 `log_tail` 读到的内容可能是不完整的，
    // 而事故面板仍会引用这个日志路径。把"日志坏了"这件事放进 trail，
    // 用户才知道该看哪里（P2-3）。
    if let Some(log_error) = crate::shell::process::take_log_write_error() {
        trail.push(format!("{log_error}（本次日志可能不完整）"));
    }
    let tail = log_tail(deps);
    // 环境类失败（端口被占、目录不可写、ABI 不匹配……）与"压根没起来"同等对待：
    // 不做插件归因、不重试停用、不进安全模式。否则重试恰好成功时（占用者退出）
    // 会把环境故障记成插件故障，并让用户去处置无辜插件（P2-4）。
    let env_marker = environment_failure(&tail);
    let plugin_ladder = kernel_started && env_marker.is_none();
    if let Some(failure) = &env_marker {
        trail.push(format!(
            "检测到环境类失败特征（{}），跳过插件归因与安全模式",
            failure.marker
        ));
        // 环境类失败必须显式标成 environment：启动诊断的「下一步」完全
        // 按 cause 生成，漏掉这一条就会让用户去处置无辜插件。
        deps.observe(WatchPhase::EnvironmentBlocked);
    }
    let mut suspects = if plugin_ladder {
        attribute(&tail, &store_items, &kernel_label)
    } else {
        Vec::new()
    };
    // 第 2 次尝试：停用归因得到的可疑插件后再试。当归因没有结果时跳过
    // ——凭空猜测只会误伤无辜插件。
    if !suspects.is_empty() {
        if cancelled() {
            return (aborted_report(port), None);
        }
        on_progress("检测到疑似引发故障的插件，正在停用后重试…");
        let records = suspect_records(
            &suspects,
            String::from("内核启动失败，错误日志指向该插件，已自动停用"),
        );
        if plugins::quarantine::add_all(deps.data_dir, &records).is_ok() {
            quarantined_this_run = true;
            refresh_wiring(deps, on_progress, &mut trail);
            deps.observe_attempt(WatchPhase::RetryPlugins, Some(2));
            let (verdict2, child2) = boot_once(deps, on_progress, Some(2), cancelled);
            if let BootVerdict::Aborted { cleanup_failure } = &verdict2 {
                // 取消发生在「已经写了隔离记录、也重接过线」之后：不还原就会
                // 把用户一批插件静默留成停用状态，而且没有任何事故记录能解释。
                if quarantined_this_run {
                    rollback_guard_changes(
                        deps,
                        &prior_quarantine,
                        manifest_snapshot.as_deref(),
                        true,
                        &mut trail,
                        on_progress,
                    );
                }
                return (
                    aborted_report_with_cleanup(port, cleanup_failure.clone()),
                    None,
                );
            }
            if matches!(verdict2, BootVerdict::Ready) {
                trail.push("停用疑似插件后启动成功".to_string());
                let incident = publish_recovered_incident(
                    deps,
                    &verdict,
                    String::from(
                        "工作台已在停用以下插件后成功启动。请查看错误原因，选择移除或保持禁用；确认插件已修复后可重新启用。",
                    ),
                    suspects,
                    trail,
                    tail,
                );
                return (
                    StartReport {
                        port,
                        running: true,
                        safe_mode: true,
                        incident: Some(incident),
                        warning: startup_warning_from_log(&log_cursor, &kernel_log_path(deps)),
                        run_id: None,
                    },
                    child2,
                );
            }
            trail.push(format!("停用疑似插件后仍失败：{}", verdict2.reason()));
            suspects.extend(attribute(&log_tail(deps), &store_items, &kernel_label));
        } else {
            trail.push(String::from("写入隔离记录失败，跳过定向停用"));
        }
    }
    // 第 3 次尝试：安全模式。如果没有第三方插件可停用——bare-profile 失
    // 败通常是内核或环境的问题。内核压根没起来时同样跳过：把"停用全部插件"
    // 施加在环境类失败上，只会在下一次重试恰好成功时把功劳错误地记到
    // "插件有问题"头上。
    if plugin_ladder && !store_items.is_empty() {
        if cancelled() {
            // 第 2 次尝试可能已经改过隔离与接线，退出前照样要还原（同上面的取消分支）。
            if quarantined_this_run {
                rollback_guard_changes(
                    deps,
                    &prior_quarantine,
                    manifest_snapshot.as_deref(),
                    true,
                    &mut trail,
                    on_progress,
                );
            }
            return (aborted_report(port), None);
        }
        on_progress("仍未启动成功，正在进入安全模式（停用全部第三方插件）后重试…");
        let already: HashSet<String> = quarantined_ids_now(deps.data_dir);
        let rest: Vec<Suspect> = store_items
            .iter()
            .filter(|item| !already.contains(&item.id))
            .map(|item| Suspect {
                kind: String::from("plugin"),
                id: item.id.clone(),
                name: item.name.clone(),
                evidence: String::new(),
            })
            .collect();
        let records = suspect_records(
            &rest,
            String::from("无法定位具体引发故障的插件，安全模式已停用全部第三方插件"),
        );
        if plugins::quarantine::add_all(deps.data_dir, &records).is_ok() {
            quarantined_this_run = true;
            refresh_wiring(deps, on_progress, &mut trail);
            deps.observe_attempt(WatchPhase::RetrySafeMode, Some(3));
            let (verdict3, child3) = boot_once(deps, on_progress, Some(3), cancelled);
            if let BootVerdict::Aborted { cleanup_failure } = &verdict3 {
                // 安全模式这次也被取消：已经写过的隔离 / 接线要还原，且不能
                // 把「取消」写成一条失败事故——那是两件不同的事。
                rollback_guard_changes(
                    deps,
                    &prior_quarantine,
                    manifest_snapshot.as_deref(),
                    quarantined_this_run,
                    &mut trail,
                    on_progress,
                );
                return (
                    aborted_report_with_cleanup(port, cleanup_failure.clone()),
                    None,
                );
            }
            if matches!(verdict3, BootVerdict::Ready) {
                trail.push("安全模式（全部第三方插件停用）下启动成功".to_string());
                // 把每个插件都报告为可疑项：用户必须按插件决定是移除还
                // 是保持禁用，那些带有真正日志证据的会一起带上摘录。
                let all_suspects: Vec<Suspect> = store_items
                    .iter()
                    .map(|item| Suspect {
                        kind: String::from("plugin"),
                        id: item.id.clone(),
                        name: item.name.clone(),
                        evidence: suspects
                            .iter()
                            .find(|s| s.id == item.id)
                            .map(|s| s.evidence.clone())
                            .unwrap_or_default(),
                    })
                    .take(MAX_SUSPECTS)
                    .collect();
                let incident = publish_recovered_incident(
                    deps,
                    &verdict,
                    String::from(
                        "工作台仅在不加载任何第三方插件时才能启动，已将全部插件临时停用。请逐个查看并决定移除或恢复。",
                    ),
                    all_suspects,
                    trail,
                    tail,
                );
                return (
                    StartReport {
                        port,
                        running: true,
                        safe_mode: true,
                        incident: Some(incident),
                        warning: startup_warning_from_log(&log_cursor, &kernel_log_path(deps)),
                        run_id: None,
                    },
                    child3,
                );
            }
            trail.push(format!("安全模式下仍失败：{}", verdict3.reason()));
        } else {
            trail.push(String::from("写入隔离记录失败，跳过安全模式"));
        }
    }
    // 全部尝试都失败：这不是插件引起的。撤销防护期间做过的所有改动，
    // 这样在防护之外采取的修复（重装内核版本、替换损坏的磁盘状态）不
    // 会被半应用的隔离或接线状态所遮蔽。
    on_progress("多次尝试后仍无法启动，正在恢复原有配置…");
    trail.push(String::from("已放弃自动修复，恢复原有接线与隔离状态"));
    rollback_guard_changes(
        deps,
        &prior_quarantine,
        manifest_snapshot.as_deref(),
        quarantined_this_run,
        &mut trail,
        on_progress,
    );
    let kernel_suspected = suspects.iter().any(|s| s.kind == "kernel");
    let multiple_versions = kernel::lifecycle::list_installed(deps.data_dir).len() > 1;
    let mut hint = String::from("当前日志不足以确定失败原因。请通过「打开日志」查看本次运行的完整内核日志与 kernel-startup 日志；日志为空时也不能据此认定插件或内核安装损坏。");
    if kernel_suspected || multiple_versions {
        hint = format!("也可先尝试在「内核版本」页切换到其他已安装版本。{hint}");
    }
    // 环境类失败给出真实原因与真实下一步：旧文案一律说"已恢复原有插件配置"，
    // 把用户引向插件/内核重装，而真正的出路（换端口、释放端口、检查数据目录权限）
    // 只埋在折叠的 attempts 里（P2-3/P2-4）。
    let mut message = String::from("多次尝试后工作台仍无法启动，已恢复原有插件配置。");
    if !quarantined_this_run {
        message = format!("工作台未能启动：{}。本次未改动插件配置。", verdict.reason());
    }
    let mut cause = if kernel_suspected {
        String::from("kernel")
    } else {
        String::from("unknown")
    };
    let env_reason = if kernel_started {
        env_marker
            .as_ref()
            .map(|failure| format!("内核启动过程中报告了环境类错误（{}）", failure.marker))
    } else {
        Some(format!("内核进程没有被拉起来：{}", verdict.reason()))
    };
    if let Some(reason) = env_reason {
        message = format!("工作台无法启动：{reason}。本次未改动任何插件配置。");
        // 这一类失败有**专属**出路时用它（预加载失败要改环境变量，重装内核
        // 毫无帮助）；没有就用通用文案。
        hint = env_marker
            .as_ref()
            .and_then(|failure| failure.hint.clone())
            .unwrap_or_else(|| {
                String::from(
                    "请按上面的原因处理后重试：端口被占用就换一个端口（设置页）或结束占用该端口的进程；\n\
                     权限 / 磁盘问题请检查数据目录是否可写、磁盘是否已满；仍不确定时用「查看日志」看完整内核日志。",
                )
            });
        cause = String::from("env");
    }
    let (failure_code, failure_stage) = verdict
        .failure_fields()
        .unwrap_or((StartFailureCode::Other, StartStage::Spawn));
    // 每次尝试失败已在 `boot_once` 里记录过一条 `kernel-start-failure`；
    // 终态不再重复写同一失败，避免同一原因出现两行结构化日志。
    let mut incident = Incident {
        recovered: false,
        safe_mode: false,
        message,
        suspects: dedup_suspects(suspects),
        attempts: trail,
        log_tail: tail,
        log_path: kernel_log_path(deps).display().to_string(),
        hint: Some(hint),
        at: crate::shell::process::epoch_secs(),
        cause,
        health: None,
        run_id: None,
        reason_code: Some(failure_code.as_str().to_string()),
        failure_stage: Some(failure_stage.as_str().to_string()),
        prior_crash: None,
        crash_notified: false,
    };
    publish_incident(deps.data_dir, &mut incident, true);
    (
        StartReport {
            port,
            running: false,
            safe_mode: false,
            incident: Some(incident),
            warning: None,
            run_id: None,
        },
        None,
    )
}
/// 撤销看护本次做过的隔离 / 接线改动。
///
/// 正常失败的收尾与「壳正在退出」的早退共用这一份：取消不是失败，但
/// **已经改过的用户配置必须还原**，否则下次启动会看到一批被静默停用的
/// 插件，而且没有任何事故记录解释它们为什么被停用。
fn rollback_guard_changes(
    deps: &GuardDeps<'_>,
    prior_quarantine: &plugins::quarantine::Quarantine,
    manifest_snapshot: Option<&str>,
    quarantined_this_run: bool,
    trail: &mut Vec<String>,
    on_progress: &mut dyn FnMut(&str),
) {
    // 隔离文档总是先写回：它便宜，而且即使本次没改过也不该被后续步骤覆盖。
    let _ = plugins::quarantine::save(deps.data_dir, prior_quarantine);
    if quarantined_this_run {
        if let Err(e) = plugins::center::restore_profile_manifest(
            deps.data_dir,
            deps.settings,
            deps.resolve_pnpm,
            manifest_snapshot,
            on_progress,
        ) {
            trail.push(format!("恢复原接线失败：{e}"));
        }
    } else {
        // 没有归因、也没进过安全模式 ⇒ 看护本次没改过插件接线，没必要用一次
        // 完整的 `pnpm install`（可能数分钟、要联网）去"恢复"它；而且那条路径
        // 会把失败原因埋进"已恢复原有插件配置"的插件口径话术里（P2-3）。
        trail.push(String::from(
            "本次未改动插件接线（无归因、未进入安全模式），跳过接线恢复与 pnpm 重装",
        ));
    }
}
fn quarantined_ids_now(data_dir: &Path) -> HashSet<String> {
    plugins::quarantine::ids(data_dir)
}
/// 按 id 合并跨次尝试的归因结果，保留先出现的证据。
fn dedup_suspects(suspects: Vec<Suspect>) -> Vec<Suspect> {
    let mut out: Vec<Suspect> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for suspect in suspects {
        if seen.insert(suspect.id.clone()) {
            out.push(suspect);
        }
    }
    out
}
fn runtime_cause(suspects: &[Suspect]) -> &'static str {
    if suspects.iter().any(|s| s.kind == "plugin") {
        "plugin"
    } else if suspects.iter().any(|s| s.kind == "kernel") {
        "kernel"
    } else {
        "unknown"
    }
}
/// 前端堆栈行在合并证据里的前缀。归因匹配与「帧是否落在客户端 bundle 路由上」
/// 的判定都靠它把堆栈行与内核日志行区分开，改这里必须两处一起改。
const FRONTEND_STACK_PREFIX: &str = "前端堆栈：";
/// 把前端健康证据放进与内核日志相同的错误形态字符串流。这样既有的保
/// 守路径/名称匹配器就能对一份从未落到 `kernel.log` 的客户端堆栈进
/// 行归因。
fn runtime_evidence(report: &HealthReport, kernel_tail: &str) -> String {
    let mut lines = Vec::new();
    if !report.kind.trim().is_empty() {
        lines.push(format!("Error: 工作台自检类型：{}", report.kind.trim()));
    }
    if !report.message.trim().is_empty() {
        lines.push(format!("Error: 工作台前端错误：{}", report.message.trim()));
    }
    for line in report
        .stack
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        lines.push(format!("Error: {FRONTEND_STACK_PREFIX}{line}"));
    }
    if !report.page_url.trim().is_empty() {
        lines.push(format!("Error: 工作台页面地址：{}", report.page_url.trim()));
    }
    if !kernel_tail.is_empty() {
        lines.push(kernel_tail.to_string());
    }
    lines.join("\n")
}
/// 报告的堆栈里是否有帧落在内核 client-modules 的 bundle 路由（`/plugins/`）上。
///
/// 只看**前端堆栈行**：内核日志里的 `GET /plugins/… 404` 访问行同样含这个路径，
/// 但它说明的是静态资源加载失败，与「某个 bundle 抛了异常」是两回事。
fn has_client_bundle_frames(evidence: &str) -> bool {
    evidence
        .lines()
        .any(|line| line.contains(FRONTEND_STACK_PREFIX) && line.contains("/plugins/"))
}
/// 健康证据里是否出现内核渲染器的槽位装配不变量（判据见 [`kernel_evidence`]）。
fn is_kernel_slot_failure(evidence: &str) -> bool {
    kernel_evidence::is_slot_failure(evidence)
}
/// 「前端 bundle」这一类事故的文案。
///
/// 判断只说证据支持的事（异常来自客户端模块 bundle、但没有包名），并且明确
/// 页面仍在运行——把一个非致命的前端异常说成「页面异常」，再让用户去切换或
/// 重装内核版本，是这次误报的直接来源。下一步先要可诊断的材料（自检证据里的
/// 消息），再谈动插件或换版本。
fn frontend_bundle_wording() -> (String, String) {
    (
        String::from(
            "工作台页面抛出了一个未处理的前端异常，异常来自内核服务的客户端模块 bundle（/plugins/），但证据里没有包名，无法区分内核内置组件与第三方插件；工作台本身仍在运行。",
        ),
        String::from(
            "请先关闭并重新打开工作台窗口——前端异常有相当一部分是启动顺序问题，刷新一次就会消失。若反复出现，请用「打开日志」查看内核侧记录，并把上方自检证据里的「消息」一并反馈（它指出具体是哪段代码或哪条数据不合法）；确认与第三方插件相关后，再到插件页停用它们验证。",
        ),
    )
}
/// 把一份**已经落盘**的旧事故重新判定为「前端 bundle」。
///
/// 只改判断与文案，不碰 suspects / attempts / log_tail —— 那些是诊断当时的原始
/// 记录，重写它们等于伪造证据。判据与 `diagnose_runtime` 完全一致：健康证据里
/// 必须真有落在 bundle 路由上的前端堆栈帧，且没有任何指向插件/内核的嫌疑对象。
fn reclassify_frontend_bundle_incident(incident: &mut Incident) {
    if incident.cause != "unknown" || !incident.suspects.is_empty() {
        return;
    }
    let Some(health) = incident.health.as_ref() else {
        return;
    };
    if !has_client_bundle_frames(&runtime_evidence(health, "")) {
        return;
    }
    let (message, hint) = frontend_bundle_wording();
    incident.cause = String::from("frontend");
    incident.message = message;
    incident.hint = Some(hint);
}
fn runtime_attempt(report: &HealthReport) -> String {
    let kind = report.kind.trim();
    let message = report.message.trim();
    match (kind.is_empty(), message.is_empty()) {
        (true, true) => String::from("工作台健康探针报告：页面异常"),
        (true, false) => format!("工作台健康探针报告：{message}"),
        (_, true) => format!("工作台健康探针报告：{kind}"),
        (false, false) => format!("工作台健康探针报告：{kind}：{message}"),
    }
}
/// 为空白页面场景构建一份「软信号」可疑项列表：当页面渲染为空白但内
/// 核仍在响应时，插件代码是最常见的沉默元凶（同步的初始化错误、把
/// 一切藏起来的 CSS bug、卡住的异步 Loader）。我们把每个已安装的第
/// 三方插件都列出为软可疑项，但不附具体的日志证据，以便用户采取行
/// 动；我们绝不在软信号下自动隔离——只有保守的 `attribute` 证据才
/// 能驱动这件事。
fn soft_attribute_blank(
    store_items: &[plugins::center::StoreItem],
    report: &HealthReport,
) -> Vec<Suspect> {
    if report.kind.trim() != "blank" || store_items.is_empty() {
        return Vec::new();
    }
    store_items
        .iter()
        .take(MAX_SUSPECTS)
        .map(|item| Suspect {
            kind: String::from("plugin"),
            id: item.id.clone(),
            name: item.name.clone(),
            evidence: String::from(
                "工作台页面加载完成后仍为空白，未发现可见内容。内核仍在响应 HTTP 请求，但页面未渲染。",
            ),
        })
        .collect()
}
/// 启发式判断：当日志中出现 HTTP 4xx/5xx 访问行时，前端很可能没能
/// 加载到某个资源——这看起来就像插件（link 模式接线指向了错误的路径）
/// 的行为，值得作为软信号展示出来。
fn log_has_http_failure(tail: &str) -> bool {
    tail.lines().any(|line| {
        let lower = line.to_ascii_lowercase();
        (lower.contains(" 4") || lower.contains(" 5"))
            && (lower.contains("http")
                || lower.contains("get ")
                || lower.contains("post ")
                || lower.contains("put ")
                || lower.contains("delete "))
    })
}
/// 在不重启、不改动运行中的内核的前提下诊断一份工作台健康报告。
/// 插件证据会被临时隔离，这样下一次重启是安全的；至于具体是保持、
/// 恢复还是移除插件，仍然由用户在故障面板里决定。
pub fn diagnose_runtime(
    data_dir: &Path,
    family: &str,
    instance_id: &str,
    report: HealthReport,
) -> Incident {
    let now = crate::shell::process::epoch_secs();
    let attempt = runtime_attempt(&report);
    // 落盘的健康证据已脱敏（home 折叠成 ~、令牌形状剥离），去重必须在同一
    // 口径下比较，否则含本地路径 / 令牌的重复上报永远命不中。
    let mut compare_report = report.clone();
    sanitize_health(&mut compare_report);
    if let Some(existing) = load_incident(data_dir) {
        if existing.health.as_ref() == Some(&compare_report) && now.saturating_sub(existing.at) < 60
        {
            return existing;
        }
    }
    let tail = log_tail(&GuardDeps {
        data_dir,
        settings: &settings::Settings::default(),
        node_path: Path::new(""),
        resolve_pnpm: &|_| Ok(PathBuf::new()),
        family: crate::shell::instance::KERNEL_FAMILY_DSH,
        instance_id: crate::shell::instance::resolve_default().1,
        observer: None,
    });
    let store_items = plugins::center::load_store(data_dir).items;
    let kernel_label = kernel::lifecycle::read_active(data_dir).unwrap_or_default();
    let evidence = runtime_evidence(&report, &tail);
    // 强证据：锚定到插件或内核的错误行。
    let mut suspects = attribute(&evidence, &store_items, &kernel_label);
    let soft_only = suspects.is_empty();
    // 软证据：插件已安装时页面空白，或者内核日志中出现 HTTP 失败。我
    // 们在这些场景下把每个已安装的插件都列为软可疑项，方便用户拿到
    // 一个具体的清单去操作，但我们不会自动隔离——只有 `attribute` 的
    // 证据强到足以在无人值守的情况下写隔离注册表。
    if soft_only {
        let blank_soft = soft_attribute_blank(&store_items, &report);
        let http_soft =
            log_has_http_failure(&tail) && !store_items.is_empty() && report.kind.trim() == "blank";
        if !blank_soft.is_empty() || http_soft {
            let mut soft = blank_soft;
            if http_soft {
                let extra: Vec<Suspect> = store_items
                    .iter()
                    .take(MAX_SUSPECTS.saturating_sub(soft.len()))
                    .map(|item| Suspect {
                        kind: String::from("plugin"),
                        id: item.id.clone(),
                        name: item.name.clone(),
                        evidence: String::from(
                            "内核日志出现 HTTP 4xx/5xx 响应，可能是插件静态资源加载失败",
                        ),
                    })
                    .collect();
                soft.extend(extra);
            }
            suspects = soft;
        }
    }
    let plugin_suspects: Vec<Suspect> = suspects
        .iter()
        .filter(|s| s.kind == "plugin")
        .cloned()
        .collect();
    let mut cause = runtime_cause(&suspects);
    // 前端 bundle 证据：帧落在内核 client-modules 的 `/plugins/` 组合路由上，却没有
    // 能锚定到包的证据。包名只存在于组合 URL 的查询串里，而 WebKit 的堆栈文本会把
    // 查询串整个丢掉（只剩 `http://127.0.0.1:3090/plugins/`），因此多成员组合里的
    // 帧既不能归给插件（同批里可能只是旁观者），也不能归给内核（同批里有第三方
    // bundle），必须如实说「未定位到包名」，而不是含糊的「暂未能归因」。
    if cause == "unknown" && has_client_bundle_frames(&evidence) {
        cause = "frontend";
    }
    // 内核槽位装配不变量单独成一类：归因仍然是内核，但它需要的第一动作和
    // 「内核组件出错」完全不同——这是启动顺序没就绪，刷新一次通常就好了，
    // 而「切版本 / 重装内核」是重得多的动作，不该被排在最前面。
    if cause == "kernel" && is_kernel_slot_failure(&evidence) {
        cause = "kernel-boot";
    }
    let mut attempts = vec![attempt];
    let (message, hint) = match cause {
        "plugin" if !soft_only => {
            // 强证据路径：自动隔离可疑项。
            let names = plugin_suspects
                .iter()
                .map(|suspect| suspect.name.as_str())
                .collect::<Vec<_>>()
                .join("、");
            let records = suspect_records(
                &plugin_suspects,
                String::from("工作台运行异常，前端或内核错误证据指向该插件，已临时隔离"),
            );
            let isolated = plugins::quarantine::add_all(data_dir, &records).is_ok();
            if isolated {
                attempts.push(format!("已临时隔离疑似插件：{names}，重启后验证"));
            } else {
                attempts.push(String::from("写入插件隔离记录失败，请在插件页手动处理"));
            }
            if isolated {
                (
                    format!(
                        "工作台页面异常，错误证据指向插件「{names}」，已临时隔离；请决定如何修复。"
                    ),
                    String::from("请到插件页选择保持禁用、重新启用或移除，然后重启工作台验证。"),
                )
            } else {
                (
                    format!("工作台页面异常，错误证据指向插件「{names}」，但自动隔离失败。"),
                    String::from("请先到插件页手动禁用或移除该插件，再重启工作台验证。"),
                )
            }
        }
        "plugin" => {
            // 软证据路径：已安装插件但页面空白或出现 HTTP 失败、且无具
            // 体日志证据。不自动隔离。
            let names = plugin_suspects
                .iter()
                .map(|suspect| suspect.name.as_str())
                .collect::<Vec<_>>()
                .join("、");
            attempts.push(format!(
                "未发现具体的内核错误堆栈，但已安装的第三方插件无法排除：{names}（已列出但未自动停用）"
            ));
            attempts.push(String::from("软信号不会自动隔离，请按下方提示人工确认。"));
            (
                String::from("工作台页面加载后仍为空白，且已安装第三方插件。无法定位到具体插件的日志证据，请人工排查。"),
                String::from(
                    "建议步骤：① 打开「内核日志」查看是否有 4xx/5xx 或资源加载错误；② 在「插件」页临时停用全部第三方插件后重启工作台；③ 若停用后正常，逐个重新启用定位问题插件。",
                ),
            )
        }
        "frontend" => {
            // 前端 bundle 路径：帧指向内核服务的客户端模块 bundle，但证据里没有
            // 可归因的包名。不隔离、不改插件，也不把页面说成坏了——页面仍在运行，
            // 抛出异常的只是其中一段 bundle 代码。
            attempts.push(String::from(
                "错误堆栈指向内核服务的客户端模块 bundle（/plugins/ 组合路由），但证据里没有可归因的包名",
            ));
            frontend_bundle_wording()
        }
        "kernel" => {
            attempts.push(String::from("错误证据指向内核组件，未自动修改插件"));
            (
                String::from("工作台页面异常，错误证据指向当前内核组件，未自动修改插件。"),
                String::from("请先查看完整内核日志，再到内核版本页切换其他版本；仍失败时删除当前版本后重新安装。"),
            )
        }
        "kernel-boot" => {
            // 内核自己的装配不变量。**第一动作是刷新工作台而不是换版本**：这条
            // 绝大多数是启动顺序没就绪——应用挂载抢在某个客户端模块激活之前，
            // 刷新一次就过去了。把它说成「切版本 / 重装」会让用户为一个几秒钟
            // 能自愈的竞态去做重得多的动作；反过来，让用户去停用第三方插件更糟
            // ——那正是 AGENTS.md 明令要避免的「把功劳记到插件头上」。
            attempts.push(String::from(
                "错误来自内核渲染器的槽位装配不变量（启动顺序未就绪），归因到内核版本，未隔离任何插件",
            ));
            (
                String::from(
                    "工作台没能完成客户端装配：内核的前端模块在启动顺序上没赶上（不是插件问题，没有隔离任何插件）。工作台窗口仍在运行。",
                ),
                String::from(
                    "请先**关闭并重新打开工作台窗口**（这类启动顺序问题多数刷新一次就恢复）；反复出现时，再到内核版本页切换到其他版本试一次，仍不行则向内核侧反馈自检证据里的错误原文。",
                ),
            )
        }
        _ => {
            // 没有安装插件，同时也没有内核证据：纯粹属于环境 / 未知这
            // 一类。仍然要给出一个比「我们不知道」更具体的下一步——
            // 内核仍在响应，所以只是页面为空。引导用户去日志（CSS/JS
            // 网络失败会出现在那里）以及去切换版本。
            let http_hint = log_has_http_failure(&tail);
            if http_hint {
                attempts.push(String::from(
                    "内核日志出现 HTTP 4xx/5xx，未定位到具体插件或内核组件",
                ));
                (
                    String::from("工作台页面异常；内核仍在响应但日志含 HTTP 4xx/5xx，未定位到具体插件或内核组件。"),
                    String::from(
                        "请打开「内核日志」查看 4xx/5xx 详情；先尝试在「内核版本」页切换到其他已安装版本，仍失败时删除当前版本后重新安装。",
                    ),
                )
            } else {
                attempts.push(String::from("未发现足够的插件或内核证据，暂不作强归因"));
                (
                    String::from("工作台页面异常，但暂未找到足够证据区分插件和内核。"),
                    String::from(
                        "请打开日志并重试；若持续发生，再到内核版本页切换其他版本或重新安装当前版本。",
                    ),
                )
            }
        }
    };
    let mut incident = Incident {
        recovered: false,
        safe_mode: false,
        message,
        suspects,
        attempts,
        log_tail: tail,
        log_path: kernel::lifecycle::current_kernel_log_path(data_dir, family, instance_id)
            .display()
            .to_string(),
        hint: Some(hint),
        at: now,
        cause: cause.to_string(),
        health: Some(report),
        run_id: None,
        reason_code: None,
        failure_stage: None,
        prior_crash: None,
        crash_notified: false,
    };
    sanitize_incident(&mut incident);
    save_incident(data_dir, &incident);
    incident
}

/// 启动前对上一份启动账本做对账，并返回需要上报给界面的意外退出事故。
///
/// 预期退出（主动停止 / 退出应用 / 重启 / 系统关机）只清理账本并写日志；
/// 意外退出会写事故（`cause = "crash"`），保留到下一次成功启动之前，
/// 让概览横幅与事故面板能看到真实原因。
pub(crate) fn reconcile_previous_launch(
    data_dir: &Path,
    family: &str,
    instance_id: &str,
) -> Option<Incident> {
    let liveness = |pid: u32, port: u16| {
        if family == crate::shell::instance::KERNEL_FAMILY_MCODE {
            kernel::lifecycle::process_liveness(pid, port)
        } else {
            kernel::lifecycle::dsh_kernel_liveness(pid, port)
        }
    };
    let outcome = lifecycle_state::reconcile_previous(family, instance_id, liveness);
    let record = outcome.crashed_record()?;
    let log_path = kernel::lifecycle::current_kernel_log_path(data_dir, family, instance_id);
    Some(report_kernel_crash(
        data_dir,
        family,
        instance_id,
        record,
        &log_path,
        false,
    ))
}

/// 把一次已确认的内核意外退出写成现有的事故文件并落 `kernel-exit` 事件。
/// 沿用 `Incident` 的展示与“查看日志 / 下一步”机制，不新增一套崩溃界面。
///
/// `already_notified` 为真表示崩溃发生时已实时发过 `harness-fault`（看护线程），
/// 此时不再写 pending，下次启动只清 `last-incident` 不重复展示。
pub(crate) fn report_kernel_crash(
    data_dir: &Path,
    family: &str,
    instance_id: &str,
    record: &LaunchRecord,
    log_path: &Path,
    already_notified: bool,
) -> Incident {
    let label = if family == crate::shell::instance::KERNEL_FAMILY_MCODE {
        "MiniMax 工作台内核"
    } else {
        "DeepSeek Harness 内核"
    };
    let version = if record.kernel_version.trim().is_empty() {
        "未知版本".to_string()
    } else {
        record.kernel_version.clone()
    };
    let nonce_head: String = record.launch_nonce.chars().take(12).collect();
    let message = format!(
        "{label}进程在运行中意外退出（pid {}，端口 {}，版本 {version}，启动标识 {nonce_head}）。这不是主动停止或重启触发的退出。",
        record.pid,
        record.port,
    );
    let hint = String::from(
        "请先重新启动工作台；若反复出现，请打开完整内核日志查看退出前最后几行，并尝试在「内核版本」页切换到其他已安装版本。插件改动前后对比也有助于定位。",
    );
    let mut incident = Incident {
        recovered: false,
        safe_mode: false,
        message,
        suspects: Vec::new(),
        attempts: vec![format!(
            "启动账本缺少预期退出标记，且 pid {} 已不在（launch nonce {}），判定为意外退出",
            record.pid, record.launch_nonce
        )],
        log_tail: read_tail(log_path, LOG_TAIL_BYTES),
        log_path: log_path.display().to_string(),
        hint: Some(hint),
        at: crate::shell::process::epoch_secs(),
        cause: String::from("crash"),
        health: None,
        run_id: None,
        reason_code: Some(String::from("unexpected_kernel_exit")),
        failure_stage: Some(StartStage::Running.as_str().to_string()),
        prior_crash: None,
        crash_notified: already_notified,
    };
    sanitize_incident(&mut incident);
    crate::shell::shell_events::record(
        "kernel-exit",
        &format!(
            "{family}/{instance_id} pid {} port {} nonce {} {} version {}",
            record.pid,
            record.port,
            record.launch_nonce,
            log_path.display(),
            record.kernel_version
        ),
    );
    save_incident(data_dir, &incident);
    if !already_notified {
        // 同时落一次性 pending：若本次启动随后失败，崩溃摘要会附到启动事故里；
        // 若成功，由 `consume_crash_on_success` 只提示一次并清掉横幅。
        save_pending_crash(data_dir, &incident);
    }
    incident
}

/// 为一次未进入 DSH 看护的启动失败（MiniMax、实例 API 的 Node 探测等）
/// 写一份结构化事故，并附上当次 pending 的上一轮崩溃摘要。
pub(crate) fn report_start_failure(
    data_dir: &Path,
    family: &str,
    instance_id: &str,
    failure: &StartFailure,
    log_path: &Path,
) -> Incident {
    let cause = match failure.code {
        StartFailureCode::NodeMissing
        | StartFailureCode::NodeUnsupported
        | StartFailureCode::PermissionDenied
        | StartFailureCode::DiskUnwritable
        | StartFailureCode::PathUnavailable
        | StartFailureCode::PortBusy
        | StartFailureCode::OrphanProcessRunning
        | StartFailureCode::LogUnavailable
        | StartFailureCode::WorkspaceUnwritable => "env",
        _ => "kernel",
    };
    let mut incident = Incident {
        recovered: false,
        safe_mode: false,
        message: failure.user_message(),
        suspects: Vec::new(),
        attempts: vec![format!(
            "启动失败（{family}/{instance_id}）：阶段 {} / 原因代码 {}",
            failure.stage.as_str(),
            failure.code.as_str()
        )],
        log_tail: read_tail(log_path, LOG_TAIL_BYTES),
        log_path: log_path.display().to_string(),
        hint: Some(failure.code.next_step().to_string()),
        at: crate::shell::process::epoch_secs(),
        cause: cause.to_string(),
        health: None,
        run_id: None,
        reason_code: Some(failure.code.as_str().to_string()),
        failure_stage: Some(failure.stage.as_str().to_string()),
        prior_crash: None,
        crash_notified: false,
    };
    attach_prior_crash(data_dir, &mut incident);
    sanitize_incident(&mut incident);
    save_incident(data_dir, &incident);
    incident
}
#[cfg(test)]
mod tests {
    use super::*;

    // 复用测试二进制作子进程，不依赖机器上装了 Node 或 shell 工具。
    #[test]
    #[ignore = "watchdog child process fixture"]
    fn watchdog_child_fixture() {
        let Ok(mode) = std::env::var("DSH_TEST_WATCHDOG_CHILD") else {
            return;
        };
        if mode == "exit" {
            return;
        }
        if let Some(path) = mode.strip_prefix("progress:") {
            use std::io::Write;
            for line in 0..200 {
                if let Ok(mut file) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                {
                    let _ = writeln!(file, "still starting {line}");
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            return;
        }
        if let Some(path) = mode.strip_prefix("writeonce:") {
            let _ = std::fs::write(path, "first progress line\n");
            std::thread::sleep(Duration::from_secs(10));
            return;
        }
        let _listener = if let Some(port) = mode.strip_prefix("listen:") {
            std::thread::sleep(Duration::from_millis(700));
            Some(std::net::TcpListener::bind(("127.0.0.1", port.parse::<u16>().unwrap())).unwrap())
        } else {
            None
        };
        std::thread::sleep(Duration::from_secs(10));
    }

    fn watchdog_fixture(mode: &str) -> Child {
        let mut cmd = crate::shell::process::command_with_path(std::env::current_exe().unwrap());
        cmd.args([
            "--ignored",
            "--exact",
            "diagnostics::guard::tests::watchdog_child_fixture",
        ])
        .env("DSH_TEST_WATCHDOG_CHILD", mode)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // 与真实内核一样建进程组，供看门狗超时后整组回收。
            unsafe {
                cmd.pre_exec(|| {
                    if libc::setsid() == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        crate::shell::process::quiet(&mut cmd).spawn().unwrap()
    }

    #[test]
    fn watchdog_allows_a_silent_child_to_become_ready() {
        let socket = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = socket.local_addr().unwrap().port();
        drop(socket);
        let mut child = watchdog_fixture(&format!("listen:{port}"));
        let result = watch_child_for(&mut child, port, Duration::from_secs(5), &|| false);
        crate::shell::process::terminate_process_tree(&mut child);
        assert!(matches!(result, WatchVerdict::Ready));
    }

    #[test]
    fn watchdog_still_kills_a_child_that_never_listens() {
        let mut child = watchdog_fixture("hang");
        let result = watch_child_for(&mut child, 0, Duration::from_millis(100), &|| false);
        assert!(child.try_wait().unwrap().is_some(), "超时必须回收进程");
        assert!(matches!(result, WatchVerdict::Hung(_)));
    }

    #[test]
    fn watchdog_carries_injected_stop_failure_in_hung_and_aborted() {
        let mut hung = watchdog_fixture("hang");
        let result = watch_child_with_stop(
            &mut hung,
            0,
            Duration::from_millis(50),
            &|| false,
            &|| None,
            &mut |_| {},
            &mut |_| kernel::lifecycle::StopOutcome::StillAlive,
        );
        assert!(
            matches!(
                result,
                WatchVerdict::Hung(kernel::lifecycle::StopOutcome::StillAlive)
            ),
            "Hung 必须携带真实停止结论：{result:?}"
        );
        assert!(
            hung.try_wait().unwrap().is_none(),
            "注入 StillAlive 时不应对子进程做无界 wait，仍需保持存活"
        );
        crate::shell::process::terminate_process_tree(&mut hung);

        let mut aborted = watchdog_fixture("hang");
        let result = watch_child_with_stop(
            &mut aborted,
            0,
            Duration::from_secs(5),
            &|| true,
            &|| None,
            &mut |_| {},
            &mut |_| kernel::lifecycle::StopOutcome::Unknown("没有权限".into()),
        );
        assert!(
            matches!(
                result,
                WatchVerdict::Aborted(kernel::lifecycle::StopOutcome::Unknown(_))
            ),
            "Aborted 必须携带真实停止结论：{result:?}"
        );
        crate::shell::process::terminate_process_tree(&mut aborted);
    }

    #[test]
    fn watchdog_stop_failure_keeps_crash_attributable_and_confirmed_stop_marks_expected() {
        let (data_dir, _env) = temp_data_dir("stop-failure-marker");
        let (family, instance_id) = crate::shell::instance::resolve_default();
        let port = 0u16;
        let mut child = watchdog_fixture("hang");
        let pid = child.id();
        lifecycle_state::record_launch(family, instance_id, pid, port, None);
        let failed = settle_watchdog_stop_with(
            &mut child,
            port,
            kernel::lifecycle::StopOutcome::StillAlive,
            family,
            instance_id,
            &|_, _, _| false,
        );
        assert!(
            failed.is_err(),
            "未确认停止必须如实返回清理失败：{failed:?}"
        );
        assert!(
            lifecycle_state::read_record(family, instance_id)
                .expect("ledger")
                .expected_exit
                .is_none(),
            "停止未确认时绝不能写 StartupFailure 预期标记，否则后续真实崩溃会被吞掉"
        );
        assert!(
            child.try_wait().unwrap().is_none(),
            "不得无界等待未停止子进程"
        );
        crate::shell::process::terminate_process_tree(&mut child);

        // 确认已停止（Stopped）才写预期标记。
        let mut stopped_child = watchdog_fixture("exit");
        let stopped_pid = stopped_child.id();
        let _ = stopped_child.wait();
        lifecycle_state::record_launch(family, instance_id, stopped_pid, port, None);
        let settled = settle_watchdog_stop_with(
            &mut stopped_child,
            port,
            kernel::lifecycle::StopOutcome::Stopped,
            family,
            instance_id,
            &|_, _, _| false,
        );
        assert!(settled.is_ok());
        assert_eq!(
            lifecycle_state::read_record(family, instance_id)
                .and_then(|record| record.expected_exit)
                .map(|exit| exit.reason),
            Some(ExpectedExitReason::StartupFailure)
        );
        lifecycle_state::clear_record(family, instance_id);
        cleanup(&data_dir);
    }

    #[test]
    fn watchdog_reports_early_exit_without_waiting_for_the_deadline() {
        let mut child = watchdog_fixture("exit");
        let result = watch_child_for(&mut child, 0, Duration::from_secs(5), &|| false);
        assert!(matches!(result, WatchVerdict::Exited(_)));
    }
    /// 慢启动保留：日志持续增长的内核超过初始等待窗口也不得被杀掉；它一直
    /// 被保留到取消判据生效（模拟壳退出），而不是被误判成挂死。
    #[test]
    fn watchdog_keeps_a_slow_start_that_keeps_writing_progress() {
        let log = temp_data_dir("slow-start-progress").0.join("kernel.log");
        std::fs::write(&log, b"").expect("create log");
        let mut child = watchdog_fixture(&format!("progress:{}", log.display()));
        let started = Instant::now();
        let cancelled = || started.elapsed() >= Duration::from_millis(1800);
        let mut extensions = 0u32;
        let result = watch_child_with_activity(
            &mut child,
            // 不绑定真实端口：让循环只能靠日志进度续命。
            0,
            Duration::from_millis(800),
            &cancelled,
            &|| kernel_log_activity(&log),
            &mut |_| extensions += 1,
        );
        crate::shell::process::terminate_process_tree(&mut child);
        assert!(
            matches!(result, WatchVerdict::Aborted(_)),
            "持续有进度的慢启动不能被判成 Hung：{result:?}"
        );
        assert!(
            extensions >= 1,
            "超过初始窗口后应触发一次慢启动延长（实际 {extensions}）"
        );
        assert!(started.elapsed() >= Duration::from_millis(1800));
        let _ = std::fs::remove_file(&log);
    }
    /// 进程仍在且持续写日志，但在总等待上限 / 最大延长次数用尽后必须超时，
    /// 不能被错误循环无限续命。
    #[test]
    fn start_wait_caps_total_time_even_with_constant_log_progress() {
        let mut wait = start_wait(Duration::from_secs(120));
        assert!(!wait.stalled(119_999));
        assert!(wait.stalled(120_000), "无进度时初始静默窗口到期即超时");
        // 每 100 秒有一次进度：直到 15 分钟上限前仍保留，超过总上限必须超时。
        for now in (100_000..=900_000).step_by(100_000) {
            wait.observe(now, true);
            if now < 900_000 {
                assert!(!wait.stalled(now), "总上限前持续进度不应超时 now={now}");
            }
        }
        assert!(
            wait.stalled(900_000),
            "持续写日志的卡死启动到 15 分钟总上限也必须超时"
        );
    }
    /// 有进度不等于永远不死：最后一次日志写入之后持续静默满窗口，仍然判挂死并回收。
    #[test]
    fn watchdog_still_kills_a_child_that_stopped_making_progress() {
        let log = std::env::temp_dir().join(format!(
            "dsh-guard-stop-progress-{}-{}.log",
            std::process::id(),
            rand::random::<u32>()
        ));
        let _ = std::fs::remove_file(&log);
        let mut child = watchdog_fixture(&format!("writeonce:{}", log.display()));
        let result = watch_child_with_activity(
            &mut child,
            0,
            Duration::from_millis(700),
            &|| false,
            &|| kernel_log_activity(&log),
            &mut |_| {},
        );
        assert!(
            matches!(result, WatchVerdict::Hung(_)),
            "写完一次后彻底静默的内核仍应在静默窗口到期后判挂死：{result:?}"
        );
        assert!(
            child.try_wait().unwrap().is_some(),
            "判挂死后必须回收子进程"
        );
        let _ = std::fs::remove_file(&log);
    }
    /// 跨午夜后内核写入新日期文件：进度检测必须跟着新文件变化，否则一直在
    /// 增长的慢启动会被误判成静默挂死。
    #[test]
    fn log_activity_follows_midnight_rollover_to_new_date_file() {
        let dir = std::env::temp_dir().join(format!(
            "dsh-guard-activity-rollover-{}-{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::create_dir_all(&dir).expect("create log dir");
        let old_day = dir.join("dev-dsh-default-dev-kernel-2026-12-30.log");
        let next_day = dir.join("dev-dsh-default-dev-kernel-2026-12-31.log");
        std::fs::write(&old_day, "day one\n").expect("write old-day log");
        let before = kernel_log_activity(&old_day).expect("activity before rollover");
        std::thread::sleep(Duration::from_millis(25));
        std::fs::write(&next_day, "day two progress\n").expect("write next-day log");
        let after = kernel_log_activity(&old_day).expect("activity after rollover");
        assert!(
            after > before,
            "跨午夜后新日期文件的写入必须算作进度：{before} -> {after}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// `log_tail` 与前端健康证据必须脱敏但不被 480 字符截断；事故面板的
    /// 「打开日志」不能因为脱敏把 32 KiB 的堆栈尾部和真实线索切掉。
    #[test]
    fn sanitize_incident_redacts_paths_without_truncating_log_tail_or_health() {
        let (data_dir, _env) = temp_data_dir("sanitize-incident");
        let home = data_dir.parent().expect("data home");
        let home_text = home.display().to_string();
        let mut tail = format!(
            "open {}/logs/kernel.log token=sk-live-1234567890\n",
            home_text
        );
        tail.push_str(&"x".repeat(700));
        tail.push_str("\nTAIL_MARKER\n");
        let mut incident = Incident {
            recovered: false,
            safe_mode: false,
            message: format!("启动失败：{home_text}/data"),
            suspects: Vec::new(),
            attempts: vec![format!("读取 {home_text}/logs/kernel.log")],
            log_tail: tail,
            log_path: format!("{home_text}/logs/kernel.log"),
            hint: Some(format!("检查 {home_text}/logs")),
            at: 1,
            cause: String::from("env"),
            health: Some(HealthReport {
                kind: String::from("runtime-error"),
                message: format!("页面异常：{home_text}/app"),
                stack: format!("Error at {home_text}/plugins/main.js\n{}", "y".repeat(700)),
                page_url: format!("http://127.0.0.1:3090/{home_text}/chat"),
            }),
            run_id: None,
            reason_code: None,
            failure_stage: None,
            prior_crash: None,
            crash_notified: false,
        };
        sanitize_incident(&mut incident);
        assert!(!incident.log_tail.contains(&home_text));
        assert!(incident.log_tail.contains("~/logs/kernel.log"));
        assert!(!incident.log_tail.contains("sk-live-1234567890"));
        assert!(
            incident.log_tail.len() > 700 && incident.log_tail.contains("TAIL_MARKER"),
            "log_tail 只脱敏不截断：{}",
            incident.log_tail.len()
        );
        let health = incident.health.as_ref().expect("health 保留");
        assert!(!health.message.contains(&home_text));
        assert!(health.message.contains("~/app"), "{}", health.message);
        assert!(!health.stack.contains(&home_text));
        assert!(
            health.stack.len() > 700 && health.stack.contains("yyy"),
            "health.stack 只脱敏不截断"
        );
        assert!(!health.page_url.contains(&home_text));
        assert!(health.page_url.contains("~/chat"), "{}", health.page_url);
        cleanup(&data_dir);
    }

    /// 意外退出事故沿用 Incident 展示链路，并带上稳定原因代码与阶段；启动期
    /// 失败事故也带结构化定位字段。
    #[test]
    fn crash_incident_records_stable_reason_code_and_stage() {
        let (data_dir, _env) = temp_data_dir("crash-incident");
        let log_path = data_dir.join("kernel.log");
        std::fs::write(&log_path, b"fatal: kernel exited\n").expect("write kernel log");
        let record = LaunchRecord {
            schema: 1,
            family: "dsh".into(),
            instance_id: "default-dev".into(),
            pid: 4242,
            port: 3091,
            launch_nonce: "b".repeat(32),
            kernel_version: "0.8.10".into(),
            started_at_ms: 1000,
            boot_time_secs: Some(100),
            boot_id: Some("boot-test".into()),
            boot_uptime_ms: Some(500_000),
            process_start_id: None,
            last_seen_uptime_ms: None,
            expected_exit: None,
            shell_pid: Some(1),
        };
        let incident =
            report_kernel_crash(&data_dir, "dsh", "default-dev", &record, &log_path, false);
        assert!(!incident.crash_notified);
        assert!(
            super::super::startup_run::load_pending_crash(&data_dir).is_some(),
            "对账发现的崩溃必须落 pending，供本轮失败附加/成功只提示一次"
        );
        assert_eq!(incident.cause, "crash");
        assert_eq!(
            incident.reason_code.as_deref(),
            Some("unexpected_kernel_exit")
        );
        assert_eq!(incident.failure_stage.as_deref(), Some("running"));
        assert!(incident.message.contains("4242"), "{}", incident.message);
        assert!(incident
            .hint
            .as_deref()
            .unwrap_or_default()
            .contains("重新启动"));
        assert!(incident.log_tail.contains("fatal: kernel exited"));
        let home = data_dir.parent().expect("data home");
        assert!(
            !incident.log_path.contains(&home.display().to_string()),
            "事故 log_path 必须脱敏 home 绝对路径：{}",
            incident.log_path
        );
        assert!(incident.log_path.contains('~'), "{}", incident.log_path);
        let loaded = load_incident(&data_dir).expect("事故已落盘");
        assert_eq!(loaded.cause, "crash");
        assert_eq!(
            loaded.reason_code.as_deref(),
            Some("unexpected_kernel_exit")
        );
        cleanup(&data_dir);
    }
    /// 取消判据一旦为真，看门狗必须马上回收子进程并报 `Aborted`，而不是把
    /// 它当成挂起或提前退出。这条决定了「退出清理之后还会不会留下占端口的
    /// 孤儿」，所以单独钉一条（取消判据是注入的，不需要动进程级标记）。
    #[test]
    fn watchdog_cancellation_stops_the_child_and_reports_aborted() {
        let mut child = watchdog_fixture("hang");
        let result = watch_child_for(&mut child, 0, Duration::from_secs(5), &|| true);
        assert!(matches!(
            result,
            WatchVerdict::Aborted(kernel::lifecycle::StopOutcome::Stopped)
        ));
        assert!(child.try_wait().unwrap().is_some(), "取消时必须回收进程");
    }
    /// 壳开始退出时 `guarded_start` 必须立刻返回取消报告：不派生内核、
    /// 不碰隔离记录，也不把取消说成失败。取消判据注入为 `|| true`，不置位
    /// 进程级单向标记（那会污染同进程并行跑的其它用例）。
    #[test]
    fn guarded_start_aborts_before_touching_anything_when_shell_is_shutting_down() {
        let (data_dir, _env) = temp_data_dir("guarded-abort");
        let settings = settings::Settings {
            port: 0,
            ..settings::Settings::default()
        };
        let (family, instance_id) = crate::shell::instance::resolve_default();
        let mut deps = GuardDeps {
            data_dir: &data_dir,
            settings: &settings,
            node_path: Path::new("/nonexistent/node"),
            resolve_pnpm: &|_| Ok(PathBuf::from("/nonexistent/pnpm")),
            family,
            instance_id,
            observer: None,
        };
        let (report, child) = guarded_start_with_cancel(&mut deps, &mut |_| {}, &|| true);
        assert!(child.is_none(), "取消时不得留下内核子进程");
        assert!(!report.running, "取消时工作台没有在运行");
        assert!(report.incident.is_none(), "取消不是失败，不得写事故");
        let warning = report.warning.unwrap_or_default();
        assert!(
            warning.contains("壳正在退出"),
            "取消原因必须原样进报告：{warning}"
        );
        assert!(
            plugins::quarantine::load(&data_dir).items.is_empty(),
            "取消不得隔离任何插件"
        );
        cleanup(&data_dir);
    }
    /// 取消发生在「已经写过隔离记录」之后时，必须把文档还原回去：取消不是
    /// 失败，不能把用户一批插件静默留成停用状态（也没有事故记录解释）。
    #[test]
    fn rollback_restores_the_prior_quarantine_document() {
        let (data_dir, _env) = temp_data_dir("rollback-quarantine");
        let prior = plugins::quarantine::load(&data_dir);
        plugins::quarantine::add_all(
            &data_dir,
            &[QuarantineItem {
                id: String::from("ghost"),
                name: String::from("ghost-plugin"),
                reason: String::from("模拟第 2 次尝试写下的隔离记录"),
                evidence: String::new(),
                at: 0,
            }],
        )
        .expect("写入模拟隔离记录");
        assert_eq!(plugins::quarantine::load(&data_dir).items.len(), 1);
        let settings = settings::Settings {
            port: 0,
            ..settings::Settings::default()
        };
        let (family, instance_id) = crate::shell::instance::resolve_default();
        let deps = GuardDeps {
            data_dir: &data_dir,
            settings: &settings,
            node_path: Path::new("/nonexistent/node"),
            resolve_pnpm: &|_| Ok(PathBuf::from("/nonexistent/pnpm")),
            family,
            instance_id,
            observer: None,
        };
        let mut trail: Vec<String> = Vec::new();
        // `quarantined_this_run = false`：只验隔离文档还原，不触发 pnpm 重装。
        rollback_guard_changes(&deps, &prior, None, false, &mut trail, &mut |_| {});
        assert!(
            plugins::quarantine::load(&data_dir).items.is_empty(),
            "取消必须把隔离文档还原到本次启动之前"
        );
        cleanup(&data_dir);
    }
    /// `StartReport.warning` 是「非致命异常」通向面板的唯一通道。
    ///
    /// 这类异常不该把启动判成失败（内核确实起来了），但也不能只写 stderr：
    /// 「同一数据目录下两个内核」需要用户去处理，而日志文件用户看不到。
    /// 因此契约有两半：有值时必须进 JSON，没值时不能多出一个 `warning: null`
    /// （面板按 `report.warning` 的真值判断，多一个 null 会让旧面板弹空提示）。
    #[test]
    fn start_report_serializes_the_non_fatal_warning_only_when_present() {
        let base = StartReport {
            port: 3090,
            running: true,
            safe_mode: false,
            incident: None,
            run_id: None,
            warning: Some(String::from(
                "上一个内核进程（pid 42）仍在运行，已交给后台线程等待其退出；\
                 同一数据目录下不应同时存在两个内核，请确认是否有残留进程",
            )),
        };
        let json = serde_json::to_value(&base).expect("序列化 StartReport");
        let warning = json
            .get("warning")
            .and_then(|value| value.as_str())
            .unwrap_or_default();
        assert!(warning.contains("pid 42"), "warning 必须原样过桥：{json}");
        assert!(warning.contains("残留进程"), "后端文案自带下一步：{json}");
        let quiet = StartReport {
            warning: None,
            run_id: None,
            ..base
        };
        let json = serde_json::to_value(&quiet).expect("序列化 StartReport");
        assert!(
            json.get("warning").is_none(),
            "没有异常时不该出现 warning 字段：{json}"
        );
    }

    /// `run_id` 的线上名必须是 `runId`。
    ///
    /// 前端（`store.js` 的 `setLastRunId`、事故面板与概览横幅的「查看启动诊断」）
    /// 一直按 camelCase 读它，而这两个结构体不走 `rename_all`——于是前端取到的
    /// 恒是 `undefined`：设计 §4.3 的「按 id 拉记录」退化成「最近一条」，事故
    /// 面板的入口永远不显示，横幅则把**另一次成功启动**的时间线当成这次事故
    /// （2026-10-18 实机截图）。
    ///
    /// 改名只动这一个字段，并给 `Incident` 留 `run_id` 读入别名：旧版落盘的
    /// `last-incident.json` 必须仍能读出来（它是跨版本存活的文件）。
    #[test]
    fn run_id_is_camel_case_on_the_wire_and_legacy_files_still_load() {
        let report = StartReport {
            port: 3090,
            running: true,
            safe_mode: false,
            incident: None,
            run_id: Some(String::from("run-current")),
            warning: None,
        };
        let json = serde_json::to_value(&report).expect("序列化 StartReport");
        assert_eq!(
            json.get("runId").and_then(|value| value.as_str()),
            Some("run-current")
        );
        assert!(json.get("run_id").is_none(), "线上名只能是 runId：{json}");

        let incident = Incident {
            run_id: Some(String::from("run-linked")),
            ..Default::default()
        };
        let json = serde_json::to_value(&incident).expect("序列化 Incident");
        assert_eq!(
            json.get("runId").and_then(|value| value.as_str()),
            Some("run-linked")
        );
        assert!(json.get("run_id").is_none(), "线上名只能是 runId：{json}");

        // 旧版文件（snake_case）照旧读得动，其余字段的名字刻意不变。
        let legacy = r#"{
            "recovered": false,
            "safe_mode": false,
            "message": "旧事故",
            "suspects": [],
            "attempts": [],
            "log_tail": "",
            "log_path": "/tmp/kernel.log",
            "at": 1,
            "cause": "kernel-boot",
            "run_id": "run-legacy"
        }"#;
        let loaded: Incident = serde_json::from_str(legacy).expect("旧文件必须仍能反序列化");
        assert_eq!(loaded.run_id.as_deref(), Some("run-legacy"));
        assert_eq!(loaded.log_path, "/tmp/kernel.log");
    }

    fn store_item(id: &str, name: &str) -> plugins::center::StoreItem {
        plugins::center::StoreItem {
            id: id.to_string(),
            name: name.to_string(),
            origin: String::from("npm"),
            source: name.to_string(),
            installed_version: String::from("1.0.0"),
            latest_version: None,
            mode: String::from("link"),
            pinned: false,
            installed_at: String::new(),
            updated_at: String::new(),
            repo_url: None,
            description: None,
        }
    }
    #[test]
    fn attributes_link_layout_by_materialized_path() {
        // Link 模式的崩溃解析路径会经过内核插件目录，该目录的路径段里携带的
        // 是商店 id（`/` → `__`），而不是 npm 包名。
        let tail = "node:internal/modules/esm/resolve\n\
                    Error: Cannot find module '/Users/u/.dsh/desktop/kernels/0.1.1/plugins/@scope__pkg/lib/index.js'\n";
        let items = vec![store_item("@scope__pkg", "@scope/pkg")];
        let suspects = attribute(tail, &items, "0.1.1");
        assert_eq!(suspects.len(), 1);
        assert_eq!(suspects[0].kind, "plugin");
        assert_eq!(suspects[0].id, "@scope__pkg");
        assert!(suspects[0].evidence.contains("Cannot find module"));
    }
    #[test]
    fn attributes_copy_layout_by_package_name() {
        // Copy 模式的崩溃解析路径经过 profile 的 node_modules，那里携带的是包名
        // 而不是商店 id。
        let tail = "Error [ERR_MODULE_NOT_FOUND]: Cannot find package '@scope/pkg' imported from /Users/u/.dsh/profiles/web/node_modules/@scope/pkg/lib/index.js\n";
        let items = vec![store_item("@scope__pkg", "@scope/pkg")];
        let suspects = attribute(tail, &items, "0.1.1");
        assert_eq!(suspects.len(), 1);
        assert_eq!(suspects[0].name, "@scope/pkg");
    }
    #[test]
    fn ignores_chatty_but_innocent_plugins() {
        // Loader 的进度行会提到很多插件；它们并不呈现错误形态，所以这些吵闹但
        // 无辜的 Loader 必须留在可疑列表之外，即便失败的包就出现在它
        // 们旁边。
        let tail = "[loader] loading plugin alpha\n\
                    [loader] loading plugin beta\n\
                    Error: Cannot find package 'beta' imported from lib/index.js\n";
        let items = vec![store_item("alpha", "alpha"), store_item("beta", "beta")];
        let suspects = attribute(tail, &items, "0.1.1");
        assert_eq!(suspects.len(), 1);
        assert_eq!(suspects[0].id, "beta");
    }
    #[test]
    fn bare_substring_occurrences_do_not_blame_short_names() {
        // 短包名在一条无关错误行里不带引号出现，不能算作证据；只有锚定形态
        // 才算数。
        let tail = "Error: something failed while preparing plugins\n";
        let items = vec![store_item("p", "p"), store_item("plug_x", "plug")];
        assert!(attribute(tail, &items, "0.1.1").is_empty());
    }
    #[test]
    fn plugin_named_like_a_url_segment_is_not_blamed() {
        // P2-7：插件名 `main` 撞上一条静态资源请求日志。旧实现的裸 `/<name>`
        // 子串规则命中 `GET /assets/main.js`，把这个插件写进 quarantine 并
        // 停用 —— 一条与它毫无关系的 5xx 就足以废掉一个正常插件。
        let tail = "Error: GET /assets/main.js 500 Internal Server Error\n";
        let items = vec![store_item("main", "main")];
        assert!(
            attribute(tail, &items, "0.1.1").is_empty(),
            "URL 路径不是包路径，不能作为归因证据"
        );
        // 连 `/main` 这种"整段就是包名"的 URL 也不能算（它不是模块路径）。
        let tail = "Error: GET /main HTTP/1.1 500\n";
        assert!(attribute(tail, &items, "0.1.1").is_empty());
    }
    #[test]
    fn module_paths_still_attribute_after_anchoring() {
        // 收紧之后真正该命中的形态不能丢：copy 模式的 profile 路径与
        // link 模式的 plugins/ 路径。
        let items = vec![store_item("main", "main")];
        let copy_tail =
            "Error: Cannot find module '/Users/u/.dsh/profiles/web/node_modules/main/index.js'\n";
        let suspects = attribute(copy_tail, &items, "0.1.1");
        assert_eq!(suspects.len(), 1);
        assert_eq!(suspects[0].id, "main");
        let link_tail = "Error: ENOENT: no such file '/Users/u/.dsh/desktop/kernels/0.1.1/plugins/main/index.js'\n";
        assert_eq!(attribute(link_tail, &items, "0.1.1").len(), 1);
    }
    #[test]
    fn plugin_name_that_prefixes_another_package_is_not_blamed() {
        // 段边界检查：`main` 不该命中 `node_modules/main-utils`。
        let tail = "Error: Cannot find module '/p/node_modules/main-utils/index.js'\n";
        let items = vec![store_item("main", "main")];
        assert!(attribute(tail, &items, "0.1.1").is_empty());
    }
    #[test]
    fn plugin_id_that_prefixes_another_id_is_not_blamed() {
        // 同一类前缀问题也存在于 `plugins/<id>`：id `main` 是 `main__extra`
        // 的前缀，必须只在真正属于它的路径段上命中。
        let tail = "Error: ENOENT: no such file '/p/plugins/main__extra/index.js'\n";
        let items = vec![
            store_item("main", "main"),
            store_item("main__extra", "@scope/main-extra"),
        ];
        let suspects = attribute(tail, &items, "0.1.1");
        assert_eq!(suspects.len(), 1);
        assert_eq!(
            suspects[0].id, "main__extra",
            "只有 id 与路径段完全一致的那个插件才算被命中"
        );
    }
    #[test]
    fn no_match_yields_empty_list() {
        let tail = "Error: EADDRINUSE: address already in use 127.0.0.1:3090\n";
        let items = vec![store_item("p", "p")];
        assert!(attribute(tail, &items, "0.1.1").is_empty());
    }
    #[test]
    fn kernel_fallback_when_no_plugin_matches() {
        let tail = "Error: Cannot find module '@deepseek-ai/dsh/lib/bin.js'\n";
        let items = vec![store_item("p", "p")];
        let suspects = attribute(tail, &items, "0.1.2");
        assert_eq!(suspects.len(), 1);
        assert_eq!(suspects[0].kind, "kernel");
        assert_eq!(suspects[0].id, "0.1.2");
    }
    #[test]
    fn kernel_fallback_for_client_module_externals_drift() {
        // 内核的 client-module loader 在其预打包 chunk 表过时时会输出这种
        // 形态。日志中的包名是一个*内建*的内核 client module，而非社
        // 区插件（这里插件商店为空），因此保守的匹配器必须把这个归到
        // 对应的内核版本，而不是返回「暂未能归因」。
        let tail = "Failed to load plugins\n\
                    failed to import loader entry 84ed0f28 \
                    (@deepseek-ai/dsh-client-ui-theme): client-modules: \
                    require(\"@deepseek-ai/dsh-client-runtime/client\") \
                    missed the module table — not a platform seed word, \
                    not a materialized module, and no registered package \
                    factory (a build-time externals drift, or a dynamic \
                    dependency that did not arrive)\n";
        let items = vec![store_item("p", "p")];
        let suspects = attribute(tail, &items, "0.1.1-rc.2");
        assert_eq!(suspects.len(), 1);
        assert_eq!(suspects[0].kind, "kernel");
        assert_eq!(suspects[0].id, "0.1.1-rc.2");
        assert!(suspects[0].evidence.contains("client-modules"));
        assert!(suspects[0].evidence.contains("build-time externals drift"));
    }
    #[test]
    fn kernel_fallback_for_any_dsh_dash_package_in_error_line() {
        // 任何提到 `@deepseek-ai/dsh-*` 包的错误行——即便不带 Loader 的特定
        // 短语——都必须归到内核，因为该命名空间专属于内核发行版。社区插
        // 件使用不同的 scope（例如 `@scope/plugin-name`），不会冲突。
        let tail = "Error: failed to load chunk for @deepseek-ai/dsh-web-app/entry\n";
        let items: Vec<plugins::center::StoreItem> = Vec::new();
        let suspects = attribute(tail, &items, "0.1.0");
        assert_eq!(suspects.len(), 1);
        assert_eq!(suspects[0].kind, "kernel");
    }
    #[test]
    fn kernel_fallback_ignores_community_plugin_with_dsh_in_name() {
        // 原则上用户可以把社区插件命名为含 "dsh" 的名字（例如
        // `@scope/dsh-foo`）。匹配器仍然必须根据*命名空间*
        // `@deepseek-ai/dsh-` 而非 `dsh` 这个子串来判断，所以这种插件
        // 仍然会落到插件分支。
        let tail = "Error: Cannot find package '@scope/dsh-foo' \
                    imported from plugins/@scope__dsh-foo/lib/index.js\n";
        let items = vec![store_item("@scope__dsh-foo", "@scope/dsh-foo")];
        let suspects = attribute(tail, &items, "0.1.0");
        assert_eq!(suspects.len(), 1);
        assert_eq!(suspects[0].kind, "plugin");
        assert_eq!(suspects[0].id, "@scope__dsh-foo");
    }
    #[test]
    fn runtime_cause_prefers_plugin_evidence_and_defaults_to_unknown() {
        assert_eq!(runtime_cause(&[]), "unknown");
        assert_eq!(
            runtime_cause(&[
                Suspect {
                    kind: "kernel".into(),
                    id: "1".into(),
                    name: "dsh".into(),
                    evidence: String::new(),
                },
                Suspect {
                    kind: "plugin".into(),
                    id: "p".into(),
                    name: "plugin".into(),
                    evidence: String::new(),
                }
            ]),
            "plugin"
        );
    }
    #[test]
    fn soft_attribute_blank_lists_installed_plugins() {
        // 空白页面报告且装有两个插件：两者都作为软可疑项呈现，让用户得到一
        // 个可以操作的具体清单，即便日志里没有任何证据专门指向其中任
        // 何一个。
        let report = HealthReport {
            kind: "blank".into(),
            message: "工作台页面加载完成后仍为空白".into(),
            stack: String::new(),
            page_url: "http://127.0.0.1:3090/".into(),
        };
        let items = vec![store_item("alpha", "alpha"), store_item("beta", "beta")];
        let soft = soft_attribute_blank(&items, &report);
        assert_eq!(soft.len(), 2);
        assert!(soft.iter().all(|s| s.kind == "plugin"));
        let names: Vec<&str> = soft.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"alpha") && names.contains(&"beta"));
    }
    #[test]
    fn soft_attribute_blank_no_plugins_returns_empty() {
        // 没有安装插件：空白页面不是插件信号，函数必须返回空列表，使归因
        // 留在内核 / 未知分支，并配有正确的下一步。
        let report = HealthReport {
            kind: "blank".into(),
            message: String::new(),
            stack: String::new(),
            page_url: String::new(),
        };
        let items: Vec<plugins::center::StoreItem> = Vec::new();
        assert!(soft_attribute_blank(&items, &report).is_empty());
    }
    #[test]
    fn soft_attribute_blank_ignores_non_blank_kinds() {
        // runtime-error / unhandled-rejection 不应走软信号路径：它们带
        // 有真正的堆栈，应该由强证据分支负责。
        let report = HealthReport {
            kind: "runtime-error".into(),
            message: String::new(),
            stack: String::new(),
            page_url: String::new(),
        };
        let items = vec![store_item("alpha", "alpha")];
        assert!(soft_attribute_blank(&items, &report).is_empty());
    }
    #[test]
    fn log_has_http_failure_detects_5xx_and_4xx_access_lines() {
        assert!(log_has_http_failure(
            "2024-01-15T12:00:00 GET /plugins/x/main.js 500 Internal Server Error"
        ));
        assert!(log_has_http_failure(
            "127.0.0.1 - - [15/Jan/2024:12:00:00] \"GET /assets/index.css HTTP/1.1\" 404 -"
        ));
        assert!(!log_has_http_failure(
            "2024-01-15T12:00:00 info: ready on port 3090"
        ));
        // 单独的 "5" 没有动词不算 HTTP 失败；没有动词的话，这个启发式会把任
        // 何 5 字符的 id 都误判为失败。
        assert!(!log_has_http_failure("id=12345"));
    }
    #[test]
    fn is_error_line_catches_more_shapes() {
        // 新识别出的错误形态，防护模块现在把它们视为证据。
        assert!(is_error_line(
            "TypeError: cannot read property 'x' of undefined"
        ));
        assert!(is_error_line("Uncaught (in promise) Connection refused"));
        assert!(is_error_line("\"GET /assets/main.js HTTP/1.1\" 500 -"));
    }
    #[test]
    fn runtime_evidence_attributes_plugin_from_frontend_stack() {
        let report = HealthReport {
            kind: "runtime-error".into(),
            message: "组件初始化失败".into(),
            stack: "at mount (http://127.0.0.1:3090/plugins/ghost/main.js:1:1)".into(),
            page_url: "http://127.0.0.1:3090".into(),
        };
        let suspects = attribute(
            &runtime_evidence(&report, ""),
            &[store_item("ghost", "ghost-plugin")],
            "1.0.0",
        );
        assert_eq!(suspects.len(), 1);
        assert_eq!(suspects[0].kind, "plugin");
        assert_eq!(suspects[0].id, "ghost");
    }
    /// 自检新增的 `bundle-load-failure`：`<script>` 加载失败事件不带 JS 栈，
    /// 但带 `src`。内核对加载失败的模块行是**静默丢弃**的，工作台随后只会抛
    /// `renderSlot('root') before any 'root' registration (boot order)` 这类启动
    /// 顺序错误，而那类堆栈落在多成员组合上、按设计拒绝归因——所以这条上报是
    /// 唯一能把包名带进证据的路径。
    #[test]
    fn bundle_load_failure_names_the_plugin_from_the_script_url() {
        let report = HealthReport {
            kind: "bundle-load-failure".into(),
            message: "内核客户端模块 bundle 加载失败：http://127.0.0.1:3090/plugins/ghost/client.js?rev=ab12".into(),
            stack: "http://127.0.0.1:3090/plugins/ghost/client.js?rev=ab12".into(),
            page_url: "http://127.0.0.1:3090".into(),
        };
        let suspects = attribute(
            &runtime_evidence(&report, ""),
            &[store_item("ghost", "ghost")],
            "1.0.0",
        );
        assert_eq!(suspects.len(), 1);
        assert_eq!(suspects[0].kind, "plugin");
        assert_eq!(suspects[0].id, "ghost");
    }
    /// 同一个上报落在一个内核包的单资源 URL 上时归因到内核版本，而不是插件。
    #[test]
    fn bundle_load_failure_names_the_kernel_package() {
        let report = HealthReport {
            kind: "bundle-load-failure".into(),
            message: String::new(),
            stack:
                "http://127.0.0.1:3090/plugins/@deepseek-ai/dsh-client-ui-layout/client.js?rev=ab12"
                    .into(),
            page_url: "http://127.0.0.1:3090".into(),
        };
        let suspects = attribute(
            &runtime_evidence(&report, ""),
            &[store_item("ghost", "ghost")],
            "1.0.0",
        );
        assert_eq!(suspects.len(), 1);
        assert_eq!(suspects[0].kind, "kernel");
        assert_eq!(suspects[0].id, "1.0.0");
    }
    /// 多成员组合仍然是「前端 bundle 异常（未定位到包名）」：那一个脚本里同时
    /// 打着多个包，按成员逐个匹配会把同批的旁观者写进隔离清单。新上报只是把
    /// 完整地址摆到证据里，**不放宽**这条拒绝规则。
    #[test]
    fn bundle_load_failure_stays_unattributed_for_a_multi_member_combo() {
        let url = "http://127.0.0.1:3090/plugins/??ghost/client.js,@deepseek-ai/dsh-client-ui-layout/client.js&rev=ab12";
        let report = HealthReport {
            kind: "bundle-load-failure".into(),
            message: String::new(),
            stack: url.into(),
            page_url: "http://127.0.0.1:3090".into(),
        };
        let evidence = runtime_evidence(&report, "");
        assert!(attribute(&evidence, &[store_item("ghost", "ghost")], "1.0.0").is_empty());
        assert!(has_client_bundle_frames(&evidence));
    }
    #[test]
    fn excerpt_caps_long_evidence() {
        let long_line = format!("Error: {}", "x".repeat(2000));
        let lines = vec!["context", long_line.as_str()];
        let text = excerpt(&lines, 1);
        assert!(text.chars().count() <= EVIDENCE_MAX_CHARS + 1);
        assert!(text.ends_with('…'));
    }
    /// 2026-09-11 在 macOS（WKWebView）上真实捕获的前端自检证据：内核
    /// client-modules 的组合 bundle URL 到了 `Error.stack` 里只剩 `/plugins/`，
    /// 只存在于查询串里的包名被 WebKit 丢掉。行号 148814 是组合脚本里的绝对行号，
    /// 因此它确实来自内核服务的那一个 bundle，但**没有**任何可归因的包名。
    const MACOS_BUNDLE_STACK: &str = "validateRecord@http://127.0.0.1:4090/plugins/:148814:26\n\
expandAssistantStream@http://127.0.0.1:4090/plugins/:148722:34\n\
replace@http://127.0.0.1:4090/plugins/:148874:80\n\
installWindow@http://127.0.0.1:4090/plugins/:149517:49\n\
acceptEventChange@http://127.0.0.1:4090/plugins/:149504:25\n\
publish@http://127.0.0.1:4090/plugins/:149479:29\n\
publish@http://127.0.0.1:4090/plugins/:147869:22\n\
replaceFromOpening@http://127.0.0.1:4090/plugins/:1115:25\n\
replaceGeneration@http://127.0.0.1:4090/plugins/:1093:28\n\
open@http://127.0.0.1:4090/plugins/:1011:28";
    /// 每个用例一个唯一的「dsh home」，data dir 是它下面的 `desktop/`。
    ///
    /// **必须连同返回的 env guard 一起持有到用例结束**：中央库在
    /// `xlink_home()/dsh-plugins`（[`plugins::store_dir`] 根本不看传入的
    /// data_dir），不锚定 `DSH_XLINK_HOME` 时夹具会写进用户真实的
    /// `~/.dsh-xlink`；并行跑的其它用例临时改这个进程级 env 时，本用例的
    /// 读写还会落进**别人的**临时目录——表现为与被测行为无关的偶发失败
    /// （store 读回变空、分类退化成 unknown、别人 teardown 报
    /// DirectoryNotEmpty）。guard 复用 [`crate::tests::scoped_xlink_home`]：
    /// 锚定 env 的同时持有互斥锁，与其它锚定型用例天然互斥。
    fn temp_data_dir(tag: &str) -> (PathBuf, crate::tests::EnvGuard) {
        let home = std::env::temp_dir().join(format!(
            "dsh-guard-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let data_dir = home.join("desktop");
        std::fs::create_dir_all(&data_dir).expect("create data dir");
        let env = crate::tests::scoped_xlink_home(&home);
        (data_dir, env)
    }
    /// 清理整个临时 home：中央库在 `<home>/dsh-plugins`（见 [`temp_data_dir`]），
    /// 只删 `desktop/` 会把夹具残留在 /tmp。
    fn cleanup(data_dir: &Path) {
        let _ = std::fs::remove_dir_all(data_dir.parent().unwrap_or(data_dir));
    }
    fn write_store(data_dir: &Path, json: &str) {
        let store_dir = plugins::center::store_dir(data_dir);
        std::fs::create_dir_all(&store_dir).expect("create store dir");
        std::fs::write(store_dir.join("store.json"), json).expect("write store");
    }
    #[test]
    fn bundle_member_requires_a_whole_member_segment() {
        // 单成员组合路由与 map 里的 `/plugins/<包名>/client.js` 都算。
        assert!(bundle_member(
            "Error: f@http://127.0.0.1:4090/plugins/??main/client.js&rev=1:2:3",
            "main"
        ));
        assert!(bundle_member(
            "Error: f@http://127.0.0.1:4090/plugins/main/client.js:2:3",
            "main"
        ));
        // 路径段前缀不是成员：`main-utils`、以及无关静态资源目录下的同名文件。
        assert!(!bundle_member(
            "Error: f@http://127.0.0.1:4090/plugins/??main-utils/client.js&rev=1:2:3",
            "main"
        ));
        assert!(!bundle_member(
            "Error: GET /assets/main/client.js 500",
            "main"
        ));
    }
    #[test]
    fn single_member_combo_attributes_plugin_from_frontend_stack() {
        // WebView2（V8）会保留查询串：单成员组合路由里的包名就是唯一成员，
        // 这条帧可以锚定到该插件。
        let report = HealthReport {
            kind: "unhandled-rejection".into(),
            message: "TypeError: 组件初始化失败".into(),
            stack:
                "at mount (http://127.0.0.1:4090/plugins/??ghost-plugin/client.js&rev=abc:12:26)"
                    .into(),
            page_url: "http://127.0.0.1:4090".into(),
        };
        let suspects = attribute(
            &runtime_evidence(&report, ""),
            &[store_item("ghost-plugin", "ghost-plugin")],
            "1.0.0",
        );
        assert_eq!(suspects.len(), 1);
        assert_eq!(suspects[0].kind, "plugin");
        assert_eq!(suspects[0].id, "ghost-plugin");
    }
    #[test]
    fn multi_member_combo_blames_neither_plugin_nor_kernel() {
        // 多成员组合是若干包拼成的同一个脚本：里面的每个包名都只是「同batch的
        // 邻居」。按成员逐条匹配会把无辜插件写进隔离清单，按内核命名空间匹配
        // 会把插件的错记到内核头上——两者都必须拒绝。
        let evidence = runtime_evidence(
            &HealthReport {
                kind: "unhandled-rejection".into(),
                message: "TypeError: boom".into(),
                stack: "at validateRecord (http://127.0.0.1:4090/plugins/??ghost-plugin/client.js,@deepseek-ai/dsh-api-session-controller/client.js&rev=abc:148814:26)".into(),
                page_url: "http://127.0.0.1:4090".into(),
            },
            "",
        );
        assert!(
            attribute(
                &evidence,
                &[store_item("ghost-plugin", "ghost-plugin")],
                "1.0.0"
            )
            .is_empty(),
            "多成员组合里的插件名不能作为指向该插件的证据"
        );
        assert!(!kernel_evidence::is_kernel_evidence(
            "Error: 前端堆栈：at validateRecord (http://127.0.0.1:4090/plugins/??ghost-plugin/client.js,@deepseek-ai/dsh-api-session-controller/client.js&rev=abc:148814:26)"
        ));
    }
    #[test]
    fn client_bundle_frames_only_count_frontend_stack_lines() {
        let evidence = runtime_evidence(
            &HealthReport {
                kind: "unhandled-rejection".into(),
                message: String::new(),
                stack: "validateRecord@http://127.0.0.1:4090/plugins/:148814:26".into(),
                page_url: String::new(),
            },
            "",
        );
        assert!(has_client_bundle_frames(&evidence));
        // 内核日志里的 `/plugins/…` 访问行说的是静态资源加载失败，
        // 不是「某个 bundle 抛了异常」，不能算 bundle 帧。
        assert!(!has_client_bundle_frames(
            "Error: GET /plugins/??x/client.js 500 Internal Server Error"
        ));
    }
    /// 归因落在「内核服务的客户端模块 bundle、但证据里没有包名」时，事故面板必须
    /// 如实说这一点：含糊的「暂未能归因」+「切换/重装内核」会把一次前端异常说成
    /// 页面故障，并让用户去动一个无辜的内核版本。同时不得隔离任何插件。
    #[test]
    fn runtime_client_bundle_fault_is_classified_without_blaming_anyone() {
        let (data_dir, _xlink_home) = temp_data_dir("frontend-bundle");
        write_store(
            &data_dir,
            r#"{"schemaVersion":1,"items":[{"id":"ghost-plugin","name":"ghost-plugin"}]}"#,
        );
        let report = HealthReport {
            kind: "unhandled-rejection".into(),
            message: "TypeError: Assistant stream raw chunk must be a lossless JSON object".into(),
            stack: MACOS_BUNDLE_STACK.into(),
            page_url: "http://127.0.0.1:4090/".into(),
        };
        let (family, instance_id) = crate::shell::instance::resolve_default();
        let incident = diagnose_runtime(&data_dir, family, instance_id, report);
        assert_eq!(incident.cause, "frontend");
        assert!(
            incident.suspects.is_empty(),
            "没有包名就不许指认任何嫌疑对象"
        );
        assert!(
            incident.message.contains("前端") && incident.message.contains("bundle"),
            "文案必须点明异常来自前端 bundle：{}",
            incident.message
        );
        assert!(
            incident.message.contains("仍在运行"),
            "页面仍在运行时不得把它说成页面故障：{}",
            incident.message
        );
        let hint = incident.hint.clone().unwrap_or_default();
        assert!(
            hint.contains("消息"),
            "下一步必须引导用户反馈自检证据里的错误消息：{hint}"
        );
        assert!(
            crate::plugins::quarantine::load(&data_dir).items.is_empty(),
            "前端 bundle 证据不得隔离任何插件"
        );
        assert_eq!(
            incident.health.map(|health| health.kind),
            Some(String::from("unhandled-rejection")),
            "自检证据必须原样留在事故里"
        );
        cleanup(&data_dir);
    }
    #[test]
    fn runtime_incident_dedupes_after_health_sanitization() {
        let (data_dir, _xlink_home) = temp_data_dir("runtime-dedupe-sanitized");
        let home_text = data_dir
            .parent()
            .expect("data parent")
            .display()
            .to_string();
        let report = HealthReport {
            kind: "runtime-error".into(),
            message: format!("页面异常：{home_text}/app.js"),
            stack: format!("Error: boom\n    at run ({home_text}/app.js:1:1)"),
            page_url: "http://127.0.0.1:4090/".into(),
        };
        let (family, instance_id) = crate::shell::instance::resolve_default();
        let first = diagnose_runtime(&data_dir, family, instance_id, report.clone());
        assert!(
            !first
                .health
                .as_ref()
                .expect("health")
                .message
                .contains(&home_text),
            "落盘的健康证据应已脱敏"
        );
        // 把已存事故的时间改早 10 秒：若第二次没有命中去重而重算，at 会变回当前时间。
        let path = crate::diagnostics::startup_run::incident_path(&data_dir);
        let mut stored: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("read stored incident"))
                .expect("stored incident json");
        let old_at = first.at.saturating_sub(10);
        stored["at"] = serde_json::json!(old_at);
        std::fs::write(&path, serde_json::to_vec(&stored).expect("encode incident"))
            .expect("rewrite stored incident");
        let second = diagnose_runtime(&data_dir, family, instance_id, report);
        assert_eq!(
            second.at, old_at,
            "60 秒内同一报告（含 home 路径）必须命中去重返回原事故"
        );
        cleanup(&data_dir);
    }
    /// 2026-09-29 本机实测（release 实例、内核 0.2.0-rc.1）的真实证据：工作台
    /// 抛 `scope 'session-maybe' rendered without an installed adapter`，栈顶帧落
    /// 在 57 个成员的组合 bundle 上。此前这条与 MACOS_BUNDLE_STACK 同形，判成
    /// 「前端 bundle 异常（未定位到包名）」，并建议用户去停用第三方插件——而它
    /// 是内核渲染器自己的装配不变量，停用插件既治不了、又把无辜插件写进了嫌疑。
    const KERNEL_BOOT_STACK: &str = concat!(
        "Error: scope 'session-maybe' rendered without an installed adapter\n",
        "    at ScopeProvider (http://127.0.0.1:3090/plugins/??@deepseek-ai/dsh-client-ui-open-in-app/client.js,",
        "@deepseek-ai/dsh-client-ui-layout/client.js,@deepseek-ai/dsh-client-ui-renderer/client.js,",
        "dsh-opencode-session/client.js&rev=6630933a6dc2:23417:34)\n",
        "    at Nl (http://127.0.0.1:3090/assets/index-Dy0OhsZ5.js:54:17263)",
    );
    #[test]
    fn runtime_kernel_slot_invariant_is_attributed_to_the_kernel_not_to_plugins() {
        let (data_dir, _xlink_home) = temp_data_dir("kernel-boot");
        write_store(
            &data_dir,
            r#"{"schemaVersion":1,"items":[{"id":"ghost-plugin","name":"ghost-plugin"}]}"#,
        );
        let report = HealthReport {
            kind: "runtime-error".into(),
            message: "Uncaught Error: scope 'session-maybe' rendered without an installed adapter"
                .into(),
            stack: KERNEL_BOOT_STACK.into(),
            page_url: "http://127.0.0.1:3090/".into(),
        };
        let (family, instance_id) = crate::shell::instance::resolve_default();
        let incident = diagnose_runtime(&data_dir, family, instance_id, report);
        assert_eq!(
            incident.cause, "kernel-boot",
            "内核渲染器的槽位装配不变量必须单独成类：{}",
            incident.message
        );
        assert!(
            incident
                .suspects
                .iter()
                .all(|suspect| suspect.kind != "plugin"),
            "不得把任何插件写进嫌疑：{:?}",
            incident.suspects
        );
        assert!(
            crate::plugins::quarantine::load(&data_dir).items.is_empty(),
            "启动顺序问题不得隔离任何插件"
        );
        let hint = incident.hint.clone().unwrap_or_default();
        assert!(
            hint.contains("重新打开工作台"),
            "第一动作必须是刷新工作台，而不是换版本或停插件：{hint}"
        );
        assert!(
            !hint.contains("停用"),
            "这类事故不许把停用插件摆在前面：{hint}"
        );
        cleanup(&data_dir);
    }
    /// 归到 `kernel-boot` 的前提是内核证据成立；一条不带内核字样的前端异常不该
    /// 蹭到这个类（否则「先刷新」会变成所有前端异常的通用建议）。
    #[test]
    fn plain_frontend_error_does_not_become_kernel_boot() {
        let report = HealthReport {
            kind: "runtime-error".into(),
            message: "TypeError: x is not a function".into(),
            stack: MACOS_BUNDLE_STACK.into(),
            page_url: "http://127.0.0.1:4090/".into(),
        };
        let evidence = runtime_evidence(&report, "");
        assert!(!is_kernel_slot_failure(&evidence));
    }
    /// 单成员组合路由里的插件名是强证据，仍必须走自动隔离路径——修多成员误报
    /// 时不能把这条真实可用的归因一起收紧掉。
    #[test]
    fn runtime_single_bundle_plugin_evidence_still_quarantines() {
        let (data_dir, _xlink_home) = temp_data_dir("frontend-single");
        write_store(
            &data_dir,
            r#"{"schemaVersion":1,"items":[{"id":"ghost-plugin","name":"ghost-plugin"}]}"#,
        );
        let (family, instance_id) = crate::shell::instance::resolve_default();
        let incident = diagnose_runtime(
            &data_dir,
            family,
            instance_id,
            HealthReport {
                kind: "unhandled-rejection".into(),
                message: "TypeError: boom".into(),
                stack:
                    "at mount (http://127.0.0.1:4090/plugins/??ghost-plugin/client.js&rev=abc:12:26)"
                        .into(),
                page_url: "http://127.0.0.1:4090/".into(),
            },
        );
        assert_eq!(incident.cause, "plugin");
        assert_eq!(incident.suspects.len(), 1);
        assert_eq!(incident.suspects[0].name, "ghost-plugin");
        let quarantined = crate::plugins::quarantine::load(&data_dir).items;
        assert_eq!(quarantined.len(), 1);
        assert_eq!(quarantined[0].id, "ghost-plugin");
        cleanup(&data_dir);
    }
    /// 已经落盘的旧事故也必须跟着改判：用户升级外壳后，概览横幅读的就是这份
    /// 文件。改判只许动判断与文案，原始证据（attempts / log_tail）与文件本身
    /// 都不能被改写——读路径不产生副作用。
    #[test]
    fn stored_bundle_incident_is_reclassified_without_rewriting_evidence() {
        let (data_dir, _xlink_home) = temp_data_dir("frontend-stored");
        let stored = Incident {
            recovered: false,
            safe_mode: false,
            message: String::from("工作台页面异常，但暂未找到足够证据区分插件和内核。"),
            suspects: Vec::new(),
            attempts: vec![
                String::from("工作台健康探针报告：unhandled-rejection：validateRecord@…"),
                String::from("未发现足够的插件或内核证据，暂不作强归因"),
            ],
            log_tail: String::from("dsh web: http://127.0.0.1:4090/?token=…\n"),
            log_path: String::from("/tmp/kernel.log"),
            hint: Some(String::from(
                "请打开日志并重试；若持续发生，再到内核版本页切换其他版本或重新安装当前版本。",
            )),
            at: 1_789_133_158,
            cause: String::from("unknown"),
            health: Some(HealthReport {
                kind: String::from("unhandled-rejection"),
                message: MACOS_BUNDLE_STACK.to_string(),
                stack: MACOS_BUNDLE_STACK.to_string(),
                page_url: String::from("http://127.0.0.1:4090/"),
            }),
            run_id: None,
            reason_code: None,
            failure_stage: None,
            prior_crash: None,
            crash_notified: false,
        };
        save_incident(&data_dir, &stored);
        let on_disk = std::fs::read_to_string(incident_path(&data_dir)).expect("read incident");
        let loaded = load_incident(&data_dir).expect("incident loads");
        assert_eq!(loaded.cause, "frontend");
        assert_eq!(loaded.message, frontend_bundle_wording().0);
        assert_eq!(loaded.hint, Some(frontend_bundle_wording().1));
        assert_eq!(loaded.attempts, stored.attempts, "原始轨迹不得被改写");
        assert_eq!(loaded.log_tail, stored.log_tail, "原始日志片段不得被改写");
        assert_eq!(loaded.at, stored.at);
        assert_eq!(
            std::fs::read_to_string(incident_path(&data_dir)).expect("read incident"),
            on_disk,
            "读路径不得回写事故文件"
        );
        cleanup(&data_dir);
    }
    /// 改判必须有边界：有嫌疑对象的事故（启动时停用了插件）和没有健康证据的
    /// 事故都不能被贴上「前端 bundle」的标签。
    #[test]
    fn reclassification_leaves_other_incidents_alone() {
        let bundle_health = Some(HealthReport {
            kind: String::from("unhandled-rejection"),
            message: MACOS_BUNDLE_STACK.to_string(),
            stack: MACOS_BUNDLE_STACK.to_string(),
            page_url: String::from("http://127.0.0.1:4090/"),
        });
        let mut with_suspect = Incident {
            recovered: true,
            safe_mode: true,
            message: String::from("工作台已在停用以下插件后成功启动。"),
            suspects: vec![Suspect {
                kind: String::from("plugin"),
                id: String::from("ghost-plugin"),
                name: String::from("ghost-plugin"),
                evidence: String::new(),
            }],
            attempts: Vec::new(),
            log_tail: String::new(),
            log_path: String::new(),
            hint: None,
            at: 1,
            cause: String::from("plugin"),
            health: bundle_health,
            run_id: None,
            reason_code: None,
            failure_stage: None,
            prior_crash: None,
            crash_notified: false,
        };
        reclassify_frontend_bundle_incident(&mut with_suspect);
        assert_eq!(with_suspect.cause, "plugin");
        assert_eq!(with_suspect.message, "工作台已在停用以下插件后成功启动。");
        let mut startup = Incident {
            cause: String::from("unknown"),
            health: None,
            run_id: None,
            ..with_suspect.clone()
        };
        startup.suspects.clear();
        reclassify_frontend_bundle_incident(&mut startup);
        assert_eq!(startup.cause, "unknown", "没有健康证据就不能改判");
    }
    /// P2-5：Windows 的反斜杠路径必须能参与段落锚定。
    ///
    /// 不归一化时 `...\node_modules\ghost-plugin\index.js` 这类**不带引号**的
    /// 路径行既匹配不到 `node_modules/<name>`，也匹配不到内核命名空间，同一份
    /// 证据在 Windows 上会退化成"未归因"或全量安全模式。
    #[test]
    fn attribution_matches_windows_backslash_paths() {
        let items = vec![store_item("ghost-plugin", "ghost-plugin")];
        let bare =
            r"Error: at C:\Users\me\kernels\0.1.5\node_modules\ghost-plugin\lib\index.js:1:1";
        assert!(
            is_anchored_plugin_hit(bare, &items[0]),
            "反斜杠路径必须命中 node_modules/<name> 段落"
        );
        let suspects = attribute(bare, &items, "0.1.5");
        assert_eq!(suspects.len(), 1, "反斜杠路径必须能归因到插件");
        assert_eq!(suspects[0].id, "ghost-plugin");
        assert!(
            kernel_evidence::is_kernel_evidence(
                r"Error: Cannot find module 'C:\Users\me\kernels\0.1.5\node_modules\@deepseek-ai\dsh\lib\bin.js'"
            ),
            "反斜杠形态的内核包路径同样要命中内核命名空间"
        );
        // 段落边界仍然生效：`ghost-plugin-utils` 不是 `ghost-plugin`。
        assert!(!is_anchored_plugin_hit(
            r"Error: at C:\tmp\node_modules\ghost-plugin-utils\index.js:1:1",
            &items[0]
        ));
    }
    /// P2-4：环境类失败特征识别（端口被占、权限、ABI 不匹配……）。
    #[test]
    fn environment_failure_recognizes_port_and_permission_errors() {
        assert!(environment_failure(
            "Error: listen EADDRINUSE: address already in use 127.0.0.1:3090"
        )
        .is_some());
        assert!(environment_failure("Error: EACCES: permission denied, open '/x'").is_some());
        assert!(environment_failure(
            "Error: The module was compiled against a different Node.js version using NODE_MODULE_VERSION 127"
        )
        .is_some());
        assert!(environment_failure("Error: ENOSPC: no space left on device").is_some());
        assert!(
            environment_failure("TypeError: cannot read property 'x' of undefined").is_none(),
            "普通前端/插件错误不得被当成环境类失败"
        );
        assert!(environment_failure("").is_none());
    }
    /// 2026-10-20 实测：用户级 `NODE_OPTIONS` 指向一个已被删除的预加载文件，
    /// 内核在**加载任何代码之前**就退出（exit code 1）。这一类必须归成"环境"，
    /// 并给出**改环境变量**这条真实出路——归成"未知"会让事故面板说出"删除当前
    /// 版本后重新安装"，而重装内核对它毫无帮助（预加载失败发生在内核代码加载
    /// 之前，内核装得好好的）。
    #[test]
    fn a_node_preload_failure_is_attributed_to_the_environment_with_a_real_next_step() {
        let tail = "node:internal/modules/cjs/loader:1573\n\
                    \x20 throw err;\n\
                    \x20 ^\n\
                    \n\
                    Error: Cannot find module 'C:/Users/zxx/AppData/Local/node-system-proxy/bootstrap.cjs'\n\
                    Require stack:\n\
                    - internal/preload\n\
                    \x20   at Module._resolveFilename (node:internal/modules/cjs/loader:1569:15)\n\
                    \x20   at loadPreloadModules (node:internal/process/pre_execution:774:5)\n\
                     } {\n\
                    \x20 code: 'MODULE_NOT_FOUND',\n\
                    \x20 requireStack: [ 'internal/preload' ]\n\
                    }\n\
                    \n\
                    Node.js v26.5.0\n";
        let failure = environment_failure(tail).expect("预加载失败必须被认成环境类失败");
        assert!(
            failure.marker.contains("node-system-proxy/bootstrap.cjs"),
            "原因里必须点名那个不存在的文件：{}",
            failure.marker
        );
        assert!(
            failure.marker.contains("NODE_OPTIONS"),
            "原因里必须点名真正的出处：{}",
            failure.marker
        );
        let hint = failure.hint.expect("这一类必须有专属的下一步");
        assert!(
            hint.contains("NODE_OPTIONS"),
            "下一步必须指向那条环境变量：{hint}"
        );
        // 下一步不能是"重装内核 / 切版本"——那对预加载失败毫无帮助（预加载失败
        // 发生在内核代码加载之前，内核装得好好的）。
        for wrong_advice in ["重新安装", "删除当前版本", "切换到其他", "内核版本页"]
        {
            assert!(
                !hint.contains(wrong_advice),
                "下一步不该说「{wrong_advice}」：{hint}"
            );
        }
    }
    /// 预加载特征必须**同时**要求 `internal/preload`：普通的
    /// `Cannot find module` 出现在插件日志里时不是环境问题（那是插件缺依赖）。
    #[test]
    fn a_missing_module_outside_the_preload_stage_is_not_an_environment_failure() {
        let tail = "Error: Cannot find module '@scope/dsh-foo'\n\
                    Require stack:\n\
                    - /x/node_modules/@scope/dsh-foo/lib/index.js\n";
        assert!(
            environment_failure(tail).is_none(),
            "插件缺依赖不是环境类失败：那正是插件归因要处理的"
        );
    }
    /// P2-3 / P2-4：内核"起来又因环境原因退出"时，看护不得进入插件阶梯，也不该
    /// 用一次完整的 pnpm install 去"恢复"从未改过的接线，事故文案要给出真实原因。
    ///
    /// 构造：假 node（脚本）打印一行 EADDRINUSE 后以非 0 退出——这正是"端口被占"
    /// 在内核日志里的形态。修复前：`kernel_started` 为真 ⇒ 进入安全模式停用全部
    /// 插件、改写 profile 接线，最后跑 `pnpm install` 恢复，并告诉用户"已恢复原有
    /// 插件配置 / 请重装内核"。
    /// 空 home 没有活动内核时，启动不需要接线；冷缓存下那只会在 pnpm 上白等网络。
    #[cfg(unix)]
    #[test]
    fn empty_home_skips_the_initial_pnpm_wiring_probe() {
        use std::os::unix::fs::PermissionsExt;
        let (data_dir, _xlink_home) = temp_data_dir("empty-wiring");
        let marker = data_dir.join("pnpm-was-called");
        let fake_pnpm = data_dir.join("fake-pnpm");
        std::fs::write(
            &fake_pnpm,
            format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display()),
        )
        .expect("write fake pnpm");
        std::fs::set_permissions(&fake_pnpm, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake pnpm");
        let fake_node = data_dir.join("fake-node");
        std::fs::write(&fake_node, "#!/bin/sh\nexit 1\n").expect("write fake node");
        std::fs::set_permissions(&fake_node, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake node");
        let settings = crate::shell::settings::Settings {
            port: 0,
            ..crate::shell::settings::Settings::default()
        };
        crate::shell::settings::save(&data_dir, &settings).expect("save settings");
        let (family, instance_id) = crate::shell::instance::resolve_default();
        let mut deps = GuardDeps {
            data_dir: &data_dir,
            settings: &settings,
            node_path: &fake_node,
            resolve_pnpm: &|_| Ok(fake_pnpm.clone()),
            family,
            instance_id,
            observer: None,
        };
        let (report, child) = guarded_start(&mut deps, &mut |_| {});
        assert!(child.is_none());
        assert!(!report.running);
        assert!(report.incident.is_some(), "空 home 也要返回事故报告");
        assert!(
            !marker.exists(),
            "没有活动内核时不应跑 pnpm 接线；pnpm 脚本被调用"
        );
    }

    #[cfg(unix)]
    #[test]
    fn environment_exit_skips_the_plugin_ladder_and_the_pnpm_restore() {
        use std::os::unix::fs::PermissionsExt;
        let (data_dir, _xlink_home) = temp_data_dir("env-exit");
        let version = "0.1.2";
        let kernel_dir = crate::kernel::lifecycle::kernel_dir(&data_dir, version);
        let bin = kernel_dir.join("node_modules/@deepseek-ai/dsh/lib/bin.js");
        std::fs::create_dir_all(bin.parent().expect("bin parent")).expect("kernel tree");
        std::fs::write(&bin, "// stub\n").expect("write bin");
        // 假 node：模拟"端口被占"的内核启动失败。
        let fake_node = data_dir.join("fake-node");
        std::fs::write(
            &fake_node,
            "#!/bin/sh\necho 'Error: listen EADDRINUSE: address already in use 127.0.0.1:3090' 1>&2\nexit 1\n",
        )
        .expect("write fake node");
        std::fs::set_permissions(&fake_node, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake node");
        // 端口用 0：`port_open(0)` 恒为假，因此这个用例不会因为并行跑的其它用例
        // 抢走临时端口而走进"端口被占用"的 SpawnFailed 分支（那会让下面的文案断言
        // 随机失败）。假 node 与端口无关，它总是打印 EADDRINUSE 后退出。
        let settings = crate::shell::settings::Settings {
            port: 0,
            ..crate::shell::settings::Settings::default()
        };
        crate::shell::settings::save(&data_dir, &settings).expect("save settings");
        crate::kernel::lifecycle::write_active(&data_dir, Some(version)).expect("write active");
        // 中央库里有一个已安装插件：修复前它会被全量停用。
        let store_dir = plugins::center::store_dir(&data_dir);
        std::fs::create_dir_all(&store_dir).expect("store dir");
        std::fs::write(
            store_dir.join("store.json"),
            r#"{"schemaVersion":1,"items":[{"id":"ghost","name":"ghost-plugin"}]}"#,
        )
        .expect("write store");
        let (family, instance_id) = crate::shell::instance::resolve_default();
        let mut deps = GuardDeps {
            data_dir: &data_dir,
            settings: &settings,
            node_path: &fake_node,
            resolve_pnpm: &|_| Ok(PathBuf::from("/nonexistent/pnpm")),
            family,
            instance_id,
            observer: None,
        };
        let (report, child) = guarded_start(&mut deps, &mut |_| {});
        assert!(child.is_none(), "环境类失败不该留下内核进程");
        let incident = report.incident.expect("必须有事故面板");
        assert_eq!(incident.cause, "env", "环境类失败必须标成 env");
        assert!(
            incident.message.contains("环境类错误"),
            "文案要点出真实原因：{}",
            incident.message
        );
        assert!(
            !incident
                .attempts
                .iter()
                .any(|entry| entry.contains("正在进入安全模式") || entry.contains("下启动成功")),
            "环境类失败不得进入安全模式；实际轨迹：{:?}",
            incident.attempts
        );
        assert!(
            incident
                .attempts
                .iter()
                .any(|entry| entry.contains("跳过接线恢复")),
            "没有改过接线就不该跑 pnpm 恢复；实际轨迹：{:?}",
            incident.attempts
        );
        assert!(
            crate::plugins::quarantine::load(&data_dir).items.is_empty(),
            "环境类失败不得隔离任何插件"
        );
        // 记录文件本身在整轮里必须仍然存在；内容层面的"记录未被清空"由
        // `unrelated_port_occupant_does_not_quarantine_plugins` 用同一份夹具断言
        // （这里不重复读盘：并行跑测试时另一次读盘可能与写盘交错，让断言变成
        // 与被测行为无关的噪声）。
        assert!(
            plugins::center::store_dir(&data_dir)
                .join("store.json")
                .is_file(),
            "插件清单文件不得被删除"
        );
        cleanup(&data_dir);
    }
    /// 内核**根本没被拉起来**时（这里是端口被无关进程占用），看护不得进入
    /// "归因 → 停用插件 → 安全模式"的阶梯。
    ///
    /// 修复前：`start_maybe` 的 Err 被折叠成普通失败，日志里自然没有插件证据
    /// （`attribute` 返回空），但第 3 次尝试仍会无条件停用**全部**第三方插件并
    /// 改写 profile 接线。若那次重试恰好成功（占用端口的进程退出了），用户会
    /// 收到"已停用以下插件后成功启动"的报告——把一次环境故障记成插件故障。
    #[test]
    fn unrelated_port_occupant_does_not_quarantine_plugins() {
        let (data_dir, _xlink_home) = temp_data_dir("spawn-failed");
        // 端口被本测试进程占用——它不是 dsh 内核。
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind port");
        let port = listener.local_addr().expect("listener addr").port();
        let settings = crate::shell::settings::Settings {
            port,
            ..crate::shell::settings::Settings::default()
        };
        crate::shell::settings::save(&data_dir, &settings).expect("save settings");
        // 中央库里有一个已安装插件：修复前它会被全量停用并写进 quarantine.json。
        let store_dir = plugins::center::store_dir(&data_dir);
        std::fs::create_dir_all(&store_dir).expect("create store dir");
        std::fs::write(
            store_dir.join("store.json"),
            r#"{"schemaVersion":1,"items":[{"id":"ghost","name":"ghost-plugin"}]}"#,
        )
        .expect("write store");
        assert_eq!(
            plugins::center::load_store(&data_dir).items.len(),
            1,
            "测试前置：store.json 必须能被解析，否则这个用例失去区分度"
        );
        let (family, instance_id) = crate::shell::instance::resolve_default();
        let mut deps = GuardDeps {
            data_dir: &data_dir,
            settings: &settings,
            node_path: Path::new("/nonexistent/node"),
            resolve_pnpm: &|_| Ok(PathBuf::from("/nonexistent/pnpm")),
            family,
            instance_id,
            observer: None,
        };
        let (report, child) = guarded_start(&mut deps, &mut |_| {});
        assert!(child.is_none(), "内核不该被拉起来");
        assert!(
            !report.running,
            "端口被无关进程占用时不得报告工作台正在运行"
        );
        // 关键断言是"有没有进入安全模式"：旧行为确实会隔离全部插件、改写
        // profile 接线，只是因为重试同样失败才在最后回滚隔离状态——所以单看
        // quarantine 是否为空无法区分。真正致命的分支是"重试恰好成功"：那时
        // 看护会把环境故障记成插件故障，并让用户按提示去处置无辜插件。
        let attempts = report
            .incident
            .as_ref()
            .map(|incident| incident.attempts.clone())
            .unwrap_or_default();
        // 判据是「有没有**进入**安全模式」，不能拿裸词「安全模式」当判据：正确路径
        // 的收尾文案里也有一句「本次未改动插件接线（无归因、未进入安全模式）」，那是
        // 否定用法，按裸词匹配会把正确行为判成失败。
        assert!(
            !attempts.iter().any(|entry| entry.starts_with("安全模式")),
            "内核根本没被拉起来时不得进入安全模式；实际轨迹：{attempts:?}"
        );
        assert!(
            report
                .incident
                .as_ref()
                .map(|incident| incident.suspects.is_empty())
                .unwrap_or(true),
            "不得把任何插件列为疑似故障源"
        );
        assert!(
            crate::plugins::quarantine::load(&data_dir).items.is_empty(),
            "环境类失败不得隔离任何插件"
        );
        assert_eq!(
            plugins::center::load_store(&data_dir).items.len(),
            1,
            "插件记录必须原样保留"
        );
        // 同一次彻底失败只能有一条结构化 `kernel-start-failure` 记录：boot_once
        // 已为失败尝试记过一次，终态不得再重复写同一原因。
        let failure_lines: Vec<String> = std::fs::read_dir(crate::shell::process::shell_logs_dir())
            .expect("shell logs dir")
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .contains("kernel-start-failure")
            })
            .flat_map(|entry| {
                std::fs::read_to_string(entry.path())
                    .unwrap_or_default()
                    .lines()
                    .filter(|line| line.contains("code=port_busy"))
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(
            failure_lines.len(),
            1,
            "同一失败阶段只应记录一条 kernel-start-failure：{failure_lines:?}"
        );
        drop(listener);
        cleanup(&data_dir);
    }

    /// 不兼容的用户插件只被内核跳过、不会阻止启动；壳要把「去升级」变成
    /// 启动成功后的可见提醒，而不是只留在用户看不到的日志文件里。
    #[test]
    fn skipped_incompatible_bundles_become_a_startup_warning() {
        let log = r#"dsh: skipping profile bundle "@deepseek-ai/dsh-subagent-codex": Error: Plugin @deepseek-ai/dsh-subagent-codex@0.2.3-alpha.4 is incompatible with dsh 0.3.0-rc.1: requirements {"a":"0.2.3-alpha.4"}.
dsh: skipping profile bundle "@deepseek-ai/dsh-feishu": Error: Plugin @deepseek-ai/dsh-feishu@0.2.3-alpha.4 is incompatible with dsh 0.3.0-rc.1: requirements {"b":"0.2.3-alpha.4"}.
dsh web: http://127.0.0.1:5090/?token=x
"#;
        let (names, version) = skipped_incompatible_bundles(log);
        assert_eq!(
            names,
            vec!["@deepseek-ai/dsh-subagent-codex", "@deepseek-ai/dsh-feishu"]
        );
        assert_eq!(version.as_deref(), Some("0.3.0-rc.1"));
        let warning = incompatible_bundles_warning(&names, version.as_deref())
            .expect("有跳过项就必须给面板一条提醒");
        assert!(warning.contains("0.3.0-rc.1"), "{warning}");
        assert!(warning.contains("dsh-feishu"), "{warning}");
        assert!(
            warning.contains("「插件」页"),
            "文案要指出手动升级的地方：{warning}"
        );
    }

    /// 只有「版本不兼容」才提醒；平台不支持、包解析失败是别的原因，不能混进
    /// 升级清单，重复的日志行也不能重复计数。
    #[test]
    fn skipped_incompatible_bundles_ignore_other_skip_reasons_and_dedupe() {
        let log = r#"dsh: skipping profile bundle "unknown-bundle": Error: dsh: cannot resolve profile bundle "unknown-bundle".
dsh: skipping profile bundle "platform-only": Error: bundle does not support this platform.
dsh: skipping profile bundle "old-plugin": Error: Plugin old-plugin@0.1.0 is incompatible with dsh 0.3.0-rc.1: requirements {}.
dsh: skipping profile bundle "old-plugin": Error: Plugin old-plugin@0.1.0 is incompatible with dsh 0.3.0-rc.1: requirements {}.
"#;
        let (names, _) = skipped_incompatible_bundles(log);
        assert_eq!(names, vec!["old-plugin"]);
        assert!(
            incompatible_bundles_warning(&names, None)
                .expect("有跳过项就要有提醒")
                .contains("当前内核"),
            "取不到内核版本时也要能提醒"
        );
        assert!(
            incompatible_bundles_warning(&[], Some("0.3.0-rc.1")).is_none(),
            "没有跳过项时不能凭空弹提醒"
        );
    }

    #[test]
    fn log_cursor_reads_only_new_text_across_rotation_and_date_change() {
        let (data_dir, _env) = temp_data_dir("log-cursor");
        let path = data_dir.join("kernel.log");
        let next = data_dir.join("kernel-next.log");

        std::fs::write(&path, "old line\n").unwrap();
        let cursor = KernelLogCursor::now(path.clone());
        std::fs::write(&path, "old line\nfresh line\n").unwrap();
        assert_eq!(cursor.new_text(&path), "fresh line\n");

        // 路径不变但文件被同名替换（大小轮转），新文件已经比旧 offset 长。
        std::fs::write(&path, "replacement line that is longer than the old file\n").unwrap();
        assert_eq!(
            cursor.new_text(&path),
            "replacement line that is longer than the old file\n"
        );

        // 跨午夜写到新日期的文件：旧文件在 offset 之后的部分和新文件都要读。
        std::fs::write(&path, "old line\nbefore midnight\n").unwrap();
        let cursor = KernelLogCursor::now(path.clone());
        std::fs::write(&path, "old line\nbefore midnight\nstray\n").unwrap();
        std::fs::write(&next, "after midnight\n").unwrap();
        assert_eq!(cursor.new_text(&next), "stray\nafter midnight\n");

        // 启动写了几行后撞上大小轮转：那几行进了 .1，新文件里是之后的输出。
        std::fs::write(&path, "old line\n").unwrap();
        let cursor = KernelLogCursor::now(path.clone());
        std::fs::write(&path, "old line\nbefore roll\n").unwrap();
        let rotated = crate::shell::process::rotated_log_path(&path, 1);
        std::fs::rename(&path, &rotated).unwrap();
        std::fs::write(&path, "after roll\n").unwrap();
        assert_eq!(cursor.new_text(&path), "before roll\nafter roll\n");

        // 文件被截得比旧 offset 还短：从头读。
        std::fs::write(&path, "a bit longer old\n").unwrap();
        let cursor = KernelLogCursor::now(path.clone());
        std::fs::write(&path, "tiny").unwrap();
        assert_eq!(cursor.new_text(&path), "tiny");
        cleanup(&data_dir);
    }
}
