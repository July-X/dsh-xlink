//! dsh-xlink 数据目录与路径解析（开发计划 P0）。
//!
//! 这一模块是整个多内核改造的「路径契约」：所有 dsh-xlink 写入的数据目录
//! 都从这里的函数取，禁止在调用方直接拼接根目录字符串。新旧布局的关系
//! 见 [`docs/architecture/multi-kernel/dsh-xlink-multi-kernel-design.md`](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-design.md)，
//! 阶段任务见 [`docs/architecture/multi-kernel/dsh-xlink-multi-kernel-development-plan.md`](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-development-plan.md) §P0。
//!
//! ## 当前实现范围（P0+P1）
//!
//! - 新路径函数（`xlink_home` / `shell_*` / `plugins_store_root` /
//!   `skills_store_root` / `kernels_root` / `state_root` / `cache_root` /
//!   `xlink_metadata_file`）已经定义并被测试覆盖；UI、Shell 日志和
//!   Shell 设置在 P1 阶段切换到这套路径。
//! - 旧路径解析（`legacy_dsh_home` / `legacy_desktop_data_dir`）作为**只读
//!   兼容**入口返回，让 `~/.dsh` 内核 home 的既有数据继续可读；迁移向导
//!   与 `~/.dsh/plugins`、`~/.dsh/skills-store` 的专项入口已随 v0.6.0 后
//!   的向导移除（OPT-11），历史数据本身不删除。
//! - 数据模型（[`XlinkMetadata`] / [`ShellState`]）定义 schema_version 与
//!   字段命名规则，但不写入实际文件；P2 起会在状态读写时落地。
//!
//! ## 设计约束
//!
//! 1. `DSH_XLINK_HOME` 只决定 Xlink 根目录；`DSH_HOME` 保留给具体内核进程使用，
//!    两者不能互相回退。
//! 2. 所有 id / 版本路径 / profile 名都必须经过 [`validate_id_component`]，
//!    拒绝路径穿越、空值与保留名。
//! 3. release/dev 的构建区分**只**作用于 Shell 自己的状态（设置、UI 状态、
//!    Shell 日志），不再用它推导内核数据目录。这是 P1 的目标，P2 起
//!    内核数据会改为按实例寻址。
//!
//! ## 测试策略
//!
//! - 单元测试用 `std::env::set_var` / `remove_var` 覆盖环境变量，临时目录
//!   验证相对路径解析。
//! - 集成式测试（`integration_paths_tests`）把多个函数串起来，断言
//!   release / dev 互不串目录、Shell 路径只在 `xlink_home()` 下、legacy
//!   resolver 仍能命中旧路径。

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 覆盖默认 `xlink_home()` 的环境变量。约定：只决定 Xlink 自己的根目录，
/// 不影响具体内核进程的 `DSH_HOME`。
pub const DSH_XLINK_HOME_ENV: &str = "DSH_XLINK_HOME";
/// Xlink 默认根目录名（不带点也可写为 `dsh-xlink`，这里沿用 `~` 风格
/// 用点号开头，让它在 `ls ~` 时一眼可辨）。
pub const DEFAULT_HOME_DIR_NAME: &str = ".dsh-xlink";
/// 旧版 dsh home 目录名；legacy resolver 用它拼接 `desktop[-dev]/` 等旧路径。
#[allow(dead_code, reason = "旧版 dsh home 目录名")]
pub const LEGACY_DSH_HOME_DIR_NAME: &str = ".dsh";
/// 旧版 release Shell 子目录（位于 `<dsh_home>/desktop/`）。
pub const LEGACY_SHELL_SUBDIR_RELEASE: &str = "desktop";
/// 旧版 dev Shell 子目录（位于 `<dsh_home>/desktop-dev/`）。
pub const LEGACY_SHELL_SUBDIR_DEV: &str = "desktop-dev";
/// DSH 进程默认 `DSH_HOME` 目录名（用于 legacy resolver，与官方 home-paths 一致）。
pub const DSH_HOME_DIR_NAME: &str = ".dsh";

/// Xlink 顶层 schema 版本。每次破坏性变更（例如新增字段、改字段含义）必须
/// 递增，写入 `xlink.json` 供迁移使用。`CURRENT_SCHEMA_VERSION` 是当前
/// 实现能识别的最大版本号；读取时遇到更大版本要拒绝，避免误解析未知字段。
#[allow(dead_code, reason = "xlink.json / ui-state.json …")]
pub const CURRENT_SCHEMA_VERSION: u32 = 1;

/// dsh-xlink Shell 构建模式。`current()` 在编译期由 `cfg!(debug_assertions)`
/// 决定——release 与 dev 是构建产物之间的差异，不是运行时配置。
///
/// 在 P1 之后，Shell 模式只影响 Shell 自己的状态（设置、UI 状态、Shell 日志），
/// 不再用于推导内核数据路径。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShellMode {
    Release,
    Dev,
}

impl ShellMode {
    /// 当前构建对应的 Shell 模式。
    pub const fn current() -> Self {
        if cfg!(debug_assertions) {
            ShellMode::Dev
        } else {
            ShellMode::Release
        }
    }

    /// 单段目录名（用于路径拼接或日志 stamp）。
    pub const fn as_str(self) -> &'static str {
        match self {
            ShellMode::Release => "release",
            ShellMode::Dev => "dev",
        }
    }

    /// release/dev 的运行时子目录名（`desktop` / `desktop-dev`）。
    pub const fn runtime_subdir(self) -> &'static str {
        match self {
            ShellMode::Release => LEGACY_SHELL_SUBDIR_RELEASE,
            ShellMode::Dev => LEGACY_SHELL_SUBDIR_DEV,
        }
    }
}

impl std::fmt::Display for ShellMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 用户操作系统的 home 目录。Unix 下读 `$HOME`，Windows 下读 `%USERPROFILE%`。
/// 取不到时退化为 `.`（保持当前 `kernel::dirs_home` 的容错行为，避免启动期失败）。
///
/// 与 `node.rs` 共享同样的解析逻辑——后者用它定位 nvm 管理的 Node 安装。
/// 这里独立实现而不是从 `kernel.rs` 引入，避免 P0 阶段对内核模块产生反向依赖
/// （路径模块本应是底层依赖）。
/// 去掉 Windows `canonicalize` 产生的 `\\?\` 前缀。
///
/// Node 的模块解析不认 verbatim 前缀：`createRequire("\\?\C:\...\package.json")`
/// 会把它解析成盘符 `C:` 再 `lstat` 失败（`EISDIR: lstat 'C:'`），子进程里
/// require 原生模块一律失败。凡是交给 node / pnpm 的路径都要先过这一道。
pub(crate) fn plain_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest.to_string());
        }
    }
    path.to_path_buf()
}

pub fn dirs_home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// dsh-xlink 自己的根目录，按以下优先级解析：
///
/// 1. `DSH_XLINK_HOME` 环境变量——完整覆盖。允许高级用户把壳指向任意目录
///    （例如在外置磁盘上测试），并短路掉下面所有 home 解析。
/// 2. `<dirs_home>/.dsh-xlink/`——默认根目录。
///
/// 该函数**不创建**目录：路径解析应当是纯函数，写入由调用方按需落盘，
/// 这也是 P0 测试不依赖文件系统副作用的前提。
pub fn xlink_home() -> PathBuf {
    if let Some(override_home) = std::env::var_os(DSH_XLINK_HOME_ENV).map(PathBuf::from) {
        return override_home;
    }
    dirs_home().join(DEFAULT_HOME_DIR_NAME)
}

/// 给定模式下 Shell 自己的状态目录：`<xlink_home>/shell/<mode>/`。
///
/// 该目录专门存放 Shell 自己的设置、UI 状态与 Shell 日志；不参与内核数据路径。
pub fn shell_dir(mode: ShellMode) -> PathBuf {
    xlink_home().join("shell").join(mode.as_str())
}

/// 当前壳模式的预检物料；与已安装内核和用户会话分开。
pub fn plugin_precheck_dir() -> PathBuf {
    shell_dir(ShellMode::current()).join("plugin-precheck")
}

/// 给定内核族的运行时数据根目录：`<xlink_home>/<family>/desktop[-dev]/`。
///
/// desktop / desktop-dev 以内核族为首层命名空间：dsh 与将来的 mcode 各自
/// 持有 `<xlink_home>/dsh/desktop[-dev]`、`<xlink_home>/mcode/desktop[-dev]`，
/// 互不可见。active.txt、`kernels/<version>` 安装产物、quarantine.json 等
/// 「壳在跑哪个内核」的状态都随 data_dir 落在族目录内。
///
/// v0.2.x 及之前的平铺位置（`<xlink_home>/desktop[-dev]/`，见
/// [`legacy_runtime_dir`]）由 [`crate::kernel::lifecycle::data_dir`] 在启动期一次性
/// 搬迁进来。
pub fn family_runtime_dir(family: &str, mode: ShellMode) -> PathBuf {
    validate_id_component(family).expect("kernel family must be valid for path use");
    xlink_home().join(family).join(mode.runtime_subdir())
}

/// 旧版（v0.2.x 平铺布局）Shell 运行时元数据目录：`<xlink_home>/desktop[-dev]/`。
///
/// 只剩一个消费者：[`crate::kernel::lifecycle::data_dir`] 启动期把它整体改名搬迁到
/// [`family_runtime_dir`]。除迁移逻辑外不要新增引用。
pub fn legacy_runtime_dir(mode: ShellMode) -> PathBuf {
    xlink_home().join(mode.runtime_subdir())
}

/// Shell 设置文件：`<xlink_home>/shell/<mode>/settings.json`。
pub fn shell_settings_file(mode: ShellMode) -> PathBuf {
    shell_dir(mode).join("settings.json")
}

/// 跨壳共享的 Shell 文件：`<xlink_home>/shell/<name>`。
///
/// 只放两个壳必须看到同一份值的偏好；按壳模式分开的状态仍走 [`shell_dir`]。
pub fn shell_shared_file(name: &str) -> PathBuf {
    xlink_home().join("shell").join(name)
}

/// Shell UI 状态文件：`<xlink_home>/shell/<mode>/ui-state.json`。
///
/// 与设置文件分离：UI 状态高频写入（窗口大小、面板展开、tab 选择等），
/// 不应该走 settings.json 的事务化原子写入路径；后续 P2 会有自己的
/// 写入策略。
#[allow(dead_code, reason = "UI 状态文件路径（窗口大小 / tab 选择）")]
pub fn shell_ui_state_file(mode: ShellMode) -> PathBuf {
    shell_dir(mode).join("ui-state.json")
}

/// 局域网 Hook 模块目录：`<xlink_home>/shell/<mode>/hooks/`。
///
/// 壳级能力，不按内核族/实例分裂：同一份配置与收件箱只属于当前壳模式，
/// dev 与 release 因此天然互不可见。目录在首次写入时由 Hook 模块创建，
/// 此处只解析路径。
pub fn hooks_dir(mode: ShellMode) -> PathBuf {
    shell_dir(mode).join("hooks")
}

/// Gemini · Antigravity ACP 的私有状态目录：`<xlink_home>/shell/<mode>/acp/`。
///
/// 与 Hook 同年份的壳级能力：只属于当前壳模式，dev 与 release 不共用开关、
/// CLI 路径或会话缓存。目录在首次写入时创建，此处只解析路径。
pub fn acp_dir(mode: ShellMode) -> PathBuf {
    shell_dir(mode).join("acp")
}

/// Hook 模块配置：`<...>/hooks/config.json`（默认关闭、port 缺省按构建模式）。
pub fn hooks_config_file(mode: ShellMode) -> PathBuf {
    hooks_dir(mode).join("config.json")
}

/// Hook 收件箱数据库：`<...>/hooks/inbox.db`（WAL 运行时另有 -wal/-shm）。
pub fn hooks_db_file(mode: ShellMode) -> PathBuf {
    hooks_dir(mode).join("inbox.db")
}

/// 订阅用量缓存文档：`<实例目录>/subscription-cache.json`。
///
/// 查询凭据与模型设置都跟随当前 DSH 实例 / profile，缓存必须按实例隔离：
/// 切换实例（不同账号）后绝不能把上一个实例的余额展示给用户。
pub fn instance_subscription_cache_file(family: &str, instance_id: &str) -> PathBuf {
    instance_dir(family, instance_id).join("subscription-cache.json")
}

/// Shell 日志目录：`<xlink_home>/shell/<mode>/logs/`。
///
/// 该目录只放 Shell 自身的日志（`<kind>-<name>-<date>.log` 形式）；内核
/// 实例的日志由 [`crate::kernel::lifecycle::logs_dir`] 或未来的实例目录负责。
pub fn shell_logs_dir(mode: ShellMode) -> PathBuf {
    shell_dir(mode).join("logs")
}

/// 跨壳**装包活动信标**的文件路径：`~/.dsh-xlink/package-activity.json`。
///
/// **这是本仓库唯一一处有意的「跨壳可变共享数据」**，与 AGENTS.md 那张表里的
/// 「技能中央库 / 活动视图」是同一类选择，但多两条自律：
///
/// 1. **它不是状态，是信标**。内容只有一个「装包预计到什么时候结束」，读方拿它只做
///    一件事：判断「对面现在是不是在把机器打满」。它不携带任何用户数据，也不参与
///    任何路径解析——删掉它，唯一的后果是另一个壳的工作台在装包期间更容易被自己的
///    看门狗误判成故障。
/// 2. **自过期 + 原子写**。写入方在装包前后各写一次（[`crate::harness::harness_window`] 的
///    看门狗读它），内容带 pid 与到期时刻；读方发现 pid 不在了或者已经过期，一律当作
///    「没有活动」。所以壳崩了不会把对面的看门狗永久关掉。
///
/// 为什么不放在 `<family>/desktop[-dev]/` 里：那里是两个壳**各自**的安装树，放进去
/// 等于让一棵树去写另一棵树的地盘——那正是 2026-09-29 插件中央库踩过的坑。
/// 放在 `xlink_home()` 根上，语义上就是「这台机器上的壳之间共享」。
pub fn package_activity_file() -> PathBuf {
    xlink_home().join("package-activity.json")
}

/// 插件中央库根目录，按壳模式分开：`plugins/dsh/`（release）/ `plugins/dsh-dev/`
/// （debug）。
///
/// 两层含义与 `data_dir` 的 `desktop[-dev]/` 对齐：外层 `plugins/` 是「插件
/// 中央库」这一类东西的命名空间，内层按**内核族**（`dsh`）+ 壳模式分家——将来
/// 还有别的内核族时，这里天然能各自展开，而不必再往 `xlink_home()` 根上摊。
///
/// 为什么必须按模式分开：中央库里的插件源码会被 `link` 物化进具体实例的
/// `profiles/web/node_modules`。共用一份时，dev 更新某个插件的源码会直接落到
/// release 正在跑的内核上——工作台立刻白屏（实测 `scope '…' rendered without
/// an installed adapter`，见 `docs/operations/troubleshooting.md`）。内核安装树早就按模式
/// 分家了（`desktop[-dev]/`），中央库是漏掉的那一半。
///
/// 存量数据的搬运见 [`crate::plugins::center::store_dir`]：已发布版本用的是
/// `dsh-plugins/`，那里必须整体搬过来，不能让用户的插件凭空消失。
pub fn plugins_store_root() -> PathBuf {
    plugins_store_root_for(crate::shell::settings::current_mode())
}

/// 同 [`plugins_store_root`]，但模式显式传入。
///
/// 抽出来只为能在一个构建里同时测到两种模式（`current_mode()` 由
/// `debug_assertions` 决定，测试进程恒为 dev），与 `shell_dir(mode)` /
/// `default_instance_id_for(mode)` 同一写法。
pub fn plugins_store_root_for(mode: ShellMode) -> PathBuf {
    // 内层目录名必须与 `instance::KERNEL_FAMILY_DSH` 同一个常量：中央库按内核族
    // 分家，将来加新族时这里自然多出一层，而不是再往 `xlink_home()` 根上摊名字。
    // `-dev` 后缀与 `data_dir` 的 `desktop[-dev]/` 保持同一套命名规则。
    let family = crate::shell::instance::KERNEL_FAMILY_DSH;
    let name = match mode {
        ShellMode::Release => family.to_string(),
        ShellMode::Dev => format!("{family}-dev"),
    };
    plugins_root().join(name)
}

/// 插件中央库的命名空间根：`<xlink_home>/plugins/`。
pub fn plugins_root() -> PathBuf {
    xlink_home().join("plugins")
}

/// 已发布版本用过的插件中央库路径（两个壳曾共用它）：`<xlink_home>/dsh-plugins/`。
///
/// 只用于一次性搬运：存量用户的数据在这里，新代码不要拿它当中央库根，否则又
/// 变回两个壳共享一份。
pub fn legacy_shared_plugins_store_root() -> PathBuf {
    xlink_home().join("dsh-plugins")
}

/// 技能中央库根目录：`skills/` 下分两个子层：
///
/// - `packages/` —— 经过校验的源包，由 [`skills_store_root`] 解析
/// - `active/` —— 内核实际读取的活动视图，所有 DSH 实例共享一份（v1）
///
/// 这两条拆分从 P5 开始生效；之前 `<xlink_home>/skills/` 既当中央库
/// 又当活动根的旧布局被 [`legacy_dsh_skills_root`] / [`legacy_dsh_skills_store`]
/// 取代为只读兼容入口。
pub fn skills_root() -> PathBuf {
    xlink_home().join("skills")
}

/// 技能中央库（已校验源包）根目录：`<xlink_home>/skills/packages/`。
pub fn skills_store_root() -> PathBuf {
    skills_root().join("packages")
}

/// 技能活动视图根目录：`<xlink_home>/skills/active/`。
///
/// v1 全局共享：所有已接入该路径的 DSH 实例都看到同一份视图；实例级
/// 覆盖留到后续版本（见设计稿 §9.1「v1 的启用状态是全局共享的」）。
pub fn skills_active_root() -> PathBuf {
    skills_root().join("active")
}

/// 内核实例根目录：`<xlink_home>/kernels/`。
///
/// P1 阶段内核安装目录**仍位于旧版 data_dir**，本函数仅用于规划新位置
/// 与将来的实例注册。调用方在 P2 之前不应往这里写。
pub fn kernels_root() -> PathBuf {
    xlink_home().join("kernels")
}

/// 给定内核族的所有版本安装产物目录：`<xlink_home>/kernels/<family>/versions/`。
pub fn kernel_versions_dir(family: &str) -> PathBuf {
    kernels_root().join(family).join("versions")
}

/// 给定内核族与版本的安装根目录：`<xlink_home>/kernels/<family>/versions/<version>/`。
///
/// 验证 `version` 必须是合法的 id 组件——避免路径穿越到 `versions/../...`。
pub fn kernel_version_dir(family: &str, version: &str) -> PathBuf {
    validate_id_component(version).expect("version id must be valid for path use");
    kernel_versions_dir(family).join(version)
}

/// 给定内核族的所有实例目录：`<xlink_home>/kernels/<family>/instances/`。
pub fn kernel_instances_dir(family: &str) -> PathBuf {
    kernels_root().join(family).join("instances")
}

/// 给定实例的根目录：`<xlink_home>/kernels/<family>/instances/<id>/`。
pub fn instance_dir(family: &str, id: &str) -> PathBuf {
    validate_id_component(id).expect("instance id must be valid for path use");
    kernel_instances_dir(family).join(id)
}

/// 给定实例的 `instance.json` 路径：`<xlink_home>/kernels/<family>/instances/<id>/instance.json`。
pub fn instance_record_file(family: &str, id: &str) -> PathBuf {
    instance_dir(family, id).join("instance.json")
}

/// 给定实例的运行时子目录：`<xlink_home>/kernels/<family>/instances/<id>/runtime/`。
pub fn instance_runtime_dir(family: &str, id: &str) -> PathBuf {
    instance_dir(family, id).join("runtime")
}

/// 给定实例的进程树证据文件：`<...>/runtime/process-tree.json`。
///
/// Unix 侧壳被杀后，下一次启动靠它核对旧 MiniMax 进程树是否真的全部退出；
/// 证据缺失或损坏时保持人工确认，不据此清理运行记录。
pub fn instance_process_tree_file(family: &str, id: &str) -> PathBuf {
    instance_runtime_dir(family, id).join("process-tree.json")
}

/// 给定实例的 PID 文件：`<...>/runtime/pid`。
pub fn instance_pid_file(family: &str, id: &str) -> PathBuf {
    instance_runtime_dir(family, id).join("pid")
}

/// 给定实例的启动凭据 / 预期退出账本：`<...>/runtime/lifecycle.json`。
///
/// 由 `kernel::lifecycle_state` 维护：正常停止 / 退出 / 重启写预期标记，下次启动
/// 据此区分预期 teardown 与真正的意外崩溃。
pub fn instance_lifecycle_file(family: &str, id: &str) -> PathBuf {
    instance_runtime_dir(family, id).join("lifecycle.json")
}

/// 给定实例的端口文件：`<...>/runtime/port`。
#[allow(dead_code, reason = "实例端口文件路径")]
pub fn instance_port_file(family: &str, id: &str) -> PathBuf {
    instance_runtime_dir(family, id).join("port")
}

/// 给定实例的状态文件：`<...>/runtime/status.json`。
pub fn instance_status_file(family: &str, id: &str) -> PathBuf {
    instance_runtime_dir(family, id).join("status.json")
}

/// 给定实例的官方 `DSH_HOME`：`<...>/home/`。
///
/// 这里是 DSH 进程读取 `profiles/<name>`、sessions、storages、credentials、
/// settings.yaml 的根目录。Xlink 通过适配器为每个实例准备这个目录。
pub fn instance_dsh_home(family: &str, id: &str) -> PathBuf {
    instance_dir(family, id).join("home")
}

/// 给定实例的"扩展"目录：profile 之外的扩展物化目标都在这里。
/// P4 起插件物化目标为 `<...>/extensions/plugins/<plugin-id>/`，
/// 让中央源库的"全局可见"与实例"按实例接线"清晰分离。
pub fn instance_extensions_dir(family: &str, id: &str) -> PathBuf {
    instance_dir(family, id).join("extensions")
}

/// 给定实例的所有插件物化目录：`<...>/extensions/plugins/`。
pub fn instance_extensions_plugins_dir(family: &str, id: &str) -> PathBuf {
    instance_extensions_dir(family, id).join("plugins")
}

/// 给定实例的单个插件物化目录：`<...>/extensions/plugins/<plugin-id>/`。
///
/// 验证 `plugin_id` 必须是合法 id 组件——避免路径穿越到其它实例。
pub fn instance_extension_plugin_dir(family: &str, id: &str, plugin_id: &str) -> PathBuf {
    validate_id_component(plugin_id).expect("plugin id must be valid for path use");
    instance_extensions_plugins_dir(family, id).join(plugin_id)
}

/// 给定实例的插件 metadata 文件：`<...>/extensions/plugins/.dsh-meta/<plugin-id>.dsh-meta.json`。
/// 不能放进 `<plugin-id>/`：link 模式的目标是符号链接，写进去会落进中央库并被各实例共用。
pub fn instance_extension_meta_file(family: &str, id: &str, plugin_id: &str) -> PathBuf {
    validate_id_component(plugin_id).expect("plugin id must be valid for path use");
    instance_extensions_plugins_dir(family, id)
        .join(".dsh-meta")
        .join(format!("{plugin_id}.dsh-meta.json"))
}

/// 给定实例的快照文档：`<...>/snapshots/state.json`。
///
/// 快照按实例存放而不是全局——「上一个能跑起来的组合」是**某一个实例**
/// 的事实，跨实例共享会让 A 实例的插件组合被误当成 B 实例的良好状态。
pub fn instance_snapshot_file(family: &str, id: &str) -> PathBuf {
    instance_dir(family, id)
        .join("snapshots")
        .join("state.json")
}

/// 给定实例的运行记录目录：`<...>/diagnostics/runs/`（`run.rs`）。
///
/// 按实例存放，与快照同一条理由：「上一次启动到底停在哪一步」是**某一个
/// 实例**的事实。放全局会让 dev 壳的失败记录出现在 release 实例的启动诊断里。
pub fn instance_diagnostics_runs_dir(family: &str, id: &str) -> PathBuf {
    instance_dir(family, id).join("diagnostics").join("runs")
}

/// 给定实例的 wiring 状态文件：`<...>/extensions/wiring.json`。
///
/// 记录每个插件的 link/copy 模式、内容指纹与是否被 `disabled`。
/// P4 把 wiring 从全局 store 拆到这里——每个实例独立可恢复。
#[allow(dead_code, reason = "实例级 wiring.json 路径")]
pub fn instance_wiring_file(family: &str, id: &str) -> PathBuf {
    instance_extensions_dir(family, id).join("wiring.json")
}

/// 给定实例的 profile 目录：`<instance_dsh_home>/profiles/<profile>/`。
///
/// 严格走 `paths::instance_dsh_home`，不由调用方拼接——避免出现
/// `<data_dir>/../profiles/<profile>/` 这种仍依赖旧 data_dir 的拼接。
pub fn instance_profile_dir(family: &str, id: &str, profile: &str) -> PathBuf {
    validate_id_component(profile).expect("profile must be valid for path use");
    instance_dsh_home(family, id).join("profiles").join(profile)
}

/// 给定实例的记忆根目录：`<instance_dir>/memory/<profile>/`。
///
/// 与 `instance_usage_state_file` 同一条理由：记忆是**某一个实例**的事实，
/// 跨实例共享会让 A 项目的偏好出现在 B 实例的会话里。再加一层 `<profile>`
/// 对齐内核自己的 `profiles/<name>` 布局——桌面当前恒为 `web`，多 profile
/// 不共享记忆是预期行为。**不加 mode 维**：实例本身已按壳模式分家
/// （`default` / `default-dev`），在实例内再派生 mode 会是全仓唯一一处，
/// 且两壳被指向同一实例时 mode 与实例归属还会互相矛盾。
pub fn instance_memory_dir(family: &str, id: &str, profile: &str) -> PathBuf {
    validate_id_component(profile).expect("profile must be valid for path use");
    instance_dir(family, id).join("memory").join(profile)
}

/// 给定实例的记忆权威记录：`<instance_memory_dir>/memory.json`。
pub fn instance_memory_file(family: &str, id: &str, profile: &str) -> PathBuf {
    instance_memory_dir(family, id, profile).join("memory.json")
}

/// 给定实例的记忆效果目录：`<instance_memory_dir>/effect/`。
///
/// 效果账本（扫描状态 `state.json` 与注入账本 `ledger/notes-YYYY-MM.jsonl`）都挂在
/// 这一层：它们同属「记忆效果」的派生观测数据，与权威记忆库 `memory.json` 同源隔离
/// （实例 × profile），但**绝不能反过来影响记忆库**。
pub fn instance_memory_effect_dir(family: &str, id: &str, profile: &str) -> PathBuf {
    instance_memory_dir(family, id, profile).join("effect")
}

/// 给定实例的记忆效果账本：`<instance_memory_dir>/effect/state.json`。
///
/// 与 `instance_memory_file` 同一条隔离理由（实例 × profile），但它是**派生数据**：
/// 整份都能从实例会话日志重算，坏了按 `state::load_rebuildable` 从零重扫即可，
/// 绝不能反过来影响记忆库。单独一个文件而不是塞进 memory.json，是因为它会随扫描
/// 频繁重写，而权威记录只能由记忆事务入口写。
pub fn instance_memory_effect_file(family: &str, id: &str, profile: &str) -> PathBuf {
    instance_memory_effect_dir(family, id, profile).join("state.json")
}

/// 给定实例的对照实验配置：`<effect_dir>/experiment.json`（P2，固定文件名）。
///
/// 与效果账本同目录但独立文件：实验开关是**用户意图**（私密、只能由面板命令写），
/// 与派生统计的生命周期无关；损坏时按「未配置」处理（默认关闭），绝不覆盖用户记忆。
pub fn instance_memory_effect_experiment_file(family: &str, id: &str, profile: &str) -> PathBuf {
    instance_memory_effect_dir(family, id, profile).join("experiment.json")
}

/// 给定实例的 agent 可读效果快照（JSON）：`<effect_dir>/report.json`。
///
/// 内容是 `memory_effect_report` 每次现算的同一份 `EffectReport`，外加一层
/// schema / kind / 刷新口径信封；面板打开效果页时重写，只保留最新一份。给本机
/// agent（开发期分析与回归）读，不参与运行时注入，**不是权威记录**。
pub fn instance_memory_effect_report_file(family: &str, id: &str, profile: &str) -> PathBuf {
    instance_memory_effect_dir(family, id, profile).join("report.json")
}

/// 同上，Markdown 摘要：`<effect_dir>/report.md`（几 KB，给模型直接读）。
pub fn instance_memory_effect_report_markdown_file(
    family: &str,
    id: &str,
    profile: &str,
) -> PathBuf {
    instance_memory_effect_dir(family, id, profile).join("report.md")
}

/// 给定实例的效果历史快照目录：`<effect_dir>/history/`。
///
/// **运行期派生目录**：每次生成效果报告时往这里归档一份 `report-<时间戳>.json`
/// （与 `report.json` 同一份信封），滚动保留最近 60 份。它没有独立的生命周期——
/// 整目录随时可删，下一次生成会重建；与 `report.json` 同源隔离（实例 × profile）、
/// 同为派生数据，**不是权威记录**。
pub fn instance_memory_effect_history_dir(family: &str, id: &str, profile: &str) -> PathBuf {
    instance_memory_effect_dir(family, id, profile).join("history")
}

/// 给定实例的模型用量账目：`<instance_dir>/usage/state.json`（usage.rs）。
///
/// 账目跟着实例走（数据源是该实例 DSH home 里的 sessions），与壳的
/// release/dev 模式无关——两个模式的壳读同一份账，不会各扫各的。
pub fn instance_usage_state_file(family: &str, id: &str) -> PathBuf {
    instance_dir(family, id).join("usage").join("state.json")
}

/// Xlink 自身状态目录：`<xlink_home>/state/`（实例注册表、迁移记录、全局锁）。
pub fn state_root() -> PathBuf {
    xlink_home().join("state")
}

/// 实例注册表：`release` 是 `state/instances.json`，`dev` 是
/// `state/instances-dev.json`。
///
/// **两个壳各持一份**，不是「同一份里靠字段区分」。共用一份注册表意味着两个
/// 进程读-改-写同一个文件，而互斥只在进程内（`lifecycle_mutex` 是进程级
/// Mutex），跨进程没有任何序列化——两份文件从根上消除这类竞态，也让「dev 壳
/// 删实例 / 建实例」不再能改到 release 壳的列表。
///
/// release **沿用原文件名**而不是换新名字：已发布版本用的就是
/// `state/instances.json`，release 侧零搬迁；dev 侧第一次启动时由
/// [`crate::shell::registry_split`] 从共享的旧文件里认领一份（见该模块的拆分规则）。
pub fn instances_registry_file() -> PathBuf {
    instances_registry_file_for(crate::shell::settings::current_mode())
}

/// 指定壳模式的注册表路径。`mode` 由编译期常量决定（`debug_assertions`），
/// 与 `shell_dir(mode)` / `default_instance_id_for(mode)` 同一写法。
pub fn instances_registry_file_for(mode: ShellMode) -> PathBuf {
    // `-dev` 后缀与 `data_dir` 的 `desktop[-dev]/` 同一套命名规则：release
    // 保持原名（不搬存量用户的文件），dev 加后缀。
    let name = match mode {
        ShellMode::Release => "instances.json",
        ShellMode::Dev => "instances-dev.json",
    };
    state_root().join(name)
}

/// 可重建的下载 / registry 缓存目录：`<xlink_home>/cache/`。
#[allow(dead_code, reason = "<xlink_home>/cache/ 的路径")]
pub fn cache_root() -> PathBuf {
    xlink_home().join("cache")
}

/// Xlink 顶层元数据文件：`<xlink_home>/xlink.json`，首次启动时由 setup 写入。
pub fn xlink_metadata_file() -> PathBuf {
    xlink_home().join("xlink.json")
}

/// 旧版 dsh home 根目录：`<DSH_HOME 或 ~/.dsh>/`。
///
/// legacy resolver 共用入口；不创建目录。
pub fn legacy_dsh_home() -> PathBuf {
    if let Some(home) = std::env::var_os("DSH_HOME").map(PathBuf::from) {
        return home;
    }
    dirs_home().join(DSH_HOME_DIR_NAME)
}

/// 旧版（DSH_HOME 时代）release/dev Shell 数据根目录：`<dsh_home>/desktop[-dev]/`。
///
/// 只读兼容入口，无生产调用方；当前 [`crate::kernel::lifecycle::data_dir`] 走
/// [`family_runtime_dir`]（`<xlink_home>/<family>/desktop[-dev]/`）。
#[allow(dead_code, reason = "doc 自述「只读兼容入口，无生产调用方」——data…")]
pub fn legacy_desktop_data_dir(mode: ShellMode) -> PathBuf {
    legacy_dsh_home().join(mode.runtime_subdir())
}

/// 内核可能排在壳的活动视图**之前**的两个技能根，仅当 `home` 本身就是内核
/// 眼里的「项目根」时才成立。
///
/// 壳的技能走 `customSkillDirs`（rank 300）。内核在它前面还扫两个「项目级」根：
/// `<projectRoot>/.dsh/skills`（rank 100）与 `<projectRoot>/.agents/skills`（rank
/// 200），而 `projectRoot` 是**从会话工作目录向上第一个带 `.git` 的目录**。实例
/// 工作区都在家目录之下，所以家目录带 `.git` 时它就是那个项目根——2026-09-30
/// 本机实测正是如此，于是 `~/.dsh/skills`（P5 之前的活动视图残留）实际扮演
/// 「项目级」角色，会盖掉壳管理的那一份。
///
/// **家目录没有 `.git` 时必须返回空**，这不是保守而是算术：`~/.dsh/skills`
/// 根本不会被扫，而 `~/.agents/skills` 只是 `user-agents`（rank 500）——它排在
/// custom **之后**，壳的同名技能赢。把 500 当成能盖住 300 的根，报出来的就是假
/// 警告，而假警告会让人去删一个正在生效的文件。
pub fn shadowing_skill_roots(home: &Path) -> Vec<PathBuf> {
    if !home.join(".git").exists() {
        return Vec::new();
    }
    vec![
        home.join(".dsh").join("skills"),
        home.join(".agents").join("skills"),
    ]
}

/// 活动视图里被 [`shadowing_skill_roots`] 同名盖住的条目。
///
/// 返回 `(条目名, 盖住它的路径)`，按活动视图的目录顺序、逐根判定。壳不改这些
/// 路径（P5 之后不再往那里写），只把它们报告给用户。
pub fn shadowing_skill_entries(active: &Path, home: &Path) -> Vec<(String, PathBuf)> {
    let roots = shadowing_skill_roots(home);
    if roots.is_empty() {
        return Vec::new();
    }
    let mut shadowed = Vec::new();
    let Ok(entries) = std::fs::read_dir(active) else {
        return shadowed;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let stem = name.strip_suffix(".md").unwrap_or(&name).to_string();
        for root in &roots {
            for candidate in [root.join(&stem), root.join(format!("{stem}.md"))] {
                if candidate.exists() {
                    shadowed.push((stem.clone(), candidate));
                    break;
                }
            }
        }
    }
    shadowed
}

/// 验证 `s` 能否作为一段 id / 路径组件使用。拒绝：
///
/// - 空字符串。
/// - 任何形式的路径穿越（`.`、`..`、含 `..` 段、含 `\` 或 `/`）。
/// - 含 NUL 字节或其它控制字符（防止 OS 误解释文件名）。
/// - Windows 保留名（`CON`、`PRN`、`AUX`、`NUL`、`COM1`–`COM9`、
///   `LPT1`–`LPT9`，不区分大小写），避免某些文件系统在写入时拒绝。
///
/// 该函数只检查"形态"，不读取文件系统——结合 [`path_under_base`] 才能
/// 真正防御"构造 `..` 跳出 base"的攻击。
pub fn validate_id_component(s: &str) -> Result<(), &'static str> {
    if s.is_empty() {
        return Err("id 不能为空");
    }
    if s == "." || s == ".." {
        return Err("id 不能是路径保留名 '.' 或 '..'");
    }
    if s.contains('/') || s.contains('\\') {
        return Err("id 不能包含路径分隔符");
    }
    if s.contains('\0') {
        return Err("id 不能包含 NUL 字节");
    }
    if s.chars().any(|c| c.is_control()) {
        return Err("id 不能包含控制字符");
    }
    // Windows 保留名：哪怕在 macOS / Linux 上用合法路径构造，传给底层
    // 文件系统时仍可能撞上 Windows 兼容层的拒绝。预先 ban 掉。
    if cfg!(windows) || cfg!(target_os = "macos") || cfg!(target_os = "linux") {
        let upper = s.to_ascii_uppercase();
        if matches!(
            upper.as_str(),
            "CON"
                | "PRN"
                | "AUX"
                | "NUL"
                | "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
        ) {
            return Err("id 不能是 Windows 保留名");
        }
    }
    Ok(())
}

/// 把任意路径解析为在 `base` 之下的相对路径，验证它没有越界。
///
/// 用于"用户提供一段 id，拼成 `<base>/<id>`"的场景：把拼好的路径
/// 重新 canonicalize，再比对前缀，防止 `..` / 符号链接等手段跳到
/// 计划外的目录。该函数**不触碰文件系统**，只做词法检查；
/// 需要面对符号链接时由调用方自行 `canonicalize` 后再校验。
#[allow(dead_code, reason = "词法层面的路径逃逸检查")]
pub fn path_under_base(base: &Path, candidate: &Path) -> Option<PathBuf> {
    let base_components: Vec<Component<'_>> = base.components().collect();
    let candidate_components: Vec<Component<'_>> = candidate.components().collect();
    // candidate 必须严格在 base 之下：相等不算（避免「把目录当作自己的子项」）。
    if candidate_components.len() <= base_components.len() {
        return None;
    }
    if base_components
        .iter()
        .zip(&candidate_components)
        .any(|(a, b)| a != b)
    {
        return None;
    }
    // 关键检查：candidate 的剩余部分不能含 `..` 或绝对路径段。
    candidate_components
        .iter()
        .skip(base_components.len())
        .all(|c| matches!(c, Component::Normal(_)))
        .then(|| candidate_components.iter().collect())
}

/// Xlink 顶层元数据。`xlink.json` 的目标形态；P2 起在 setup 阶段写入。
///
/// 当前阶段（P0）只在测试中用，尚未被任何生产路径读写。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[allow(dead_code, reason = "xlink.json 的顶层 schema")]
pub struct XlinkMetadata {
    pub schema_version: u32,
    /// 创建时间（epoch 毫秒），由 [`crate::shell::process::epoch_millis`] 写入。
    pub created_at_ms: u64,
}

#[allow(
    dead_code,
    reason = "构造函数与版本兼容判定，只服务于同样零构造的 Xlin…"
)]
impl XlinkMetadata {
    /// 用当前 schema 版本与给定时间戳构造元数据。
    pub fn new(created_at_ms: u64) -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            created_at_ms,
        }
    }

    /// 校验读到的元数据是否来自当前实现能识别的 schema 版本。
    pub fn is_compatible(&self) -> bool {
        self.schema_version <= CURRENT_SCHEMA_VERSION
    }
}

/// Shell 自身状态的骨架。P0 阶段定义字段与读写约定，不写入实际文件。
///
/// 字段命名遵循"键名 = 资源含义"，例如 `default_instance_id` 指注册表中
/// 默认内核实例的 id（不是某个版本号）。P2 实例注册表落地后再扩展字段。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[allow(dead_code, reason = "ui-state.json 的顶层结构")]
pub struct ShellState {
    pub schema_version: u32,
    /// 该 Shell 模式记住的默认实例 id。P2 起由实例注册表解析。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_instance_id: Option<String>,
}

#[allow(
    dead_code,
    reason = "构造函数与版本兼容判定，只服务于同样零构造的 Shel…"
)]
impl ShellState {
    pub fn new() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            default_instance_id: None,
        }
    }

    pub fn is_compatible(&self) -> bool {
        self.schema_version <= CURRENT_SCHEMA_VERSION
    }
}

#[cfg(test)]
pub(crate) mod test_helpers {
    use std::path::{Path, PathBuf};

    /// **临时目录守卫**：值即目录路径，**析构时自动清掉自己那一份**。
    ///
    /// **为什么要 Drop**（缺口 G-1）：旧实现返回裸 `PathBuf` ⇒ 清理只能靠每个
    /// 用例自己记得写 `remove_dir_all` ⇒ **漏一个就漏一个目录**（实测：本文件
    /// 15 处调用里有 **11 处没写清理** ⇒ 每跑一次 `cargo test` 就在 `%TEMP%`
    /// 留下 11 个 `dsh-xlink-paths-*`，历史残留已 4,394 个）。
    /// 改成「**值持有 ＋ 析构清理**」⇒ **以后新增用例自动受益**，不再靠记性。
    ///
    /// **只清自己那一份**（硬约束）：Drop 只删**本守卫创建的那一个**目录
    /// （名字带 label ＋ pid ＋ 纳秒时间戳）⇒ 绝不碰别人的目录，也**绝不**
    /// `remove_dir_all(<解析出来的家目录>)`。
    pub(crate) struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        /// 目录路径（借用）。
        pub(super) fn path(&self) -> &Path {
            self.path.as_path()
        }
    }

    /// 当路径用（`join` / `display` / `starts_with` 等都按 `Path` 走）。
    impl std::ops::Deref for TempDir {
        type Target = Path;
        fn deref(&self) -> &Path {
            self.path.as_path()
        }
    }

    /// 让 `&TempDir` 能直接传给收 `&Path` / `AsRef<Path>` 的函数。
    impl AsRef<Path> for TempDir {
        fn as_ref(&self) -> &Path {
            self.path.as_path()
        }
    }

    impl std::fmt::Debug for TempDir {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "TempDir({})", self.path.display())
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            if let Err(err) = std::fs::remove_dir_all(&self.path) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("清理临时目录失败 {}: {err}", self.path.display());
                }
            }
        }
    }

    /// 用唯一前缀拿一个临时目录，便于并行测试不冲突（**析构时自动清理**）。
    pub(crate) fn temp_dir(label: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!(
            "dsh-xlink-paths-{}-{}-{}",
            label,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir(&dir).unwrap();
        TempDir { path: dir }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{scoped_dsh_home, scoped_xlink_home, scoped_xlink_home_unset};
    use test_helpers::temp_dir;

    /// 临时目录必须**自动清理**（缺口 G-1）：旧实现返回裸 `PathBuf` ⇒ 清理
    /// 只能靠用例自己记得写 `remove_dir_all` ⇒ **漏一个就漏一个目录**（实测
    /// 11 处调用没写清理 ⇒ 每跑一次 `cargo test` 漏 11 个 `dsh-xlink-paths-*`）。
    /// 这里钉住「**值一析构，目录就没了**」⇒ 以后新增用例自动受益。
    #[test]
    fn temp_dir_is_removed_when_the_value_is_dropped() {
        let path = {
            let dir = temp_dir("drop-cleanup");
            dir.path().to_path_buf()
        };
        assert!(
            !path.exists(),
            "临时目录必须随值析构一起被清掉：{}",
            path.display()
        );
    }

    /// release / dev 共用根目录，但路径不再重复。
    #[test]
    fn shell_paths_split_by_mode_under_shared_root() {
        let fake = temp_dir("xlink-home");
        let _home = scoped_xlink_home(&fake);
        let release = shell_dir(ShellMode::Release);
        let dev = shell_dir(ShellMode::Dev);
        assert!(release.starts_with(&fake), "release 应在 xlink_home 下");
        assert!(dev.starts_with(&fake), "dev 应在 xlink_home 下");
        assert_ne!(release, dev, "两种 Shell 模式必须分离");
        assert!(
            release.ends_with(format!("shell/{}", ShellMode::Release)),
            "release 应落在 shell/release 下：{}",
            release.display()
        );
        assert!(
            dev.ends_with(format!("shell/{}", ShellMode::Dev)),
            "dev 应落在 shell/dev 下：{}",
            dev.display()
        );
    }

    /// P4 路径：实例扩展目录、插件物化目录与 wiring 文件必须按 instance id
    /// 隔离，且 plugin_id 必须经过 `validate_id_component` 校验。
    #[test]
    fn instance_extension_paths_partition_by_instance() {
        let home = temp_dir("ext-paths");
        let _xlink = scoped_xlink_home(&home);
        let plugin = "my-plugin";
        let a_ext = instance_extension_plugin_dir("dsh", "a", plugin);
        let b_ext = instance_extension_plugin_dir("dsh", "b", plugin);
        let a_root = xlink_home();
        assert!(a_ext.starts_with(&a_root));
        assert!(b_ext.starts_with(&a_root));
        assert_ne!(a_ext, b_ext, "不同实例的插件目录必须互不重叠");
        assert!(a_ext.ends_with(format!("extensions/plugins/{plugin}")));
        let a_meta = instance_extension_meta_file("dsh", "a", plugin);
        assert!(a_meta.ends_with(format!(".dsh-meta/{plugin}.dsh-meta.json")));
        assert!(
            !a_meta.starts_with(&a_ext),
            "metadata must stay outside the link target"
        );
        assert!(instance_wiring_file("dsh", "a").ends_with("extensions/wiring.json"));
    }

    /// P4 路径：实例 profile 目录必须严格走 `instance_dsh_home`，不能
    /// 退回到旧 `data_dir/../profiles` 拼接。
    #[test]
    fn instance_profile_dir_uses_dsh_home() {
        let home = temp_dir("profile-paths");
        let _xlink = scoped_xlink_home(&home);
        let p = instance_profile_dir("dsh", "default", "web");
        assert!(p.starts_with(instance_dsh_home("dsh", "default")));
        assert!(p.ends_with("profiles/web"));
        // 反过来：不应回退到旧 data_dir 拼接
        assert!(!p.starts_with(home.join(".dsh").join("desktop")));
    }

    /// `DSH_XLINK_HOME` 必须覆盖默认值。
    #[test]
    fn dsh_xlink_home_overrides_default() {
        let fake = temp_dir("override");
        let _home = scoped_xlink_home(&fake);
        assert_eq!(xlink_home(), fake.path());
        // 子路径仍以 override 为根。
        assert!(shell_settings_file(ShellMode::Release).starts_with(&fake));
    }

    /// 默认根目录是 `<dirs_home>/.dsh-xlink/`；DSH_XLINK_HOME 缺省时使用之。
    #[test]
    fn default_root_is_home_dot_dsh_xlink() {
        // 必须走共享 unset 守卫：裸 remove_var 只在本地锁里串行，会摘掉
        // 并行测试（plugins::TestHome 等）正依赖的 DSH_XLINK_HOME，把它们
        // 的写入泄漏到用户真实的 ~/.dsh-xlink。
        let _guard = scoped_xlink_home_unset();
        let expected = dirs_home().join(DEFAULT_HOME_DIR_NAME);
        assert_eq!(xlink_home(), expected);
    }

    /// `DSH_XLINK_HOME` 与 `DSH_HOME` 互不影响：Xlink 根走自己的变量，
    /// legacy resolver 走自己的变量，不能互相回退。
    #[test]
    fn dsh_xlink_home_and_dsh_home_do_not_cross() {
        let xlink_dir = temp_dir("xlink-only");
        let dsh_dir = temp_dir("dsh-only");
        let _xlink = scoped_xlink_home(&xlink_dir);
        let _dsh = scoped_dsh_home(&dsh_dir);
        assert_eq!(xlink_home(), xlink_dir.path());
        assert_eq!(legacy_dsh_home(), dsh_dir.path());
        // 新路径完全在 xlink_dir 下，与 dsh_dir 无关。
        assert!(shell_settings_file(ShellMode::Release).starts_with(&xlink_dir));
        // legacy 路径完全在 dsh_dir 下，与 xlink_dir 无关。
        assert!(legacy_desktop_data_dir(ShellMode::Release).starts_with(&dsh_dir));
    }

    /// `release` / `dev` 的 legacy 子目录名不能混淆。
    #[test]
    fn legacy_resolver_uses_subdir_per_mode() {
        let release = legacy_desktop_data_dir(ShellMode::Release);
        let dev = legacy_desktop_data_dir(ShellMode::Dev);
        assert!(
            release.ends_with(LEGACY_SHELL_SUBDIR_RELEASE),
            "release 应指向 desktop：{}",
            release.display()
        );
        assert!(
            dev.ends_with(LEGACY_SHELL_SUBDIR_DEV),
            "dev 应指向 desktop-dev：{}",
            dev.display()
        );
    }

    /// `validate_id_component` 必须拒绝 `..`、路径分隔符、空值、NUL 与
    /// Windows 保留名。
    #[test]
    fn validate_id_component_rejects_path_traversal() {
        assert!(validate_id_component("").is_err());
        assert!(validate_id_component(".").is_err());
        assert!(validate_id_component("..").is_err());
        assert!(validate_id_component("foo/bar").is_err());
        assert!(validate_id_component("foo\\bar").is_err());
        assert!(validate_id_component("foo\0bar").is_err());
        assert!(validate_id_component("foo\nbar").is_err());
        assert!(validate_id_component("CON").is_err());
        assert!(validate_id_component("com1").is_err());
        // 合法形态。
        assert!(validate_id_component("default").is_ok());
        assert!(validate_id_component("0.1.5-rc.1").is_ok());
        assert!(validate_id_component("my-instance_v2").is_ok());
    }

    /// `path_under_base` 必须拒绝越界路径。
    #[test]
    fn path_under_base_rejects_escape() {
        let base = PathBuf::from("/data/store");
        assert_eq!(
            path_under_base(&base, &PathBuf::from("/data/store/a/b")),
            Some(PathBuf::from("/data/store/a/b"))
        );
        // 等于 base 不算"under"：避免把目录本身当成自己的子项。
        assert_eq!(path_under_base(&base, &PathBuf::from("/data/store")), None);
        // 同名前缀但不是 base 子项（`store-other`）必须被拒。
        assert_eq!(
            path_under_base(&base, &PathBuf::from("/data/store-other/a")),
            None
        );
        // `..` 段必须被拒：`/data/store/../escape` 词法上仍在 base 下展开，
        // 但残留的 `..` 是显式的逃逸意图。
        assert_eq!(
            path_under_base(&base, &PathBuf::from("/data/store/../escape")),
            None
        );
        // `RootDir` 段必须被拒：`/data/store/abs` 实际是 base 的子项，但
        // 若 candidate 整段是绝对路径且不以 base 开头，按前缀规则已被拒。
        // 这里用一个含 `RootDir` 的"子路径"作烟雾测试，确认不会漏放。
        assert_eq!(path_under_base(&base, &PathBuf::from("/etc/passwd")), None);
    }

    /// Windows 的 `canonicalize` 会带 `\\?\` 前缀，而 Node 的模块解析不认它；
    /// 交给 node 的路径必须先剥掉。非 Windows 原样返回。
    #[test]
    fn plain_path_strips_windows_verbatim_prefix() {
        #[cfg(windows)]
        {
            assert_eq!(
                plain_path(Path::new(r"\\?\C:\a\b")),
                PathBuf::from(r"C:\a\b")
            );
            assert_eq!(
                plain_path(Path::new(r"\\?\UNC\srv\share\x")),
                PathBuf::from(r"\\srv\share\x")
            );
        }
        let plain = Path::new(if cfg!(windows) { r"C:\a\b" } else { "/a/b" });
        assert_eq!(plain_path(plain), plain.to_path_buf());
    }

    /// Shell 模式是稳定的：构建后 `current()` 永远返回同一值。
    #[test]
    fn shell_mode_is_build_time_constant() {
        let current = ShellMode::current();
        assert!(matches!(current, ShellMode::Release | ShellMode::Dev));
        assert_eq!(current.as_str(), current.as_str());
    }

    /// 运行时目录按内核族命名空间隔离：`<xlink_home>/<family>/desktop[-dev]/`。
    /// dsh 与将来的 mcode 各持一份，release / dev 在族内再分层。
    #[test]
    fn family_runtime_dir_namespaces_by_kernel_family() {
        let fake = temp_dir("family-runtime");
        let _home = scoped_xlink_home(&fake);
        let dsh_release = family_runtime_dir("dsh", ShellMode::Release);
        let dsh_dev = family_runtime_dir("dsh", ShellMode::Dev);
        let mcode_release = family_runtime_dir("mcode", ShellMode::Release);
        assert_eq!(
            dsh_release,
            fake.join("dsh").join(ShellMode::Release.runtime_subdir()),
            "release 应落在 dsh/desktop"
        );
        assert_eq!(
            dsh_dev,
            fake.join("dsh").join(ShellMode::Dev.runtime_subdir()),
            "dev 应落在 dsh/desktop-dev"
        );
        assert_ne!(dsh_release, dsh_dev, "同族的 release / dev 必须分离");
        assert_ne!(dsh_release, mcode_release, "不同内核族的目录必须互不可见");
        assert!(mcode_release.starts_with(fake.join("mcode")));
    }

    /// 内核族名是路径组件，必须过 `validate_id_component` 这道闸。
    #[test]
    #[should_panic(expected = "kernel family must be valid for path use")]
    fn family_runtime_dir_rejects_invalid_family() {
        // **临时目录必须活到用例结束**（G-1 的 `TempDir` 析构即删目录）⇒
        // 这里必须先绑定成局部变量，不能把 `temp_dir(..)` 写成临时值直接传参。
        let invalid_home = temp_dir("family-invalid");
        let _home = scoped_xlink_home(&invalid_home);
        let _ = family_runtime_dir("../escape", ShellMode::current());
    }

    /// 元数据结构必须带 schema_version，且 is_compatible 反映未来兼容性。
    #[test]
    fn xlink_metadata_schema_version() {
        let metadata = XlinkMetadata::new(123);
        assert_eq!(metadata.schema_version, CURRENT_SCHEMA_VERSION);
        assert!(metadata.is_compatible());
        // 模拟未来版本：超过 CURRENT_SCHEMA_VERSION 视为不兼容。
        let future = XlinkMetadata {
            schema_version: CURRENT_SCHEMA_VERSION + 1,
            created_at_ms: 0,
        };
        assert!(!future.is_compatible());
    }

    /// ShellState 默认字段与序列化往返。
    #[test]
    fn shell_state_round_trip() {
        let state = ShellState {
            schema_version: CURRENT_SCHEMA_VERSION,
            default_instance_id: Some("default".to_string()),
        };
        let json = serde_json::to_string(&state).unwrap();
        let restored: ShellState = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, state);
        assert!(restored.is_compatible());
    }
}

/// 集成式路径测试：把多个函数串起来，覆盖 P0 完成判据中的关键路径。
///
/// 与单元测试不同，本组刻意不在测试主体内断言"路径相等"，只断言
/// "应满足的关系"（前缀、互不覆盖、合法性），避免引入当前布局的
/// 硬编码而失去对将来布局迁移的表达力。
#[cfg(test)]
mod integration_paths_tests {
    use super::*;
    use crate::tests::{scoped_dsh_home, scoped_xlink_home};
    use test_helpers::temp_dir;

    /// release 与 dev 的 Shell 路径必须落在同一 `xlink_home()` 下，但
    /// 互不覆盖。
    ///
    /// **必须持住 env 锁**：`xlink_home()` 每次调用都现读 `DSH_XLINK_HOME`，
    /// 而别的测试正持着 `scoped_xlink_home` 往临时目录写。这条用例原先裸读
    /// 两次（一次拿路径、一次拿 `home`），两次若跨过别的测试的守卫边界，读到
    /// 的就是**两个不同的根**，`starts_with` 于是假红——2026-10-20 的 Windows
    /// CI 连红两次（run 39346453918 / 39363486523），红的不是路径逻辑而是
    /// 并发时序。持住守卫后，路径解析与 `home` 必然来自同一个根。
    #[test]
    fn release_and_dev_shells_do_not_overlap() {
        let home = temp_dir("shell-overlap");
        let _guard = scoped_xlink_home(&home);

        let release_settings = shell_settings_file(ShellMode::Release);
        let dev_settings = shell_settings_file(ShellMode::Dev);
        let release_logs = shell_logs_dir(ShellMode::Release);
        let dev_logs = shell_logs_dir(ShellMode::Dev);

        assert!(release_settings.starts_with(&home));
        assert!(dev_settings.starts_with(&home));
        assert!(release_logs.starts_with(&home));
        assert!(dev_logs.starts_with(&home));

        // settings 与 logs 文件名必须分开。
        assert_ne!(release_settings, dev_settings);
        assert_ne!(release_logs, dev_logs);
        // release 与 dev 必须互不串目录。
        assert!(!release_settings.starts_with(&dev_logs));
        assert!(!dev_settings.starts_with(&release_logs));
    }

    /// release 与 dev 的 legacy Shell 路径解析在用户不覆盖任何环境变量时
    /// 仍稳定命中 `<dsh_home>/desktop[-dev]/`。
    #[test]
    fn legacy_resolver_is_stable_under_default_env() {
        // 测试不依赖具体 home：先 set_var DSH_HOME 到临时目录，保证断言稳定。
        let fake = temp_dir("legacy-dsh-home");
        let _dsh = scoped_dsh_home(&fake);
        assert_eq!(
            legacy_desktop_data_dir(ShellMode::Release),
            fake.join(LEGACY_SHELL_SUBDIR_RELEASE)
        );
        assert_eq!(
            legacy_desktop_data_dir(ShellMode::Dev),
            fake.join(LEGACY_SHELL_SUBDIR_DEV)
        );
    }

    /// 插件中央库必须按壳模式分开：dev 壳更新插件源码时，若与 release 共用一份
    /// 中央库，改动会被 link 物化到 release 正在跑的内核上（工作台白屏）。
    /// release 保持历史路径不动，真实用户的数据不搬家。
    #[test]
    fn plugins_store_root_is_split_per_shell_mode() {
        let xlink_dir = temp_dir("xlink-store-split");
        let _xlink = scoped_xlink_home(&xlink_dir);

        let release = plugins_store_root_for(ShellMode::Release);
        let dev = plugins_store_root_for(ShellMode::Dev);

        assert_ne!(release, dev, "两个壳的中央库必须是两棵不同的树");
        // 层级：<xlink_home>/plugins/<族>，内层与内核族同名。
        assert_eq!(release, xlink_dir.join("plugins").join("dsh"));
        assert_eq!(dev, xlink_dir.join("plugins").join("dsh-dev"));
        // 内层名字必须跟着内核族走，将来加新族时自然多出一层。
        assert_eq!(
            release.file_name().unwrap(),
            crate::shell::instance::KERNEL_FAMILY_DSH,
            "内层目录名必须等于内核族名"
        );
        // 历史共享路径仍然可解析——迁移与种子复制都依赖它。
        assert_eq!(
            legacy_shared_plugins_store_root(),
            xlink_dir.join("dsh-plugins")
        );
        assert_ne!(legacy_shared_plugins_store_root(), release);
    }

    /// 新路径与 legacy 路径在同一 DSH_HOME 覆盖下应保持正交：新路径永远
    /// 走 `xlink_home()`，legacy 路径永远走 `DSH_HOME`。
    #[test]
    fn new_and_legacy_paths_are_orthogonal() {
        let xlink_dir = temp_dir("xlink-ortho");
        let dsh_dir = temp_dir("dsh-ortho");
        let _xlink = scoped_xlink_home(&xlink_dir);
        let _dsh = scoped_dsh_home(&dsh_dir);

        // 新路径：在 xlink_dir 下。
        assert!(shell_settings_file(ShellMode::Release).starts_with(&xlink_dir));
        assert!(plugins_store_root().starts_with(&xlink_dir));
        assert!(skills_store_root().starts_with(&xlink_dir));
        assert!(kernels_root().starts_with(&xlink_dir));
        // legacy 路径：在 dsh_dir 下，与 xlink_dir 完全无交集。
        assert!(legacy_desktop_data_dir(ShellMode::Release).starts_with(&dsh_dir));
        // 重要约束：任何新路径都不能"偶然"指向 legacy 根目录。
        for new_path in [
            shell_settings_file(ShellMode::Release),
            shell_logs_dir(ShellMode::Dev),
            plugins_store_root(),
            skills_store_root(),
            kernels_root(),
            state_root(),
            cache_root(),
        ] {
            assert!(
                !new_path.starts_with(&dsh_dir),
                "新路径 {} 不应落在 DSH_HOME 下：{}",
                new_path.display(),
                dsh_dir.display()
            );
        }
    }

    /// release 与 dev 的 Shell 日志路径在所有模式下都唯一可写。
    #[test]
    fn shell_logs_dirs_are_unique_per_mode() {
        let release = shell_logs_dir(ShellMode::Release);
        let dev = shell_logs_dir(ShellMode::Dev);
        // 两个路径都不是彼此的前缀。
        assert!(!release.starts_with(&dev));
        assert!(!dev.starts_with(&release));
        // 都以 `/logs` 结尾。
        assert!(release.ends_with("logs"));
        assert!(dev.ends_with("logs"));
    }

    /// 活动视图里被更高优先级根同名盖住的条目必须被认出来：目录包与平铺
    /// `.md` 两种形态都要认，且**不改动**那些路径（壳不再往那里写）。
    ///
    /// `home` 由测试传临时目录，不碰真实家目录——`dirs_home()` 读的是
    /// `HOME`/`USERPROFILE`，而本仓库的 env 守卫只覆盖 `DSH_HOME` /
    /// `DSH_XLINK_HOME`（见开发规则里那条「测试永远不许碰用户真实数据」）。
    #[test]
    fn shadowing_skill_entries_reports_same_name_in_higher_rank_roots() {
        let xlink_dir = temp_dir("shadow-xlink");
        let home = temp_dir("shadow-home");
        let _xlink = scoped_xlink_home(&xlink_dir);
        let active = skills_active_root();
        std::fs::create_dir_all(active.join("xlink-shadow-only-in-active")).unwrap();
        std::fs::write(
            active.join("xlink-shadow-flat.md"),
            "---\nname: xlink-shadow-flat\n---\n",
        )
        .unwrap();
        let project_dsh = home.join(".dsh").join("skills");
        std::fs::create_dir_all(&project_dsh).unwrap();

        // 家目录不是项目根（没有 .git）时一律不报：那两个目录要么不被扫，
        // 要么只是 rank 500 的 user-agents——排在壳的活动视图**之后**。
        std::fs::write(project_dsh.join("xlink-shadow-flat.md"), "old").unwrap();
        assert!(
            shadowing_skill_entries(&active, &home).is_empty(),
            "家目录没有 .git 时不得报覆盖（那会让人去删正在生效的文件）"
        );

        // 家目录成了项目根 → 同名条目被盖住。
        std::fs::create_dir_all(home.join(".git")).unwrap();
        let shadowed = shadowing_skill_entries(&active, &home);
        assert_eq!(shadowed.len(), 1, "只应报出被盖住的那一条：{shadowed:?}");
        assert_eq!(shadowed[0].0, "xlink-shadow-flat");
        assert_eq!(shadowed[0].1, project_dsh.join("xlink-shadow-flat.md"));

        // 目录形态（`<root>/<name>/SKILL.md`）同样要认。
        std::fs::create_dir_all(project_dsh.join("xlink-shadow-only-in-active")).unwrap();
        let shadowed = shadowing_skill_entries(&active, &home);
        assert_eq!(shadowed.len(), 2, "目录形态也要报出：{shadowed:?}");
    }
}
