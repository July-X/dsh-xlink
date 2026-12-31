//! 启动诊断的编排：从开记录到收尾归因，中间只管「把阶段事件打进时间线」。
//!
//! ## 为什么单独一个模块
//!
//! `commands::start_kernel_blocking` 是本仓最大的文件之一，且在代码预算的
//! **反棘轮**上（基线超 600 行，预算只许下调）。启动诊断要往启动流程里插
//! 十几个阶段事件 + 一套收尾归因，这些逻辑「只在启动诊断这一条路径上成立」，
//! 挤进 `commands.rs` 只会让那个文件继续变大。本模块把「记录怎么长」这件事
//! 收在一处，`commands.rs` 只剩编排骨架。
//!
//! ## 与看护的分工
//!
//! 看护内部（`GuardDeps::run_push`）只落盘、不推通道；它攒下的信封由
//! [`flush`] 在 `guarded_start` 返回后一次补发。见 `GuardDeps::run_push`
//! 的注释解释为什么不能就地推。

use std::path::{Path, PathBuf};

use crate::diagnostics::guard::{StartReport, WatchPhase};
use crate::diagnostics::run;
use crate::shell::shell_events;

/// 把一条启动阶段事件送进通道与运行记录。
///
/// **刻意用宏而不是闭包**：进度回调是 `&mut dyn FnMut(&str)`，任何捕获它的
/// 闭包都会独占这份可变借用，而 `guarded_start` 与 `promise_pnpm` 还要继续
/// 用它。宏在展开点直接用 `$send(...)`，借用只在那一瞬间存在。
///
/// 通道里只发**一个**信封（`run::channel_envelope`）：进度浮层取它的
/// `message` 显示人话，诊断时间线取整个事件。发两条（一条纯文本一条
/// JSON）会让日志区把同一句话记两遍。
macro_rules! stage {
    ($send:expr, $recorder:expr, $stage:expr, $status:expr, $message:expr, $attempt:expr $(,)?) => {{
        $recorder.push($stage, $status, $message, $attempt, None);
        for envelope in $recorder.take_pending() {
            $send(&envelope);
        }
    }};
}

/// 开一条启动运行记录。
///
/// 记录从**解析实例之后**才开：Node 探测与 pnpm 解析也要进时间线，但它们的
/// family / instance 需要先解析一次。`pinned_from_incident` 在这里传入，
/// 是因为它要读 `data_dir`——事故文件按壳的 data_dir 存放，而本模块其余部分
/// 一律按 (family, instance) 定位，两条路径的交点只有调用方知道。
pub(crate) fn begin(
    send: &mut dyn FnMut(&str),
    family: &str,
    instance: &str,
    kernel_version: &str,
    profile: &str,
    data_dir: &Path,
) -> run::Recorder {
    let mut recorder = run::Recorder::begin(
        family,
        instance,
        run::kind::STARTUP,
        kernel_version,
        profile,
        run::pinned_from_incident(data_dir),
    );
    passed(
        send,
        &mut recorder,
        run::stage::RESOLVE_INSTANCE,
        &format!("已解析实例 {instance}"),
    );
    recorder
}

/// 记录一个已通过的前置阶段。
pub(crate) fn passed(
    send: &mut dyn FnMut(&str),
    recorder: &mut run::Recorder,
    stage: &str,
    message: &str,
) {
    stage!(send, recorder, stage, run::status::SUCCESS, message, None);
}

/// 记录一个进行中的阶段。
#[allow(dead_code, reason = "「记录一个进行中的阶段」")]
pub(crate) fn running(
    send: &mut dyn FnMut(&str),
    recorder: &mut run::Recorder,
    stage: &str,
    message: &str,
) {
    stage!(send, recorder, stage, run::status::RUNNING, message, None);
}

/// 记录一个失败阶段并结束运行记录，归因为环境类。
///
/// **启动失败和记录失败是两件事**：这里先如实结束记录，调用方再把原始错误
/// 原样抛出——不能因为多了记录层而改写用户的启动结果。
pub(crate) fn fail_environment(recorder: &mut run::Recorder, stage: &str, reason: &str) {
    recorder.push(stage, run::status::FAILURE, reason, None, None);
    let _ = recorder.finish(run::status::FAILURE, run::cause::ENVIRONMENT, reason, None);
    log_timing(recorder, run::status::FAILURE);
}

/// 启动耗时的阶段名（与时间线事件一一对应；同一阶段重试时累加）。
const TIMING_STAGES: &[(&str, &str)] = &[
    ("resolve_instance", run::stage::RESOLVE_INSTANCE),
    ("detect_node", run::stage::DETECT_NODE),
    ("resolve_pnpm", run::stage::RESOLVE_PNPM),
    ("wiring", run::stage::PREPARE_WIRING),
    ("spawn", run::stage::SPAWN_KERNEL),
    ("ready", run::stage::WAIT_READY),
    ("health", run::stage::HEALTH_CHECK),
];

/// 把一次启动的总耗时与关键阶段耗时写成一行壳日志。
///
/// 时间线本来就有每条事件的 `duration_ms`，但它是相对上一条事件的、散在
/// 20 条事件里，排查「这台机器启动慢」时没人愿意逐条加。这里按阶段聚合成
/// 一行 `key=value`，直接按 `startup-timing` 过滤即可对比多台机器。
fn timing_line(recorder: &run::Recorder, outcome: &str) -> String {
    let mut line = format!(
        "启动工作台耗时：total_ms={} outcome={outcome} run={}",
        recorder.elapsed_ms(),
        recorder.id()
    );
    for (name, stage) in TIMING_STAGES {
        let total: u64 = recorder
            .run()
            .events
            .iter()
            .filter(|event| event.stage == *stage)
            .filter_map(|event| event.duration_ms)
            .sum();
        line.push_str(&format!(" {name}_ms={total}"));
    }
    line
}

fn log_timing(recorder: &run::Recorder, outcome: &str) {
    shell_events::record("startup-timing", &timing_line(recorder, outcome));
}

/// 看护返回后补发它攒下的信封，让实时时间线不丢任何阶段。
pub(crate) fn flush(send: &mut dyn FnMut(&str), recorder: &mut run::Recorder) {
    for envelope in recorder.take_pending() {
        send(&envelope);
    }
}

/// 启动成功后的收尾：注册子进程、确保事件订阅线程在跑。
///
/// 这两件事**不属于诊断**，但它们是「启动流程的尾部」，而看护不碰它们
/// （看护只管进程活没活起来）。放这里是为了让 `commands.rs` 的启动主体
/// 只剩「装配 + 调看护 + 收尾」。
pub(crate) fn after_started(
    app: &tauri::AppHandle,
    state: &crate::commands::AppState,
    data_dir: &Path,
    port: u16,
    child: Option<std::process::Child>,
    report: &mut StartReport,
) {
    if let Some(child) = child {
        // 非致命异常照样要进日志文件（stderr）与面板（report.warning）。
        if let Some(warning) = crate::commands::register_child(state, data_dir, port, child) {
            eprintln!("dsh-xlink: {warning}");
            report.warning = Some(match report.warning.take() {
                Some(existing) => format!("{warning}；{existing}"),
                None => warning,
            });
        }
    }
    // 内核已经在服务（本次是新拉起的，或者端口上本来就有一个健康实例
    // ——`guarded_start` 的 no-op 分支）：确保事件订阅线程在跑。
    // `start_watcher` 幂等，重复调用不会叠加线程；反过来，"内核在跑却没
    // 有人订阅"就等于任务完成通知静默失效。
    if crate::kernel_running(app) {
        let (family, instance_id) = crate::shell::instance::resolve_default();
        crate::commands::spawn_kernel_exit_watcher(app, data_dir, family, instance_id);
        crate::notify::task::start_watcher(app);
    }
}

/// 事故文件的位置。
pub fn incident_path(data_dir: &Path) -> PathBuf {
    data_dir.join("last-incident.json")
}

/// 一次性待展示崩溃事故：检测到上一轮内核意外退出时写入。失败事故只读取它
/// 并附到 `Incident.prior_crash`（不删除，连续失败每次都能看到）；下一次
/// **成功**启动消费一次后删除，避免每次启动重复弹。
pub fn pending_crash_path(data_dir: &Path) -> PathBuf {
    data_dir.join("pending-crash.json")
}

/// 持久化故障信息，使其在 Shell 重启后仍然存在；尽力而为地写，因为写入
/// 失败不能掩盖用户正在等待的启动结果。
pub fn save_incident(data_dir: &Path, incident: &crate::diagnostics::guard::Incident) {
    // 生产事故在构造层（guard::publish_incident / report_* / diagnose_runtime）
    // 已完成脱敏；这里直接落盘，保留旧事故文件的原始证据不被读时改写。
    crate::shell::state::save_best_effort(&incident_path(data_dir), incident);
}

pub fn save_pending_crash(data_dir: &Path, incident: &crate::diagnostics::guard::Incident) {
    crate::shell::state::save_best_effort(&pending_crash_path(data_dir), incident);
}

pub fn load_pending_crash(data_dir: &Path) -> Option<crate::diagnostics::guard::Incident> {
    let bytes = std::fs::read(pending_crash_path(data_dir)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// 读取并删除 pending crash（只消费一次）。文件损坏时也删除并记一条事件日志，
/// 否则坏文件会永久残留、后续每次启动都静默解析失败。
pub fn take_pending_crash(data_dir: &Path) -> Option<crate::diagnostics::guard::Incident> {
    let path = pending_crash_path(data_dir);
    let bytes = std::fs::read(&path).ok()?;
    match serde_json::from_slice::<crate::diagnostics::guard::Incident>(&bytes) {
        Ok(incident) => {
            let _ = std::fs::remove_file(&path);
            Some(incident)
        }
        Err(_) => {
            let _ = std::fs::remove_file(&path);
            crate::shell::shell_events::record(
                "kernel-lifecycle",
                &format!("清理损坏的 pending-crash.json：{}", path.display()),
            );
            None
        }
    }
}

/// 读取待展示的崩溃事故但不消费：供失败事故附着 `prior_crash` 摘要。
/// 兼容上一版只写 `last-incident.json` 的崩溃记录——先迁移成 pending，
/// 这样后续失败覆盖 `last-incident.json` 后崩溃摘要也不会丢。
pub fn peek_or_migrate_crash(data_dir: &Path) -> Option<crate::diagnostics::guard::Incident> {
    if let Some(incident) = load_pending_crash(data_dir) {
        return Some(incident);
    }
    let existing = load_incident(data_dir)?;
    if existing.cause != "crash" || existing.crash_notified {
        return None;
    }
    save_pending_crash(data_dir, &existing);
    Some(existing)
}

/// 成功启动时真正消费待展示的崩溃事故：优先删除 pending；兼容上一版只写
/// `last-incident.json` 的崩溃记录，也消费一次后清掉。
pub fn take_pending_or_last_crash(data_dir: &Path) -> Option<crate::diagnostics::guard::Incident> {
    if let Some(incident) = take_pending_crash(data_dir) {
        return Some(incident);
    }
    let existing = load_incident(data_dir)?;
    if existing.cause == "crash" {
        clear_incident(data_dir);
        // 看护线程在崩溃发生时已经实时提示过的事故只清理、不重复弹出。
        if existing.crash_notified {
            None
        } else {
            Some(existing)
        }
    } else {
        None
    }
}

/// 在一次干净、正常的启动后清除已记录的故障——否则这份陈旧的报告会与刚刚
/// 健康启动的工作台相矛盾。
pub fn clear_incident(data_dir: &Path) {
    let _ = std::fs::remove_file(incident_path(data_dir));
}

/// 成功启动后的统一收尾（DSH / MiniMax / start_instance 共用）：
/// 清掉 `last-incident.json`，并把待展示的崩溃事故返回给调用方**只提示一次**。
/// 崩溃事故不会因为后续启动成功而永久留在概览横幅上。
pub fn consume_crash_on_success(data_dir: &Path) -> Option<crate::diagnostics::guard::Incident> {
    let incident = take_pending_or_last_crash(data_dir);
    clear_incident(data_dir);
    incident
}

/// 读取最近一次记录的故障（供展示历史的命令使用）。
///
/// 读路径上会对旧记录重新判定一次「前端 bundle」这一类：判断与措辞的修复
/// 必须能作用到已经落盘的事故上，否则升级外壳后概览横幅仍在念旧的「暂未能
/// 归因」文案。重新判定是纯读操作：不写隔离、不改接线、也不回写文件。
pub(crate) fn load_incident(data_dir: &Path) -> Option<crate::diagnostics::guard::Incident> {
    let text = std::fs::read_to_string(incident_path(data_dir)).ok()?;
    let mut incident: crate::diagnostics::guard::Incident = serde_json::from_str(&text).ok()?;
    crate::diagnostics::guard::reclassify(&mut incident);
    Some(incident)
}

/// 安全网 P0：启动成功且**没有事故** → 打一个 `startup-ok` 快照。
///
/// 这是唯一能确立「上一个能跑起来的组合」的时点：安装完成、用户点确定都
/// 不代表能跑起来，只有真正起来并应答过才算。
///
/// **刻意要求 `incident.is_none()`**：带事故启动的实例不算"良好"——比如
/// 看护停用了两个插件才起来的环境，把它记成 last-known-good，等于让恢复时
/// 把"停用过的状态"当成用户原本的样子。
///
/// 八个参数是两组正交的东西：前三项是「往哪儿打」（通道 + 记录 + 报告），
/// 后五项是「当前环境」，与 `snapshot::record` 的签名逐个对应。全仓调用它
/// 的两处都把这五项原样传下去，抽成一个结构体只是让签名变好看，而
/// `snapshot::record` / `restore` / `bisect` 那几条链仍然按五个散参传——
/// 两套写法并存才是真的更难读。
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_good_snapshot(
    send: &mut dyn FnMut(&str),
    recorder: &mut run::Recorder,
    report: &StartReport,
    data_dir: &Path,
    family: &str,
    instance: &str,
    profile: &str,
    port: u16,
) {
    if !report.running || report.incident.is_some() {
        return;
    }
    let outcome = crate::diagnostics::snapshot::record(
        data_dir,
        family,
        instance,
        profile,
        port,
        crate::diagnostics::snapshot::reason::STARTUP_OK,
    )
    .map(|_| ())
    .map_err(|error| error.to_string());
    if let Err(error) = &outcome {
        eprintln!("dsh-xlink: 记录启动快照失败：{error}");
    }
    match outcome {
        Ok(()) => stage!(
            send,
            recorder,
            run::stage::RECORD_STARTUP_OK,
            run::status::SUCCESS,
            "已保存本次成功启动的快照",
            None
        ),
        Err(error) => stage!(
            send,
            recorder,
            run::stage::RECORD_STARTUP_OK,
            run::status::WARNING,
            &format!("启动成功，但保存快照失败：{error}"),
            None
        ),
    }
}

/// 收尾：定终态、归因，并把运行 id 写回事故记录。
///
/// **三档必须分开，不能压成「成功 / 失败」两档**：安全模式启动与带事故启动
/// **都真的起来了**，把它们记成普通成功会让启动诊断说「一切正常」，而用户
/// 眼前的工作台正跑在停用了插件的状态里。
///
/// 事故 `cause` 可能为空（旧文件 / 未知归因）。空值会让运行记录在列表里没有
/// 任何归因标签，所以回退到 `unknown`——而不是让 cause 整个空着，前端对空
/// cause 显示不出任何东西。
pub(crate) fn finish(
    recorder: &mut run::Recorder,
    report: &mut StartReport,
    data_dir: &Path,
    family: &str,
    instance: &str,
    port: u16,
) {
    let evidence = run::RunEvidence {
        kernel_log: crate::kernel::lifecycle::current_kernel_log_path(data_dir, family, instance)
            .display()
            .to_string()
            .into(),
        incident_id: report.incident.as_ref().map(|_| recorder.id().to_string()),
        sandbox_log: None,
    };
    let (final_status, final_cause, final_summary): (&str, String, String) =
        match (&report.incident, report.running) {
            (Some(incident), true) => (
                run::status::WARNING,
                String::from(incident.cause.as_str()),
                incident.message.clone(),
            ),
            (Some(incident), false) => (
                run::status::FAILURE,
                String::from(incident.cause.as_str()),
                incident.message.clone(),
            ),
            (None, true) => (
                run::status::SUCCESS,
                String::from(run::cause::UNKNOWN),
                format!("工作台已启动，端口 {port}"),
            ),
            (None, false) => (
                run::status::INCONCLUSIVE,
                String::from(run::cause::UNKNOWN),
                String::from("工作台未在本次启动后运行，且没有留下可归因的事故记录"),
            ),
        };
    // 命令返回值里的 runId 必须与事件信封里的同一个（设计 §4.3 最后一条）。
    // 前端拿它确认「我拉到的是不是刚才这条」——靠「最近一条」去猜的话，
    // 两次启动挨得近就会读到上一条的时间线。
    report.run_id = Some(recorder.id().to_string());
    if let Err(error) = recorder.finish(final_status, &final_cause, &final_summary, Some(&evidence))
    {
        eprintln!("dsh-xlink: 写入启动诊断记录失败：{error}");
    }
    log_timing(recorder, final_status);
    // 事故面板的「查看启动诊断」靠这条引用跳转；顺带让运行记录的裁剪知道
    // 这份记录不能删。
    if let Some(incident) = report.incident.as_mut() {
        incident.run_id = Some(recorder.id().to_string());
        let path = data_dir.join("last-incident.json");
        crate::shell::state::save_best_effort(&path, incident);
    }
}

/// 壳在启动途中退出：把这次运行记成「已取消」。
///
/// 不能复用 [`finish`] 的收尾：那条把「没起来、也没有事故」折成
/// `inconclusive`（证据不足），而取消是壳自己中止的，不是失败也不存在
/// 证据不足；`run::status::CANCELED` 与前端「用户中止」文案就是为这种
/// 情形准备的。证据与事故引用都不用补——这一次没有任何失败可归因。
pub(crate) fn finish_canceled(
    recorder: &mut run::Recorder,
    report: &mut StartReport,
    summary: &str,
) {
    report.run_id = Some(recorder.id().to_string());
    if let Err(error) = recorder.cancel(summary) {
        eprintln!("dsh-xlink: 写入启动诊断记录失败：{error}");
    }
    log_timing(recorder, run::status::CANCELED);
}

/// 探测可用的 Node.js，失败时如实结束运行记录并返回原始原因。
///
/// **缓存失效判据**：缓存只在安装内核与托管 Node 时作废，而启动是低频动作，
/// 所以命中失败时强制重探一次——避免「检测 Node.js」刚报成功、「启动工作台」
/// 仍拿旧结论拒绝（用户在壳运行期间用安装器 / nvm 装好了 Node 的情形）。
pub(crate) fn resolve_node(
    send: &mut dyn FnMut(&str),
    recorder: &mut run::Recorder,
    state: &crate::commands::AppState,
    settings: &crate::shell::settings::Settings,
) -> Result<crate::node::detect::NodeInfo, String> {
    let mut info = crate::commands::cached_node(state, settings);
    if !info.ok {
        *crate::lock(&state.node_cache) = None;
        info = crate::commands::cached_node(state, settings);
    }
    if !info.ok {
        let (family, instance_id) = crate::shell::instance::resolve_default();
        let code = crate::kernel::start_failure::classify_detail(&info.reason);
        let failure = crate::kernel::start_failure::StartFailure::new(
            crate::kernel::start_failure::StartStage::DetectNode,
            code,
            info.reason.clone(),
        )
        .with_context(family, instance_id, None);
        failure.record();
        let log_path =
            crate::kernel::lifecycle::current_kernel_log_path(&state.data_dir, family, instance_id);
        let _ = crate::diagnostics::guard::report_start_failure(
            &state.data_dir,
            family,
            instance_id,
            &failure,
            &log_path,
        );
        fail_environment(recorder, run::stage::DETECT_NODE, &info.reason);
        return Err(info.reason.clone());
    }
    passed(
        send,
        recorder,
        run::stage::DETECT_NODE,
        "检测到满足要求的 Node.js",
    );
    Ok(info)
}

/// 看护阶段 → 落盘事件的映射表。
///
/// **文案与阶段标识在这里，而不在看护里**：看护只说「发生了什么」，
/// 怎么说归诊断层管。新增一个启动阶段时改这张表即可，看护不动。
struct WatchText {
    stage: &'static str,
    status: &'static str,
    message: &'static str,
}

const fn watch_text(phase: WatchPhase) -> WatchText {
    match phase {
        WatchPhase::AlreadyRunning => WatchText {
            stage: run::stage::HEALTH_CHECK,
            status: run::status::SUCCESS,
            message: "工作台已在运行，本次未重复启动",
        },
        WatchPhase::Spawning => WatchText {
            stage: run::stage::SPAWN_KERNEL,
            status: run::status::RUNNING,
            message: "正在派生内核进程",
        },
        WatchPhase::AlreadyServing => WatchText {
            stage: run::stage::SPAWN_KERNEL,
            status: run::status::SUCCESS,
            message: "内核已在服务（端口已有应答）",
        },
        WatchPhase::WaitingReady => WatchText {
            stage: run::stage::WAIT_READY,
            status: run::status::RUNNING,
            message: "等待内核端口就绪（冷启动可能需要较长时间）",
        },
        WatchPhase::SlowStart => WatchText {
            stage: run::stage::WAIT_READY,
            status: run::status::RUNNING,
            message: "内核仍在启动（持续有进度），继续等待",
        },
        WatchPhase::PortReady => WatchText {
            stage: run::stage::WAIT_READY,
            status: run::status::SUCCESS,
            message: "端口已开始应答",
        },
        WatchPhase::SpawnFailed => WatchText {
            stage: run::stage::SPAWN_KERNEL,
            status: run::status::FAILURE,
            message: "无法拉起内核进程",
        },
        WatchPhase::Exited => WatchText {
            stage: run::stage::WAIT_READY,
            status: run::status::FAILURE,
            message: "内核进程在就绪前退出",
        },
        WatchPhase::TimedOut => WatchText {
            stage: run::stage::WAIT_READY,
            status: run::status::FAILURE,
            message: "等待内核就绪超时",
        },
        WatchPhase::RetryPlugins => WatchText {
            stage: run::stage::RETRY,
            status: run::status::RUNNING,
            message: "检测到疑似引发故障的插件，正在停用后重试",
        },
        WatchPhase::RetrySafeMode => WatchText {
            stage: run::stage::RETRY,
            status: run::status::RUNNING,
            message: "仍未启动成功，正在进入安全模式（停用全部第三方插件）后重试",
        },
        WatchPhase::EnvironmentBlocked => WatchText {
            stage: run::stage::HEALTH_CHECK,
            status: run::status::FAILURE,
            message: "检测到环境类问题，已跳过插件归因",
        },
        WatchPhase::Wiring => WatchText {
            stage: run::stage::PREPARE_WIRING,
            status: run::status::RUNNING,
            message: "正在准备插件接线",
        },
        WatchPhase::WiringReady => WatchText {
            stage: run::stage::PREPARE_WIRING,
            status: run::status::SUCCESS,
            message: "插件接线已就绪",
        },
    }
}

/// 启动诊断的阶段观察者：把看护的阶段翻译成运行记录里的事件。
///
/// **只落盘，不推通道。** 通道回调被 `guarded_start` 以 `&mut dyn FnMut(&str)`
/// 持有，而看护期间 `&mut Observer` 归这里独占；就地推通道就得让观察者
/// 长期借用那个回调，命令层随后连 `recorder.finish()` 都做不了。
///
/// 看护期间的事件即时落盘，在 `guarded_start` 返回后由 [`flush`] 补发通道。
pub struct WatchObserver<'a> {
    recorder: &'a mut run::Recorder,
}

impl<'a> WatchObserver<'a> {
    pub fn new(recorder: &'a mut run::Recorder) -> Self {
        Self { recorder }
    }
}

impl crate::diagnostics::guard::StageObserver for WatchObserver<'_> {
    fn on_stage(&mut self, phase: WatchPhase, attempt: Option<u32>) {
        let text = watch_text(phase);
        // 只有拿到 Child 才能完成派生阶段；端口成功必须等 PortReady。
        // 不能把一次「开始」通知同时翻译成「开始 + 成功」。
        if matches!(phase, WatchPhase::WaitingReady) {
            self.recorder.push(
                run::stage::SPAWN_KERNEL,
                run::status::SUCCESS,
                "内核进程已派生",
                attempt,
                None,
            );
        }
        self.recorder
            .push(text.stage, text.status, text.message, attempt, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::scoped_xlink_home;

    /// 造一份最小的启动报告：只有 `running` / `incident` 两项被测，其余给
    /// 中性值。`Incident` 有 `Default`（旧事故文件缺字段时本就需要默认值），
    /// 但 `StartReport` 没有——为一个测试 convenience 给它加 `Default`
    /// 会改动生产类型的契约。
    fn report(running: bool, incident: Option<crate::diagnostics::guard::Incident>) -> StartReport {
        StartReport {
            port: 3090,
            running,
            safe_mode: false,
            incident,
            warning: None,
            run_id: None,
        }
    }

    fn incident(message: &str, cause: &str) -> crate::diagnostics::guard::Incident {
        crate::diagnostics::guard::Incident {
            message: String::from(message),
            cause: String::from(cause),
            ..Default::default()
        }
    }

    fn temp_home(tag: &str) -> std::path::PathBuf {
        let home =
            std::env::temp_dir().join(format!("dsh-startup-run-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("temp home");
        home
    }

    #[test]
    fn timing_line_has_total_and_each_key_stage() {
        let home = temp_home("timing");
        let _guard = scoped_xlink_home(&home);
        let mut recorder = run::Recorder::begin(
            "dsh",
            "default",
            run::kind::STARTUP,
            "0.2.1",
            "web",
            Default::default(),
        );
        recorder.push(
            run::stage::DETECT_NODE,
            run::status::SUCCESS,
            "已找到 Node.js",
            None,
            None,
        );
        recorder.push(
            run::stage::WAIT_READY,
            run::status::SUCCESS,
            "端口已应答",
            None,
            None,
        );
        let line = timing_line(&recorder, run::status::SUCCESS);
        for key in [
            "total_ms=",
            "outcome=success",
            "detect_node_ms=",
            "resolve_pnpm_ms=",
            "wiring_ms=",
            "spawn_ms=",
            "ready_ms=",
            "health_ms=",
        ] {
            assert!(line.contains(key), "启动耗时日志缺字段 {key}：{line}");
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_timeout_never_records_port_readiness_or_premature_stage_success() {
        use crate::diagnostics::guard::StageObserver;
        let home = temp_home("watch-timeout");
        let _guard = scoped_xlink_home(&home);
        let mut recorder = run::Recorder::begin(
            "dsh",
            "default",
            run::kind::STARTUP,
            "0.2.1",
            "web",
            Default::default(),
        );
        let mut observer = WatchObserver::new(&mut recorder);
        for phase in [WatchPhase::Wiring, WatchPhase::Spawning] {
            observer.on_stage(phase, None);
        }
        assert!(recorder
            .run()
            .events
            .iter()
            .all(|e| e.status == run::status::RUNNING));
        let mut observer = WatchObserver::new(&mut recorder);
        observer.on_stage(WatchPhase::WaitingReady, None);
        observer.on_stage(WatchPhase::TimedOut, None);
        let events = &recorder.run().events;
        assert!(events.iter().any(|e| e.stage == run::stage::SPAWN_KERNEL
            && e.status == run::status::SUCCESS
            && e.message == "内核进程已派生"));
        assert!(!events
            .iter()
            .any(|e| e.stage == run::stage::WAIT_READY && e.status == run::status::SUCCESS));
        assert_eq!(events.last().unwrap().status, run::status::FAILURE);
        assert!(!events.iter().any(|e| e.message.contains("已有应答")));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn port_success_requires_the_ready_notification() {
        use crate::diagnostics::guard::StageObserver;
        let home = temp_home("watch-ready");
        let _guard = scoped_xlink_home(&home);
        let mut recorder = run::Recorder::begin(
            "dsh",
            "default",
            run::kind::STARTUP,
            "0.2.1",
            "web",
            Default::default(),
        );
        let mut observer = WatchObserver::new(&mut recorder);
        observer.on_stage(WatchPhase::WaitingReady, Some(2));
        assert_eq!(
            recorder.run().events.last().unwrap().status,
            run::status::RUNNING
        );
        WatchObserver::new(&mut recorder).on_stage(WatchPhase::PortReady, Some(2));
        let ready = recorder.run().events.last().unwrap();
        assert_eq!(ready.stage, run::stage::WAIT_READY);
        assert_eq!(ready.status, run::status::SUCCESS);
        assert_eq!(ready.attempt, Some(2));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_stage_pushes_exactly_one_envelope_and_keeps_the_human_text() {
        let home = temp_home("envelope");
        let _guard = scoped_xlink_home(&home);
        let mut recorder = run::Recorder::begin(
            "dsh",
            "default",
            run::kind::STARTUP,
            "0.2.1",
            "web",
            Default::default(),
        );
        let mut seen: Vec<String> = Vec::new();
        {
            let mut send = |msg: &str| seen.push(msg.to_string());
            running(
                &mut send,
                &mut recorder,
                run::stage::DETECT_NODE,
                "正在检查 Node.js",
            );
        }
        assert_eq!(
            seen.len(),
            1,
            "一个阶段只发一个信封，否则日志区会把同一句记两遍"
        );
        let parsed = run::channel_envelope(recorder.id(), &recorder.run().events[0]);
        assert_eq!(parsed, seen[0]);
        assert!(seen[0].contains("正在检查 Node.js"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn environment_failure_ends_the_run_without_touching_the_caller() {
        let home = temp_home("env-fail");
        let _guard = scoped_xlink_home(&home);
        let mut recorder = run::Recorder::begin(
            "dsh",
            "default",
            run::kind::STARTUP,
            "0.2.1",
            "web",
            Default::default(),
        );
        fail_environment(&mut recorder, run::stage::DETECT_NODE, "未找到 Node.js");
        let loaded = run::get("dsh", "default", recorder.id()).expect("记录已落盘");
        assert_eq!(loaded.status, run::status::FAILURE);
        assert_eq!(loaded.cause, run::cause::ENVIRONMENT);
        assert_eq!(loaded.summary, "未找到 Node.js");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_workbench_that_started_under_an_incident_is_warning_not_success() {
        // 安全模式启动真的起来了，但它跑在停用了插件的状态里。记成 success
        // 会让诊断页说「一切正常」，而用户的插件正被停着。
        let home = temp_home("warning");
        let _guard = scoped_xlink_home(&home);
        let mut recorder = run::Recorder::begin(
            "dsh",
            "default",
            run::kind::STARTUP,
            "0.2.1",
            "web",
            Default::default(),
        );
        let mut report = report(true, Some(incident("停用两个插件后才起来", "plugin")));
        finish(&mut recorder, &mut report, &home, "dsh", "default", 3090);
        let loaded = run::get("dsh", "default", recorder.id()).expect("记录已落盘");
        assert_eq!(loaded.status, run::status::WARNING);
        assert_eq!(loaded.cause, "plugin");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_workbench_that_did_not_run_is_inconclusive() {
        // 「没起来但没有事故」是证据不足，不是失败——画成失败会让用户去
        // 处置无辜插件。
        let home = temp_home("inconclusive");
        let _guard = scoped_xlink_home(&home);
        let mut recorder = run::Recorder::begin(
            "dsh",
            "default",
            run::kind::STARTUP,
            "0.2.1",
            "web",
            Default::default(),
        );
        let mut report = report(false, None);
        finish(&mut recorder, &mut report, &home, "dsh", "default", 3090);
        let loaded = run::get("dsh", "default", recorder.id()).expect("记录已落盘");
        assert_eq!(loaded.status, run::status::INCONCLUSIVE);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_incident_blocks_the_startup_ok_snapshot() {
        // 「启动成功但带事故」绝不能确立 last-known-good：看护停用了两个
        // 插件才起来的环境被记成良好状态，恢复时就会把「停用过的样子」
        // 当成用户原本的样子。
        for (tag, start_report, expect_snapshot) in [
            ("clean", report(true, None), true),
            (
                "incident",
                report(true, Some(incident("停用两个插件后才起来", "plugin"))),
                false,
            ),
            ("down", report(false, None), false),
        ] {
            let home = temp_home(&format!("snapshot-{tag}"));
            let _guard = scoped_xlink_home(&home);
            let mut recorder = run::Recorder::begin(
                "dsh",
                "default",
                run::kind::STARTUP,
                "0.2.1",
                "web",
                Default::default(),
            );
            record_good_snapshot(
                &mut |_| {},
                &mut recorder,
                &start_report,
                &home,
                "dsh",
                "default",
                "web",
                3090,
            );
            // 打了快照才有一条 RECORD_STARTUP_OK 事件；没打就没有。
            // 读 recorder 内存态而不是落盘文件：没打快照的那条路径一次
            // push 都不做，运行记录因此压根没落盘——那是设计使然，
            // 不是什么坏了。
            let recorded = recorder
                .run()
                .events
                .iter()
                .any(|e| e.stage == run::stage::RECORD_STARTUP_OK);
            assert_eq!(
                recorded, expect_snapshot,
                "case {tag}: 只有「跑起来且无事故」才该确立 last-known-good"
            );
            let _ = std::fs::remove_dir_all(&home);
        }
    }

    #[test]
    fn finish_puts_the_same_run_id_in_the_report_and_the_incident() {
        // 设计 §4.3：命令返回值里的 runId 与事件中的必须一致。前端拿它
        // 确认「我拉到的是不是刚才这条」，不一致就会读到上一次的时间线。
        let home = temp_home("same-id");
        let _guard = scoped_xlink_home(&home);
        let mut recorder = run::Recorder::begin(
            "dsh",
            "default",
            run::kind::STARTUP,
            "0.2.1",
            "web",
            Default::default(),
        );
        let mut report = report(false, Some(incident("内核启动失败", "kernel")));
        finish(&mut recorder, &mut report, &home, "dsh", "default", 3090);
        assert_eq!(report.run_id.as_deref(), Some(recorder.id()));
        assert_eq!(
            report.incident.as_ref().and_then(|i| i.run_id.as_deref()),
            Some(recorder.id()),
            "事故引用与命令返回值必须指向同一条记录"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn finish_writes_the_run_id_back_into_the_incident() {
        let home = temp_home("run-id");
        let _guard = scoped_xlink_home(&home);
        let mut recorder = run::Recorder::begin(
            "dsh",
            "default",
            run::kind::STARTUP,
            "0.2.1",
            "web",
            Default::default(),
        );
        let mut report = report(false, Some(incident("内核启动失败", "kernel")));
        finish(&mut recorder, &mut report, &home, "dsh", "default", 3090);
        let incident = report.incident.expect("事故仍在");
        assert_eq!(
            incident.run_id.as_deref(),
            Some(recorder.id()),
            "事故面板的「查看启动诊断」靠这条引用跳转"
        );
        assert!(
            home.join("last-incident.json").exists(),
            "事故文件要落盘，否则下次打开壳看不到这条记录"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn crash_then_failed_twice_then_success_keeps_crash_summary_and_consumes_once() {
        let home = temp_home("pending-crash-failed-twice");
        let _guard = scoped_xlink_home(&home);
        let data_dir = home.join("desktop");
        std::fs::create_dir_all(&data_dir).expect("data dir");
        let crash = incident("内核进程在运行中意外退出", "crash");
        save_incident(&data_dir, &crash);
        save_pending_crash(&data_dir, &crash);

        for (index, message) in ["第一次启动失败", "第二次启动失败"].iter().enumerate()
        {
            let mut failed = incident(message, "env");
            crate::diagnostics::guard::publish_incident(&data_dir, &mut failed, true);
            assert_eq!(
                failed
                    .prior_crash
                    .as_ref()
                    .map(|prior| prior.message.as_str()),
                Some("内核进程在运行中意外退出"),
                "第 {} 次失败仍必须显示上一轮崩溃摘要：{}",
                index + 1,
                message
            );
            assert!(
                load_pending_crash(&data_dir).is_some(),
                "失败事故展示时不能删除 pending，必须保留到成功启动消费"
            );
            let loaded = load_incident(&data_dir).expect("失败事故落盘");
            assert_eq!(loaded.cause, "env");
            assert_eq!(
                loaded.prior_crash.map(|prior| prior.message),
                Some("内核进程在运行中意外退出".to_string()),
                "落盘的失败事故第 {} 次仍要带 prior_crash",
                index + 1
            );
        }

        let consumed = consume_crash_on_success(&data_dir)
            .expect("首次成功启动消费 pending 崩溃摘要并只返回一次");
        assert_eq!(consumed.message, "内核进程在运行中意外退出");
        assert!(
            load_pending_crash(&data_dir).is_none(),
            "成功后才消费 pending"
        );
        assert!(
            load_incident(&data_dir).is_none(),
            "成功启动清理 last-incident"
        );
        assert!(
            consume_crash_on_success(&data_dir).is_none(),
            "下一次成功启动不能重复弹出同一崩溃"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn crash_then_failed_then_success_keeps_pending_until_success_then_emits_once() {
        let home = temp_home("pending-crash-failed-success");
        let _guard = scoped_xlink_home(&home);
        let data_dir = home.join("desktop");
        std::fs::create_dir_all(&data_dir).expect("data dir");
        let crash = incident("MiniMax 内核意外退出", "crash");
        save_incident(&data_dir, &crash);
        save_pending_crash(&data_dir, &crash);

        let mut failed = incident("启动失败一次", "env");
        crate::diagnostics::guard::publish_incident(&data_dir, &mut failed, true);
        assert_eq!(
            failed
                .prior_crash
                .as_ref()
                .map(|prior| prior.message.as_str()),
            Some("MiniMax 内核意外退出")
        );
        assert!(load_pending_crash(&data_dir).is_some());

        let consumed = consume_crash_on_success(&data_dir).expect("失败后成功启动仍能弹出一次崩溃");
        assert_eq!(consumed.message, "MiniMax 内核意外退出");
        assert!(load_pending_crash(&data_dir).is_none());
        assert!(load_incident(&data_dir).is_none());
        assert!(consume_crash_on_success(&data_dir).is_none());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn minimax_crash_is_emitted_once_then_cleared_on_next_start() {
        let home = temp_home("consume-crash");
        let _guard = scoped_xlink_home(&home);
        let data_dir = home.join("desktop");
        std::fs::create_dir_all(&data_dir).expect("data dir");
        let crash = incident("MiniMax 内核意外退出", "crash");
        save_incident(&data_dir, &crash);
        save_pending_crash(&data_dir, &crash);

        let first = consume_crash_on_success(&data_dir).expect("首次成功启动消费一次崩溃");
        assert_eq!(first.cause, "crash");
        assert!(
            load_incident(&data_dir).is_none(),
            "成功启动后 last-incident 必须清掉，概览横幅不再残留"
        );
        assert!(
            consume_crash_on_success(&data_dir).is_none(),
            "连续第二次成功启动不能重复弹同一崩溃"
        );

        // 兼容上一版只写 last-incident.json 的崩溃事故：也消费一次后清理。
        save_incident(&data_dir, &incident("旧版崩溃记录", "crash"));
        let legacy = consume_crash_on_success(&data_dir).expect("旧版崩溃只提示一次");
        assert_eq!(legacy.message, "旧版崩溃记录");
        assert!(load_incident(&data_dir).is_none());
        assert!(consume_crash_on_success(&data_dir).is_none());

        // 看护线程实时提示过的崩溃（crash_notified=true）：成功启动只清理，不再弹第二次。
        let mut notified = incident("运行时已提示的崩溃", "crash");
        notified.crash_notified = true;
        save_incident(&data_dir, &notified);
        assert!(
            consume_crash_on_success(&data_dir).is_none(),
            "已实时提示过的崩溃不能在下次启动重复展示"
        );
        assert!(
            load_incident(&data_dir).is_none(),
            "但仍要清掉 last-incident"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn recovered_success_consumes_attached_pending_crash_so_next_clean_start_is_quiet() {
        let home = temp_home("recovered-pending");
        let _guard = scoped_xlink_home(&home);
        let data_dir = home.join("desktop");
        std::fs::create_dir_all(&data_dir).expect("data dir");
        let crash = incident("内核进程在运行中意外退出", "crash");
        save_incident(&data_dir, &crash);
        save_pending_crash(&data_dir, &crash);

        let mut recovered = incident("工作台已在停用可疑插件后成功启动", "plugin");
        recovered.recovered = true;
        recovered.safe_mode = true;
        crate::diagnostics::guard::publish_incident(&data_dir, &mut recovered, true);
        assert_eq!(
            recovered
                .prior_crash
                .as_ref()
                .map(|prior| prior.message.as_str()),
            Some("内核进程在运行中意外退出"),
            "recovered 事故展示前已附着 pending 摘要"
        );
        crate::diagnostics::guard::consume_attached_prior_crash(&data_dir, &recovered);
        assert!(
            load_pending_crash(&data_dir).is_none(),
            "recovered 成功展示后必须静默消费 pending"
        );
        let stored = load_incident(&data_dir).expect("recovered last-incident 保留");
        assert!(stored.recovered && stored.safe_mode);
        assert_eq!(
            stored.prior_crash.map(|prior| prior.message),
            Some("内核进程在运行中意外退出".to_string())
        );

        let next = consume_crash_on_success(&data_dir);
        assert!(
            next.is_none(),
            "下一次干净成功不得再次弹出同一崩溃：{next:?}"
        );
        assert!(
            load_incident(&data_dir).is_none(),
            "干净成功清掉旧 recovered 横幅"
        );

        let guard_source = include_str!("guard.rs");
        assert!(
            guard_source.contains("consume_attached_prior_crash(deps.data_dir, &incident);")
                && guard_source.matches("publish_recovered_incident(").count() >= 3,
            "两个 recovered 成功分支都必须经 publish_recovered_incident 静默消费 pending"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn corrupt_pending_crash_file_is_removed_instead_of_lingering_forever() {
        let home = temp_home("corrupt-pending");
        let _guard = scoped_xlink_home(&home);
        let data_dir = home.join("desktop");
        std::fs::create_dir_all(&data_dir).expect("data dir");
        let path = pending_crash_path(&data_dir);
        std::fs::write(&path, b"{not json").expect("write corrupt pending");
        assert!(load_pending_crash(&data_dir).is_none());
        assert!(take_pending_crash(&data_dir).is_none());
        assert!(
            !path.exists(),
            "损坏 pending 必须在 take 时删除，不能永久残留"
        );

        std::fs::write(&path, b"{not json").expect("write corrupt pending again");
        assert!(consume_crash_on_success(&data_dir).is_none());
        assert!(!path.exists(), "成功启动收尾同样会清理损坏 pending");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn report_start_failure_attaches_pending_crash_and_redacts_paths() {
        let home = temp_home("start-failure-incident");
        let _guard = scoped_xlink_home(&home);
        let data_dir = home.join("desktop");
        std::fs::create_dir_all(&data_dir).expect("data dir");
        let log_path = data_dir.join("kernel.log");
        std::fs::write(&log_path, b"startup failed\n").expect("log");
        let crash = incident("上一次意外退出", "crash");
        save_pending_crash(&data_dir, &crash);
        let failure = crate::kernel::start_failure::StartFailure::new(
            crate::kernel::start_failure::StartStage::DetectNode,
            crate::kernel::start_failure::StartFailureCode::NodeMissing,
            format!("找不到 Node：{}", home.display()),
        )
        .with_context("mcode", "mcode-test", None);
        let report = crate::diagnostics::guard::report_start_failure(
            &data_dir,
            "mcode",
            "mcode-test",
            &failure,
            &log_path,
        );
        assert_eq!(report.cause, "env");
        assert_eq!(report.reason_code.as_deref(), Some("node_missing"));
        assert_eq!(report.failure_stage.as_deref(), Some("detect-node"));
        assert_eq!(
            report
                .prior_crash
                .as_ref()
                .map(|prior| prior.message.as_str()),
            Some("上一次意外退出")
        );
        assert!(
            !report.message.contains(&home.display().to_string()),
            "事故文案不能带出 home 绝对路径：{}",
            report.message
        );
        assert!(
            load_pending_crash(&data_dir).is_some(),
            "失败事故只引用 pending 摘要，不能提前消费"
        );
        let loaded = load_incident(&data_dir).expect("事故落盘");
        assert_eq!(loaded.reason_code.as_deref(), Some("node_missing"));
        assert!(!loaded.message.contains(&home.display().to_string()));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn non_utf8_pending_crash_is_removed_instead_of_lingering_forever() {
        let home = temp_home("pending-non-utf8");
        let _guard = scoped_xlink_home(&home);
        let data_dir = home.join("desktop");
        std::fs::create_dir_all(&data_dir).expect("data dir");
        let path = pending_crash_path(&data_dir);
        std::fs::write(&path, [0xffu8, 0xfe, 0xfd]).expect("write non-utf8 pending");
        assert!(load_pending_crash(&data_dir).is_none());
        assert!(take_pending_crash(&data_dir).is_none());
        assert!(
            !path.exists(),
            "非法 UTF-8 的 pending 也必须在 take 时删除，不能永久残留"
        );
        let _ = std::fs::remove_dir_all(&home);
    }
}
