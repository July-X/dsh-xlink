//! 安装预检的两段式事务：先在一次性沙盒里真的装一次、真的起一次内核，
//! 通过了才把包提交到目标实例。
//!
//! ## 分层
//!
//! - [`crate::plugins::sandbox`] 只管「起一个临时内核、探它、收摊」，与装什么无关，
//!   技能预检将来直接复用它。
//! - 本模块管**事务**：快照中央库 → 装进沙盒 → 启动探测 → 提交或回滚。
//! - [`crate::plugins::center`] 只暴露两条缝：真实的安装入口（`install_for_instance`）
//!   与 `store.json` 的路径。预检因此能验证**生产安装路径本身**，而不是
//!   它的某种近似。
//!
//! 为什么单独成文件而不是塞进 `plugins.rs`：预检是一次跨「取源 / 物化 /
//! 接线 / 启动」的长事务，把它埋在已经 3000 行的插件模块里，会让两件事
//! 同时恶化——插件模块读不懂，预检想复用到技能上也无从下手。
//!
//! ## 判定为什么要有基线
//!
//! 只跑一次「装了候选包的内核」无法归因：它起不来，可能是候选包的锅，也
//! 可能是用户环境本来就坏了。`guard.rs` 早就为同一个问题付过代价——它宁
//! 可放弃插件归因，也不肯「因为环境问题去停用一批无辜插件」。这里用同一
//! 条纪律：**先在不装任何插件的沙盒里起一次作为基线**，只有基线正常、而
//! 装了候选包之后才失败，才判 [`sandbox::Verdict::Fail`]。
//!
//! ## 预检期间用户环境的变化
//!
//! 物化与接线只发生在沙盒实例里。真实实例的 `extensions/` 与
//! `wiring.json` 在预检通过之前一个字节都不会变。判 `Fail` 时中央库按
//! 快照逐字节回滚；还原失败时明确报错并保留日志，不声称环境已恢复。

use crate::plugins;
use std::path::Path;
use std::time::Instant;

/// 预检阶段事件：写进运行记录并立刻推通道。
///
/// 与 `commands.rs` 的同名宏同一条纪律：通道里只发结构化信封
/// （`run::channel_envelope`），进度浮层取它的 `message` 显示人话。
macro_rules! precheck_stage {
    ($send:expr, $recorder:expr, $stage:expr, $status:expr, $message:expr $(,)?) => {{
        $recorder.push($stage, $status, $message, None, None);
        for envelope in $recorder.take_pending() {
            $send(&envelope);
        }
    }};
}

use crate::plugins::sandbox;
use crate::shell::error::AppError;
use crate::shell::settings;

/// 一次沙盒启动的观测结果。
struct BootProbe {
    /// 内核是否正常应答（起来 + HTTP 2xx/3xx）。
    ready: bool,
    /// 给人看的一句话，说明「卡在哪一步」。
    detail: String,
    /// 该次启动的内核日志末尾。
    log: String,
}

/// 预检期间对中央库做的快照。回滚靠它把「用户从没装过这个包」的磁盘状态
/// 原样还回去——**按字节还原 `store.json`**，而不是反算字段：预检的失败
/// 可能发生在写清单的任意一环，按字段反算等于让预检自己实现一套 store
/// 写语义，那正是它要检验的东西。
struct StoreSnapshot {
    /// `store.json` 原始字节；`None` = 预检前根本没有这个文件。
    bytes: Option<Vec<u8>>,
    /// 预检前中央库里已有的条目名。快照之后新增的都属于本次预检。
    entries: std::collections::BTreeSet<std::ffi::OsString>,
}

impl StoreSnapshot {
    fn capture(data_dir: &Path) -> std::io::Result<Self> {
        use std::io::ErrorKind::NotFound;
        let entries = match std::fs::read_dir(plugins::center::store_dir(data_dir)) {
            Ok(dir) => dir
                .map(|entry| entry.map(|e| e.file_name()))
                .collect::<std::io::Result<_>>()?,
            Err(error) if error.kind() == NotFound => Default::default(),
            Err(error) => return Err(error),
        };
        let bytes = match std::fs::read(plugins::center::store_file(data_dir)) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == NotFound => None,
            Err(error) => return Err(error),
        };
        Ok(Self { bytes, entries })
    }

    /// 把中央库还原到快照时刻。**不会**碰预检前就存在的目录——用户自己
    /// 装的插件绝不能被一次失败的预检带走。
    fn rollback(&self, data_dir: &Path) -> Result<(), String> {
        use std::io::ErrorKind::NotFound;
        let file = plugins::center::store_file(data_dir);
        let restored = match &self.bytes {
            Some(raw) => crate::shell::process::atomic_write(&file, raw),
            None => match std::fs::remove_file(&file) {
                Err(error) if error.kind() == NotFound => Ok(()),
                result => result,
            },
        };
        // 清单尚未还原时保留候选内容，避免留下指向已删除目录的记录。
        restored.map_err(|error| format!("还原插件清单 {} 失败：{error}", file.display()))?;
        let root = plugins::center::store_dir(data_dir);
        let dir = match std::fs::read_dir(&root) {
            Ok(dir) => dir,
            Err(error) if error.kind() == NotFound => return Ok(()),
            Err(error) => return Err(format!("读取插件库 {} 失败：{error}", root.display())),
        };
        for entry in dir {
            let entry = entry
                .map_err(|error| format!("读取插件库 {} 条目失败：{error}", root.display()))?;
            if self.entries.contains(&entry.file_name()) {
                continue;
            }
            let path = entry.path();
            let removed = if path.is_dir() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
            match removed {
                Err(error) if error.kind() == NotFound => {}
                Err(error) => return Err(format!("清理预检条目 {} 失败：{error}", path.display())),
                Ok(()) => {}
            }
        }
        Ok(())
    }
}

/// 预检还原守卫：正常出口显式检查结果；提前退出或 panic 时由 `Drop` 兜底并落盘失败。
///
/// **为什么不靠「每条 `return` 之前记得调 `rollback`」**：那条路已经漏过一次。
/// 2026-10-07 用户实测：预检通过后回到插件页，那枚按钮直接显示「已安装」，
/// 而同一份报告正文写着「尚未安装到当前实例」——因为候选包是用**生产安装路径**
/// 装进**真实中央库**的（只有目标实例换成了沙盒），失败的两条出口都调了回滚，
/// 唯独「装上并通过」这条把中央库留在了记账状态。面板的「已安装」判据读的就是
/// 中央库清单，于是用户看到一份自己没要求过的安装。
///
/// 守卫保证每条出口都尝试还原，普通出口还会检查结果，不能把失败当作成功。
struct StoreRestore<'a> {
    snapshot: Option<StoreSnapshot>,
    data_dir: &'a Path,
}

impl StoreRestore<'_> {
    fn restore(&mut self) -> Result<(), String> {
        let Some(snapshot) = self.snapshot.take() else {
            return Ok(());
        };
        snapshot.rollback(self.data_dir).map_err(|reason| {
            let error = format!(
                "预检环境未完整还原：{reason}；请勿继续应用，先检查目录权限或文件占用并核对插件库。日志目录：{}",
                crate::shell::process::shell_logs_dir().display()
            );
            crate::shell::shell_events::record("plugin-precheck", &error);
            error
        })
    }

    fn finish(
        mut self,
        result: Result<sandbox::PrecheckReport, AppError>,
        recorder: &mut crate::diagnostics::run::Recorder,
        on_progress: &mut dyn FnMut(&str),
    ) -> Result<sandbox::PrecheckReport, AppError> {
        use crate::diagnostics::run;
        if let Err(rollback) = self.restore() {
            let error = match result {
                Ok(_) => rollback,
                Err(original) => format!("{original}；{rollback}"),
            };
            precheck_stage!(
                on_progress,
                recorder,
                run::stage::REPORT,
                run::status::FAILURE,
                &error
            );
            let _ = recorder.finish(run::status::FAILURE, run::cause::ENVIRONMENT, &error, None);
            return Err(AppError::Plugin(error));
        }
        result
    }
}

impl Drop for StoreRestore<'_> {
    fn drop(&mut self) {
        // Drop 无法返回错误；restore 已把失败写进壳日志。
        let _ = self.restore();
    }
}

/// 在沙盒里起一次内核、探一次 HTTP、收摊，读回日志。**任何**返回路径都
/// 已经把子进程停掉，调用方拿到的 `sandbox` 可以安全地继续用。
fn probe_boot(
    sandbox: &mut sandbox::Sandbox,
    install_root: &Path,
    node_path: &Path,
    on_progress: &mut dyn FnMut(&str),
) -> BootProbe {
    if let Err(error) = sandbox.start(install_root, node_path) {
        let log = sandbox.read_log_tail();
        return BootProbe {
            ready: false,
            detail: error,
            log,
        };
    }
    // `probe` 自己就判「什么算就绪」（2xx/3xx，且必须带得进去），所以这里
    // 不再重复一遍状态码区间——两处各判一次，迟早有一处忘了带上启动令牌。
    let probe = sandbox.probe();
    let (ready, detail) = match probe {
        Ok(code) => (true, format!("内核应答 HTTP {code}")),
        Err(error) => (false, error),
    };
    let log = sandbox.read_log_tail();
    sandbox.shutdown();
    on_progress(&format!("沙盒内核探测结果：{detail}"));
    BootProbe { ready, detail, log }
}

/// 把候选插件的来源信息填进报告（设计 §6.5 首屏五项）。
///
/// **为什么单独一个函数**：三条返回路径（沙盒建不起来、基线失败、正常走完）
/// 都要填同一批字段，而它们分处函数前中后三段。散着填必然漏一条——漏掉的
/// 那条在 UI 上表现为「来源未知」，用户看到的是一个不敢装的包。
fn fill_source_info(
    report: &mut sandbox::PrecheckReport,
    spec_str: &str,
    mode: &str,
    family: &str,
    target_instance: &str,
) {
    use crate::shell::instance;
    // 解析失败不阻断预检：取源阶段本来就会再解析一次并给出真正的错误。
    // 这里失败就把来源留空，让 UI 显示「来源未知」——**不编一个假来源**。
    if let Ok(spec) = plugins::center::parse_spec(spec_str) {
        report.source_kind = spec.origin.clone();
        // 只给短名称（npm 包名 / `owner/repo`），不给完整 URL——后者可能
        // 带凭据（`https://user:token@…`），而报告会进运行记录。
        report.source_label = if let Some(repo) = &spec.repo_url {
            repo.rsplit('/').next().unwrap_or(repo.as_str()).to_string()
        } else if spec.origin == "git" {
            // 私有 git URL 的 repo_url 为空，先脱敏再取短名；
            // 没有路径的 URL 其 spec.name 仍可能带 userinfo。
            let redacted = strip_url_credentials(&spec.source);
            redacted.rsplit('/').next().unwrap_or(&redacted).to_string()
        } else {
            spec.source.clone()
        };
        report.pin = spec.pin.clone().unwrap_or_default();
    }
    // 第二阶段要用的来源契约，**与上面三个展示字段分开**：`source_label` 是
    // 给用户看的短名，装不回去；`apply_spec` 是给机器用的、能原样装回去的
    // spec。两者混用就是 R2-P1-01 那个 bug 的根（拿 `plugin_id` 当 spec）。
    report.apply_spec = strip_url_credentials(spec_str);
    report.materialize = mode.to_string();
    report.target_instance = target_instance.to_string();
    let (default_family, default_instance) = instance::resolve_default();
    report.affects_default_instance =
        family == default_family && target_instance == default_instance;
}

/// 从可能带凭据的安装来源里摘掉 URL 的 userinfo：
/// `https://user:token@github.com/o/r.git` → `https://github.com/o/r.git`。
///
/// 报告要进运行记录，而运行记录有条「不含凭据」的纪律；而 `apply_spec` 又
/// 必须能原样装回去——私有的 Git 源正是靠 URL 里的 token 认证的。于是只能
/// 摘掉凭据、保留其余部分，并把「这份来源现在没带认证」这件事交给上层照实
/// 说（装不上会拿到 401，而不是拿到一个假的「认证失败」结论）。
///
/// **只在有 `://` 的部分动手**：npm 的作用域包 `@scope/pkg` 里的 `@` 不是
/// userinfo，少了这个判据会把包名砍成 `pkg`，装上另一个东西。
fn strip_url_credentials(spec: &str) -> String {
    let Some(scheme_end) = spec.find("://") else {
        return spec.to_string();
    };
    let (scheme, rest) = spec.split_at(scheme_end + "://".len());
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let (authority, path) = rest.split_at(authority_end);
    if !authority.contains('@') {
        return spec.to_string();
    }
    // 多个 `@` 时取最后一个：密码本身允许含 `@`，真正的分隔符是它前面那个。
    let host = authority.rsplit('@').next().unwrap_or(authority);
    format!("{scheme}{host}{path}")
}

/// 填充分阶段结果（OPT-07）。
///
/// 取源 / 构建 / 规范 / 接线四步共用同一次生产安装事务，因此「安装已执行」
/// 时它们一起标为通过，具体到哪一步失败仍以错误文本为准，不在报告里伪造
/// 更细的归因；构建阶段按来源区分 npm（无 prepare）与 git（以当前用户
/// 权限跑依赖安装 / prepare）。未执行的阶段明确写 not_run，不画成通过。
#[allow(clippy::too_many_arguments)]
fn fill_stages(
    report: &mut sandbox::PrecheckReport,
    spec_str: &str,
    sandbox_status: &str,
    sandbox_detail: &str,
    install_executed: bool,
    install_reason: &str,
    boot_status: &str,
    boot_detail: &str,
) {
    use sandbox::stage_status;
    let git = plugins::center::parse_spec(spec_str)
        .map(|spec| spec.origin == "git")
        .unwrap_or(false);
    report.stages.push(sandbox::PrecheckStage::new(
        "sandbox",
        "准备临时环境",
        sandbox_status,
        sandbox_detail,
    ));
    for (id, label) in [
        ("source", "下载与校验"),
        ("build", "依赖与构建"),
        ("spec", "格式校验"),
        ("wiring", "配置加载"),
    ] {
        let (status, detail) = if !install_executed {
            (stage_status::NOT_RUN, install_reason)
        } else {
            match id {
                "build" if git => (
                    stage_status::PASSED,
                    "Git 来源已执行依赖安装与构建脚本（以当前用户权限运行）",
                ),
                "build" => (stage_status::SKIPPED, "npm 插件无需额外构建"),
                "source" => (stage_status::PASSED, "已完成下载与文件校验"),
                "spec" => (stage_status::PASSED, "已完成插件格式校验"),
                _ => (stage_status::PASSED, "已在临时环境中加载插件配置"),
            }
        };
        report
            .stages
            .push(sandbox::PrecheckStage::new(id, label, status, detail));
    }
    report.stages.push(sandbox::PrecheckStage::new(
        "boot",
        "启动测试",
        boot_status,
        boot_detail,
    ));
    report.stages.push(sandbox::PrecheckStage::new(
        "plan",
        "锁定安装包",
        stage_status::NOT_RUN,
        "尚未生成安装记录",
    ));
}

fn set_plan_stage(report: &mut sandbox::PrecheckReport, status: &str, detail: &str) {
    if let Some(stage) = report.stages.iter_mut().find(|stage| stage.id == "plan") {
        stage.status = status.to_string();
        stage.detail = detail.to_string();
    }
}

/// 预检失败的收尾：把保留下来的证据路径同时挂进**报告**与**运行记录**，
/// 然后收尾并把运行 id 与验证时刻写回报告。
///
/// 这三件事过去散在两个失败分支里各写一遍，而基线那条**漏了前两件**（审查
/// R2-P1-03）：路径只进了 shell event，于是 `OperationDiagnosis.vue` 的证据卡
/// 判不到它、最需要线索的那次失败反而在页面上点不开日志。抽成一个助手不是为了
/// 少写几行，是为了让「漏挂证据」变成一个**写不出来**的错误——两条分支现在
/// 只能通过这个出口返回。
fn finish_with_evidence(
    recorder: &mut crate::diagnostics::run::Recorder,
    report: &mut sandbox::PrecheckReport,
    status: &str,
    cause: &str,
    summary: &str,
) {
    use crate::diagnostics::run;
    let evidence = run::RunEvidence {
        kernel_log: None,
        incident_id: None,
        sandbox_log: report.evidence_path.clone().into(),
    };
    let _ = recorder.finish(status, cause, summary, Some(&evidence));
    report.run_id = recorder.id().to_string();
    report.verified_at_ms = crate::shell::process::epoch_millis();
}

/// 插件安装预检：在一个一次性沙盒实例里**真的装一次、真的起一次**内核，
/// 通过了才把包物化到目标实例。
#[allow(clippy::too_many_arguments)]
pub fn plugin_install(
    family: &str,
    target_instance: &str,
    data_dir: &Path,
    settings: &settings::Settings,
    pnpm_exe: &Path,
    node_path: &Path,
    node_version: &str,
    spec_str: &str,
    mode: &str,
    on_progress: &mut dyn FnMut(&str),
) -> Result<sandbox::PrecheckReport, AppError> {
    use crate::diagnostics::run;
    use crate::plugins::sandbox::Verdict;
    let mut redact_progress = |message: &str| on_progress(&strip_url_credentials(message));
    let on_progress: &mut dyn FnMut(&str) = &mut redact_progress;
    let _store_guard = plugins::center::lock_store();
    let started = Instant::now();

    // 目标实例的**内核还在跑**时拒绝预检（设计 §6.2）。判据按实例 pid 文件
    // 而不是「本壳工作台在不在跑」：用户自建实例有意留在两份注册表里，
    // 另一个壳正跑着它时本壳的判据会说「没在跑」，于是预检会把插件装进
    // 一个正在被使用的实例——而预检末尾的 commit 会**改接线**，那等于在
    // 用户正工作的时候动它的依赖。
    if let Some(record) = crate::shell::instance::instance_kernel_running(family, target_instance) {
        // 复用 instance.rs 那份文案：同一句话写两遍，迟早有一处漏掉
        // 「先关闭再试」这半句——而那半句正是用户下一步要做的事。
        return Err(AppError::Io(
            crate::shell::instance::instance_kernel_running_message(
                &record,
                target_instance,
                "做兼容性预检",
            ),
        ));
    }

    let version = crate::kernel::lifecycle::read_active(data_dir).ok_or_else(|| {
        AppError::Kernel(
            "本机还没有启用任何内核版本，无法为插件做兼容性预检。请先到「内核版本」页安装并启用一个版本"
                .into(),
        )
    })?;
    // 与 `kernel::start_instance` 完全同一套解析：优先适配器声明的新位置，
    // 落回 legacy `kernels/<version>/`。预检必须跑的是**生产同款**内核。
    let install_root = crate::kernel::kernel_adapter::lookup(family)
        .and_then(|adapter| adapter.resolve_install_dir(&version))
        .unwrap_or_else(|| crate::kernel::lifecycle::kernel_dir(data_dir, &version));

    // 运行记录在**读完内核版本之后**才开：预检跑的是这个版本的沙盒内核，
    // 版本都读不到时根本没有一次可追溯的「预检」——那次只是一次安装。
    let mut recorder = run::Recorder::begin(
        family,
        target_instance,
        run::kind::PLUGIN_PRECHECK,
        &version,
        &settings.profile,
        Default::default(),
    );
    precheck_stage!(
        on_progress,
        &mut recorder,
        run::stage::SANDBOX_CREATE,
        run::status::RUNNING,
        "正在创建一次性沙盒环境"
    );
    let mut sandbox = match sandbox::Sandbox::create(
        family,
        &version,
        &settings.profile,
        &sandbox::used_ports(family),
        on_progress,
    ) {
        Ok(sandbox) => sandbox,
        Err(reason) => {
            // 沙盒自己都建不起来：无从判断候选包好坏。
            // **不安装**（两阶段契约，2026-10-06 用户拍板）：沙盒都建不起来时
            // 没有任何证据支持安装，替他装上就是把「没验过」说成「验过没问题」。
            // 这里如实返回 inconclusive，应用按钮据此禁用。
            let mut report = sandbox::PrecheckReport::new(
                "",
                &strip_url_credentials(spec_str),
                Verdict::Inconclusive,
            );
            fill_source_info(&mut report, spec_str, mode, family, target_instance);
            fill_stages(
                &mut report,
                spec_str,
                sandbox::stage_status::FAILED,
                &format!("一次性沙盒实例创建失败：{reason}"),
                false,
                "兼容性预检环境不可用，未安装候选",
                sandbox::stage_status::NOT_RUN,
                "未启动内核",
            );
            report.summary = format!("兼容性预检环境不可用，没有安装任何东西：{reason}");
            report.hint = "这条提示说明兼容性预检环境本身不可用，与插件质量无关。可以在插件页关闭兼容性预检后直接安装，或查看日志确认沙盒为何起不来。"
                .into();
            report.duration_ms = started.elapsed().as_millis() as u64;
            // 归因 `environment`：沙盒起不来与候选插件无关，写成 plugin
            // 会让用户去处置一个无辜的包。
            precheck_stage!(
                on_progress,
                &mut recorder,
                run::stage::SANDBOX_CREATE,
                run::status::FAILURE,
                &format!("兼容性预检环境不可用：{reason}")
            );
            let _ = recorder.finish(
                run::status::INCONCLUSIVE,
                run::cause::ENVIRONMENT,
                &format!("兼容性预检环境不可用，未安装任何插件：{reason}"),
                None,
            );
            report.run_id = recorder.id().to_string();
            report.verified_at_ms = crate::shell::process::epoch_millis();
            return Ok(report);
        }
    };
    // 沙盒起来了就**当场**记终态。成功路径原先不发，于是「1. 创建沙盒环境」
    // 永远停在进行中，而摘要已经写了「已完成」——同一次运行自己跟自己打架。
    precheck_stage!(
        on_progress,
        &mut recorder,
        run::stage::SANDBOX_CREATE,
        run::status::SUCCESS,
        "一次性沙盒环境已就绪"
    );

    on_progress("正在建立环境基线：不装任何插件启动一次内核");
    precheck_stage!(
        on_progress,
        &mut recorder,
        run::stage::BASELINE,
        run::status::RUNNING,
        "正在建立环境基线（不装任何插件）"
    );
    let baseline = probe_boot(&mut sandbox, &install_root, node_path, on_progress);
    if !baseline.ready {
        let mut report = sandbox::PrecheckReport::new(
            "",
            &strip_url_credentials(spec_str),
            Verdict::Inconclusive,
        );
        report.summary = format!(
            "基础环境启动失败，无法继续检查（{}），未安装任何插件",
            baseline.detail
        );
        // 报告里的证据会原样渲染进对话框的 <pre>，而内核启动那行带
        // `?token=`——它是当前进程的入口凭据。落盘那份日志不受影响（那是用户
        // 自己的机器），**进报告的这几行要过一遍脱敏**：`run.rs` 的纪律是
        // 「记录不含凭据」，这条报告也是会落进运行记录的东西。
        report.evidence = crate::diagnostics::run::sanitize(&baseline.log);
        // 沙盒目录随 `Drop` 一起删掉，所以此刻就把内核日志另存一份。
        // 2026-10-06 这次基线失败之所以查了半天，是因为这条路径**根本没有**
        // 取证：报告里的 `evidence` 是一段空字符串（日志本身也是空的——内核
        // 静默退出），沙盒目录又被删干净，磁盘上什么都不剩。fail 路径留了
        // 取证、基线路径没留，等于「最需要线索的那次没线索」。
        if let Some(path) = sandbox::preserve_evidence(data_dir, &sandbox, "baseline") {
            // 路径要**三处**都拿到（审查 R2-P1-03）：报告给对话框的「查看日志」，
            // 运行记录给诊断页的证据卡，shell event 给托盘旁的排查线索。
            // 过去只给了第三处，于是最需要线索的那次失败反而在页面上点不开
            // 日志——用户看到「请查看下方日志」，而下方没有任何日志入口。
            report.evidence_path = path.to_string_lossy().into_owned();
            crate::shell::shell_events::record(
                "precheck",
                &format!("环境基线未能启动，内核日志已存至 {}", path.display()),
            );
        }
        report.hint = "不安装插件时临时工作台也无法启动，说明问题出在当前运行环境而非该插件。请展开启动日志排查内核版本、Node.js 或端口问题，或在插件页切换为「直装」。"
            .into();
        precheck_stage!(
            on_progress,
            &mut recorder,
            run::stage::BASELINE,
            run::status::FAILURE,
            &format!("环境基线未能启动：{}", baseline.detail)
        );
        // **候选插件不背这口锅**：基线就没起来时，任何归因到插件的结论都
        // 没有事实基础。判 inconclusive 而不是 fail 是这一层存在的意义。
        finish_with_evidence(
            &mut recorder,
            &mut report,
            run::status::INCONCLUSIVE,
            run::cause::ENVIRONMENT,
            &format!("环境基线没能起来，无法判断候选插件：{}", baseline.detail),
        );
        // 同样**不装**（两阶段契约）：基线都没起来时这个候选包根本没被测过，
        // 装上去等于把「没验过」说成「验过没问题」。
        fill_source_info(&mut report, spec_str, mode, family, target_instance);
        fill_stages(
            &mut report,
            spec_str,
            sandbox::stage_status::PASSED,
            "一次性沙盒实例已就绪",
            false,
            "环境基线未通过，未安装候选",
            sandbox::stage_status::FAILED,
            &format!("环境基线未能启动：{}", baseline.detail),
        );
        report.duration_ms = started.elapsed().as_millis() as u64;
        return Ok(report);
    }

    precheck_stage!(
        on_progress,
        &mut recorder,
        run::stage::BASELINE,
        run::status::SUCCESS,
        &format!("环境基线正常：{}", baseline.detail)
    );
    precheck_stage!(
        on_progress,
        &mut recorder,
        run::stage::INSTALL_CANDIDATE,
        run::status::RUNNING,
        "正在把候选插件装入沙盒"
    );
    // 取源 + 装进沙盒：走的就是生产安装路径本身，只是目标实例换成了沙盒。
    // 所有普通出口统一检查还原结果；panic 时仍由守卫兜底。
    let restore = StoreRestore {
        snapshot: Some(StoreSnapshot::capture(data_dir).map_err(|e| {
            AppError::Plugin(format!(
                "无法完整读取插件库快照 {}（{e}）；检查该目录权限后重试",
                plugins::center::store_dir(data_dir).display()
            ))
        })?),
        data_dir,
    };
    let result = (|| {
        let mut prepared = plugins::prepared::Draft::new().map_err(AppError::Plugin)?;
        let profile_artifact = prepared.path.join("profile");
        // 沙盒安装按目标实例的用户依赖与锁文件准备完整运行树。
        let target_profile =
            crate::shell::paths::instance_profile_dir(family, target_instance, &settings.profile);
        let profile_fingerprint = plugins::prepared::profile_fingerprint(
            data_dir,
            family,
            target_instance,
            &settings.profile,
        )
        .map_err(AppError::Plugin)?;
        let sandbox_profile = crate::shell::paths::instance_profile_dir(
            family,
            sandbox.instance_id(),
            &settings.profile,
        );
        for name in [
            "package.json",
            "pnpm-workspace.yaml",
            "pnpm-lock.yaml",
            ".npmrc",
        ] {
            match std::fs::read(target_profile.join(name)) {
                Ok(bytes) => crate::shell::atomic_write::atomic_write_private(
                    &sandbox_profile.join(name),
                    &bytes,
                )
                .map_err(|e| AppError::Io(e.to_string()))?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(AppError::Io(format!("读取目标运行配置失败：{error}"))),
            }
        }
        let item = match plugins::center::install_for_precheck(
            family,
            sandbox.instance_id(),
            data_dir,
            settings,
            pnpm_exe,
            spec_str,
            mode,
            on_progress,
        ) {
            Ok(item) => item,
            Err(error) => {
                // `install_for_instance` 在写完 store 行之后的任何一步失败都会留下
                // 一个已记账的插件。预检必须把它撤掉，否则「预检失败」反而让面板
                // 多出一行用户没要求的东西——中央库的还原由上面那个守卫在离开作用域时兜住。
                let error_text = strip_url_credentials(&error.to_string());
                precheck_stage!(
                    on_progress,
                    &mut recorder,
                    run::stage::INSTALL_CANDIDATE,
                    run::status::FAILURE,
                    &format!("候选插件未能装入沙盒：{error_text}")
                );
                let _ = recorder.finish(
                    run::status::FAILURE,
                    run::cause::UNKNOWN,
                    &format!("候选插件安装失败：{error_text}"),
                    None,
                );
                return Err(AppError::Plugin(error_text));
            }
        };

        // 在启动前冻结并验证可搬迁性；启动结束后再次比对，不能事后改写依赖。
        prepared
            .capture(
                &plugins::center::store_dir(data_dir).join(&item.id),
                &install_root,
            )
            .map_err(AppError::Plugin)?;
        precheck_stage!(
            on_progress,
            &mut recorder,
            run::stage::INSTALL_CANDIDATE,
            run::status::SUCCESS,
            &format!("候选插件 {} 已装入沙盒", item.name)
        );
        on_progress(&format!("正在验证插件 {} 能否带起内核", item.name));
        precheck_stage!(
            on_progress,
            &mut recorder,
            run::stage::PROBE_CANDIDATE,
            run::status::RUNNING,
            &format!("正在启动沙盒内核并探测 {}", item.name)
        );
        let candidate = probe_boot(&mut sandbox, &install_root, node_path, on_progress);

        let mut report = sandbox::PrecheckReport::new(&item.id, &item.name, Verdict::Pass);
        // 正常路径也要填来源：它只走到最后一步就 commit，漏填的话用户在诊断页
        // 看到的仍是「来源未知」——而那正是最需要说清来源的一条路径。
        fill_source_info(&mut report, spec_str, mode, family, target_instance);
        report.warnings = sandbox::scan_log_markers(&candidate.log)
            .into_iter()
            .map(|warning| strip_url_credentials(&warning))
            .collect();
        let boot_status = if candidate.ready {
            sandbox::stage_status::PASSED
        } else {
            sandbox::stage_status::FAILED
        };
        fill_stages(
            &mut report,
            spec_str,
            sandbox::stage_status::PASSED,
            "一次性沙盒实例已就绪",
            true,
            "",
            boot_status,
            &candidate.detail,
        );
        report.duration_ms = started.elapsed().as_millis() as u64;

        if !candidate.ready {
            // 基线正常、装了候选包就挂 —— 这才是可归因的失败。中央库由 `restore`
            // 守卫在返回时还原。
            report.verdict = Verdict::Fail.as_str().to_string();
            report.summary = format!(
                "兼容性预检未通过：装上 {} 之后内核起不来（{}）。",
                item.name, candidate.detail
            );
            report.evidence = crate::diagnostics::run::sanitize(&candidate.log);
            if let Some(path) = sandbox::preserve_evidence(data_dir, &sandbox, &item.id) {
                report.evidence_path = path.to_string_lossy().into_owned();
            }
            report.hint = "这说明该插件与当前内核版本不兼容。可以换一个版本重试，或向作者反馈；确认无问题也可以直接关闭兼容性预检后安装。"
            .into();
            precheck_stage!(
                on_progress,
                &mut recorder,
                run::stage::PROBE_CANDIDATE,
                run::status::FAILURE,
                &format!("装上 {} 之后内核起不来：{}", item.name, candidate.detail)
            );
            precheck_stage!(
                on_progress,
                &mut recorder,
                run::stage::REPORT,
                run::status::RUNNING,
                "正在生成兼容性预检报告"
            );
            let evidence = run::RunEvidence {
                kernel_log: None,
                incident_id: None,
                sandbox_log: report.evidence_path.clone().into(),
            };
            let _ = recorder.finish(
                run::status::FAILURE,
                run::cause::PLUGIN,
                &report.summary,
                Some(&evidence),
            );
            report.run_id = recorder.id().to_string();
            report.verified_at_ms = crate::shell::process::epoch_millis();
            return Ok(report);
        }
        precheck_stage!(
            on_progress,
            &mut recorder,
            run::stage::PROBE_CANDIDATE,
            run::status::SUCCESS,
            &format!("候选插件通过启动验证：{}", candidate.detail)
        );
        // **到此为止，什么都没装**（两阶段契约，2026-10-06 用户拍板）：预检只负责
        // 取证，改接线是用户点「应用变更」之后的事。真实实例的 extensions/ 与
        // wiring.json 在这一刻仍然与点「安装」之前逐字节相同。
        on_progress("兼容性检查通过，等待确认是否安装");
        report.summary = format!(
            "兼容性检查通过：{} 已在临时环境中成功启动。当前尚未安装，请点击下方按钮确认。",
            item.name
        );
        if report.warnings.is_empty() {
            report.hint = "点击「确认安装」正式安装，安装前会自动保存可回退的环境备份。检查仅覆盖启动阶段，不包含打开工作台后的页面异常。".into();
        } else {
            report.hint = "兼容性检查通过，但启动日志中存在告警（见上）。你可以选择放弃安装；若继续安装，首次打开工作台时请留意是否异常。".into();
        }
        precheck_stage!(
            on_progress,
            &mut recorder,
            run::stage::REPORT,
            run::status::SUCCESS,
            "兼容性预检通过，等待确认应用"
        );
        // 「通过但有告警」必须记成 warning 而不是 success：诊断页据此显示
        // 不同标题，压成普通通过就等于把告警藏起来了。
        let final_status = if report.warnings.is_empty() {
            run::status::SUCCESS
        } else {
            run::status::WARNING
        };
        let _ = recorder.finish(final_status, run::cause::UNKNOWN, &report.summary, None);
        report.run_id = recorder.id().to_string();
        report.verified_at_ms = crate::shell::process::epoch_millis();
        // OPT-06：把「验过的到底是哪一份产物」固化成不可变计划。生成失败时预检
        // 结论仍然有效，但没有可应用的计划——应用按钮必须因此不可用，不能退回
        // 按原始 spec 重新解析（那正是预检与应用可能装到两份东西的根源）。
        let plan = plugins::prepared::capture_profile(
            &sandbox_profile,
            &crate::shell::paths::instance_extensions_plugins_dir(family, sandbox.instance_id()),
            &plugins::center::store_dir(data_dir),
            &install_root,
            &profile_artifact,
        )
        .map_err(|e| format!("无法保存已验证的运行依赖：{e}"))
        .and_then(|()| {
            build_install_plan(
                family,
                target_instance,
                data_dir,
                settings,
                node_version,
                spec_str,
                mode,
                &version,
                &item,
                &report,
                &profile_artifact,
                profile_fingerprint,
            )
        })
        .and_then(|plan| {
            prepared.publish(&plan, &item)?;
            Ok(plan)
        });
        match plan {
            Ok(mut plan) => {
                let short_digest = plan.content_digest.chars().take(12).collect::<String>();
                set_plan_stage(
                    &mut report,
                    sandbox::stage_status::PASSED,
                    &format!(
                        "已锁定版本 {}（校验码 {}…）",
                        strip_url_credentials(&plan.pinned_spec),
                        short_digest
                    ),
                );
                // 报告会进运行记录/事故记录；磁盘上的计划保留真实凭据供应用核对。
                plan.pinned_spec = strip_url_credentials(&plan.pinned_spec);
                report.plan = Some(plan);
            }
            Err(reason) => {
                let reason = strip_url_credentials(&reason);
                set_plan_stage(
                    &mut report,
                    sandbox::stage_status::FAILED,
                    &format!("未能生成安装计划：{reason}"),
                );
                report
                    .warnings
                    .push(format!("未能生成可应用的安装计划：{reason}"));
                report.hint.push_str(
                " 本次兼容性预检没有生成可应用的计划（无法证明应用时仍会装上同一份产物），请重新预检。",
            );
            }
        }
        Ok(report)
    })();
    restore.finish(result, &mut recorder, on_progress)
}

/// 从预检结果生成不可变安装计划（OPT-06）。
///
/// 固定来源取「实际装进沙盒的那一份」：npm 用解析出的精确版本，git 用完整
/// commit（读沙盒中央库树的 HEAD；不能拿分支名或短 hash）。摘要覆盖插件树
/// 含依赖，应用阶段重新计算后比对。
#[allow(clippy::too_many_arguments)]
fn build_install_plan(
    family: &str,
    target_instance: &str,
    data_dir: &Path,
    settings: &settings::Settings,
    node_version: &str,
    spec_str: &str,
    mode: &str,
    kernel_version: &str,
    item: &plugins::center::StoreItem,
    report: &sandbox::PrecheckReport,
    profile_artifact: &Path,
    profile_fingerprint: String,
) -> Result<crate::plugins::install_plan::InstallPlan, String> {
    let spec = plugins::center::parse_spec(spec_str).map_err(|e| e.to_string())?;
    let store_root = plugins::center::store_dir(data_dir).join(&item.id);
    let resolved_commit = if spec.origin == "git" {
        crate::plugins::install_plan::git_head_commit(&store_root)
    } else {
        String::new()
    };
    let pinned_spec = crate::plugins::install_plan::build_pinned_spec(
        &spec,
        &item.installed_version,
        &resolved_commit,
    )?;
    let content_digest = crate::plugins::install_plan::tree_digest(&store_root)?;
    let now = crate::shell::process::epoch_millis();
    Ok(crate::plugins::install_plan::InstallPlan {
        schema_version: crate::plugins::install_plan::SCHEMA_VERSION,
        plan_id: String::new(),
        spec: strip_url_credentials(spec_str),
        pinned_spec,
        source_kind: spec.origin.clone(),
        requested_pin: spec.pin.clone().unwrap_or_default(),
        resolved_version: item.installed_version.clone(),
        resolved_commit,
        integrity: report.integrity.clone(),
        content_digest,
        artifact_item_digest: crate::plugins::install_plan::hex_sha256(
            &serde_json::to_vec(item).map_err(|e| e.to_string())?,
        ),
        profile_artifact_digest: crate::plugins::install_plan::full_tree_digest(profile_artifact)?,
        profile_fingerprint,
        kernel_fingerprint: plugins::prepared::kernel_fingerprint(data_dir, kernel_version)?,
        kernel_version: kernel_version.to_string(),
        family: family.to_string(),
        target_instance: target_instance.to_string(),
        profile: settings.profile.clone(),
        port: settings.port,
        materialize: if mode == "copy" { "copy" } else { "link" }.to_string(),
        platform: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        node_version: node_version.to_string(),
        created_at_ms: now,
        expires_at_ms: now + crate::plugins::install_plan::TTL_MS,
        evidence_run_id: report.run_id.clone(),
    }
    .finalize())
}

/// 应用阶段装完后的产物校验：内容摘要 + 来源身份 / 版本 / commit。
///
/// 内容摘要不再覆盖 `.dsh-source.json`（`fetchedAt` 每次都变）与构建日志
/// （FIX-01），所以来源身份必须在这里单独核对，不能因为摘要稳定就丢掉来源
/// 校验。任何一项不符都返回可操作原因，发布事务统一恢复应用前状态。
///
/// `digest` 由调用方注入（生产传 [`crate::plugins::install_plan::tree_digest`]），
/// 单测可以由此模拟「摘要遍历中途文件消失」这类故障面。
pub(crate) fn verify_applied_artifact(
    plan: &crate::plugins::install_plan::InstallPlan,
    item: &plugins::center::StoreItem,
    installed_root: &Path,
    digest: impl FnOnce(&Path) -> Result<String, String>,
) -> Result<(), String> {
    let actual_digest =
        digest(installed_root).map_err(|e| format!("安装后计算产物摘要失败：{e}"))?;
    if actual_digest != plan.content_digest {
        return Err("兼容性预检产物摘要与应用时解析到的产物不一致，已拒绝应用".to_string());
    }
    let expected = plugins::center::parse_spec(&plan.pinned_spec).map_err(|e| {
        format!(
            "预检计划里的固定来源无法解析：{}",
            strip_url_credentials(&e.to_string())
        )
    })?;
    let marker = crate::pkg::fetch::read_source_marker(installed_root)?;
    // 复用预检时的来源标记版本；git HEAD 在下方另按完整 commit 校验。
    let expected_version = plan.resolved_version.as_str();
    if marker.id != item.id
        || marker.origin != expected.origin
        || marker.source != expected.source
        || marker.version != expected_version
    {
        let expected_source = strip_url_credentials(&expected.source);
        let marker_source = strip_url_credentials(&marker.source);
        return Err(format!(
            "安装后的来源身份与兼容性预检计划不一致（计划 {}/{}@{}，实际 {}/{}@{}），已拒绝应用",
            plan.source_kind,
            expected_source,
            expected_version,
            marker.origin,
            marker_source,
            marker.version
        ));
    }
    if plan.source_kind == "git" && !plan.resolved_commit.is_empty() {
        let head = crate::plugins::install_plan::git_head_commit(installed_root);
        if head != plan.resolved_commit {
            return Err(format!(
                "安装后的 commit 与兼容性预检计划不一致（计划 {}，实际 {}），已拒绝应用",
                plan.resolved_commit,
                if head.is_empty() {
                    "无法读取"
                } else {
                    head.as_str()
                }
            ));
        }
    }
    Ok(())
}

/// 用户确认后把插件应用到目标实例（两阶段契约的第二阶段）。
///
/// 消费预检冻结的本地物料，由中央库发布事务完成安装及离线接线。
/// 应用前校验计划与目标环境；不重复取源、构建或启动预检。
#[allow(clippy::too_many_arguments)]
pub fn plugin_apply(
    family: &str,
    target_instance: &str,
    data_dir: &Path,
    settings: &settings::Settings,
    spec_str: &str,
    mode: &str,
    plan_id: Option<&str>,
    node_version: &str,
    verified_at_ms: u64,
    on_progress: &mut dyn FnMut(&str),
) -> Result<sandbox::PrecheckReport, AppError> {
    let _store_guard = plugins::center::lock_store();
    // 守卫与预检同一条：目标实例的内核还在跑时改接线，等于在用户正工作的
    // 时候动它的依赖。**这一步不能只在 UI 置灰**。
    if let Some(record) = crate::shell::instance::instance_kernel_running(family, target_instance) {
        return Err(AppError::Io(
            crate::shell::instance::instance_kernel_running_message(
                &record,
                target_instance,
                "安装插件",
            ),
        ));
    }

    // OPT-06：应用只消费预检产出的不可变计划。计划缺失 / 过期 / 环境变化时
    // 拒绝应用并要求重新预检——按原始 spec 重新解析就是「验的是 A、装的是 B」
    // 的老问题，不能在这里降级成普通安装。
    let plan_id = plan_id
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| AppError::Plugin("本次未生成可用的安装记录，请重新检查后再安装".into()))?;
    let mut plan = crate::plugins::install_plan::load(plan_id).ok_or_else(|| {
        AppError::Plugin("检查记录已过期或缓存已清理（超过 30 分钟），请重新检查后再安装".into())
    })?;
    if plan.spec != strip_url_credentials(spec_str) {
        return Err(AppError::Plugin(
            "要安装的来源与检查记录不一致，请重新检查".into(),
        ));
    }
    plan.validate_for(
        family,
        target_instance,
        data_dir,
        settings,
        mode,
        node_version,
    )
    .map_err(AppError::Plugin)?;
    let pinned_spec = strip_url_credentials(plan.pinned_spec().map_err(AppError::Plugin)?);
    on_progress(&format!("正在按兼容性预检计划安装固定来源 {pinned_spec}"));

    // 快照在**任何写入之前**（设计 §6.6）。打不出来不阻断应用：用户等的是
    // 「装上」，而快照是兜底不是前提——挡住了就是用一个可选的保险换一个
    // 硬失败。但 id 要交回报告，让界面能显示「没有回退点」而不是假装有。
    let mut snapshot_id = String::new();
    match crate::diagnostics::snapshot::record(
        data_dir,
        family,
        target_instance,
        &settings.profile,
        settings.port,
        crate::diagnostics::snapshot::reason::PRE_CHANGE,
    ) {
        Ok(Some(snapshot)) => {
            snapshot_id = snapshot.id;
            on_progress(&format!("已保存变更前备份（编号 {snapshot_id}）"));
        }
        Ok(None) => {}
        Err(error) => {
            eprintln!("dsh-xlink: 应用前未能打 pre-change 快照：{error}");
            on_progress(&format!(
                "注意：未能保存变更前备份（{error}），安装后将无法一键恢复"
            ));
        }
    }

    on_progress("正在安装已验证的本地缓存文件（无需重新下载）");
    let item = plugins::center::install_prepared_for_instance(
        family,
        target_instance,
        data_dir,
        settings,
        &plan,
        on_progress,
    )
    .map_err(|error| {
        crate::shell::shell_events::record(
            "plugin-precheck-apply",
            &format!(
                "应用预检插件 {} 失败：{}",
                strip_url_credentials(&plan.pinned_spec),
                strip_url_credentials(&error.to_string())
            ),
        );
        error
    })?;
    crate::plugins::install_plan::forget(plan_id);

    let mut report = sandbox::PrecheckReport::new(&item.id, &item.name, sandbox::Verdict::Pass);
    report.installed = true;
    report.pre_change_snapshot_id = snapshot_id;
    fill_source_info(&mut report, spec_str, mode, family, target_instance);
    report.summary = if report.pre_change_snapshot_id.is_empty() {
        format!("已安装 {}（本次未能保存变更前备份）", item.name)
    } else {
        format!(
            "已安装 {}。安装前配置已备份（编号 {}），如需回退可在「环境备份」中恢复。",
            item.name, report.pre_change_snapshot_id
        )
    };
    // 说明这次不是「随便重装一遍」：来源由预检计划固定，装完还核对了摘要。
    let verified_at = if plan.created_at_ms > 0 {
        plan.created_at_ms
    } else {
        verified_at_ms
    };
    let ago_secs = crate::shell::process::epoch_millis().saturating_sub(verified_at) / 1000;
    report.hint = format!(
        "本次直接安装了刚才验证通过的缓存文件（{}，生成于 {ago_secs} 秒前），已核对文件完整性。",
        strip_url_credentials(&plan.pinned_spec)
    );
    // 报告会被持久化到事故记录；真实凭据只留在应用前已消费的磁盘计划里。
    plan.pinned_spec = strip_url_credentials(&plan.pinned_spec);
    report.plan = Some(plan);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::scoped_xlink_home;
    use std::fs;

    /// 来源信息必须在**每一条**返回路径上填满。
    ///
    /// 漏填的那条在 UI 上表现为「来源未知」——而漏掉的恰恰可能是**没跑成**
    /// 的那几条（沙盒建不起来、基线没起来）：用户是在「预检没做」的情况下看着
    /// 一个 inconclusive 的，那时他最需要知道原本要装的是哪个地址的什么版本。
    #[test]
    fn source_info_is_filled_for_every_npm_spec() {
        let home = std::env::temp_dir().join(format!(
            "dsh-src-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _guard = scoped_xlink_home(&home);
        fs::create_dir_all(&home).expect("home");

        let mut report = sandbox::PrecheckReport::new("id", "name", sandbox::Verdict::Inconclusive);
        fill_source_info(
            &mut report,
            "npm install @scope/pkg@1.2.3",
            "link",
            "dsh",
            "default",
        );
        assert_eq!(report.source_kind, "npm", "取源类型要能区分 npm / github");
        assert_eq!(report.source_label, "@scope/pkg");
        assert_eq!(
            report.pin, "1.2.3",
            "版本钉必须带出来：同一个包名不同版本是两份东西"
        );
        assert_eq!(report.materialize, "link");
        assert_eq!(report.target_instance, "default");
        // 解析失败不编造来源：宁可显示「来源未知」，也不能让用户以为装的是
        // 官方包。
        let mut bad = sandbox::PrecheckReport::new("id", "name", sandbox::Verdict::Fail);
        fill_source_info(
            &mut bad,
            "这不是一个合法的安装请求",
            "copy",
            "dsh",
            "default",
        );
        assert_eq!(bad.source_label, "", "解析失败时来源必须留空而不是编一个");

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn stages_distinguish_passed_from_not_run() {
        use crate::plugins::sandbox::stage_status;
        fn status_of(report: &sandbox::PrecheckReport, id: &str) -> String {
            report
                .stages
                .iter()
                .find(|stage| stage.id == id)
                .map(|stage| stage.status.clone())
                .unwrap_or_default()
        }
        let mut report = sandbox::PrecheckReport::new("id", "name", sandbox::Verdict::Pass);
        fill_stages(
            &mut report,
            "owner/repo",
            stage_status::PASSED,
            "一次性沙盒实例已就绪",
            true,
            "",
            stage_status::PASSED,
            "内核应答 HTTP 200",
        );
        assert_eq!(report.stages.len(), 7, "六个阶段 + 计划占位");
        assert_eq!(status_of(&report, "sandbox"), stage_status::PASSED);
        assert_eq!(status_of(&report, "source"), stage_status::PASSED);
        assert_eq!(
            status_of(&report, "build"),
            stage_status::PASSED,
            "git 来源会跑 prepare"
        );
        assert_eq!(status_of(&report, "spec"), stage_status::PASSED);
        assert_eq!(status_of(&report, "wiring"), stage_status::PASSED);
        assert_eq!(status_of(&report, "boot"), stage_status::PASSED);
        assert_eq!(
            status_of(&report, "plan"),
            stage_status::NOT_RUN,
            "生成前不得画成通过"
        );
        set_plan_stage(&mut report, stage_status::PASSED, "已固定来源");
        assert_eq!(status_of(&report, "plan"), stage_status::PASSED);

        let mut skipped =
            sandbox::PrecheckReport::new("id", "name", sandbox::Verdict::Inconclusive);
        fill_stages(
            &mut skipped,
            "npm-pkg",
            stage_status::PASSED,
            "环境就绪",
            false,
            "基线未通过，未安装候选",
            stage_status::NOT_RUN,
            "未启动内核",
        );
        assert_eq!(status_of(&skipped, "source"), stage_status::NOT_RUN);
        assert_eq!(status_of(&skipped, "build"), stage_status::NOT_RUN);
        assert_eq!(status_of(&skipped, "boot"), stage_status::NOT_RUN);
    }
    #[test]
    fn apply_without_a_plan_is_refused() {
        let home = std::env::temp_dir().join(format!(
            "dsh-apply-no-plan-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _guard = scoped_xlink_home(&home);
        fs::create_dir_all(&home).expect("home");
        let settings = crate::shell::settings::Settings::default();
        let mut progress = |_msg: &str| {};
        let error = plugin_apply(
            "dsh",
            "default",
            &home,
            &settings,
            "@scope/pkg@1.2.3",
            "link",
            None,
            "v20.0.0",
            0,
            &mut progress,
        )
        .expect_err("没有计划必须拒绝应用");
        let text = error.to_string();
        assert!(text.contains("安装记录"), "{text}");
        let _ = fs::remove_dir_all(&home);
    }

    /// 应用阶段产物校验用的计划：npm 来源、固定 spec 与 resolved_version 一致。
    fn applied_plan(content_digest: &str) -> crate::plugins::install_plan::InstallPlan {
        crate::plugins::install_plan::InstallPlan {
            schema_version: crate::plugins::install_plan::SCHEMA_VERSION,
            plan_id: String::new(),
            spec: "@scope/pkg@1.2.3".to_string(),
            pinned_spec: "@scope/pkg@1.2.3".to_string(),
            source_kind: "npm".to_string(),
            requested_pin: "1.2.3".to_string(),
            resolved_version: "1.2.3".to_string(),
            resolved_commit: String::new(),
            integrity: "sha512".to_string(),
            artifact_item_digest: String::new(),
            profile_artifact_digest: String::new(),
            profile_fingerprint: String::new(),
            kernel_fingerprint: String::new(),
            content_digest: content_digest.to_string(),
            kernel_version: "0.2.2-alpha.2".to_string(),
            family: "dsh".to_string(),
            target_instance: "default".to_string(),
            profile: "web".to_string(),
            port: 3090,
            materialize: "link".to_string(),
            platform: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            node_version: "v20.0.0".to_string(),
            created_at_ms: 0,
            expires_at_ms: 0,
            evidence_run_id: "run".to_string(),
        }
        .finalize()
    }

    fn applied_item(id: &str) -> plugins::center::StoreItem {
        plugins::center::StoreItem {
            id: id.to_string(),
            name: "@scope/pkg".to_string(),
            source: "@scope/pkg".to_string(),
            installed_version: "1.2.3".to_string(),
            origin: "npm".to_string(),
            ..Default::default()
        }
    }

    /// 造一份「装好」的中央库目录：内容 + 来源标记。
    fn applied_artifact_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "dsh-verify-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("artifact dir");
        fs::write(dir.join("index.js"), b"plugin entry").expect("artifact file");
        crate::pkg::fetch::write_source_marker(&dir, "scope__pkg", "npm", "@scope/pkg", "1.2.3")
            .expect("source marker");
        dir
    }

    /// FIX-01 / FIX-02：摘要计算失败与摘要不一致都必须被拒绝，且原因可操作。
    #[test]
    fn applied_artifact_rejects_digest_failure_and_mismatch() {
        let dir = applied_artifact_dir("digest");
        let digest = crate::plugins::install_plan::tree_digest(&dir).expect("digest");
        let plan = applied_plan(&digest);
        let item = applied_item("scope__pkg");
        verify_applied_artifact(
            &plan,
            &item,
            &dir,
            crate::plugins::install_plan::tree_digest,
        )
        .expect("内容与来源都一致时必须通过");

        let error =
            verify_applied_artifact(&plan, &item, &dir, |_| Err("遍历中文件消失".to_string()))
                .expect_err("摘要计算失败必须拒绝");
        assert!(error.contains("摘要"), "{error}");
        assert!(error.contains("文件消失"), "{error}");

        let error = verify_applied_artifact(&plan, &item, &dir, |_| Ok("other".to_string()))
            .expect_err("摘要不一致必须拒绝");
        assert!(error.contains("不一致"), "{error}");
        let _ = fs::remove_dir_all(&dir);
    }

    /// FIX-01：摘要不再覆盖来源标记，来源身份/版本因此必须单独核对；
    /// 只变动态字段（fetchedAt）不算来源变化。
    #[test]
    fn applied_artifact_rejects_source_identity_drift() {
        let dir = applied_artifact_dir("identity");
        let digest = crate::plugins::install_plan::tree_digest(&dir).expect("digest");
        let plan = applied_plan(&digest);
        let item = applied_item("scope__pkg");

        // 仅重写动态时间戳：来源身份未变，必须仍然通过。
        crate::pkg::fetch::write_source_marker(&dir, "scope__pkg", "npm", "@scope/pkg", "1.2.3")
            .expect("rewrite marker");
        verify_applied_artifact(
            &plan,
            &item,
            &dir,
            crate::plugins::install_plan::tree_digest,
        )
        .expect("只有 fetchedAt 变化不应影响校验");

        for (id, origin, source, version) in [
            ("scope__pkg", "git", "@scope/pkg", "1.2.3"),
            ("scope__pkg", "npm", "other-pkg", "1.2.3"),
            ("scope__pkg", "npm", "@scope/pkg", "9.9.9"),
            ("other__pkg", "npm", "@scope/pkg", "1.2.3"),
        ] {
            crate::pkg::fetch::write_source_marker(&dir, id, origin, source, version)
                .expect("rewrite marker");
            let error = verify_applied_artifact(
                &plan,
                &item,
                &dir,
                crate::plugins::install_plan::tree_digest,
            )
            .expect_err("来源身份/版本变化必须拒绝");
            assert!(
                error.contains("来源身份"),
                "{id}/{origin}/{source}/{version}：{error}"
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// 私有 https git 来源的 userinfo 只能留在磁盘计划里供安装核对；
    /// 报告展示与校验错误必须剥掉，不能把 token 写进故障记录。
    #[test]
    fn credentialed_git_sources_are_redacted_from_report_and_verify_errors() {
        let mut report = sandbox::PrecheckReport::new("id", "name", sandbox::Verdict::Pass);
        fill_source_info(
            &mut report,
            "https://alice:ghp_SECRET@git.example/team/plugin.git#main",
            "link",
            "dsh",
            "default",
        );
        assert!(
            !report.source_label.contains("ghp_SECRET"),
            "{}",
            report.source_label
        );
        assert!(
            !report.apply_spec.contains("ghp_SECRET"),
            "{}",
            report.apply_spec
        );

        let dir = applied_artifact_dir("credentials");
        let digest = crate::plugins::install_plan::tree_digest(&dir).expect("digest");
        let mut plan = applied_plan(&digest);
        plan.spec = "https://git.example/team/plugin.git#main".to_string();
        plan.source_kind = "git".to_string();
        plan.resolved_version = "main".to_string();
        plan.resolved_commit = "0123456789abcdef0123456789abcdef01234567".to_string();
        plan.pinned_spec = format!(
            "https://alice:ghp_SECRET@git.example/team/plugin.git#{}",
            plan.resolved_commit
        );
        let item = applied_item("scope__pkg");
        crate::pkg::fetch::write_source_marker(
            &dir,
            "scope__pkg",
            "git",
            "https://bob:ghp_OTHER@git.example/team/other.git",
            "main",
        )
        .expect("source marker");
        let error = verify_applied_artifact(&plan, &item, &dir, |_| Ok(digest.clone()))
            .expect_err("来源不一致必须拒绝");
        assert!(error.contains("来源身份"), "{error}");
        assert!(
            error.contains("https://git.example/team/plugin.git"),
            "{error}"
        );
        assert!(
            error.contains("https://git.example/team/other.git"),
            "{error}"
        );
        assert!(!error.contains("ghp_SECRET"), "{error}");
        assert!(!error.contains("ghp_OTHER"), "{error}");
        let _ = fs::remove_dir_all(&dir);
    }

    /// `apply_spec` 必须是**能原样装回去的 spec**，且不含凭据。
    ///
    /// 这条钉的是 R2-P1-01：UI 过去拿 `plugin_id`（`@scope__pkg` 那种中央库
    /// id）回传给 `plugin_precheck_apply` 去重新解析，会解析成别的东西。
    /// 四类来源都要能逐字往返——少一类就是一条「预检通过、应用装错」的路径。
    #[test]
    fn apply_spec_round_trips_every_source_shape_without_credentials() {
        let home = std::env::temp_dir().join(format!(
            "dsh-apply-spec-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _guard = scoped_xlink_home(&home);
        fs::create_dir_all(&home).expect("home");

        // 不带凭据的四种来源：原样往返，一个字符都不许动。
        for spec in [
            "@scope/pkg@1.2.3",
            "elysia395/dsh-wallpaper-engine",
            "owner/repo#v1.0.0",
            "https://github.com/owner/repo.git",
        ] {
            let mut report = sandbox::PrecheckReport::new("id", "n", sandbox::Verdict::Pass);
            fill_source_info(&mut report, spec, "link", "dsh", "default");
            assert_eq!(report.apply_spec, spec, "{spec} 必须原样往返");
        }

        // 带凭据的 git URL：只摘 userinfo，其余（scheme、host、path、tag）保留。
        // 摘干净是硬要求——报告会进运行记录，而运行记录有条「不含凭据」的纪律。
        let mut secret = sandbox::PrecheckReport::new("id", "n", sandbox::Verdict::Pass);
        fill_source_info(
            &mut secret,
            "https://user:ghp_TOKEN@github.com/owner/private.git#main",
            "link",
            "dsh",
            "default",
        );
        assert_eq!(
            secret.apply_spec, "https://github.com/owner/private.git#main",
            "凭据必须摘掉，host / path / tag 一个都不能少"
        );
        assert!(
            !secret.apply_spec.contains("ghp_TOKEN"),
            "token 不许留在任何字段里"
        );

        let _ = fs::remove_dir_all(&home);
    }

    /// npm 作用域包名里的 `@` 不是 userinfo。
    ///
    /// 这条是 `strip_url_credentials` 最容易写错的地方：少了「先看有没有
    //://」这个判据，`@scope/pkg` 会被砍成 `pkg`——于是一次正确的安装变成
    /// 装上另一个包，而报告里一切看着正常。
    #[test]
    fn scoped_npm_names_are_not_mistaken_for_url_credentials() {
        assert_eq!(strip_url_credentials("@scope/pkg"), "@scope/pkg");
        assert_eq!(
            strip_url_credentials("@scope/pkg@1.2.3"),
            "@scope/pkg@1.2.3"
        );
        assert_eq!(strip_url_credentials("pkg"), "pkg");
        // 密码本身含 `@` 时，真正的分隔符是最后一个。
        assert_eq!(
            strip_url_credentials("https://u:p@ss@github.com/o/r.git"),
            "https://github.com/o/r.git"
        );
        // 没有 path 的 authority-only 形式也不能被切坏。
        assert_eq!(
            strip_url_credentials("https://host:8443"),
            "https://host:8443"
        );
    }

    /// 收尾必须把证据**同时**挂进报告与运行记录（审查 R2-P1-03）。
    ///
    /// 基线失败那条过去只把路径写进 shell event，于是
    /// `OperationDiagnosis.vue` 的证据卡判不到它——最需要线索的那次失败
    /// 反而在页面上点不开日志。这条直接跑助手本身，所以两条失败分支共用它
    /// 之后，「漏挂证据」写不出来。
    #[test]
    fn failure_finish_puts_the_sandbox_log_in_both_the_report_and_the_run() {
        use crate::diagnostics::run;
        let home = std::env::temp_dir().join(format!(
            "dsh-finish-evidence-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _guard = scoped_xlink_home(&home);
        fs::create_dir_all(&home).expect("home");

        let mut recorder = run::Recorder::begin(
            "dsh",
            "default",
            run::kind::PLUGIN_PRECHECK,
            "0.2.0-rc.2",
            "web",
            Default::default(),
        );
        let mut report = sandbox::PrecheckReport::new("id", "n", sandbox::Verdict::Inconclusive);
        report.evidence_path = "/logs/precheck-baseline.log".to_string();
        let run_id = recorder.id().to_string();
        finish_with_evidence(
            &mut recorder,
            &mut report,
            run::status::INCONCLUSIVE,
            run::cause::ENVIRONMENT,
            "环境基线没能起来",
        );

        assert_eq!(
            report.run_id, run_id,
            "报告要带上运行 id，诊断页靠它拉时间线"
        );
        assert!(
            report.verified_at_ms > 0,
            "验证时刻不能是 0：界面要显示「这是多久前的结论」"
        );

        let detail = run::get("dsh", "default", &run_id).expect("运行记录要落盘");
        assert_eq!(
            detail.evidence.sandbox_log.as_deref(),
            Some("/logs/precheck-baseline.log"),
            "运行记录要带 sandbox_log，否则诊断页没有证据卡可显示"
        );

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn integrity_label_never_calls_an_unverified_download_verified() {
        use crate::plugins::sandbox::integrity;
        assert!(!integrity::label(integrity::SHA1).contains("较强"));
        assert!(integrity::label(integrity::NONE).contains("未能"));
        assert!(integrity::label(integrity::SHA512).contains("sha512"));
    }

    /// 预检的**全部**安全承诺就是这一条：判失败之后，中央库要回到用户点
    /// 「安装」之前的样子——不多一条 store 行、不多一个插件目录、字节级
    /// 还原。少任何一半，用户都会在面板里看到一个自己没要求、还装坏了的
    /// 插件。
    #[test]
    fn rollback_restores_store_bytes_and_removes_only_new_entries() {
        let home = std::env::temp_dir().join(format!("dsh-precheck-{}", std::process::id()));
        fs::create_dir_all(&home).expect("home");
        let _guard = scoped_xlink_home(&home);
        let data_dir = home.join("desktop");
        let store = plugins::center::store_dir(&data_dir);
        fs::create_dir_all(&store).unwrap();

        // 预检前：已有一个用户自己装的插件，store.json 里有它。
        fs::create_dir_all(store.join("keeper")).unwrap();
        fs::write(store.join("keeper/keep.txt"), "keep").unwrap();
        let before = serde_json::json!({
            "schemaVersion": 1,
            "items": [{ "id": "keeper", "name": "keeper" }],
        });
        let original = serde_json::to_string_pretty(&before).unwrap();
        fs::write(plugins::center::store_file(&data_dir), &original).unwrap();

        let snapshot = StoreSnapshot::capture(&data_dir).unwrap();

        // 预检装入了一个新包。
        fs::create_dir_all(store.join("candidate")).unwrap();
        fs::write(store.join("candidate/bundle.js"), "boom").unwrap();
        let after = serde_json::json!({
            "schemaVersion": 1,
            "items": [{ "id": "keeper" }, { "id": "candidate" }],
        });
        fs::write(
            plugins::center::store_file(&data_dir),
            serde_json::to_string_pretty(&after).unwrap(),
        )
        .unwrap();

        snapshot.rollback(&data_dir).unwrap();

        assert_eq!(
            fs::read_to_string(plugins::center::store_file(&data_dir)).unwrap(),
            original,
            "store.json 必须按字节还原"
        );
        assert!(
            !store.join("candidate").exists(),
            "预检装入的插件目录必须被删掉"
        );
        assert!(
            store.join("keeper").is_dir(),
            "用户预检前就装好的插件绝不能被一次失败的预检带走"
        );
        assert!(store.join("keeper/keep.txt").is_file());

        let _ = fs::remove_dir_all(&home);
    }

    /// 守卫真正的意义在这一条：调用点**不写任何回滚代码**也会还原。
    /// 上面两条测的是 `rollback` 本身——它们全绿，并不能说明「每条出口都
    /// 记得调它」，2026-10-07 那次漏掉正是这么发生的。
    #[test]
    fn store_restore_guard_rolls_back_just_by_leaving_scope() {
        let home = std::env::temp_dir().join(format!("dsh-precheck-guard-{}", std::process::id()));
        fs::create_dir_all(&home).expect("home");
        let _home_guard = scoped_xlink_home(&home);
        let data_dir = home.join("desktop");
        let store = plugins::center::store_dir(&data_dir);
        fs::create_dir_all(&store).unwrap();
        let original = r#"{"schemaVersion":1,"items":[{"id":"keeper"}]}"#;
        fs::write(plugins::center::store_file(&data_dir), original).unwrap();

        // 模拟「装上候选包 → 探测通过 → 直接 return」的那条出口：
        // 作用域里只做安装动作，一句 rollback 都不写。
        {
            let _restore = StoreRestore {
                snapshot: Some(StoreSnapshot::capture(&data_dir).unwrap()),
                data_dir: &data_dir,
            };
            fs::create_dir_all(store.join("candidate")).unwrap();
            fs::write(
                plugins::center::store_file(&data_dir),
                r#"{"schemaVersion":1,"items":[{"id":"keeper"},{"id":"candidate"}]}"#,
            )
            .unwrap();
            // 这里就是那条曾经漏掉的出口
        }

        assert_eq!(
            fs::read_to_string(plugins::center::store_file(&data_dir)).unwrap(),
            original,
            "预检**通过**之后中央库也必须回到原样：面板的「已安装」判据读的就是它"
        );
        assert!(!store.join("candidate").exists());

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn rollback_failure_keeps_candidate_and_records_evidence() {
        let home = std::env::temp_dir().join(format!(
            "dsh-precheck-rollback-failure-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let _guard = scoped_xlink_home(&home);
        let data_dir = home.join("desktop");
        let store = plugins::center::store_dir(&data_dir);
        fs::create_dir_all(&store).unwrap();
        let manifest = plugins::center::store_file(&data_dir);
        fs::write(&manifest, "original").unwrap();
        {
            let _restore = StoreRestore {
                snapshot: Some(StoreSnapshot::capture(&data_dir).unwrap()),
                data_dir: &data_dir,
            };
            fs::create_dir(store.join("candidate")).unwrap();
            // 目录挡住清单写回；比 chmod 更可靠，也适用于管理员运行测试。
            fs::remove_file(&manifest).unwrap();
            fs::create_dir(&manifest).unwrap();
        }
        assert!(
            store.join("candidate").is_dir(),
            "清单尚未还原，不能先删候选内容"
        );
        let log = fs::read_dir(crate::shell::process::shell_logs_dir())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let evidence = fs::read_to_string(log).unwrap();
        assert!(evidence.contains("预检环境未完整还原"), "{evidence}");
        assert!(
            evidence.contains(&manifest.display().to_string()),
            "{evidence}"
        );
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn checked_rollback_covers_reports_and_early_errors() {
        use crate::diagnostics::run;
        for outcome in ["pass", "fail", "error"] {
            for fail_restore in [false, true] {
                let home = std::env::temp_dir().join(format!(
                    "dsh-checked-rollback-{:032x}",
                    rand::random::<u128>()
                ));
                let _guard = scoped_xlink_home(&home);
                let data_dir = home.join("desktop");
                let store = plugins::center::store_dir(&data_dir);
                fs::create_dir_all(&store).unwrap();
                let manifest = plugins::center::store_file(&data_dir);
                fs::write(&manifest, "original").unwrap();
                let restore = StoreRestore {
                    snapshot: Some(StoreSnapshot::capture(&data_dir).unwrap()),
                    data_dir: &data_dir,
                };
                fs::create_dir(store.join("candidate")).unwrap();
                fs::write(&manifest, "candidate").unwrap();
                if fail_restore {
                    fs::remove_file(&manifest).unwrap();
                    fs::create_dir(&manifest).unwrap();
                }
                let mut recorder = run::Recorder::begin(
                    "dsh",
                    "default",
                    run::kind::PLUGIN_PRECHECK,
                    "0.2.0",
                    "web",
                    Default::default(),
                );
                let status = if outcome == "pass" {
                    run::status::SUCCESS
                } else {
                    run::status::FAILURE
                };
                let evidence = run::RunEvidence {
                    sandbox_log: Some("sandbox-evidence".into()),
                    ..Default::default()
                };
                recorder
                    .finish(
                        status,
                        run::cause::UNKNOWN,
                        "已撤销测试候选",
                        Some(&evidence),
                    )
                    .unwrap();
                let result = if outcome == "error" {
                    Err(AppError::Plugin("候选安装失败fixture".into()))
                } else {
                    Ok(sandbox::PrecheckReport::new(
                        "candidate",
                        "candidate",
                        if outcome == "pass" {
                            sandbox::Verdict::Pass
                        } else {
                            sandbox::Verdict::Fail
                        },
                    ))
                };
                let mut progress = Vec::new();
                let result = restore.finish(result, &mut recorder, &mut |message| {
                    progress.push(message.to_string())
                });
                if fail_restore {
                    let error = result.unwrap_err().to_string();
                    assert!(error.contains("预检环境未完整还原"), "{error}");
                    assert!(error.contains(&manifest.display().to_string()), "{error}");
                    assert!(error.contains("日志目录"), "{error}");
                    assert!(!error.contains("已撤销"), "{error}");
                    if outcome == "error" {
                        assert!(error.contains("候选安装失败fixture"), "{error}");
                    }
                    assert!(progress
                        .iter()
                        .any(|line| line.contains("预检环境未完整还原")));
                    assert!(store.join("candidate").exists());
                } else {
                    assert_eq!(fs::read_to_string(&manifest).unwrap(), "original");
                    assert!(!store.join("candidate").exists());
                    if outcome == "error" {
                        assert!(result
                            .unwrap_err()
                            .to_string()
                            .contains("候选安装失败fixture"));
                    } else {
                        assert_eq!(result.unwrap().verdict, outcome);
                    }
                }
                let detail = run::get("dsh", "default", recorder.id()).unwrap();
                assert_eq!(
                    detail.status,
                    if fail_restore {
                        run::status::FAILURE
                    } else {
                        status
                    }
                );
                assert_eq!(detail.evidence.sandbox_log, evidence.sandbox_log);
                if fail_restore {
                    assert_eq!(detail.cause, run::cause::ENVIRONMENT);
                    assert!(detail.summary.contains("预检环境未完整还原"));
                    assert!(!detail.summary.contains("已撤销"));
                }
                fs::remove_dir_all(&home).unwrap();
            }
        }
    }

    #[test]
    fn audit_unreadable_store_is_not_an_absent_manifest() {
        let home = std::env::temp_dir().join(format!("precheck-read-error-{}", std::process::id()));
        let _guard = scoped_xlink_home(&home);
        let file = plugins::center::store_file(&home);
        fs::create_dir_all(&file).unwrap();
        assert!(StoreSnapshot::capture(&home).is_err());
        assert!(file.is_dir());
        fs::remove_dir_all(home).unwrap();
    }

    /// 首次安装（预检前根本没有 store.json）失败回滚后，不能凭空留下一个
    /// 空清单文件——那会让「装过 / 没装过」在面板上说不清。
    #[test]
    fn rollback_deletes_store_file_when_it_did_not_exist() {
        let home = std::env::temp_dir().join(format!("dsh-precheck-fresh-{}", std::process::id()));
        fs::create_dir_all(&home).expect("home");
        let _guard = scoped_xlink_home(&home);
        let data_dir = home.join("desktop");
        fs::create_dir_all(plugins::center::store_dir(&data_dir)).unwrap();

        let snapshot = StoreSnapshot::capture(&data_dir).unwrap();
        assert!(snapshot.bytes.is_none());

        fs::write(plugins::center::store_file(&data_dir), "{}").unwrap();
        snapshot.rollback(&data_dir).unwrap();

        assert!(
            !plugins::center::store_file(&data_dir).exists(),
            "预检前不存在的 store.json 不该被回滚凭空造出来"
        );
        let _ = fs::remove_dir_all(&home);
    }

    /// 同前缀不等于归本壳所有；活着的另一个壳也不能被启动清理打断。
    #[test]
    fn sweep_keeps_unowned_and_live_sandboxes() {
        let home = std::env::temp_dir().join(format!("dsh-sweep-{}", std::process::id()));
        let _guard = scoped_xlink_home(&home);
        let family = crate::shell::instance::KERNEL_FAMILY_DSH;
        let root = crate::shell::paths::kernel_instances_dir(family);
        fs::create_dir_all(root.join("sbx-abc-1")).unwrap();
        fs::create_dir_all(root.join("default")).unwrap();
        fs::write(root.join("default/keep.txt"), "x").unwrap();
        let mut exited = crate::skills::store_owner::spawn_exiting();
        exited.wait().unwrap();
        for (name, pid) in [("sbx-old", exited.id()), ("sbx-live", std::process::id())] {
            fs::create_dir_all(root.join(name)).unwrap();
            fs::write(
                root.join(name).join(".xlink-precheck-owner"),
                pid.to_string(),
            )
            .unwrap();
        }

        let removed = sandbox::sweep_stale(family);

        assert_eq!(removed, 1, "只应回收 1 个沙盒目录");
        assert!(root.join("sbx-abc-1").is_dir());
        assert!(root.join("sbx-live").is_dir());
        assert!(!root.join("sbx-old").exists());
        assert!(root.join("default").is_dir(), "真实实例目录必须原样保留");
        let _ = fs::remove_dir_all(&home);
    }

    /// Rust 与 `PrecheckDialog.vue` 靠这三个字符串对齐判定。改一边不改
    /// 另一边，后果是「预检失败」被画成「预检通过」——所以在这里钉死。
    #[test]
    fn verdict_strings_match_the_ui_contract() {
        use crate::plugins::sandbox::Verdict;
        assert_eq!(Verdict::Pass.as_str(), "pass");
        assert_eq!(Verdict::Fail.as_str(), "fail");
        assert_eq!(Verdict::Inconclusive.as_str(), "inconclusive");
    }

    /// 预检默认开启：省掉的是十几秒，保住的是用户整个工作环境。
    #[test]
    fn precheck_defaults_to_enabled() {
        let on = settings::Settings::default();
        assert!(settings::plugin_precheck_enabled(&on));
        let off = settings::Settings {
            plugin_precheck: Some(false),
            ..settings::Settings::default()
        };
        assert!(!settings::plugin_precheck_enabled(&off));
    }
}
