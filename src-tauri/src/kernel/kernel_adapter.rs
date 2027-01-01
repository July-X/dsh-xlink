//! 内核适配器接口与首份 DSH 实现（开发计划 §P3）。
//!
//! "适配器"是把 dsh-xlink 的通用实例生命周期映射到具体内核族（`dsh`、
//! 未来的 `mcode` 等）的模块。`kernel.rs` 只依赖适配器接口；DSH 专有的
//! 路径、profile 接线、DSH_HOME 注入与原生模块验证集中到 [`DshAdapter`]。
//!
//! ## 设计动机
//!
//! 改造前 `kernel.rs` 里有大量形如 `kernels/<version>/node_modules/...`、
//! `<data_dir>/profiles/<name>/`、`DSH_HOME` 隐式依赖 `$HOME` 的代码片段；
//! 这些路径与 `release/dev` 强耦合，且在多内核场景下会相互覆盖。适配器把
//! 这些知识集中到一处，未来 mcode / 自定义内核只需新增一个适配器实现，
//! 通用实例管理（注册表、端口、锁、生命周期）不变。
//!
//! ## 当前阶段（P3）的取舍
//!
//! - 安装目录 `kernels/<family>/versions/<version>/` **尚未迁移**：现存
//!   用户的内核二进制仍在 legacy `<dsh_home>/desktop[-dev]/kernels/<version>/`。
//!   P3 仅在适配器里提供 `resolve_install_dir` 函数，按"新位置优先、
//!   legacy 路径兜底"的双查找方式定位内核入口。完全迁移是 P3 第二步。
//! - `DSH_HOME`、`profile`、`workspace` 三个环境变量已经在 P3 切到实例
//!   目录：每个实例的内核进程拿到的是 `kernels/<family>/instances/<id>/home/`，
//!   互不串 session / storage / credentials。

use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::{Deserialize, Serialize};

use crate::kernel::profile_manifest;
use crate::shell::instance::{InstanceRecord, KERNEL_FAMILY_DSH, KERNEL_FAMILY_MCODE};
use crate::shell::paths;

/// PATH 类环境变量在不同平台的分隔符。Windows 上是 `;`，其他平台是 `:`。
#[cfg(windows)]
const ENV_PATH_SEP: &str = ";";
#[cfg(not(windows))]
const ENV_PATH_SEP: &str = ":";

fn configure_startup_cache(
    cmd: &mut std::process::Command,
    record: &InstanceRecord,
    kernel: &Path,
) {
    if std::env::var_os("DSH_XLINK_DISABLE_STARTUP_CACHE").as_deref() == Some("1".as_ref()) {
        return;
    }
    use base64::Engine;
    let preload =
        base64::engine::general_purpose::STANDARD.encode(include_str!("startup-cache.mjs"));
    cmd.arg("--import")
        .arg(format!("data:text/javascript;base64,{preload}"))
        .env("DSH_XLINK_KERNEL_ROOT", kernel)
        .env(
            "DSH_XLINK_RESOLVE_CACHE",
            paths::instance_runtime_dir(&record.kernel_family, &record.id)
                .join("module-resolve-cache.json"),
        );
}

/// 适配器声明的具体能力位。
///
/// 不是所有内核族都支持同一组操作；命令层与 UI 据此决定按钮可见性。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AdapterCapability {
    /// 能从 npm registry / GitHub Releases 安装新版本。
    InstallVersion,
    /// 启动时会创建 profile `package.json` 并把插件接到 profile dep。
    /// 不支持的内核只把中央库当只读源。
    ProfileWiring,
    /// 接受 `DSH_HOME` / `customSkillDirs` 等 DSH 专有约定。
    DshHomeEnv,
    /// 启动后支持热重载插件（DSH 不支持，mcode 也许支持）。
    HotReload,
}

impl AdapterCapability {
    #[allow(dead_code, reason = "能力枚举的字符串形式")]
    pub const fn as_str(self) -> &'static str {
        match self {
            AdapterCapability::InstallVersion => "install-version",
            AdapterCapability::ProfileWiring => "profile-wiring",
            AdapterCapability::DshHomeEnv => "dsh-home-env",
            AdapterCapability::HotReload => "hot-reload",
        }
    }
}

/// 适配器能力集合，UI / 命令层据此渲染提示。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdapterCapabilities {
    flags: u32,
}

impl AdapterCapabilities {
    pub const NONE: AdapterCapabilities = AdapterCapabilities { flags: 0 };

    pub fn from_iter<I: IntoIterator<Item = AdapterCapability>>(iter: I) -> Self {
        let mut flags = 0u32;
        for cap in iter {
            flags |= 1 << (cap as u32);
        }
        Self { flags }
    }

    pub fn contains(self, cap: AdapterCapability) -> bool {
        (self.flags & (1 << (cap as u32))) != 0
    }

    #[allow(dead_code, reason = "能力位掩码 → 能力列表")]
    pub fn list(self) -> Vec<AdapterCapability> {
        [
            AdapterCapability::InstallVersion,
            AdapterCapability::ProfileWiring,
            AdapterCapability::DshHomeEnv,
            AdapterCapability::HotReload,
        ]
        .into_iter()
        .filter(|cap| self.contains(*cap))
        .collect()
    }
}

/// 内核族。字符串形式用于 `kernels/<family>/` 下的目录归属。
pub type KernelFamily = str;

/// 适配器错误族。每个变体附带可操作的修复建议——调用方负责把
/// `AppError` 翻译成 UI 文案。
#[derive(Debug, Clone)]
#[allow(
    dead_code,
    reason = "四个未被构造的变体：预留的错误形态（端口被无关进程占用…"
)]
pub enum AdapterError {
    /// 实例记录指向的版本未在 versions 目录里，也不在 legacy data_dir。
    VersionNotInstalled { family: String, version: String },
    /// profile 名字非法（空、含路径分隔符、Windows 保留名）。
    InvalidProfile(String),
    /// 启动前的健康检查发现端口已被无关进程占用。
    PortBusy { port: u16, owner_pid: Option<u32> },
    /// 缺少原生模块（`Cannot find module *.node`），写入失败前的可操作提示。
    NativeModuleMissing { package: String, relative: String },
    /// 通用 I/O 错误。
    Io(String),
    /// pnpm 启动失败（带 stderr 摘要）。
    Pnpm(String),
    /// 适配器声明「不支持」，把控制权交回调用方走默认行为。
    Unsupported(String),
}

impl std::fmt::Display for AdapterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AdapterError::VersionNotInstalled { family, version } => {
                write!(f, "内核族 {family} 的版本 {version} 未安装或安装不完整")
            }
            AdapterError::InvalidProfile(name) => {
                write!(f, "profile 名非法：{name:?}")
            }
            AdapterError::PortBusy { port, owner_pid } => match owner_pid {
                Some(pid) => write!(f, "端口 {port} 已被无关进程占用（pid {pid}）"),
                None => write!(f, "端口 {port} 已被无关进程占用"),
            },
            AdapterError::NativeModuleMissing { package, relative } => write!(
                f,
                "内核依赖的原生模块未构建完成：{package}（缺 {relative}）"
            ),
            AdapterError::Io(msg) => write!(f, "I/O 错误：{msg}"),
            AdapterError::Pnpm(msg) => write!(f, "pnpm 启动失败：{msg}"),
            AdapterError::Unsupported(msg) => write!(f, "适配器不支持该操作：{msg}"),
        }
    }
}

/// 内核族 → 适配器的中央注册表。当前只有 `dsh`，未来 `mcode` 在此处追加。
///
/// 选用 `Vec<Box<dyn KernelAdapter>>` 而非 `match` 是为了让后续
/// `mcode` 适配器能作为独立 crate 引入；运行时多态省一层硬编码分支。
/// （`HashSet` 要求 trait 实现 `Hash + Eq`，与 `dyn` trait 对象不兼容，
/// 所以这里用 `Vec` + 线性扫描；适配器数量天然很少，开销可忽略。）
pub fn adapters() -> Vec<Box<dyn KernelAdapter>> {
    vec![Box::new(DshAdapter), Box::new(McodeAdapter::new())]
}

/// 按 `family` 字符串查询适配器。找不到时返回 `None`，调用方应使用
/// `Unsupported` 错误把 UI 引导到"内核族不支持"分支。
pub fn lookup(family: &str) -> Option<Box<dyn KernelAdapter>> {
    adapters().into_iter().find(|a| a.family() == family)
}

/// 通用内核适配器接口。
///
/// `Send + Sync` 是为了能让适配器存进全局注册表 / Tauri state。
pub trait KernelAdapter: Send + Sync {
    /// 内核族标识：对应 `kernels/<family>/` 下的目录归属。
    fn family(&self) -> &'static KernelFamily;

    /// 声明能力位集合。
    fn capabilities(&self) -> AdapterCapabilities;

    /// 描述适配器的人类可读名字（UI 上展示）。
    #[allow(dead_code, reason = "trait 方法，doc 说「UI 上展示」")]
    fn display_name(&self) -> &'static str;

    /// 定位版本安装根目录：`kernels/<family>/versions/<version>/`。
    ///
    /// P3 阶段新增的位置会优先；legacy `<dsh_home>/desktop[-dev]/kernels/<version>/`
    /// 作为兜底存在，以便现存用户平滑过渡。返回 `None` 表示新旧位置都
    /// 找不到，调用方应报 `VersionNotInstalled`。
    fn resolve_install_dir(&self, version: &str) -> Option<PathBuf>;

    /// 验证 `version` 字符串是否符合规范。DSH 默认是 semver，可由适配器
    /// 自定义更严格的版本形态。
    #[allow(dead_code, reason = "trait 方法，校验版本号是否适配本适配器")]
    fn validate_version(&self, version: &str) -> Result<(), String>;

    /// 准备实例目录：按内核族惯例创建 `home / profile / sessions / ...` 子目录，
    /// 并把 profile 模板与 `cordis.patch.yml`、`pnpm-workspace.yaml` 落盘。
    fn prepare_instance(&self, record: &InstanceRecord) -> Result<(), AdapterError>;

    /// 自定义技能目录列表。默认空——内核族不主动接入额外技能源。
    ///
    /// 返回的路径会被 `start` 注入到内核进程（具体 env 名 / 注入格式
    /// 由各 adapter 在 `start` 内部约定；DSH 端的接入方式需要 DSH
    /// 自身支持）。即使内核端**暂未消费**该注入，把路径放在这里也是
    /// 接口完整化的一部分——DSH 端升级后不需要再改 Xlink 代码。
    fn custom_skill_dirs(&self) -> Vec<PathBuf> {
        Vec::new()
    }

    /// 启动实例。`install_root` 是 `resolve_install_dir` 的结果；`node`
    /// 是 `node` 可执行文件路径；`logs_dir` 是内核 stdout/stderr 的落盘
    /// 目录（`<data_dir>/logs`，日志面板只扫这里）。
    ///
    /// 适配器必须设置 `DSH_HOME` 等环境变量，并把进程的 `cwd` 设到
    /// 实例 workspace。
    fn start(
        &self,
        record: &InstanceRecord,
        install_root: &Path,
        node: &Path,
        logs_dir: &Path,
    ) -> Result<std::process::Child, AdapterError>;
}

// ─── DSH 适配器 ──────────────────────────────────────────────────────────

/// 把一条启动失败落进 `kernel-start` 日志，并把同一个错误原样返回。
///
/// **`start()` 的每一条失败出口都要经过它**，不能只有进程派生那一支：用户看到的
/// 是对话框里一句话，关掉就没了，日志是事后唯一查得到的东西（2026-10-19：
/// 入口缺失、工作目录建不出来这些更常见的失败一条日志都没落，而文档叫用户
/// 「同时查看启动诊断和 kernel-start 日志」）。
fn start_failure(error: AdapterError) -> AdapterError {
    crate::shell::shell_events::record("kernel-start", &error.to_string());
    error
}

/// DeepSeek Harness 的具体实现。
///
/// P3 阶段负责：
/// - `DSH_HOME` = `kernels/dsh/instances/<id>/home/`
/// - profile = `<DSH_HOME>/profiles/<name>/`
/// - workspace = `kernels/dsh/instances/<id>/workspace/`
/// - 内核入口 = `kernels/dsh/versions/<version>/node_modules/@deepseek-ai/dsh/lib/bin.js`
///   （legacy：`<data_dir>/kernels/<version>/node_modules/@deepseek-ai/dsh/lib/bin.js`）
#[derive(Debug, Default)]
pub struct DshAdapter;

impl DshAdapter {
    /// 已安装内核自带的 profile 模板（读不到 ⇒ `None`，调用方用内置兜底）。
    fn installed_profile_template(record: &InstanceRecord) -> Option<Vec<String>> {
        let version = record.kernel_version.as_deref()?;
        let root = crate::kernel::lifecycle::kernel_dir(
            &crate::kernel::lifecycle::data_dir(&record.kernel_family),
            version,
        );
        crate::kernel::profile_manifest::installed_template_bundles(&root, &record.profile)
    }

    pub const KERNEL_BIN_REL: &'static str = "node_modules/@deepseek-ai/dsh/lib/bin.js";

    /// 给定实例返回 DSH 进程要使用的 `DSH_HOME`。
    pub fn dsh_home_for(record: &InstanceRecord) -> PathBuf {
        paths::instance_dsh_home(record.kernel_family.as_str(), record.id.as_str())
    }
}

impl KernelAdapter for DshAdapter {
    fn family(&self) -> &'static KernelFamily {
        KERNEL_FAMILY_DSH
    }

    fn capabilities(&self) -> AdapterCapabilities {
        // P3：DSH 适配器支持安装版本、profile 接线与 DSH_HOME env；
        // 不支持热重载（DSH 设计上要求重启实例）。
        AdapterCapabilities::from_iter([
            AdapterCapability::InstallVersion,
            AdapterCapability::ProfileWiring,
            AdapterCapability::DshHomeEnv,
        ])
    }

    fn display_name(&self) -> &'static str {
        "DeepSeek Harness"
    }

    fn resolve_install_dir(&self, version: &str) -> Option<PathBuf> {
        if paths::validate_id_component(version).is_err() {
            return None;
        }
        let new_path = paths::kernel_version_dir(KERNEL_FAMILY_DSH, version);
        if new_path.join(Self::KERNEL_BIN_REL).is_file() {
            return Some(new_path);
        }
        // 兜底：legacy `<dsh_home>/desktop[-dev]/kernels/<version>/`。
        // 实际位置由调用方通过 [`crate::kernel::lifecycle::data_dir`] 取到，再
        // 与 version 拼接。这里先打桩：让 caller 自己 fallback。
        None
    }

    fn validate_version(&self, version: &str) -> Result<(), String> {
        // DSH 用 semver（含可选 `-rc.N` 后缀）。允许空字符串与额外
        // 标识符——官方版本号会随时间演进，过于严格的形态校验会在
        // 升级到新命名规则时拒绝合法版本。
        if version.is_empty() {
            return Err("版本号不能为空".into());
        }
        Ok(())
    }

    fn custom_skill_dirs(&self) -> Vec<PathBuf> {
        // 壳管理的技能活动视图（设计稿 §9.1）——`<xlink_home>/skills/active/`。
        // 2026-09-30 实测：已装内核 0.2.0-rc.2 **不读** `DSH_CUSTOM_SKILL_DIRS`
        // （全树 3481 个 js/d.ts 无一处 `process.env.DSH_CUSTOM_SKILL_DIRS`），
        // 它只从 `cordis.patch.yml` 的插件配置读 `customSkillDirs`——所以真正
        // 接通内核的是 [`ensure_skill_wiring`] 写的那一行 loader 配置。
        // 这条 env 仍然留着：内核一旦补上回退（对齐 `agentsHome` 的既有写法），
        // 不必改壳就能生效，而在那之前它无害。
        vec![paths::skills_active_root()]
    }

    fn prepare_instance(&self, record: &InstanceRecord) -> Result<(), AdapterError> {
        paths::validate_id_component(&record.id).map_err(|e| AdapterError::Io(e.to_string()))?;
        paths::validate_id_component(&record.kernel_family)
            .map_err(|e| AdapterError::Io(e.to_string()))?;
        paths::validate_id_component(&record.profile)
            .map_err(|_e| AdapterError::InvalidProfile(record.profile.clone()))?;
        crate::shell::instance::ensure_instance_dirs(record)
            .map_err(|e| AdapterError::Io(e.to_string()))?;
        // profile 目录的初值由 `profile_manifest::seed` 一家写：清单的**形状**
        // 是内核的启动契约（缺 `dsh.profile.bundles` 时内核解析出零个插件就正常
        // 退出，见该模块文档的实测矩阵）。这里此前落的是一个不带 bundle 的 stub，
        // 于是每一次新建实例——包括每一次预检沙盒——都起不来内核。
        let home = Self::dsh_home_for(record);
        // 新实例的 profile 模板优先取**已安装内核**里的真实模板：上游随版本
        // 增删默认 bundle 时壳不用跟着改；读不到时退回内置兜底。两者不同时留
        // 一条日志，升级内核后「这层官方能力是谁加进来的」可查。
        let template = Self::installed_profile_template(record);
        if let Some(bundles) = &template {
            let fallback = profile_manifest::template_bundles(&record.profile);
            if bundles != &fallback {
                crate::shell::shell_events::record(
                    "profile-template",
                    &format!(
                        "profile {} 按内核模板落盘：{}（内置兜底：{}）",
                        record.profile,
                        bundles.join(", "),
                        fallback.join(", ")
                    ),
                );
            }
        }
        profile_manifest::seed(
            &home.join("profiles").join(&record.profile),
            &record.profile,
            template.as_deref(),
        )
        .map_err(|e| AdapterError::Io(format!("无法准备实例 profile 目录：{e}")))?;
        // dsh-app-boot 要求 `cordis.patch.yml`（可缺席）是**顶层 YAML 数组**
        // （loader patch 条目列表）。P3 起的占位模板曾写成 `schema_version: 1`
        // 映射——内核从不读默认 `~/.dsh` 下不存在的同名文件所以多年无恙，而
        // e0cb7e6 把启动切到实例 DSH_HOME 后内核首次真正读到它，启动即
        // `fatal uncaught exception`（exit status 1），且安全模式不触及该文件、
        // 重试永远复现。这里除首次写入正确模板外，还把历史构建写出的坏模板
        // **字节级匹配**后原位改写；用户或内核写入的任何其他内容不动。
        const PATCH_YML_BROKEN: &str = "# dsh-xlink managed cordis patch\nschema_version: 1\n";
        // 早期构建写出的**合法**占位模板，现在已是历史形状。它同样是「没有
        // 接线」的状态，且顶层的 `[]` 与后面追加的 patch 条目不能共存于同一个
        // YAML 文档（空流式序列已经结束了一个文档），因此一并按字节匹配后重写。
        const PATCH_YML_LEGACY: &str = "# dsh-xlink managed cordis patch\n[]\n";
        const PATCH_YML_HEADER: &str = "# dsh-xlink managed cordis patch\n";
        let patch_yml = home.join("cordis.patch.yml");
        let _patch_guard = crate::lock(&profile_manifest::PATCH_MUTATION);
        if record
            .kernel_version
            .as_deref()
            .and_then(|version| semver::Version::parse(version).ok())
            .is_some_and(|version| (version.major, version.minor) >= (0, 3))
        {
            for path in [
                home.join("profiles")
                    .join(&record.profile)
                    .join("cordis.patch.yml"),
                patch_yml.clone(),
            ] {
                let migrate = || -> std::io::Result<()> {
                    let text = match std::fs::read_to_string(&path) {
                        Ok(text) => text,
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                        Err(error) => return Err(error),
                    };
                    if let Some(next) =
                        crate::kernel::patch_file::remove_empty_agent_loop_config(&text)
                    {
                        crate::shell::atomic_write::atomic_write_preserving_permissions(
                            &path,
                            next.as_bytes(),
                        )?;
                    }
                    Ok(())
                };
                migrate().map_err(|error| {
                    AdapterError::Io(format!(
                        "无法迁移 Agent Loop 配置（{}）：{error}",
                        path.display()
                    ))
                })?;
            }
        }
        let existing = match std::fs::read_to_string(&patch_yml) {
            Ok(text) if text == PATCH_YML_BROKEN || text == PATCH_YML_LEGACY => {
                PATCH_YML_HEADER.to_string()
            }
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                PATCH_YML_HEADER.to_string()
            }
            Err(error) => return Err(AdapterError::Io(error.to_string())),
        };
        // 技能接线写不进去**不能让工作台起不来**（少一批技能 ≠ 内核不可用），
        // 但它是「用户看得见后果」的动作，必须留下可查的痕迹。
        match crate::kernel::skill_wiring::ensure_skill_wiring(
            &existing,
            &paths::skills_active_root(),
        ) {
            Ok(next) if next != existing => {
                if let Err(error) = crate::shell::atomic_write::atomic_write_preserving_permissions(
                    &patch_yml,
                    next.as_bytes(),
                ) {
                    let line = format!(
                        "技能接线写入失败（{}）：{error}；工作台看不到壳管理的技能",
                        patch_yml.display()
                    );
                    crate::shell::shell_events::record("skill-wiring", &line);
                    eprintln!("{line}");
                }
            }
            Ok(_) => {}
            Err(why) => {
                let line = format!("跳过技能接线（{why}）：{}", patch_yml.display());
                crate::shell::shell_events::record("skill-wiring", &line);
                eprintln!("{line}");
            }
        }
        // OpenDesign 模型路由（pi-ai 自定义 provider 行）：与技能接线同一套 patch 纪律，
        // 失败也不阻断工作台启动；后续登录/账号同步依赖这条路由，失败会记进事件日志。
        // 旧内核没有 `@deepseek-ai/dsh-llm-pi-ai/provider` 子路径时不写，避免 loader 启动失败。
        let supports_opendesign = record.kernel_version.as_deref().is_some_and(|version| {
            let root = crate::kernel::lifecycle::kernel_dir(
                &crate::kernel::lifecycle::data_dir(&record.kernel_family),
                version,
            );
            crate::kernel::opendesign_wiring::kernel_supports_provider_row(&root)
        });
        if supports_opendesign {
            let profile_patch = home
                .join("profiles")
                .join(&record.profile)
                .join("cordis.patch.yml");
            let fail = |line: String| {
                crate::shell::shell_events::record("opendesign-wiring", &line);
                eprintln!("{line}");
            };
            let current = match std::fs::read_to_string(&profile_patch) {
                Ok(text) => Some(text),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(String::new()),
                Err(error) => {
                    fail(format!(
                        "读取 OpenDesign 路由接线失败（{}）：{error}",
                        profile_patch.display()
                    ));
                    None
                }
            };
            let profile_ready = match current {
                Some(current) => {
                    match crate::kernel::opendesign_wiring::ensure_opendesign_wiring(
                        &current, &existing,
                    ) {
                        Ok(next) if next == current => true,
                        Ok(next) => {
                            match crate::shell::atomic_write::atomic_write_preserving_permissions(
                                &profile_patch,
                                next.as_bytes(),
                            ) {
                                Ok(()) => true,
                                Err(error) => {
                                    fail(format!(
                                        "OpenDesign 路由接线写入失败（{}）：{error}；模型选择器可能看不到 OpenDesign",
                                        profile_patch.display()
                                    ));
                                    false
                                }
                            }
                        }
                        Err(why) => {
                            fail(format!(
                                "跳过 OpenDesign 路由接线（{why}）：{}",
                                profile_patch.display()
                            ));
                            false
                        }
                    }
                }
                None => false,
            };
            // 迁移旧版壳落在 home patch 的行：home patch 优先级更高，留着会让 profile 里的编辑不生效。
            if profile_ready {
                match std::fs::read_to_string(&patch_yml) {
                    Ok(current) => {
                        if current.contains(crate::kernel::opendesign_wiring::OPENDESIGN_ROW_ID) {
                            match crate::kernel::opendesign_wiring::remove_home_wiring(&current) {
                                Some(next)
                                    if !next.contains(
                                        crate::kernel::opendesign_wiring::OPENDESIGN_ROW_ID,
                                    ) =>
                                {
                                    if let Err(error) =
                                        crate::shell::atomic_write::atomic_write_preserving_permissions(
                                            &patch_yml,
                                            next.as_bytes(),
                                        )
                                    {
                                        fail(format!(
                                            "OpenDesign 路由接线迁移失败（{}）：{error}；home patch 仍会覆盖 profile 里的模型设置",
                                            patch_yml.display()
                                        ));
                                    }
                                }
                                _ => fail(format!(
                                    "未能清除 home patch 里的 OpenDesign 路由行（{}）；home patch 仍会覆盖 profile 里的模型设置",
                                    patch_yml.display()
                                )),
                            }
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => fail(format!(
                        "读取 home patch 失败（{}）：{error}；OpenDesign 路由可能仍被旧接线覆盖",
                        patch_yml.display()
                    )),
                }
            }
        }
        Ok(())
    }

    fn start(
        &self,
        record: &InstanceRecord,
        install_root: &Path,
        node: &Path,
        logs_dir: &Path,
    ) -> Result<std::process::Child, AdapterError> {
        let bin = install_root.join(Self::KERNEL_BIN_REL);
        let metadata = std::fs::metadata(&bin).map_err(|error| {
            // 「文件不存在」是**版本没装**，不是 I/O 故障——两者的出路不同
            // （去「内核版本」页装 / 重装 vs. 查磁盘与安全软件），
            // `VersionNotInstalled` 正是这个语义的变体，别让它只剩 mock 在构造。
            // 其它错误（拒绝访问、路径不是目录…）才是真 I/O 故障。
            if error.kind() == std::io::ErrorKind::NotFound {
                return start_failure(AdapterError::VersionNotInstalled {
                    family: record.kernel_family.clone(),
                    version: record.kernel_version.clone().unwrap_or_default(),
                });
            }
            start_failure(AdapterError::Io(format!(
                "检查内核入口失败（{}）：{error}。{}。日志目录：{}",
                bin.display(),
                crate::shell::error::io_error_guidance(&error),
                logs_dir.display()
            )))
        })?;
        if !metadata.is_file() {
            return Err(start_failure(AdapterError::Io(format!(
                "内核入口不是文件（{}）。请在「内核版本」页重新安装对应版本。日志目录：{}",
                bin.display(),
                logs_dir.display()
            ))));
        }
        let dsh_home = Self::dsh_home_for(record);
        if !dsh_home.join("profiles").join(&record.profile).is_dir() {
            return Err(start_failure(AdapterError::InvalidProfile(format!(
                "实例 {} 的 profile {} 目录尚未准备好",
                record.id, record.profile
            ))));
        }
        let node_dir = node.parent().unwrap_or_else(|| Path::new("."));
        let mut cmd = crate::shell::process::command_with_path_dirs(node, &[node_dir]);
        configure_startup_cache(&mut cmd, record, install_root);
        let port_arg = record.port.to_string();
        // `current_dir` 设到实例 workspace —— DSH 启动后写入的 cwd 派
        // 生路径会从这里展开。`record.workspace` 默认指向
        // `kernels/<family>/instances/<id>/workspace`，允许用户改成
        // 外部目录。
        let workspace = PathBuf::from(&record.workspace);
        std::fs::create_dir_all(&workspace).map_err(|error| {
            start_failure(AdapterError::Io(format!(
                "创建内核工作目录失败（{}）：{error}。{}。日志目录：{}",
                workspace.display(),
                crate::shell::error::io_error_guidance(&error),
                logs_dir.display()
            )))
        })?;
        cmd.arg(&bin)
            .arg("web")
            .arg("--no-open")
            .arg("--port")
            .arg(&port_arg)
            .current_dir(&workspace)
            .env("DSH_HOME", &dsh_home)
            // DSH 也接受 `DSH_PROFILE`，但官方默认 profile 仍走
            // `$DSH_HOME/profiles/<name>/`，此处显式声明以防命令覆盖。
            .env("DSH_PROFILE", &record.profile);
        // P5：把 [`custom_skill_dirs`] 通过 `DSH_CUSTOM_SKILL_DIRS` 注入
        // ——以 PATH 风格冒号分隔。**当前内核不消费它**（见 `custom_skill_dirs`
        // 的注释），接通靠的是 `prepare_instance` 写进 `cordis.patch.yml` 的
        // 接线行；这条 env 是给「内核补上回退」那天留的，空列表时**不**写，
        // 避免把空字符串污染到 DSH 端。
        let skill_dirs = self.custom_skill_dirs();
        if !skill_dirs.is_empty() {
            let joined = skill_dirs
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(ENV_PATH_SEP);
            cmd.env("DSH_CUSTOM_SKILL_DIRS", joined);
        }
        // 内嵌 openai-oauth 插件的本地桥接（P2）：接线行在实例 patch 里时
        // 注入地址与令牌；桥接起不来不阻断内核启动（见 bridge::launch_env）。
        crate::plugins::builtin::runtime::refresh_enabled(&dsh_home, &record.profile, install_root)
            .map_err(|error| {
                start_failure(AdapterError::Io(format!(
                    "{error}。日志目录：{}",
                    logs_dir.display()
                )))
            })?;
        // 上游 hook 脚本的可写状态目录（`CLAUDE_CONFIG_DIR`）。**必须显式指**：
        // ponytail 的脚本默认写 `<家目录>/.claude`，那是另一个工具的配置目录，
        // 与同机 Claude Code 的那份共用——两边互相覆盖档位而界面毫无异常。
        if let Some(spec) = crate::plugins::builtin::builtins::BUILTINS
            .iter()
            .find(|spec| spec.upstream.is_some())
        {
            cmd.env(
                "CLAUDE_CONFIG_DIR",
                crate::plugins::builtin::upstream::state_dir(&dsh_home, spec),
            );
        }
        // 内置插件的回环桥（`/ponytail-update` 与账号自动切换共用）。**起不来不阻断
        // 启动**：面板上的「检查更新」不依赖它，少一个能力不该让工作台起不来。
        let bridge_scope =
            crate::plugins::builtin::bridge::scope_key(&record.kernel_family, &record.id);
        crate::account_switch::broker::record_kernel_capability(&bridge_scope, install_root);
        if let Some((url, token)) =
            crate::plugins::builtin::bridge::launch(&dsh_home, &bridge_scope)
        {
            cmd.env(crate::plugins::builtin::bridge::URL_ENV, url);
            cmd.env(crate::plugins::builtin::bridge::TOKEN_ENV, token);
            cmd.env("XLINK_ACCOUNT_SWITCH_INSTANCE", &bridge_scope);
        }
        for (key, value) in crate::openai::bridge::launch_env(
            &dsh_home,
            &record.profile,
            &record.kernel_family,
            &record.id,
        ) {
            cmd.env(key, value);
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // 让 kill -pid 能回收整个进程组。
            unsafe {
                cmd.pre_exec(|| {
                    if libc::setsid() == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }

        let mut child = crate::shell::process::quiet(&mut cmd)
            .spawn()
            .map_err(|error| {
                start_failure(AdapterError::Io(format!(
                    "无法启动内核（Node：{}；入口：{}；工作目录：{}）：{error}。{}。日志目录：{}",
                    node.display(),
                    bin.display(),
                    workspace.display(),
                    crate::shell::error::io_error_guidance(&error),
                    logs_dir.display()
                )))
            })?;
        crate::shell::process::adopt_kernel_process(&child);
        if let Err(error) = crate::shell::process::attach_log_drainers(
            &mut child,
            logs_dir,
            &crate::kernel::lifecycle::kernel_log_spec(&record.kernel_family, &record.id),
        ) {
            crate::shell::process::terminate_process_tree(&mut child);
            return Err(start_failure(AdapterError::Io(format!(
                "无法接管内核日志（{}）：{error}。{}",
                logs_dir.display(),
                crate::shell::error::io_error_guidance(&error)
            ))));
        }
        Ok(child)
    }
}

// ─── MiniMax WebUI 适配器 ──────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McodeLaunchConfig {
    pub package_dir: PathBuf,
    pub miniapp_port: u16,
}

pub struct McodePrepared {
    node: PathBuf,
    entry: PathBuf,
    data_dir: PathBuf,
    workspace: PathBuf,
    port: u16,
    miniapp_port: u16,
    /// 进程树证据的落盘目标：壳被杀后，下一次启动靠它核对旧树是否已退出。
    #[cfg(not(windows))]
    tree_evidence: crate::kernel::mcode_tree::EvidenceTarget,
    /// 内置插件回环桥（地址 + 令牌）：MiniMax 服务进程继承这两个环境变量，
    /// 插件的 hook / MCP 子进程再由它读到。起不来是 None——少一项能力不该让
    /// 工作台起不来（与 DSH 内核那条同口径）。
    bridge_env: Option<(String, String)>,
}

pub(crate) struct McodeProcess {
    pub(crate) child: std::process::Child,
    #[cfg(windows)]
    job: crate::kernel::mcode_job::McodeJob,
    #[cfg(windows)]
    assignment_error: Option<String>,
    #[cfg(windows)]
    forced_unacknowledged: bool,
    // Unix：根进程 + 已观察到的后代。脱离进程组的那些（setsid / 被
    // reparent）只有这里有名字——进程组收尾杀不到它们。
    #[cfg(not(windows))]
    tree: crate::kernel::mcode_tree::McodeTree,
}

impl McodeProcess {
    pub(crate) fn id(&self) -> u32 {
        self.child.id()
    }

    #[cfg(windows)]
    pub(crate) fn owned_tree_empty(&self) -> Result<bool, String> {
        if self.assignment_error.is_some() {
            return Ok(false);
        }
        self.job
            .active_count()
            .map(|count| count == 0)
            .map_err(|error| format!("无法检查 MiniMax 进程树：{error}"))
    }

    /// Unix：进程树是否已空。跟踪器知道根与全部后代（含脱离进程组的那些），
    /// 已知 pid 全部不在、且当前进程表里没有根的后代才算空。
    #[cfg(not(windows))]
    pub(crate) fn owned_tree_empty(&self) -> Result<bool, String> {
        self.tree.empty()
    }

    pub(crate) fn release(&mut self) -> std::io::Result<()> {
        use std::io::Write;
        #[cfg(windows)]
        if let Some(error) = &self.assignment_error {
            return Err(std::io::Error::other(format!(
                "无法建立 MiniMax 独立进程归属：{error}"
            )));
        }
        // Unix 同样先固定组长身份，不能让服务先派生后代再补归属。
        #[cfg(not(windows))]
        self.tree.capture().map_err(std::io::Error::other)?;
        let stdin = self
            .child
            .stdin
            .as_mut()
            .ok_or_else(|| std::io::Error::other("MiniMax 启动器通道不存在"))?;
        stdin.write_all(&[1])?;
        stdin.flush()
    }

    pub(crate) fn owns_pid(&self, pid: u32) -> bool {
        #[cfg(windows)]
        {
            self.assignment_error.is_none() && self.job.contains_pid(pid).unwrap_or(false)
        }
        #[cfg(not(windows))]
        {
            self.tree.contains_pid(pid).unwrap_or(false)
        }
    }

    pub(crate) fn stop(&mut self, acknowledge_forced: bool) -> Result<(), String> {
        #[cfg(windows)]
        {
            use std::io::Write;
            if self.forced_unacknowledged && !acknowledge_forced {
                return Err("MiniMax 未能正常退出，已强制停止；请确认后重试停止以清理记录".into());
            }
            if self.assignment_error.is_some() {
                // The launcher was never released, so it cannot have spawned
                // WebUI. Close its pipe and terminate via its owned handle.
                drop(self.child.stdin.take());
                let _ = self.child.kill();
                self.job
                    .stop()
                    .map_err(|error| format!("无法确认 MiniMax 启动器已停止：{error}"))?;
            } else if self
                .job
                .active_count()
                .map_err(|error| format!("无法检查 MiniMax 进程树：{error}"))?
                != 0
            {
                let request = self
                    .child
                    .stdin
                    .as_mut()
                    .ok_or_else(|| std::io::Error::other("MiniMax 控制通道不可用"))
                    .and_then(|stdin| {
                        stdin.write_all(&[2])?;
                        stdin.flush()
                    });
                let graceful = request.is_ok()
                    && self
                        .job
                        .wait_empty(std::time::Duration::from_secs(10))
                        .is_ok();
                if !graceful {
                    self.forced_unacknowledged = true;
                    self.job.stop().map_err(|error| {
                        format!("MiniMax 正常退出失败，强制停止也无法确认：{error}")
                    })?;
                    return Err(
                        "MiniMax 未能正常退出，已强制停止；请确认后重试停止以清理记录".into(),
                    );
                }
            }
            self.forced_unacknowledged = false;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            loop {
                match self.child.try_wait() {
                    Ok(Some(_)) => return Ok(()),
                    Err(error) => return Err(format!("无法确认 MiniMax 启动器退出：{error}")),
                    Ok(None) if std::time::Instant::now() < deadline => {
                        std::thread::sleep(std::time::Duration::from_millis(50))
                    }
                    Ok(None) => return Err("无法确认 MiniMax 启动器退出".into()),
                }
            }
        }
        #[cfg(not(windows))]
        {
            use crate::kernel::lifecycle::StopOutcome;
            use crate::shell::process::GroupStopOutcome;
            let _ = acknowledge_forced;
            // 先按既有惯例收进程组（TERM → 有界等待 → KILL），再由跟踪器
            // 收尾脱离进程组的后代，最后做一次终局扫描确认整棵树已空。
            // 发 TERM 前补拍：组长退出后后代会被 reparent，届时已无法沿父链发现。
            let capture = self.tree.capture();
            let group = crate::kernel::lifecycle::stop(&mut self.child);
            let tree = self.tree.stop();
            let failure = match (&group, &tree) {
                (StopOutcome::Stopped, GroupStopOutcome::Stopped) => capture.err().map(|reason| {
                    format!("MiniMax 进程组已停止，但停止前无法完整记录后代：{reason}。记录已保留，请检查日志后重试")
                }),
                (_, GroupStopOutcome::Unknown(reason)) => Some(format!(
                    "无法确认 MiniMax 子进程树是否已停止：{reason}。停止记录已保留，请稍后重试；也可先在活动监视器里确认它是否仍在运行"
                )),
                (StopOutcome::Unknown(reason), _) => Some(format!(
                    "无法确认 MiniMax 进程是否已停止：{reason}。停止记录已保留，请稍后重试"
                )),
                _ => Some(
                    "MiniMax 仍有进程在运行：已发送终止信号，但进程组或它派生的进程仍未退出。请在活动监视器中结束后重试"
                        .to_string(),
                ),
            };
            match failure {
                Some(reason) => Err(reason),
                None => Ok(()),
            }
        }
    }
}

// The launcher does not execute user preloads or start WebUI until the shell
// has assigned it to its dedicated Job and persisted the PID record.
#[cfg(windows)]
pub(super) const MCODE_WINDOWS_LAUNCHER: &str = r#"
const { spawn } = require('node:child_process');
let logFd = 'ignore';
try {
  const logPath = process.env.DSH_XLINK_MCODE_LOG_FILE;
  if (logPath) logFd = require('node:fs').openSync(logPath, 'a');
} catch {}
const options = process.env.DSH_XLINK_MCODE_NODE_OPTIONS;
delete process.env.DSH_XLINK_MCODE_NODE_OPTIONS;
if (options !== undefined) process.env.NODE_OPTIONS = options;
let started = false;
let child;
let stopping = false;
const hook = 'process.on("message", m => { if (m === "dsh-xlink-stop" && process.listenerCount("SIGTERM") > 0) process.emit("SIGTERM"); });';
function requestStop() {
  stopping = true;
  if (!child || !child.connected) return;
  try { child.send('dsh-xlink-stop', () => {}); } catch {}
}
const retryStop = setInterval(() => { if (stopping) requestStop(); }, 250);
retryStop.unref();
process.stdin.on('data', bytes => {
  for (const byte of bytes) {
    if (byte === 1 && !started) {
      started = true;
      child = spawn(process.execPath, ['--import', 'data:text/javascript,' + encodeURIComponent(hook), process.argv[1]], { stdio: ['ignore', logFd, logFd, 'ipc'], windowsHide: true, env: process.env });
      child.once('error', () => process.exit(1));
      child.once('exit', code => process.exit(code === 0 ? 0 : 1));
    } else if (byte === 2 && started) requestStop();
    else { process.exit(1); return; }
  }
});
process.stdin.on('end', () => { if (!started) process.exit(1); else requestStop(); });
process.stdin.resume();
"#;

/// MiniMax 在通用适配器表里的占位。
///
/// **mcode 不走通用链路**：受管安装、子进程与工作台窗口都由
/// [`crate::kernel::mcode_service`] 负责（`prepare_launch` / `spawn_prepared`）。
/// 这里保留一个 trait 实现，是为了让 `lookup("mcode")` 在通用调用方（插件
/// 中央库、预检、沙盒）那里返回一个**什么都不做**的适配器——它们按 family
/// 分派，而 mcode 的插件与技能由 `plugins/builtin/mcode_*` 与
/// `skills/mcode.rs` 单独管理，走通用链路会把 mcode 当成「没装」。
pub struct McodeAdapter;

impl McodeAdapter {
    pub const fn new() -> Self {
        McodeAdapter
    }

    pub(crate) fn validate_native(
        node: &Path,
        package_dir: &Path,
        logs_dir: &Path,
    ) -> Result<(), AdapterError> {
        let node_dir = node.parent().unwrap_or_else(|| Path::new("."));
        let mut check = crate::shell::process::command_with_path_dirs(node, &[node_dir]);
        check.arg("-e").arg("const r=require('module').createRequire(process.argv[1]);const D=r('better-sqlite3');new D(':memory:').close();r('node-pty')")
            .arg(crate::shell::paths::plain_path(&package_dir.join("package.json")));
        let native = crate::shell::process::run_command_capture_with_timeout(
            check,
            "MiniMax 原生依赖检查",
            std::time::Duration::from_secs(15),
        )
        .map_err(|error| {
            AdapterError::Io(format!(
                "MiniMax 原生依赖检查失败：{error}。日志目录：{}",
                logs_dir.display()
            ))
        })?;
        if !native.0 {
            // 只给一句「加载失败」时，用户和排查的人都不知道是缺模块、ABI 不匹配
            // 还是别的；Node 的报错在 stderr，两路截断后一起带上。
            let detail: String = format!("{}{}", native.2, native.1)
                .trim()
                .chars()
                .take(600)
                .collect();
            return Err(AdapterError::Io(format!(
                "MiniMax 的 SQLite 或终端依赖无法由当前 Node 加载：{detail}。请按安装说明重装原生依赖"
            )));
        }
        Ok(())
    }

    /// 检查用户指定的 npm 包，不修改包目录。
    pub fn validate_package(package_dir: &Path) -> Result<PathBuf, AdapterError> {
        let package_dir = package_dir.canonicalize().map_err(|error| {
            AdapterError::Io(format!(
                "无法读取 MiniMax 安装目录：{error}。请重新选择安装位置"
            ))
        })?;
        let manifest = package_dir.join("package.json");
        let resolved_manifest = manifest.canonicalize().map_err(|error| {
            AdapterError::Io(format!(
                "无法读取 MiniMax 包信息：{error}。请重新安装或选择安装目录"
            ))
        })?;
        if !resolved_manifest.starts_with(&package_dir) {
            return Err(AdapterError::Io(
                "MiniMax 包信息不在安装目录内，请重新选择安装目录".into(),
            ));
        }
        let metadata = std::fs::metadata(&manifest).map_err(|error| {
            AdapterError::Io(format!(
                "无法读取 MiniMax 包信息：{error}。请重新安装或选择安装目录"
            ))
        })?;
        if !metadata.is_file() || metadata.len() > 128 * 1024 {
            return Err(AdapterError::Io(
                "MiniMax 包信息无效，请重新选择安装目录".into(),
            ));
        }
        let bytes =
            std::fs::read(&manifest).map_err(|error| AdapterError::Io(error.to_string()))?;
        let manifest: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|_| AdapterError::Io("MiniMax 包信息无法解析，请重新安装该包".into()))?;
        if manifest["name"].as_str() != Some("@minimax-webui/minimax-code")
            || !manifest["version"]
                .as_str()
                .is_some_and(crate::kernel::mcode_install::supported_version)
            || manifest["bin"]["mcode-webui"].as_str() != Some("bin/mcode-webui.mjs")
        {
            return Err(AdapterError::Unsupported(
                "请选择 @minimax-webui/minimax-code 的安装目录（包名或工作台入口不符）".into(),
            ));
        }
        let entry = package_dir
            .join("bin/mcode-webui.mjs")
            .canonicalize()
            .map_err(|error| {
                AdapterError::Io(format!("MiniMax 工作台入口不存在：{error}。请重新安装该包"))
            })?;
        if !entry.starts_with(&package_dir) || !entry.is_file() {
            return Err(AdapterError::Io(
                "MiniMax 工作台入口不在安装目录内，请重新选择安装目录".into(),
            ));
        }
        Ok(entry)
    }

    /// 按用户明确选择的包和端口启动，不走 DSH 安装目录回退。
    pub fn prepare_launch(
        &self,
        record: &InstanceRecord,
        config: &McodeLaunchConfig,
        node: &Path,
        logs_dir: &Path,
    ) -> Result<McodePrepared, AdapterError> {
        if record.kernel_family != KERNEL_FAMILY_MCODE {
            return Err(AdapterError::Unsupported(
                "MiniMax 启动要求 mcode 实例".into(),
            ));
        }
        paths::validate_id_component(&record.id).map_err(|error| AdapterError::Io(error.into()))?;
        if record.port == 0 || config.miniapp_port == 0 || record.port == config.miniapp_port {
            return Err(AdapterError::Io(
                "MiniMax 工作台与应用端口必须是不同的有效端口".into(),
            ));
        }
        if !node.is_absolute() {
            return Err(AdapterError::Io(
                "请为 MiniMax 选择绝对路径的 Node.js 可执行文件".into(),
            ));
        }
        // 交给我们自己的 node 子进程的路径不能带 Windows verbatim 前缀：
        // Node 的模块解析与主模块加载都不认 `\\?\`（症状是 lstat 'C:' 失败）。
        let node = crate::shell::paths::plain_path(&node.canonicalize().map_err(|error| {
            AdapterError::Io(format!("无法读取所选 Node.js：{error}。请重新选择 Node.js"))
        })?);
        let entry = crate::shell::paths::plain_path(&Self::validate_package(&config.package_dir)?);
        let package_dir = crate::shell::paths::plain_path(
            &config.package_dir.canonicalize().map_err(|error| {
                AdapterError::Io(format!(
                    "无法读取 MiniMax 安装目录：{error}。请重新选择安装位置"
                ))
            })?,
        );
        let node_version = crate::node::detect::version_of(&node)
            .ok_or_else(|| AdapterError::Io("无法运行选定的 Node.js，请检查路径并重试".into()))?;
        if !mcode_node_supported(&node_version) {
            return Err(AdapterError::Unsupported(format!(
                "Node.js {node_version} 不符合 MiniMax 要求，请使用 22.19+ 的 22.x 或 24.2 至 26.x"
            )));
        }
        self.prepare_instance(record)?;
        let data_dir = paths::instance_dsh_home(KERNEL_FAMILY_MCODE, &record.id);
        #[cfg(windows)]
        if node_version.trim().trim_start_matches('v') == "26.12.0" {
            let canonical = data_dir
                .canonicalize()
                .map_err(|error| AdapterError::Io(format!("无法核对 MiniMax 数据目录：{error}")))?;
            let path = canonical.to_str().ok_or_else(|| {
                AdapterError::Io(
                    "无法核对 MiniMax 数据目录的路径长度，请使用有效的 Windows 路径".into(),
                )
            })?;
            validate_mcode_windows_data_path(path)?;
        }
        Self::validate_native(&node, &package_dir, logs_dir)?;
        let workspace = PathBuf::from(&record.workspace);
        std::fs::create_dir_all(&workspace).map_err(|error| {
            AdapterError::Io(format!(
                "创建 MiniMax 工作目录失败：{error}。日志目录：{}",
                logs_dir.display()
            ))
        })?;
        // 官网对话引用的 MCP server 与记忆 hook 都经这条回环桥拿数据/凭据。
        // 桥在 MiniMax 启动前落到这里，由 `spawn_prepared` 注入服务进程环境。
        let bridge_env = crate::plugins::builtin::bridge::launch(
            &data_dir,
            &crate::plugins::builtin::bridge::scope_key(KERNEL_FAMILY_MCODE, &record.id),
        );
        Ok(McodePrepared {
            node,
            entry,
            data_dir,
            workspace,
            port: record.port,
            miniapp_port: config.miniapp_port,
            bridge_env,
            #[cfg(not(windows))]
            tree_evidence: crate::kernel::mcode_tree::EvidenceTarget {
                path: paths::instance_process_tree_file(KERNEL_FAMILY_MCODE, &record.id),
                owner: crate::kernel::mcode_tree::evidence_owner(
                    &record.id,
                    record.port,
                    crate::shell::settings::current_mode().as_str(),
                ),
            },
        })
    }

    pub(crate) fn spawn_prepared(
        &self,
        prepared: &McodePrepared,
        log_path: &Path,
    ) -> Result<McodeProcess, AdapterError> {
        let node_dir = prepared.node.parent().unwrap_or_else(|| Path::new("."));
        let mut command =
            crate::shell::process::command_with_path_dirs(&prepared.node, &[node_dir]);
        #[cfg(windows)]
        let launcher = MCODE_WINDOWS_LAUNCHER;
        #[cfg(not(windows))]
        let launcher = include_str!("mcode-unix-launcher.cjs");
        command.arg("-e").arg(launcher).arg(&prepared.entry);
        // 预加载只交给服务，不能让用户脚本抢先运行或占用启动器控制管道。
        command.env_remove("NODE_OPTIONS");
        match std::env::var("NODE_OPTIONS")
            .ok()
            .and_then(|value| crate::shell::node_options::sanitize(&value))
        {
            Some(value) => {
                command.env("DSH_XLINK_MCODE_NODE_OPTIONS", value);
            }
            None => {
                command.env_remove("DSH_XLINK_MCODE_NODE_OPTIONS");
            }
        }
        command.stdin(Stdio::piped());
        command
            .current_dir(&prepared.workspace)
            .env("MINIMAX_DATA_DIR", &prepared.data_dir)
            .env("WEBUI_HOST", "127.0.0.1")
            .env("WEBUI_SERVER_PORT", prepared.port.to_string())
            .env("WEBUI_MINIAPP_PORT", prepared.miniapp_port.to_string())
            .env("WEBUI_OPEN_BROWSER", "0")
            // 启动器把服务自己的 stdout/stderr 追加进这份日志；壳只拿得到退出码时，
            // 真正的报错（例如迁移锁）只能靠它。
            .env("DSH_XLINK_MCODE_LOG_FILE", log_path)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some((url, token)) = &prepared.bridge_env {
            command
                .env(crate::plugins::builtin::bridge::URL_ENV, url)
                .env(crate::plugins::builtin::bridge::TOKEN_ENV, token);
        }
        crate::shell::env::apply_proxy_env(&mut command);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            unsafe {
                command.pre_exec(|| {
                    if libc::setsid() == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        #[cfg(windows)]
        let job = crate::kernel::mcode_job::McodeJob::create().map_err(|error| {
            AdapterError::Io(format!(
                "无法创建 MiniMax 独立进程组：{error}。日志：{}",
                log_path.display()
            ))
        })?;
        let child = crate::shell::process::quiet(&mut command)
            .spawn()
            .map_err(|error| {
                AdapterError::Io(format!(
                    "启动 MiniMax 工作台失败：{error}。日志：{}",
                    log_path.display()
                ))
            })?;
        #[cfg(windows)]
        let assignment_error = job.assign(&child).err().map(|error| error.to_string());
        #[cfg(not(windows))]
        crate::shell::process::adopt_kernel_process(&child);
        // Unix：从这一刻起跟踪整棵子树（脱离进程组的后代也在册）。
        #[cfg(not(windows))]
        let tree = crate::kernel::mcode_tree::McodeTree::start(
            child.id(),
            Some(prepared.tree_evidence.clone()),
        );
        Ok(McodeProcess {
            child,
            #[cfg(windows)]
            job,
            #[cfg(windows)]
            assignment_error,
            #[cfg(windows)]
            forced_unacknowledged: false,
            #[cfg(not(windows))]
            tree,
        })
    }
}

// shortcut: MiniMax 0.1.7 + Node 26.12.0 backup fails at 252 UTF-16 units;
// keep a conservative limit until another Windows package/Node pair is verified.
#[cfg(any(windows, test))]
fn validate_mcode_windows_data_path(canonical_path: &str) -> Result<(), AdapterError> {
    let length = if let Some(unc) = canonical_path.strip_prefix(r"\\?\UNC\") {
        2 + unc.encode_utf16().count()
    } else {
        canonical_path
            .strip_prefix(r"\\?\")
            .unwrap_or(canonical_path)
            .encode_utf16()
            .count()
    };
    if length > 140 {
        return Err(AdapterError::Io(format!(
            "MiniMax 数据目录路径过长（{length}，此版本建议不超过 140 个 UTF-16 单元），Windows 上备份可能无法创建。请使用更短的 DSH_XLINK_HOME 后重新配置工作台；原实例数据不会被自动搬迁或删除。"
        )));
    }
    Ok(())
}

pub(crate) fn mcode_node_supported(version: &str) -> bool {
    let mut parts = version.trim().trim_start_matches('v').split('.');
    let Some(major) = parts.next().and_then(|part| part.parse::<u32>().ok()) else {
        return false;
    };
    let Some(minor) = parts.next().and_then(|part| part.parse::<u32>().ok()) else {
        return false;
    };
    if parts
        .next()
        .and_then(|part| part.parse::<u32>().ok())
        .is_none()
        || parts.next().is_some()
    {
        return false;
    }
    matches!((major, minor), (22, 19..) | (24, 2..) | (25..=26, _))
}

impl Default for McodeAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl KernelAdapter for McodeAdapter {
    fn family(&self) -> &'static KernelFamily {
        // `KernelFamily = str`（P2 引入的类型别名）—— `&'static str`
        // 直接满足 trait 方法签名，无需转换。
        KERNEL_FAMILY_MCODE
    }

    fn capabilities(&self) -> AdapterCapabilities {
        // 不声明任何能力——通用链路据此不渲染「安装 / 同步 / 接线」按钮，
        // 也不该把 mcode 拉进 DSH 的插件中央库（mcode 的插件另有一条路）。
        AdapterCapabilities::NONE
    }

    fn display_name(&self) -> &'static str {
        "MiniMax Code"
    }

    fn resolve_install_dir(&self, _version: &str) -> Option<PathBuf> {
        // 不解析安装目录：mcode 的安装目录由 `mcode_install` 管，通用链路
        // 拿到 `None` 会走 legacy / 兜底，不会把 mcode 误当成 DSH 内核。
        None
    }

    fn validate_version(&self, version: &str) -> Result<(), String> {
        if crate::kernel::mcode_install::supported_version(version) {
            Ok(())
        } else {
            Err(format!("MiniMax 版本号不合法：{version}"))
        }
    }

    fn prepare_instance(&self, record: &InstanceRecord) -> Result<(), AdapterError> {
        if record.kernel_family != KERNEL_FAMILY_MCODE {
            return Err(AdapterError::Unsupported("MiniMax 要求 mcode 实例".into()));
        }
        paths::validate_id_component(&record.id).map_err(|error| AdapterError::Io(error.into()))?;
        std::fs::create_dir_all(paths::instance_dsh_home(KERNEL_FAMILY_MCODE, &record.id))
            .map_err(|error| AdapterError::Io(format!("创建 MiniMax 数据目录失败：{error}")))
    }

    fn start(
        &self,
        record: &InstanceRecord,
        _install_root: &Path,
        _node: &Path,
        _logs_dir: &Path,
    ) -> Result<std::process::Child, AdapterError> {
        // 不走通用启动路径：mcode 的进程由 `mcode_service::start` 拉起
        // （它自己管端口归属、进程树与记忆桥），这里只负责让通用调用方
        // 拿到一个明确的「这条家族不走这里」。
        Err(AdapterError::VersionNotInstalled {
            family: record.kernel_family.clone(),
            version: record.kernel_version.clone().unwrap_or_default(),
        })
    }
}

// ─── 兼容期工具函数 ──────────────────────────────────────────────────────

/// 给定实例 + 适配器，按"新位置优先 / legacy 兜底"解析内核入口。
///
/// 返回 `Ok(install_root)` 表示找到了 `node_modules/@deepseek-ai/dsh/lib/bin.js`；
/// 返回 `Err(AdapterError::VersionNotInstalled)` 表示两处都没有。
#[allow(dead_code, reason = "lib.rs 的死代码策略段点名的「第二内核接入入口」…")]
pub fn resolve_install_root(
    record: &InstanceRecord,
    legacy_install_root: &Path,
) -> Result<PathBuf, AdapterError> {
    if let Some(adapter) = lookup(record.kernel_family.as_str()) {
        if let Some(version) = record.kernel_version.as_deref() {
            if let Some(new_path) = adapter.resolve_install_dir(version) {
                return Ok(new_path);
            }
        }
        let _ = adapter; // 不使用，避免未使用告警
    }
    // Legacy 兜底：调用方传入的 `legacy_install_root` 仍可能是
    // `<dsh_home>/desktop[-dev]/`（dev/release 共享）。
    let bin = legacy_install_root
        .join("kernels")
        .join(record.kernel_version.as_deref().unwrap_or(""));
    if bin.join(DshAdapter::KERNEL_BIN_REL).is_file() {
        return Ok(bin);
    }
    Err(AdapterError::VersionNotInstalled {
        family: record.kernel_family.clone(),
        version: record.kernel_version.clone().unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::instance::InstanceRecord;
    use crate::shell::paths;
    use crate::tests::scoped_xlink_home;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "dsh-xlink-adapter-{}-{}-{}",
            label,
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_record() -> InstanceRecord {
        InstanceRecord::new("default", KERNEL_FAMILY_DSH, 3090, 1700000000000)
    }

    #[test]
    fn startup_cache_preloads_shell_code_and_keeps_state_in_instance_runtime() {
        use base64::Engine;
        let home = temp_dir("startup-cache");
        let guard = scoped_xlink_home(&home);
        let record = sample_record();
        let kernel = home.join("readonly-kernel");
        let mut command = std::process::Command::new("node");
        configure_startup_cache(&mut command, &record, &kernel);
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args[0], "--import");
        let encoded = args[1]
            .to_str()
            .unwrap()
            .strip_prefix("data:text/javascript;base64,")
            .unwrap();
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .unwrap(),
            include_bytes!("startup-cache.mjs")
        );
        let env: std::collections::HashMap<_, _> = command.get_envs().collect();
        assert_eq!(
            env[std::ffi::OsStr::new("DSH_XLINK_KERNEL_ROOT")],
            Some(kernel.as_os_str())
        );
        let cache = paths::instance_runtime_dir(&record.kernel_family, &record.id)
            .join("module-resolve-cache.json");
        assert_eq!(
            env[std::ffi::OsStr::new("DSH_XLINK_RESOLVE_CACHE")],
            Some(cache.as_os_str())
        );
        assert!(!kernel.exists(), "配置缓存不能修改安装树");
        std::fs::remove_dir_all(&home).unwrap();
        drop(guard);
    }

    /// AdapterCapabilities 必须正确编码与解码。
    #[test]
    fn adapter_capabilities_round_trip() {
        let caps = AdapterCapabilities::from_iter([
            AdapterCapability::InstallVersion,
            AdapterCapability::ProfileWiring,
        ]);
        assert!(caps.contains(AdapterCapability::InstallVersion));
        assert!(caps.contains(AdapterCapability::ProfileWiring));
        assert!(!caps.contains(AdapterCapability::HotReload));
        assert_eq!(
            caps.list(),
            vec![
                AdapterCapability::InstallVersion,
                AdapterCapability::ProfileWiring,
            ]
        );
    }

    /// DshAdapter 声明能力位正确（Install + Wiring + DshHomeEnv，但无 HotReload）。
    #[test]
    fn dsh_adapter_declares_expected_capabilities() {
        let adapter = DshAdapter;
        let caps = adapter.capabilities();
        assert!(caps.contains(AdapterCapability::InstallVersion));
        assert!(caps.contains(AdapterCapability::ProfileWiring));
        assert!(caps.contains(AdapterCapability::DshHomeEnv));
        assert!(!caps.contains(AdapterCapability::HotReload));
    }

    /// lookup("dsh") 必须返回 DshAdapter；非空 family 都能找到（当前
    /// 只有 dsh）。
    #[test]
    fn lookup_finds_dsh() {
        let adapter = lookup(KERNEL_FAMILY_DSH).expect("dsh adapter");
        assert_eq!(adapter.family(), KERNEL_FAMILY_DSH);
        // 未知 family 返回 None。
        assert!(lookup("does-not-exist").is_none());
    }

    /// validate_version 必须拒绝空串，接受合法版本号。
    #[test]
    fn validate_version_rejects_empty() {
        let adapter = DshAdapter;
        assert!(adapter.validate_version("").is_err());
        assert!(adapter.validate_version("0.1.5-rc.1").is_ok());
        assert!(adapter.validate_version("v1.2.3").is_ok());
    }

    /// `resolve_install_dir` 在版本非法或目录不存在时返回 None。
    #[test]
    fn resolve_install_dir_returns_none_when_missing() {
        let home = temp_dir("resolve-none");
        let _xlink = scoped_xlink_home(&home);
        let adapter = DshAdapter;
        // 新位置 `kernels/dsh/versions/0.1.5/...` 不存在；返回 None。
        assert!(adapter.resolve_install_dir("0.1.5").is_none());
        std::fs::remove_dir_all(&home).ok();
    }

    #[test]
    fn prepare_instance_removes_the_saved_empty_agent_list_only_for_new_kernels() {
        let home = temp_dir("migrate-agent-loop");
        let _xlink = scoped_xlink_home(&home);
        let mut record = sample_record();
        let profile = DshAdapter::dsh_home_for(&record)
            .join("profiles")
            .join(&record.profile);
        std::fs::create_dir_all(&profile).unwrap();
        let path = profile.join("cordis.patch.yml");
        let original = "- id: agent-loop\n  name: \"@deepseek-ai/dsh-agent-loop\"\n  config:\n    agents: []\n    maxParallelToolCalls: 3\n";
        std::fs::write(&path, original).unwrap();
        record.kernel_version = Some("0.2.3-alpha.4".into());
        DshAdapter.prepare_instance(&record).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        record.kernel_version = Some("0.3.0-rc.1".into());
        DshAdapter.prepare_instance(&record).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            original.replace("    agents: []\n", "")
        );
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// `prepare_instance` 必须创建 profile 模板与 cordis.patch.yml 占位。
    #[test]
    fn prepare_instance_creates_dsh_home_layout() {
        let home = temp_dir("prepare");
        let _xlink = scoped_xlink_home(&home);
        let adapter = DshAdapter;
        let mut record = sample_record();
        record.kernel_version = Some("0.1.5-rc.1".into());
        // 先准备目录再 prepare。
        crate::shell::instance::ensure_instance_dirs(&record).expect("ensure dirs");
        adapter.prepare_instance(&record).expect("prepare");

        let dsh_home = DshAdapter::dsh_home_for(&record);
        let profile_pkg = dsh_home
            .join("profiles")
            .join(&record.profile)
            .join("package.json");
        let workspace_yml = dsh_home
            .join("profiles")
            .join(&record.profile)
            .join("pnpm-workspace.yaml");
        let patch_yml = dsh_home.join("cordis.patch.yml");
        assert!(
            profile_pkg.is_file(),
            "缺 profile package.json：{}",
            profile_pkg.display()
        );
        assert!(
            workspace_yml.is_file(),
            "缺 pnpm-workspace.yaml：{}",
            workspace_yml.display()
        );
        assert!(
            patch_yml.is_file(),
            "缺 cordis.patch.yml：{}",
            patch_yml.display()
        );
        // dsh-app-boot 要求顶层数组：壳管理的这份文件必须是一条 patch 列表，
        // 且列表里必须有技能接线行（否则工作台看不到壳管理的技能）。
        let patch_text = std::fs::read_to_string(&patch_yml).unwrap();
        assert!(
            patch_text.contains(crate::kernel::skill_wiring::SKILL_WIRING_ROW_ID),
            "cordis.patch.yml 缺技能接线行，实际：{patch_text:?}"
        );
        assert!(
            patch_text.contains(&crate::kernel::skill_wiring::skill_wiring_path_token(
                &paths::skills_active_root()
            )),
            "接线行必须指向共享活动视图，实际：{patch_text:?}"
        );
        assert!(
            !patch_text.lines().any(|line| line.trim() == "[]"),
            "顶层的 [] 会结束整个 YAML 文档，不能与后面的 patch 条目共存：{patch_text:?}"
        );
        // package.json 的形状是**内核的启动契约**，不是壳的记账簿。
        // 2026-10-06 前这里断言的是 `schema_version` 与 `kernel_family` 两个
        // 装饰字段——它们只存在于旧 stub 里，没有任何代码读过，本机真正跑得
        // 起来的实例也从来没有它们，而那份 stub 恰恰是内核起不来的原因。
        // 改钉真正决定成败的那两把钥匙。
        let text = std::fs::read_to_string(&profile_pkg).unwrap();
        let manifest: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(
            !profile_manifest::needs_repair(&manifest),
            "prepare_instance 落下的清单必须带 dependencies 与 dsh.profile.bundles，实际：{text}"
        );
        assert!(
            manifest["dsh"]["profile"]["bundles"]
                .as_array()
                .is_some_and(|b| b.iter().any(|x| x == "@deepseek-ai/dsh-web-app")),
            "web profile 必须带 web-app 层，实际：{text}"
        );
        std::fs::remove_dir_all(&home).ok();
    }

    /// 历史构建写出的坏模板（`schema_version: 1` 映射）必须被原位修复；
    /// 早期的合法占位模板（顶层 `[]`）也必须换成带接线行的列表。
    /// 用户改过的内容不得被删改，只允许在末尾追加壳自己的行。
    #[test]
    fn prepare_instance_repairs_broken_patch_template() {
        let home = temp_dir("patch-repair");
        let _xlink = scoped_xlink_home(&home);
        let adapter = DshAdapter;
        let record = sample_record();
        crate::shell::instance::ensure_instance_dirs(&record).expect("ensure dirs");
        let patch_yml = DshAdapter::dsh_home_for(&record).join("cordis.patch.yml");
        let active = paths::skills_active_root();
        std::fs::create_dir_all(patch_yml.parent().unwrap()).unwrap();

        // 坏模板：字节级匹配历史构建的输出 → 修复。
        std::fs::write(
            &patch_yml,
            "# dsh-xlink managed cordis patch\nschema_version: 1\n",
        )
        .unwrap();
        adapter.prepare_instance(&record).expect("prepare");
        let repaired = std::fs::read_to_string(&patch_yml).unwrap();
        assert!(
            repaired.contains(crate::kernel::skill_wiring::SKILL_WIRING_ROW_ID)
                && repaired.contains(&crate::kernel::skill_wiring::skill_wiring_path_token(
                    &active
                )),
            "坏模板必须被改写成带技能接线的列表，实际：{repaired:?}"
        );

        // 早期的合法占位模板：顶层 `[]` 同样要换成带接线行的列表。
        std::fs::write(&patch_yml, "# dsh-xlink managed cordis patch\n[]\n").unwrap();
        adapter.prepare_instance(&record).expect("prepare");
        let upgraded = std::fs::read_to_string(&patch_yml).unwrap();
        assert!(
            upgraded.contains(crate::kernel::skill_wiring::SKILL_WIRING_ROW_ID)
                && !upgraded.lines().any(|line| line.trim() == "[]"),
            "旧占位模板必须被升级成带接线的列表，实际：{upgraded:?}"
        );

        // 用户自己的 patch 条目：不得被覆盖，只在其后追加壳的行。
        std::fs::write(&patch_yml, "- my: patch\n").unwrap();
        adapter.prepare_instance(&record).expect("prepare");
        let merged = std::fs::read_to_string(&patch_yml).unwrap();
        assert!(
            merged.starts_with("- my: patch\n"),
            "用户自己的 patch 内容不得被覆盖，实际：{merged:?}"
        );
        assert!(
            merged.contains(crate::kernel::skill_wiring::SKILL_WIRING_ROW_ID),
            "壳的接线行必须追加在用户内容之后，实际：{merged:?}"
        );
        std::fs::remove_dir_all(&home).ok();
    }

    /// 接线行必须幂等：反复 prepare 不该让文件无限增长。
    #[test]
    fn prepare_instance_writes_skill_wiring_once() {
        let home = temp_dir("patch-idempotent");
        let _xlink = scoped_xlink_home(&home);
        let adapter = DshAdapter;
        let record = sample_record();
        crate::shell::instance::ensure_instance_dirs(&record).expect("ensure dirs");
        adapter.prepare_instance(&record).expect("prepare");
        let patch_yml = DshAdapter::dsh_home_for(&record).join("cordis.patch.yml");
        let first = std::fs::read_to_string(&patch_yml).unwrap();
        adapter.prepare_instance(&record).expect("prepare");
        assert_eq!(
            first,
            std::fs::read_to_string(&patch_yml).unwrap(),
            "重复 prepare 不得改动已经就位的接线文件"
        );
        std::fs::remove_dir_all(&home).ok();
    }

    /// OpenDesign 行必须写进 profile patch（DSH 配置编辑器只允许编辑/移除这一层），
    /// 并把旧版壳落在 home patch 的受管行迁出去；重复 prepare 保持幂等。
    #[test]
    fn prepare_instance_writes_opendesign_row_into_profile_patch_and_migrates_home() {
        let home = temp_dir("opendesign-profile-patch");
        let _xlink = scoped_xlink_home(&home);
        let adapter = DshAdapter;
        let mut record = sample_record();
        record.kernel_version = Some("9.9.9".into());
        let kernel = crate::kernel::lifecycle::kernel_dir(
            &crate::kernel::lifecycle::data_dir(&record.kernel_family),
            "9.9.9",
        );
        let pkg = kernel.join("node_modules/@deepseek-ai/dsh-llm-pi-ai/package.json");
        std::fs::create_dir_all(pkg.parent().unwrap()).unwrap();
        std::fs::write(
            &pkg,
            r#"{"exports":{"./provider":"./lib/provider-row.js"}}"#,
        )
        .unwrap();

        let dsh_home = DshAdapter::dsh_home_for(&record);
        let home_patch = dsh_home.join("cordis.patch.yml");
        let profile_patch = dsh_home
            .join("profiles")
            .join(&record.profile)
            .join("cordis.patch.yml");
        std::fs::create_dir_all(profile_patch.parent().unwrap()).unwrap();
        std::fs::write(&profile_patch, "[]\n").unwrap();
        let old_home = crate::kernel::opendesign_wiring::ensure_opendesign_wiring(
            "# dsh-xlink managed cordis patch\n",
            "",
        )
        .unwrap();
        // 旧版用户改过显示名、移除过模型。迁移不能用内置目录覆盖这些修改。
        let old_home = old_home
            .replace("displayName: OpenDesign", "displayName: 我的 OpenDesign")
            .replace("id: claude-fable-5\n", "id: my-custom-model\n")
            .replace('\n', "\r\n");
        std::fs::write(&home_patch, old_home).unwrap();

        adapter.prepare_instance(&record).expect("prepare");
        let profile_text = std::fs::read_to_string(&profile_patch).unwrap();
        assert!(profile_text.contains("xlink-opendesign-provider"));
        assert!(profile_text.contains("provider: xlink-opendesign"));
        assert!(profile_text.contains("displayName: 我的 OpenDesign"));
        assert!(profile_text.contains("id: my-custom-model"));
        assert!(!profile_text.contains("id: claude-fable-5\n"));
        let home_text = std::fs::read_to_string(&home_patch).unwrap();
        assert!(!home_text.contains("xlink-opendesign-provider"));
        assert!(home_text.contains(crate::kernel::skill_wiring::SKILL_WIRING_ROW_ID));
        adapter.prepare_instance(&record).expect("prepare again");
        assert_eq!(
            profile_text,
            std::fs::read_to_string(&profile_patch).unwrap()
        );
        assert_eq!(home_text, std::fs::read_to_string(&home_patch).unwrap());
        let edited = profile_text.replace("my-custom-model", "edited-model");
        std::fs::write(&profile_patch, &edited).unwrap();
        adapter.prepare_instance(&record).expect("after model edit");
        assert_eq!(edited, std::fs::read_to_string(&profile_patch).unwrap());
        std::fs::remove_dir_all(&home).ok();
    }

    /// 2026-10-06 回归：`prepare_instance` 此前落的是一个**不带
    /// `dsh.profile.bundles`** 的 stub。内核读到零个插件就正常退出（exit 0）
    /// 且一行日志不打，于是每一个新建实例——包括每一次安装预检的沙盒——都
    /// 起不来内核，报告里只剩「沙盒内核在就绪前退出（exit status: 0）」。
    ///
    /// 钉在**适配器的产出**这一侧而不是只测清单模块：那次 bug 的本质就是
    /// 两边各写各的形状，只测 `profile_manifest` 自己的测试全绿也照样漏。
    #[test]
    fn prepare_instance_leaves_a_profile_the_kernel_can_boot() {
        let home = temp_dir("prepare-bootable");
        let _xlink = scoped_xlink_home(&home);
        let adapter = DshAdapter;
        let record = sample_record();
        adapter.prepare_instance(&record).expect("prepare");

        let manifest = DshAdapter::dsh_home_for(&record)
            .join("profiles")
            .join(&record.profile)
            .join("package.json");
        let root: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&manifest).unwrap()).unwrap();
        assert!(
            !profile_manifest::needs_repair(&root),
            "prepare_instance 产出的清单必须带 dependencies 与 dsh.profile.bundles，实际：{root}"
        );
        let bundles = root["dsh"]["profile"]["bundles"].as_array().unwrap();
        assert!(
            bundles.iter().any(|b| b == "@deepseek-ai/dsh-web-app"),
            "web profile 必须带 web-app 层，否则内核启动后工作台是空的：{bundles:?}"
        );
        std::fs::remove_dir_all(&home).ok();
    }

    /// 存量实例已经被那个 stub 污染过了（`ensure_profile` 见到 `package.json`
    /// 存在就早退，永远补不上）。所以 `prepare_instance` 不能只在文件缺席时
    /// 落初值，还必须把写坏的那份修回来——修的时候不许动别的字段。
    #[test]
    fn prepare_instance_repairs_a_stub_left_by_an_older_build() {
        let home = temp_dir("prepare-repairs-stub");
        let _xlink = scoped_xlink_home(&home);
        let adapter = DshAdapter;
        let record = sample_record();
        crate::shell::instance::ensure_instance_dirs(&record).expect("ensure dirs");
        let profile = DshAdapter::dsh_home_for(&record)
            .join("profiles")
            .join(&record.profile);
        std::fs::create_dir_all(&profile).unwrap();
        // 逐字节复刻旧构建写出的 stub——修不认得就等于没修。
        std::fs::write(
            profile.join("package.json"),
            "{\n  \"name\": \"dsh-xlink-instance-default\",\n  \"private\": true,\n  \"version\": \"0.0.0\",\n  \"schema_version\": 1,\n  \"kernel_family\": \"dsh\"\n}\n",
        )
        .unwrap();

        adapter.prepare_instance(&record).expect("prepare");
        let root: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(profile.join("package.json")).unwrap())
                .unwrap();
        assert!(!profile_manifest::needs_repair(&root), "实际：{root}");
        assert_eq!(
            root["kernel_family"], "dsh",
            "修清单不是重写清单：别的字段必须原样保留"
        );
        std::fs::remove_dir_all(&home).ok();
    }

    /// `resolve_install_root` 在 legacy 路径命中时返回 legacy 目录。
    #[test]
    fn resolve_install_root_falls_back_to_legacy() {
        let home = temp_dir("legacy");
        let _xlink = scoped_xlink_home(&home);
        let mut record = sample_record();
        record.kernel_version = Some("0.1.5-rc.1".into());

        // legacy_root/kernels/0.1.5-rc.1/node_modules/@deepseek-ai/dsh/lib/bin.js
        let legacy_root = temp_dir("legacy-root");
        let bin = legacy_root
            .join("kernels")
            .join("0.1.5-rc.1")
            .join("node_modules")
            .join("@deepseek-ai")
            .join("dsh")
            .join("lib")
            .join("bin.js");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(&bin, b"// stub").unwrap();

        let resolved =
            resolve_install_root(&record, &legacy_root).expect("legacy fallback should hit");
        assert_eq!(resolved, legacy_root.join("kernels").join("0.1.5-rc.1"));
        std::fs::remove_dir_all(&home).ok();
        std::fs::remove_dir_all(&legacy_root).ok();
    }

    /// `resolve_install_root` 在两处都没有时返回 VersionNotInstalled。
    #[test]
    fn resolve_install_root_errors_when_missing() {
        let home = temp_dir("missing");
        let _xlink = scoped_xlink_home(&home);
        let mut record = sample_record();
        record.kernel_version = Some("0.1.5-rc.1".into());
        let empty = temp_dir("empty-legacy");
        let err = resolve_install_root(&record, &empty).expect_err("should miss");
        match err {
            AdapterError::VersionNotInstalled { family, version } => {
                assert_eq!(family, KERNEL_FAMILY_DSH);
                assert_eq!(version, "0.1.5-rc.1");
            }
            other => panic!("unexpected: {other:?}"),
        }
        std::fs::remove_dir_all(&home).ok();
        std::fs::remove_dir_all(&empty).ok();
    }

    /// start 必须先校验 bin：**不存在的入口 = 版本没装**，要报结构化的
    /// `VersionNotInstalled`（UI 据此引导去「内核版本」页），不是 I/O 故障。
    #[test]
    fn start_reports_a_missing_binary_as_version_not_installed() {
        let home = temp_dir("start-missing");
        let _xlink = scoped_xlink_home(&home);
        let adapter = DshAdapter;
        let mut record = sample_record();
        record.kernel_version = Some("0.1.5-rc.1".into());
        let empty = temp_dir("start-empty");
        let err = adapter
            .start(&record, &empty, Path::new("/nonexistent/node"), &empty)
            .expect_err("应拒绝");
        match err {
            AdapterError::VersionNotInstalled { family, version } => {
                assert_eq!(family, record.kernel_family);
                assert_eq!(version, "0.1.5-rc.1");
            }
            other => panic!("unexpected: {other:?}"),
        }
        std::fs::remove_dir_all(&home).ok();
        std::fs::remove_dir_all(&empty).ok();
    }

    /// 入口位置上是个**目录**（卸载残骸）时 metadata 成功但不 `is_file`——
    /// 这一支才是 I/O 故障，文案要带路径与日志目录。
    #[test]
    fn start_reports_a_directory_entry_as_an_io_error() {
        let home = temp_dir("start-dir-entry");
        let _xlink = scoped_xlink_home(&home);
        let adapter = DshAdapter;
        let mut record = sample_record();
        record.kernel_version = Some("0.1.5-rc.1".into());
        let empty = temp_dir("start-dir-entry-root");
        let bin = empty.join(DshAdapter::KERNEL_BIN_REL);
        std::fs::create_dir_all(&bin).unwrap();
        let err = adapter
            .start(&record, &empty, Path::new("/nonexistent/node"), &empty)
            .expect_err("应拒绝");
        match err {
            AdapterError::Io(detail) => {
                assert!(detail.contains(&bin.display().to_string()), "{detail}");
                assert!(detail.contains("内核入口不是文件"), "{detail}");
                assert!(detail.contains(&format!("日志目录：{}", empty.display())));
            }
            other => panic!("unexpected: {other:?}"),
        }
        std::fs::remove_dir_all(&home).ok();
        std::fs::remove_dir_all(&empty).ok();
    }

    #[test]
    fn custom_skill_dirs_default_returns_empty_for_minimal_adapter() {
        // 最小适配器不主动注入技能目录；DshAdapter 覆盖该方法返回非空。
        struct MinimalAdapter;
        impl KernelAdapter for MinimalAdapter {
            fn family(&self) -> &'static KernelFamily {
                KERNEL_FAMILY_DSH
            }
            fn capabilities(&self) -> AdapterCapabilities {
                AdapterCapabilities::NONE
            }
            fn display_name(&self) -> &'static str {
                "minimal"
            }
            fn resolve_install_dir(&self, _version: &str) -> Option<PathBuf> {
                None
            }
            fn validate_version(&self, _version: &str) -> Result<(), String> {
                Ok(())
            }
            fn prepare_instance(&self, _record: &InstanceRecord) -> Result<(), AdapterError> {
                Ok(())
            }
            fn start(
                &self,
                _record: &InstanceRecord,
                _install_root: &Path,
                _node: &Path,
                _logs_dir: &Path,
            ) -> Result<std::process::Child, AdapterError> {
                Err(AdapterError::Io("unused".into()))
            }
        }
        assert!(MinimalAdapter.custom_skill_dirs().is_empty());
    }

    #[test]
    fn dsh_adapter_custom_skill_dirs_returns_skills_active_root() {
        // DshAdapter 必须报告 Xlink 的共享技能活动视图——v1 全局共享。
        let home = temp_dir("dsh-skill-dirs");
        let _xlink = scoped_xlink_home(&home);
        let dirs = DshAdapter.custom_skill_dirs();
        assert_eq!(dirs.len(), 1);
        assert_eq!(dirs[0], paths::skills_active_root());
        std::fs::remove_dir_all(&home).ok();
    }

    // --- P7：mcode 适配器占位测试 ---------------------------------------

    #[test]
    fn adapters_returns_both_dsh_and_mcode() {
        // 注册表必须同时返回 dsh 与 mcode 适配器——证明通用实例模型能
        // 容纳第二种内核（开发计划 §P7 测试要求）。按 family 排序便于
        // 测试断言稳定。
        let mut adapters = adapters();
        adapters.sort_by(|a, b| a.family().cmp(b.family()));
        let families: Vec<_> = adapters.iter().map(|a| a.family()).collect();
        assert_eq!(families, vec!["dsh", "mcode"]);
    }

    #[test]
    fn lookup_finds_mcode() {
        let adapter = lookup("mcode").expect("mcode adapter must be registered");
        assert_eq!(adapter.family(), "mcode");
        assert_eq!(adapter.display_name(), "MiniMax Code");
    }

    #[test]
    fn mcode_adapter_declares_no_capabilities() {
        // mcode 不声明任何能力——命令层据此不渲染「安装 / 同步 / 接线」按钮。
        let caps = McodeAdapter.capabilities();
        assert!(caps.list().is_empty(), "mcode 不应声明任何能力位");
    }

    #[test]
    fn mcode_adapter_resolve_install_dir_returns_none() {
        // mcode 不解析通用安装目录——调用方拿到 None 会走 legacy / 兜底。
        assert!(McodeAdapter.resolve_install_dir("0.1.0").is_none());
    }

    #[test]
    fn mcode_adapter_prepare_instance_uses_its_own_home() {
        let home = temp_dir("mcode-prepare");
        let _xlink = scoped_xlink_home(&home);
        let mut record = sample_record();
        record.kernel_family = "mcode".into();
        record.kernel_version = Some("0.1.0".into());
        McodeAdapter
            .prepare_instance(&record)
            .expect("prepare mcode home");
        assert!(paths::instance_dsh_home("mcode", &record.id).is_dir());
        std::fs::remove_dir_all(&home).ok();
    }

    #[test]
    fn mcode_adapter_start_rejects_as_unsupported() {
        let home = temp_dir("mcode-start");
        let _xlink = scoped_xlink_home(&home);
        let mut record = sample_record();
        record.kernel_family = "mcode".into();
        record.kernel_version = Some("0.1.0".into());
        let empty = temp_dir("mcode-start-empty");
        let err = McodeAdapter
            .start(&record, &empty, Path::new("/nonexistent/node"), &empty)
            .expect_err("mcode 不应走通用启动路径");
        match err {
            AdapterError::VersionNotInstalled { .. } => {}
            other => panic!("unexpected: {other:?}"),
        }
        std::fs::remove_dir_all(&home).ok();
        std::fs::remove_dir_all(&empty).ok();
    }

    #[test]
    fn mcode_adapter_custom_skill_dirs_returns_empty() {
        // mcode 不通过通用适配器接入技能目录（它有 skills/mcode.rs 自己那套）。
        assert!(McodeAdapter.custom_skill_dirs().is_empty());
    }

    #[test]
    fn mcode_node_version_boundaries() {
        for version in ["v22.19.0", "v24.2.0", "v25.0.0", "v26.12.0"] {
            assert!(mcode_node_supported(version), "{version}");
        }
        for version in [
            "v22.18.0",
            "v23.0.0",
            "v24.1.0",
            "v27.0.0",
            "broken",
            "v26.12.0-rc.1",
            "v24.2",
        ] {
            assert!(!mcode_node_supported(version), "{version}");
        }
    }

    #[test]
    fn mcode_windows_data_path_uses_canonical_utf16_length() {
        let at_limit = format!("C:\\{}", "中".repeat(137));
        let over_limit = format!("{at_limit}中");
        assert!(validate_mcode_windows_data_path(&at_limit).is_ok());
        assert!(validate_mcode_windows_data_path(&format!(r"\\?\{at_limit}")).is_ok());
        assert!(validate_mcode_windows_data_path(&over_limit).is_err());
        let unc = format!(r"\\server\{}", "a".repeat(131));
        assert!(validate_mcode_windows_data_path(&unc).is_ok());
        assert!(
            validate_mcode_windows_data_path(&format!(r"\\?\UNC\server\{}", "a".repeat(131)))
                .is_ok()
        );
        assert!(validate_mcode_windows_data_path(&format!("C:\\{}😀", "a".repeat(136))).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn mcode_unassigned_launcher_is_not_released_and_can_be_stopped() {
        let home = temp_dir("mcode-unassigned-job");
        let guard = scoped_xlink_home(&home);
        let fixture = home.join("fixture.js");
        let sentinel = home.join("started");
        std::fs::write(&fixture, "require('node:fs').writeFileSync(process.env.MCODE_JOB_TEST_SENTINEL, 'started'); setInterval(()=>{},1000);").unwrap();
        let node = std::process::Command::new("where.exe")
            .arg("node.exe")
            .output()
            .unwrap();
        assert!(
            node.status.success(),
            "Node is required for the Windows Job test"
        );
        let path = String::from_utf8(node.stdout)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .trim()
            .to_owned();
        let mut command = std::process::Command::new(path);
        command
            .arg("-e")
            .arg(MCODE_WINDOWS_LAUNCHER)
            .arg(fixture)
            .current_dir(&home)
            .env_remove("NODE_OPTIONS")
            .env_remove("DSH_XLINK_MCODE_NODE_OPTIONS")
            .env("MCODE_JOB_TEST_SENTINEL", &sentinel)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let child = crate::shell::process::quiet(&mut command).spawn().unwrap();
        let mut process = McodeProcess {
            child,
            job: crate::kernel::mcode_job::McodeJob::create().unwrap(),
            assignment_error: Some("simulated assignment failure".into()),
            forced_unacknowledged: false,
        };
        assert!(process.release().is_err());
        assert!(!sentinel.exists());
        process
            .stop(false)
            .expect("unreleased launcher exits through owned handle");
        assert!(!sentinel.exists());
        drop(process);
        drop(guard);
        crate::kernel::mcode_job::remove_fixture_directory(&home).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn mcode_stop_delivers_real_sigterm_handler_before_job_closes() {
        let home = temp_dir("mcode-graceful-job");
        let guard = scoped_xlink_home(&home);
        let fixture = home.join("fixture.js");
        let started = home.join("started");
        let stopped = home.join("stopped");
        std::fs::write(&fixture, r#"
          const fs = require('node:fs');
          process.once('SIGTERM', () => { fs.writeFileSync(process.env.MCODE_JOB_TEST_STOPPED, 'stopped'); process.exit(0); });
          fs.writeFileSync(process.env.MCODE_JOB_TEST_STARTED, 'started');
          setInterval(() => {}, 1000);
        "#).unwrap();
        let node = std::process::Command::new("where.exe")
            .arg("node.exe")
            .output()
            .unwrap();
        assert!(
            node.status.success(),
            "Node is required for the Windows Job test"
        );
        let path = String::from_utf8(node.stdout)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .trim()
            .to_owned();
        let mut command = std::process::Command::new(path);
        command
            .arg("-e")
            .arg(MCODE_WINDOWS_LAUNCHER)
            .arg(fixture)
            .current_dir(&home)
            .env_remove("NODE_OPTIONS")
            .env_remove("DSH_XLINK_MCODE_NODE_OPTIONS")
            .env("MCODE_JOB_TEST_STARTED", &started)
            .env("MCODE_JOB_TEST_STOPPED", &stopped)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let child = crate::shell::process::quiet(&mut command).spawn().unwrap();
        let job = crate::kernel::mcode_job::McodeJob::create().unwrap();
        job.assign(&child).unwrap();
        let mut process = McodeProcess {
            child,
            job,
            assignment_error: None,
            forced_unacknowledged: false,
        };
        process.release().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !started.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert!(started.exists(), "owned service did not start");
        process.stop(false).expect("graceful stop");
        assert!(
            stopped.exists(),
            "upstream SIGTERM handler must run before stop succeeds"
        );
        assert_eq!(process.job.active_count().unwrap(), 0);
        drop(process);
        drop(guard);
        crate::kernel::mcode_job::remove_fixture_directory(&home).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn mcode_forced_stop_requires_explicit_followup_before_clearing_evidence() {
        let home = temp_dir("mcode-forced-job");
        let guard = scoped_xlink_home(&home);
        let fixture = home.join("fixture.js");
        let started = home.join("started");
        std::fs::write(&fixture, "require('node:fs').writeFileSync(process.env.MCODE_JOB_TEST_STARTED, 'started'); setInterval(()=>{},1000);").unwrap();
        let node = std::process::Command::new("where.exe")
            .arg("node.exe")
            .output()
            .unwrap();
        assert!(
            node.status.success(),
            "Node is required for the Windows Job test"
        );
        let path = String::from_utf8(node.stdout)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .trim()
            .to_owned();
        let mut command = std::process::Command::new(path);
        command
            .arg("-e")
            .arg(MCODE_WINDOWS_LAUNCHER)
            .arg(fixture)
            .current_dir(&home)
            .env_remove("NODE_OPTIONS")
            .env_remove("DSH_XLINK_MCODE_NODE_OPTIONS")
            .env("MCODE_JOB_TEST_STARTED", &started)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let child = crate::shell::process::quiet(&mut command).spawn().unwrap();
        let job = crate::kernel::mcode_job::McodeJob::create().unwrap();
        job.assign(&child).unwrap();
        let mut process = McodeProcess {
            child,
            job,
            assignment_error: None,
            forced_unacknowledged: false,
        };
        process.release().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !started.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert!(started.exists(), "owned service did not start");
        drop(process.child.stdin.take()); // simulate a lost control channel
        assert!(process
            .stop(false)
            .expect_err("forced stop must be reported")
            .contains("强制停止"));
        assert!(
            process.stop(false).is_err(),
            "internal retries must retain the forced-stop evidence"
        );
        process
            .stop(true)
            .expect("explicit followup confirms cleanup");
        assert_eq!(process.job.active_count().unwrap(), 0);
        drop(process);
        drop(guard);
        crate::kernel::mcode_job::remove_fixture_directory(&home).unwrap();
    }

    #[test]
    fn mcode_package_validation_requires_pinned_identity_and_entry() {
        let root = temp_dir("mcode-package");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin/mcode-webui.mjs"), "").unwrap();
        std::fs::write(root.join("package.json"), r#"{"name":"@minimax-webui/minimax-code","version":"0.1.7","bin":{"mcode-webui":"bin/mcode-webui.mjs"}}"#).unwrap();
        assert!(McodeAdapter::validate_package(&root).is_ok());
        // 版本不再钉死 0.1.7：官方列表里的其它合法版本同样可安装 / 可启动。
        std::fs::write(root.join("package.json"), r#"{"name":"@minimax-webui/minimax-code","version":"0.1.6","bin":{"mcode-webui":"bin/mcode-webui.mjs"}}"#).unwrap();
        assert!(McodeAdapter::validate_package(&root).is_ok());
        // 版本号不合法（不是合法路径组件）仍然拦下。
        std::fs::write(root.join("package.json"), r#"{"name":"@minimax-webui/minimax-code","version":"not-a-version","bin":{"mcode-webui":"bin/mcode-webui.mjs"}}"#).unwrap();
        assert!(McodeAdapter::validate_package(&root).is_err());
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"other","version":"0.1.7","bin":{"mcode-webui":"bin/mcode-webui.mjs"}}"#,
        )
        .unwrap();
        assert!(McodeAdapter::validate_package(&root).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dsh_and_mcode_have_distinct_family_strings() {
        // 防止未来有人把两个 family 写成同名（同名字符串会让 lookup
        // 走到错误的 adapter 上）。
        assert_ne!(McodeAdapter.family(), DshAdapter.family());
    }
}
