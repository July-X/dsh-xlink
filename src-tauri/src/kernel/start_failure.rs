//! 内核启动失败的结构化记录：稳定的原因代码 + 发生的阶段 + 下一步。
//!
//! 启动链跨了多个层次（Node 探测、权限/目录、实例准备、依赖、派生、等待就绪），
//! 用户看到的往往只有句子本身，日志里也只有一段中文。把失败压成
//! [`StartStage`] × [`StartFailureCode`] 的短组合后：
//!
//! - `kernel-start-failure` 日志行可以按 `code=` / `stage=` / `host=` 直接筛选；
//! - 诊断事故（`Incident`）能带上同一组字段，界面不必从长句里猜阶段；
//! - 测试可以断言分类本身，而不是去匹配一段随时会改的文案。
//!
//! 本模块只做分类与落盘，不决定是否重试、是否隔离插件——那是 `diagnostics::guard`
//! 的职责。DSH 与 MiniMax 两族共用这套词表，避免各自长出一套「原因码」。

use serde::Serialize;

use crate::kernel::kernel_adapter::AdapterError;

/// 启动当前所在的阶段。字符串值是稳定的诊断契约（写进日志与事故记录）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
#[allow(dead_code, reason = "稳定诊断词表：日志 / 事故 / 前端与后续适配器共用")]
pub enum StartStage {
    ResolveInstance,
    DetectNode,
    PrepareDependencies,
    PrepareInstance,
    Spawn,
    WaitReady,
    HealthCheck,
    Running,
}

impl StartStage {
    pub const fn as_str(self) -> &'static str {
        match self {
            StartStage::ResolveInstance => "resolve-instance",
            StartStage::DetectNode => "detect-node",
            StartStage::PrepareDependencies => "prepare-dependencies",
            StartStage::PrepareInstance => "prepare-instance",
            StartStage::Spawn => "spawn-kernel",
            StartStage::WaitReady => "wait-ready",
            StartStage::HealthCheck => "health-check",
            StartStage::Running => "running",
        }
    }
}

/// 稳定的启动失败原因代码。线上/日志/事故记录都只使用这里的字符串值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[allow(dead_code, reason = "稳定诊断词表：日志 / 事故 / 前端与后续适配器共用")]
pub enum StartFailureCode {
    NodeMissing,
    NodeUnsupported,
    PermissionDenied,
    DiskUnwritable,
    PathUnavailable,
    KernelVersionUnset,
    KernelNotInstalled,
    EntryMissing,
    ProfileInvalid,
    InstancePrepareFailed,
    WorkspaceUnwritable,
    DependencyMissing,
    DependencyFailed,
    PreparationFailed,
    LogUnavailable,
    PortBusy,
    OrphanProcessRunning,
    GlobalAgentsFailed,
    AdapterUnavailable,
    Unsupported,
    SpawnFailed,
    ChildExitedEarly,
    ReadyTimeout,
    StartupAborted,
    Other,
}

impl StartFailureCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            StartFailureCode::NodeMissing => "node_missing",
            StartFailureCode::NodeUnsupported => "node_unsupported",
            StartFailureCode::PermissionDenied => "permission_denied",
            StartFailureCode::DiskUnwritable => "disk_unwritable",
            StartFailureCode::PathUnavailable => "path_unavailable",
            StartFailureCode::KernelVersionUnset => "kernel_version_unset",
            StartFailureCode::KernelNotInstalled => "kernel_not_installed",
            StartFailureCode::EntryMissing => "entry_missing",
            StartFailureCode::ProfileInvalid => "profile_invalid",
            StartFailureCode::InstancePrepareFailed => "instance_prepare_failed",
            StartFailureCode::WorkspaceUnwritable => "workspace_unwritable",
            StartFailureCode::DependencyMissing => "dependency_missing",
            StartFailureCode::DependencyFailed => "dependency_failed",
            StartFailureCode::PreparationFailed => "preparation_failed",
            StartFailureCode::LogUnavailable => "log_unavailable",
            StartFailureCode::PortBusy => "port_busy",
            StartFailureCode::OrphanProcessRunning => "orphan_process_running",
            StartFailureCode::GlobalAgentsFailed => "global_agents_failed",
            StartFailureCode::AdapterUnavailable => "adapter_unavailable",
            StartFailureCode::Unsupported => "unsupported",
            StartFailureCode::SpawnFailed => "spawn_failed",
            StartFailureCode::ChildExitedEarly => "child_exited_early",
            StartFailureCode::ReadyTimeout => "ready_timeout",
            StartFailureCode::StartupAborted => "startup_aborted",
            StartFailureCode::Other => "other",
        }
    }

    /// 面向用户的可操作下一步。事故文案与结构化日志共用同一份措辞。
    pub const fn next_step(self) -> &'static str {
        match self {
            StartFailureCode::NodeMissing | StartFailureCode::NodeUnsupported => {
                "请在「设置 → 运行时」重新检测 Node.js，或安装符合要求的 Node.js 后重试；也可以在概览页使用「安装 Node.js」让外壳托管运行时。"
            }
            StartFailureCode::PermissionDenied => {
                "请检查数据目录与所选路径的读写权限（Windows 可尝试以当前用户完整控制；macOS 检查隐私与安全授权），处理后重试。"
            }
            StartFailureCode::DiskUnwritable | StartFailureCode::PathUnavailable => {
                "请确认数据目录所在磁盘仍可写、空间充足且路径存在；必要时到设置页检查数据目录或清理磁盘后重试。"
            }
            StartFailureCode::KernelVersionUnset => {
                "请先在「内核版本」页安装并切换一个内核版本，再启动工作台。"
            }
            StartFailureCode::KernelNotInstalled | StartFailureCode::EntryMissing => {
                "请到「内核版本」页重新安装当前版本，或切换到其他已安装版本后重试。"
            }
            StartFailureCode::ProfileInvalid => {
                "请检查实例的 profile 名称与实例记录是否完整；必要时在实例设置里恢复默认 profile 后重试。"
            }
            StartFailureCode::InstancePrepareFailed => {
                "请检查实例目录与 profile 配置是否可写；可在日志中查看具体失败路径，修复后重试。"
            }
            StartFailureCode::WorkspaceUnwritable => {
                "请检查实例工作目录是否存在且可写（用户自定义的外部目录也要确认），修复后重试。"
            }
            StartFailureCode::DependencyMissing => {
                "内核依赖的原生模块或必需包缺失：请到「内核版本」页重新安装该内核版本（安装会校验原生依赖与锁步版本），或切换到其他已安装版本后重试。"
            }
            StartFailureCode::DependencyFailed => {
                "内核依赖安装或准备步骤失败：请先查看日志里的依赖/网络/构建错误；若确实缺包再重新安装该版本，不要仅凭失败就重装。"
            }
            StartFailureCode::PreparationFailed => {
                "启动前准备步骤失败（实例接线、技能同步、记忆/官网对话插件或配置保存）：请查看完整日志里的具体路径与权限，按该项提示处理后重试，不必重装内核。"
            }
            StartFailureCode::LogUnavailable => {
                "请检查日志目录是否可写、磁盘是否已满，处理后重试；日志路径见错误详情。"
            }
            StartFailureCode::PortBusy => {
                "请在「设置」页改用其他端口，或结束占用该端口的进程后重试。"
            }
            StartFailureCode::OrphanProcessRunning => {
                "请先结束残留的旧内核进程（可在任务管理器 / 活动监视器确认），或使用「查看日志」核对孤儿回收记录后再启动。"
            }
            StartFailureCode::GlobalAgentsFailed => {
                "请检查全局规则文件/目录是否可写，修复权限后重试。"
            }
            StartFailureCode::AdapterUnavailable | StartFailureCode::Unsupported => {
                "当前内核族或版本不受支持，请切换到受支持的 DSH / MiniMax 内核后重试。"
            }
            StartFailureCode::SpawnFailed => {
                "请查看内核日志确认进程启动失败的具体输出，并检查 Node.js 路径、可执行权限与安全软件拦截。"
            }
            StartFailureCode::ChildExitedEarly => {
                "内核进程在就绪前退出：请打开完整日志查看退出前的报错；若错误指向插件可先停用相关插件，否则检查内核版本与安装完整性。"
            }
            StartFailureCode::ReadyTimeout => {
                "内核在超时窗口内没有任何进度（日志不增长、端口未就绪）：请查看完整日志确认是否卡在插件加载或环境检查；仍失败时切换其他内核版本或使用安全模式。"
            }
            StartFailureCode::StartupAborted => "应用正在退出，本次启动已取消；重新打开应用后再启动工作台即可。",
            StartFailureCode::Other => {
                "请打开完整日志查看失败阶段与具体输出，再根据日志处理；若日志为空，请重试一次并在反馈中附上该日志。"
            }
        }
    }
}

/// 一次结构化的启动失败。`host` 字段沿用内核族（`dsh` / `mcode`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StartFailure {
    pub code: StartFailureCode,
    pub stage: StartStage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kernel_version: Option<String>,
    pub detail: String,
}

impl StartFailure {
    pub fn new(stage: StartStage, code: StartFailureCode, detail: impl Into<String>) -> Self {
        Self {
            code,
            stage,
            family: None,
            instance_id: None,
            kernel_version: None,
            detail: detail.into(),
        }
    }

    pub fn with_context(
        mut self,
        family: &str,
        instance_id: &str,
        kernel_version: Option<&str>,
    ) -> Self {
        self.family = Some(family.to_string());
        self.instance_id = Some(instance_id.to_string());
        self.kernel_version = kernel_version
            .filter(|value| !value.trim().is_empty())
            .map(str::to_string);
        self
    }

    /// 单行结构化日志：字段之间用空格分隔；先经诊断脱敏折叠 home 路径与令牌形状，
    /// 再把换行折成空格。日志会进「查看日志」面板，不能把绝对路径原样带出去。
    pub fn log_line(&self) -> String {
        let clean = |value: &str| -> String {
            let sanitized = crate::diagnostics::run::sanitize(value);
            let single = sanitized
                .replace(['\r', '\n', '\t'], " ")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if single.chars().count() <= 400 {
                single
            } else {
                let mut out: String = single.chars().take(400).collect();
                out.push('…');
                out
            }
        };
        format!(
            "code={} stage={} host={} instance={} version={} reason={} next={}",
            self.code.as_str(),
            self.stage.as_str(),
            self.family.as_deref().unwrap_or("unknown"),
            self.instance_id.as_deref().unwrap_or("unknown"),
            self.kernel_version.as_deref().unwrap_or("-"),
            clean(&self.detail),
            self.code.next_step(),
        )
    }

    /// 写进 `shell_logs_dir/<kind>-kernel-start-failure-<date>.log`。
    pub fn record(&self) {
        crate::shell::shell_events::record("kernel-start-failure", &self.log_line());
    }

    /// 把阶段/代码/原因拼成一条用户可读的句子（保持在既有错误文案末尾）。
    #[allow(dead_code, reason = "诊断词表对外提供的统一文案格式")]
    pub fn user_message(&self) -> String {
        format!(
            "{}（{} / {}）。下一步：{}",
            crate::diagnostics::run::sanitize(&self.detail),
            self.stage.as_str(),
            self.code.as_str(),
            self.code.next_step()
        )
    }
}

/// I/O 错误 → 稳定原因码。权限与磁盘满是最常见的两类，单独分类，
/// 避免把「拒绝访问」「磁盘已满」都塞进 `other` 让下一步失去针对性。
#[allow(dead_code, reason = "供适配器/安装路径复用同一份 I/O 原因分类")]
pub fn classify_io(error: &std::io::Error) -> StartFailureCode {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::PermissionDenied => StartFailureCode::PermissionDenied,
        ErrorKind::NotFound => StartFailureCode::PathUnavailable,
        _ => match error.raw_os_error() {
            // ENOSPC / EDQUOT / EROFS（Unix）与 ERROR_DISK_FULL / ERROR_HANDLE_DISK_FULL（Windows）
            Some(28 | 122 | 30) | Some(112 | 39) => StartFailureCode::DiskUnwritable,
            // EACCES / EPERM（Unix）与 ERROR_ACCESS_DENIED（Windows）
            Some(13 | 1) | Some(5) => StartFailureCode::PermissionDenied,
            _ => StartFailureCode::Other,
        },
    }
}

/// 从已有错误文案里识别常见失败类型（适配器/守卫层的几种错误只带字符串）。
/// 先匹配越具体的特征，端口与权限类不要被泛泛的「失败」吞掉。
pub fn classify_detail(detail: &str) -> StartFailureCode {
    let lower = detail.to_ascii_lowercase();
    // 统一走 lower 做大小写不敏感匹配（英文错误码 / 模块名 / MISSING 等不再
    // 因为原文大小写不同而漏判）。
    let has = |needle: &str| lower.contains(&needle.to_ascii_lowercase());
    // 版本不兼容必须排在「未检测到满足 dsh 要求」之前：只找到旧版 Node 时
    // 后者也会出现，且文案里同时带着「不满足 dsh 要求」。
    if has("不满足 dsh 要求")
        || has("不符合 minimax 要求")
        || has("不支持 minimax 内核")
        || has("版本不支持")
    {
        return StartFailureCode::NodeUnsupported;
    }
    if has("找不到 node")
        || has("没有可用的 node")
        || has("找不到 node.js")
        || has("未检测到满足 dsh 要求")
        || has("未找到可用 node")
    {
        return StartFailureCode::NodeMissing;
    }
    // 壳退出 / 启动代次失效属于取消，不是失败事故：放在「技能 / 官网对话」
    // 等准备阶段分类之前，避免「壳正在退出，…；技能运行占位清理失败」被写成
    // 真实启动失败。注意「共享技能同步失败，已取消启动」「无法确认…已取消启动」
    // 是真实失败，措辞是「已取消启动」而不是「启动已取消」，不会命中这里。
    if has("壳正在退出") || has("启动已取消") || has("启动代次已改变") {
        return StartFailureCode::StartupAborted;
    }
    // 超时与早退的文案会附上停止结果 / 依赖提示（可能含「端口仍被占用」或
    // 「请检查安装和依赖」），主因判断必须排在端口、权限、依赖等关键词之前。
    if has("就绪超时") {
        return StartFailureCode::ReadyTimeout;
    }
    if has("服务提前退出") {
        return StartFailureCode::ChildExitedEarly;
    }
    if has("端口") && (has("占用") || has("已在监听")) {
        return StartFailureCode::PortBusy;
    }
    if has("遗留内核进程")
        || has("留有运行占位")
        || (has("旧 minimax 进程") && (has("无法确认") || has("状态无法")))
    {
        return StartFailureCode::OrphanProcessRunning;
    }
    if has("拒绝访问")
        || has("permission denied")
        || has("access is denied")
        || has("os error 5")
        || has("os error 13")
        || has("eacces")
        || has("eperm")
    {
        return StartFailureCode::PermissionDenied;
    }
    if has("磁盘已满")
        || has("no space")
        || has("enospc")
        || has("os error 112")
        || has("os error 28")
    {
        return StartFailureCode::DiskUnwritable;
    }
    if has("无法启动内核")
        || has("无法拉起内核进程")
        || has("启动 minimax 服务失败")
        || has("启动 minimax 工作台失败")
    {
        return StartFailureCode::SpawnFailed;
    }
    if has("无法接管内核日志") {
        return StartFailureCode::LogUnavailable;
    }
    if has("创建内核工作目录失败") || has("创建 minimax 工作目录失败") {
        return StartFailureCode::WorkspaceUnwritable;
    }
    if has("检查内核入口失败") || has("内核入口不是文件") || has("找不到内核入口")
    {
        return StartFailureCode::EntryMissing;
    }
    if has("尚未指定内核版本") {
        return StartFailureCode::KernelVersionUnset;
    }
    if has("profile") && (has("尚未准备") || has("非法") || has("不存在")) || has("profile_invalid")
    {
        return StartFailureCode::ProfileInvalid;
    }
    if has("原生模块")
        || has("原生依赖")
        || has("依赖锁步")
        || has("missing")
        || has("cannot find module")
    {
        return StartFailureCode::DependencyMissing;
    }
    if has("依赖") || has("pnpm") {
        return StartFailureCode::DependencyFailed;
    }
    if has("未安装") || has("未找到内核安装目录") {
        return StartFailureCode::KernelNotInstalled;
    }
    if has("全局规则") {
        return StartFailureCode::GlobalAgentsFailed;
    }
    if has("技能")
        || has("记忆")
        || has("ponytail")
        || has("官网对话")
        || has("接线")
        || has("配置保存")
    {
        return StartFailureCode::PreparationFailed;
    }
    if has("实例记录") || has("实例不存在") || has("实例与设置不一致") {
        return StartFailureCode::InstancePrepareFailed;
    }
    if has("没有可用适配器") {
        return StartFailureCode::AdapterUnavailable;
    }
    if has("尚未安装 minimax") || has("未安装 minimax") {
        return StartFailureCode::KernelNotInstalled;
    }
    if has("拒绝访问") || has("无法准备实例") || has("无法写入实例") {
        return StartFailureCode::InstancePrepareFailed;
    }
    StartFailureCode::Other
}

/// 从 `start_instance` / 适配器透出的错误文案推出（原因码, 阶段）。
/// 适配器内部已经按阶段记录了更精确的结构化事件；这里是守卫层构造事故时的兜底映射。
pub fn classify_start_error(detail: &str) -> (StartFailureCode, StartStage) {
    let code = classify_detail(detail);
    let stage = match code {
        StartFailureCode::NodeMissing | StartFailureCode::NodeUnsupported => StartStage::DetectNode,
        StartFailureCode::PortBusy | StartFailureCode::OrphanProcessRunning => {
            StartStage::HealthCheck
        }
        StartFailureCode::KernelVersionUnset
        | StartFailureCode::AdapterUnavailable
        | StartFailureCode::Unsupported => StartStage::ResolveInstance,
        StartFailureCode::PermissionDenied
        | StartFailureCode::DiskUnwritable
        | StartFailureCode::PathUnavailable
        | StartFailureCode::ProfileInvalid
        | StartFailureCode::InstancePrepareFailed
        | StartFailureCode::GlobalAgentsFailed => StartStage::PrepareInstance,
        StartFailureCode::WorkspaceUnwritable
        | StartFailureCode::EntryMissing
        | StartFailureCode::KernelNotInstalled
        | StartFailureCode::LogUnavailable
        | StartFailureCode::SpawnFailed => StartStage::Spawn,
        StartFailureCode::DependencyMissing
        | StartFailureCode::DependencyFailed
        | StartFailureCode::PreparationFailed => StartStage::PrepareDependencies,
        StartFailureCode::ChildExitedEarly
        | StartFailureCode::ReadyTimeout
        | StartFailureCode::StartupAborted => StartStage::WaitReady,
        StartFailureCode::Other => StartStage::Spawn,
    };
    (code, stage)
}

/// 适配器错误 → (阶段, 原因码)。`AdapterError` 自带比字符串更准确的类别：
/// Pnpm / 原生模块失败发生在准备依赖，版本/入口缺失与 profile 问题发生在准备实例，
/// 端口冲突发生在健康检查，其余 Io 再按文案与调用方给的阶段兜底。
pub fn classify_adapter_error(
    hint_stage: StartStage,
    error: &AdapterError,
) -> (StartStage, StartFailureCode) {
    let (stage, code) = match error {
        AdapterError::VersionNotInstalled { .. } => (
            StartStage::PrepareInstance,
            StartFailureCode::KernelNotInstalled,
        ),
        AdapterError::InvalidProfile(_) => (
            StartStage::PrepareInstance,
            StartFailureCode::ProfileInvalid,
        ),
        AdapterError::PortBusy { .. } => (StartStage::HealthCheck, StartFailureCode::PortBusy),
        AdapterError::NativeModuleMissing { .. } => (
            StartStage::PrepareDependencies,
            StartFailureCode::DependencyMissing,
        ),
        AdapterError::Pnpm(_) => (
            StartStage::PrepareDependencies,
            StartFailureCode::DependencyFailed,
        ),
        AdapterError::Unsupported(_) => {
            (StartStage::ResolveInstance, StartFailureCode::Unsupported)
        }
        AdapterError::Io(detail) => {
            let (code, inferred) = classify_start_error(detail);
            let stage = if inferred == StartStage::Spawn && hint_stage != StartStage::Spawn {
                hint_stage
            } else {
                inferred
            };
            (stage, code)
        }
    };
    (stage, code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn io_permission_and_disk_errors_get_specific_codes() {
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert_eq!(classify_io(&denied), StartFailureCode::PermissionDenied);
        let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert_eq!(classify_io(&missing), StartFailureCode::PathUnavailable);
        let other = std::io::Error::other("boom");
        assert_eq!(classify_io(&other), StartFailureCode::Other);
    }

    #[test]
    fn adapter_errors_map_to_stable_codes_and_effective_stages() {
        let cases = [
            (
                AdapterError::VersionNotInstalled {
                    family: "dsh".into(),
                    version: "0.1.0".into(),
                },
                StartFailureCode::KernelNotInstalled,
                StartStage::PrepareInstance,
            ),
            (
                AdapterError::InvalidProfile("bad name".into()),
                StartFailureCode::ProfileInvalid,
                StartStage::PrepareInstance,
            ),
            (
                AdapterError::PortBusy {
                    port: 3090,
                    owner_pid: None,
                },
                StartFailureCode::PortBusy,
                StartStage::HealthCheck,
            ),
            (
                AdapterError::NativeModuleMissing {
                    package: "fs-ext".into(),
                    relative: "build/Release/fs_ext.node".into(),
                },
                StartFailureCode::DependencyMissing,
                StartStage::PrepareDependencies,
            ),
            (
                AdapterError::Pnpm("exit 1".into()),
                StartFailureCode::DependencyFailed,
                StartStage::PrepareDependencies,
            ),
            (
                AdapterError::Io("创建内核工作目录失败：路径不可用".into()),
                StartFailureCode::WorkspaceUnwritable,
                StartStage::Spawn,
            ),
            (
                AdapterError::Io("检查内核入口失败：拒绝访问 (os error 5)".into()),
                StartFailureCode::PermissionDenied,
                StartStage::PrepareInstance,
            ),
        ];
        for (error, code, stage) in cases {
            let (actual_stage, actual_code) = classify_adapter_error(StartStage::Spawn, &error);
            assert_eq!(actual_code, code, "{error}");
            assert_eq!(actual_stage, stage, "{error}");
        }
    }

    #[test]
    fn detail_classification_picks_actionable_categories() {
        let cases = [
            (
                "端口 3090 已被其它进程占用，无法启动工作台",
                StartFailureCode::PortBusy,
            ),
            (
                "实例 dsh/default 仍有一个遗留内核进程（pid 42，端口 3090）",
                StartFailureCode::OrphanProcessRunning,
            ),
            ("找不到 Node.js 运行时", StartFailureCode::NodeMissing),
            (
                "版本 0.1.0 未安装或安装不完整",
                StartFailureCode::KernelNotInstalled,
            ),
            (
                "无法启动内核（Node：...）：拒绝访问 (os error 5)",
                StartFailureCode::PermissionDenied,
            ),
            (
                "检查内核入口失败（...）：系统找不到指定的文件",
                StartFailureCode::EntryMissing,
            ),
            (
                "无法启动内核（Node：...）：磁盘已满 (os error 112)",
                StartFailureCode::DiskUnwritable,
            ),
            (
                "准备实例目录失败：profile 名非法",
                StartFailureCode::ProfileInvalid,
            ),
            (
                "MiniMax 共享技能同步失败，已取消启动",
                StartFailureCode::PreparationFailed,
            ),
            ("MiniMax 记忆桥接失败", StartFailureCode::PreparationFailed),
            (
                "MiniMax 官网对话引用接线失败",
                StartFailureCode::PreparationFailed,
            ),
            (
                "Cannot find module 'fs-ext' 缺少原生依赖",
                StartFailureCode::DependencyMissing,
            ),
            (
                "native build failed: MODULE_NOT_FOUND / MiSsInG binding",
                StartFailureCode::DependencyMissing,
            ),
            (
                "依赖安装失败：pnpm exit 1",
                StartFailureCode::DependencyFailed,
            ),
            ("MiniMax 启动已取消", StartFailureCode::StartupAborted),
            (
                "壳正在退出，已取消 MiniMax 启动",
                StartFailureCode::StartupAborted,
            ),
            (
                "壳正在退出，MiniMax 启动已取消；技能运行占位清理失败：busy",
                StartFailureCode::StartupAborted,
            ),
            ("MiniMax 启动代次已改变", StartFailureCode::StartupAborted),
        ];
        for (text, expected) in cases {
            assert_eq!(classify_detail(text), expected, "{text}");
        }
        assert_eq!(
            classify_detail("MiniMax 共享技能同步失败，已取消启动以避免加载旧副本"),
            StartFailureCode::PreparationFailed,
            "真实清理失败的「已取消启动」不能被取消码吞掉"
        );
        assert_ne!(
            StartFailureCode::DependencyMissing.as_str(),
            StartFailureCode::DependencyFailed.as_str(),
            "原生模块缺失与依赖准备失败必须保留区分度"
        );
        let (code, stage) = classify_start_error("没有可用的 Node.js，请选择安装位置");
        assert_eq!(
            (code, stage),
            (StartFailureCode::NodeMissing, StartStage::DetectNode)
        );
        let (code, stage) = classify_start_error("收到拒绝访问 (os error 5)");
        assert_eq!(
            (code, stage),
            (
                StartFailureCode::PermissionDenied,
                StartStage::PrepareInstance
            )
        );
        let preparation = classify_detail("MiniMax 共享技能同步失败");
        assert!(
            !StartFailureCode::PreparationFailed
                .next_step()
                .contains("重新安装该内核版本"),
            "准备步骤失败不能误导用户重装内核"
        );
        assert_eq!(preparation, StartFailureCode::PreparationFailed);
    }

    #[test]
    fn real_error_messages_keep_their_primary_failure_code() {
        let cases = [
            (
                "未检测到满足 dsh 要求（^22.19 || >=24）的 Node.js。请通过下列任一方式安装 Node.js 22.19+",
                StartFailureCode::NodeMissing,
            ),
            (
                "未检测到满足 dsh 要求（^22.19 || >=24）的 Node.js。检测到 /usr/bin/node（版本 18.0.0 不满足 dsh 要求（^22.19 || >=24））。",
                StartFailureCode::NodeUnsupported,
            ),
            (
                "配置路径不可用且未找到可用 node。请通过下列任一方式安装 Node.js",
                StartFailureCode::NodeMissing,
            ),
            (
                "MiniMax 服务提前退出（exit status: 1），完整输出见 /tmp/kernel.log；请检查安装和依赖",
                StartFailureCode::ChildExitedEarly,
            ),
            (
                "等待 MiniMax 工作台就绪超时（静默窗口 120 秒或总上限 900 秒内没有有效页面/握手进度），停止结果：MiniMax 进程已停止，但工作台或应用端口仍被占用；保留进程记录，请检查残留进程后重试。完整输出见 /tmp/kernel.log",
                StartFailureCode::ReadyTimeout,
            ),
            (
                "I/O 错误：启动 MiniMax 工作台失败：boom。日志：/tmp/kernel.log",
                StartFailureCode::SpawnFailed,
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(classify_detail(text), expected, "{text}");
        }
    }

    #[test]
    fn log_line_carries_code_stage_host_and_next_step_without_newlines() {
        let failure = StartFailure::new(
            StartStage::WaitReady,
            StartFailureCode::ReadyTimeout,
            "等待内核就绪超时\n（期间没有日志输出）",
        )
        .with_context("dsh", "default-dev", Some("0.8.10"));
        let line = failure.log_line();
        assert!(line.contains("code=ready_timeout"), "{line}");
        assert!(line.contains("stage=wait-ready"), "{line}");
        assert!(line.contains("host=dsh"), "{line}");
        assert!(line.contains("instance=default-dev"), "{line}");
        assert!(line.contains("version=0.8.10"), "{line}");
        assert!(!line.contains('\n'), "日志必须保持单行：{line}");
        assert!(line.contains("next="), "必须带下一步：{line}");
        assert!(line.contains("超时"), "{line}");
        let message = failure.user_message();
        assert!(message.contains("wait-ready"), "{message}");
        assert!(message.contains("ready_timeout"), "{message}");
        assert!(message.contains("下一步"), "{message}");
    }

    #[test]
    fn log_line_redacts_home_paths_and_token_shapes() {
        let home = std::env::temp_dir().join(format!(
            "dsh-start-failure-redact-{}-{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::create_dir_all(&home).expect("temp home");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let detail = format!(
            "启动 /home/alice/secret 下的内核失败：{}；token=sk-live-1234567890abcdef",
            home.display()
        );
        let failure = StartFailure::new(StartStage::Spawn, StartFailureCode::SpawnFailed, detail)
            .with_context("dsh", "default-dev", None);
        let line = failure.log_line();
        assert!(
            !line.contains(&home.display().to_string()),
            "日志不能原样带出数据根绝对路径：{line}"
        );
        assert!(line.contains('~'), "脱敏后应折叠成 ~：{line}");
        assert!(
            !line.contains("sk-live-1234567890abcdef"),
            "日志不能带出令牌形状：{line}"
        );
        let message = failure.user_message();
        assert!(!message.contains(&home.display().to_string()), "{message}");
        assert!(!message.contains("sk-live-1234567890abcdef"), "{message}");
        drop(_guard);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn every_code_has_a_distinct_wire_name_and_non_empty_next_step() {
        let codes = [
            StartFailureCode::NodeMissing,
            StartFailureCode::NodeUnsupported,
            StartFailureCode::PermissionDenied,
            StartFailureCode::DiskUnwritable,
            StartFailureCode::PathUnavailable,
            StartFailureCode::KernelVersionUnset,
            StartFailureCode::KernelNotInstalled,
            StartFailureCode::EntryMissing,
            StartFailureCode::ProfileInvalid,
            StartFailureCode::InstancePrepareFailed,
            StartFailureCode::WorkspaceUnwritable,
            StartFailureCode::DependencyMissing,
            StartFailureCode::DependencyFailed,
            StartFailureCode::PreparationFailed,
            StartFailureCode::LogUnavailable,
            StartFailureCode::PortBusy,
            StartFailureCode::OrphanProcessRunning,
            StartFailureCode::GlobalAgentsFailed,
            StartFailureCode::AdapterUnavailable,
            StartFailureCode::Unsupported,
            StartFailureCode::SpawnFailed,
            StartFailureCode::ChildExitedEarly,
            StartFailureCode::ReadyTimeout,
            StartFailureCode::StartupAborted,
            StartFailureCode::Other,
        ];
        let mut names: Vec<&str> = codes.iter().map(|code| code.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        for code in codes {
            assert!(!code.next_step().is_empty(), "{code:?}");
        }
        // 每个枚举值都有独立线上名（DependencyMissing / DependencyFailed 也分开）。
        assert_eq!(names.len(), codes.len());
    }
}
