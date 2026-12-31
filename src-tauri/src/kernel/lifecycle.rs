//! 内核生命周期：安装固定版本的内核、管理当前激活版本，并启动 / 停止壳所内嵌的
//! `dsh web` 进程。
//!
//! 壳的元数据与内核自身的数据并列存放，统一位于 harness home 目录下：
//! `<dsh_home>/desktop/`（默认即 `~/.dsh/desktop/`）。安装一个内核版本时，
//! 在专属目录中运行 pnpm：
//!
//! ```text
//! <dsh_home>/desktop/kernels/<version>/
//!   package.json                     # pnpm 安装的最小桩包
//!   node_modules/@deepseek-ai/dsh/   # 固定版本的内核
//! ```
//!
//! 安装使用 `hoisted` node-linker，使 `node_modules` 保持平铺——与 npm 生成的
//! 布局一致——内核入口路径可直接以普通路径解析，无需依赖支持符号链接的文件系统。
//! pnpm 的全局内容寻址存储让重复安装其他版本比冷启动的 npm 安装快得多。
//! `append-only` reporter 会把每个生命周期事件以一行日志输出到 stdout，
//! 实时流式推送给 UI。
//!
//! 当前激活版本记录在 `<dsh_home>/desktop/active.txt` 中。

use crate::shell;
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Child;

use crate::shell::process::{
    atomic_write, build_log_kind, run_with_progress, run_with_progress_at, LogSpec,
};

use serde::Serialize;

use crate::shell::error::AppError;
// KERNEL_FAMILY_DSH 仅在 test 块使用；non-test 代码走
// `crate::shell::instance::KERNEL_FAMILY_DSH` 完全路径。cfg_attr(not(test))
// 让 `cargo check` 不报警，`cargo test` 仍按"真用才不报警"的标准。
use crate::kernel::kernel_adapter;
use crate::kernel::kernel_deps;
use crate::kernel::lifecycle_state::{self, ExpectedExitReason, Liveness};
use crate::kernel::start_failure::{self, StartFailure, StartFailureCode, StartStage};
#[cfg_attr(not(test), allow(unused_imports))]
use crate::shell::instance::{InstanceRecord, InstanceRuntime, KERNEL_FAMILY_DSH};
use crate::shell::settings::Settings;
// 同理：`paths` 仅在 test 块用 `paths::instance_dir`（更短）。
#[cfg_attr(not(test), allow(unused_imports))]
use crate::shell::paths;

/// dsh 自身的 home 目录名（参见 `@deepseek-ai/dsh-home-paths`）。
/// 保留仅为 legacy 中央库扫描（[migration::LegacySource::path]）和
/// 旧 fixture 测试使用；`kernel::data_dir` 已经切到
/// [`crate::shell::paths::family_runtime_dir`]（`xlink_home/<family>/desktop[-dev]/`），
/// 不再依赖这条常量。
#[allow(dead_code, reason = "doc 自述「旧 fixture 测试使用")]
pub const DSH_HOME_DIR_NAME: &str = ".dsh";
/// 内核 web 服务器的默认端口。debug 构建默认为 3091（比 release 的 3090 多一），
/// 这样 `tauri dev` 与已安装的 release 壳可以在同一台机器上运行而不会在 loopback 上
/// 冲突。该值仅在 settings.json 缺失或没有 `port` 字段时生效；用户一旦持久化保存了
/// 某个值，就会原样读回使用。
pub const DEFAULT_PORT: u16 = if cfg!(debug_assertions) { 3091 } else { 3090 };
/// 已安装包中内核 CLI 入口的相对路径。
pub(crate) const KERNEL_BIN_REL: &str = "node_modules/@deepseek-ai/dsh/lib/bin.js";
/// 磁盘上已安装的一个内核版本。
#[derive(Debug, Clone, Serialize)]
pub struct InstalledVersion {
    pub version: String,
    pub active: bool,
    /// 仅内核入口文件（`KERNEL_BIN_REL`）的大小——一种廉价的完整性信号，
    /// 而非整个安装的占用体积。
    pub size_bytes: u64,
}

/// UI 在每次状态刷新时渲染的快照。
#[derive(Debug, Clone, Serialize)]
pub struct KernelStatus {
    pub installed: Vec<InstalledVersion>,
    pub active: Option<String>,
    pub active_installed: bool,
    pub running: bool,
    pub port: u16,
    /// 壳元数据根目录的展示形式，当路径位于用户 home 下时把 home 前缀
    /// 缩短为 `~`。UI 把该值显示在「打开」按钮旁边，按钮点击后也打开
    /// 同一路径——这样标签和操作指向的是同一个目录。
    pub data_dir: String,
    /// **应用数据根目录**（`paths::xlink_home()`，即 `~/.dsh-xlink`）的展示形式。
    ///
    /// 与 `data_dir` 分开：后者是族 + 壳模式再往下两层的**当前实例**目录
    /// （`~/.dsh-xlink/dsh/desktop`），概览那一格只有约 141px 宽，`data_dir`
    /// 在那里被 `display_short` 截成 `~/.dsh-xlink/dsh/…`，看起来像坏掉的
    /// 路径。用户要看到并打开的是「这个应用的数据放在哪」的答案，那一层就是
    /// 根目录；实例目录仍作为 title 挂在旁边，一个字都没丢（2026-10-08）。
    pub xlink_home: String,
    /// 设置文件损坏 / 读不出来时的说明。非空时 UI 必须显示它：此时端口已经
    /// 无声回退到默认值，不提示的话用户只会看到"工作台跑到别的端口去了"。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings_warning: Option<String>,
}

/// 壳的元数据根目录，按以下优先级解析：
///
/// 1. `DSH_DESKTOP_DATA_DIR`——完整覆盖。允许高级用户把壳指向任意目录
///    （例如在外置磁盘上测试），同时短路掉下文的 home 解析。
/// 2. `<xlink_home>/<family>/desktop[-dev]/`——按内核族命名的默认根目录。
///    dsh 与将来的 mcode 各有一份（`dsh/desktop`、`mcode/desktop`），互不
///    可见。所有 Shell 状态（内核安装、活动指针、quarantine）都落在族目录内。
///
/// **只有这两级，没有第三级**（2026-10-08 用户拍板）。此前这里有一条回落到
/// Tauri `app_data_dir()` 的兜底，声称「xlink_home 不可写时宁愿在某个地方
/// 启动」。那条兜底要撤掉，理由不是「兜底不好」，而是它让**同一个产品在不同
/// 平台上数据落在完全不同的地方**：macOS 是 `~/Library/Application Support/<id>`、
/// Windows 是 `%APPDATA%\<id>`，两者都既不在 `~` 下面、也不随 `DSH_XLINK_HOME`
/// 走。用户要的是「数据目录恒在 `~/.dsh-xlink`」，Windows 同样如此——一条平台
/// 分支会让这个承诺在 Windows 上不成立。
///
/// 放弃启动期兜底不等于放弃启动：建不出目录时仍然返回 `<xlink_home>` 下的族
/// 目录，并**明确打印失败原因**。此后的每一次写入都会各自失败并报出来，错误信息
/// 指着同一条路径；比静默换到一个用户没预期的目录、事后在别处排查要好定位。
pub fn data_dir(family: &str) -> PathBuf {
    if let Some(override_dir) = std::env::var_os("DSH_DESKTOP_DATA_DIR").map(PathBuf::from) {
        let _ = fs::create_dir_all(&override_dir);
        return override_dir;
    }
    match resolve_family_runtime_dir(family) {
        Some(dir) => dir,
        None => {
            let dir = crate::shell::paths::family_runtime_dir(
                family,
                crate::shell::paths::ShellMode::current(),
            );
            eprintln!(
                "dsh-xlink: 无法创建数据目录 {}：{}；\
                 仍按该路径继续（不再回落到系统 app-data 目录，否则数据会落在 \
                 与 ~/.dsh-xlink 无关的地方），后续写入会各自报错",
                dir.display(),
                fs::create_dir_all(&dir)
                    .err()
                    .map(|e| e.to_string())
                    .unwrap_or_default()
            );
            dir
        }
    }
}

/// 解析当前构建模式的族运行时目录，并把平铺旧布局搬迁进来。
///
/// - 旧目录（`<xlink_home>/desktop[-dev]/`）存在且新目录不存在：同卷
///   `rename` 原子搬迁，active.txt、内核安装产物、quarantine 等一起过去。
///   失败则**继续使用旧目录**——宁可留在平铺位置也不能让用户面对一个
///   空的新目录（设置、活动版本全部「丢失」）。
/// - 新旧并存（上次搬迁中断）：新目录优先，旧目录原样保留等用户手动清理。
/// - xlink_home 不可写：返回 `None`，调用方走 app-data 回退。
fn resolve_family_runtime_dir(family: &str) -> Option<PathBuf> {
    let mode = crate::shell::paths::ShellMode::current();
    let new_dir = crate::shell::paths::family_runtime_dir(family, mode);
    let legacy_dir = crate::shell::paths::legacy_runtime_dir(mode);
    if legacy_dir.is_dir() && !new_dir.exists() {
        if let Some(parent) = new_dir.parent() {
            let _ = fs::create_dir_all(parent);
        }
        return match fs::rename(&legacy_dir, &new_dir) {
            Ok(()) => Some(new_dir),
            Err(error) => {
                eprintln!(
                    "dsh-xlink: 运行时目录搬迁失败 {} → {}：{error}；\
                     本次继续使用旧目录，数据不会丢失",
                    legacy_dir.display(),
                    new_dir.display()
                );
                Some(legacy_dir)
            }
        };
    }
    if legacy_dir.is_dir() && new_dir.exists() {
        eprintln!(
            "dsh-xlink: 平铺旧目录 {} 与族目录 {} 并存（上次搬迁中断或手动恢复过）；\
             使用族目录，旧目录保留待手动清理",
            legacy_dir.display(),
            new_dir.display()
        );
    }
    if fs::create_dir_all(&new_dir).is_ok() {
        return Some(new_dir);
    }
    None
}

/// 用户的操作系统 home 目录（Unix 下为 `$HOME`，Windows 下为 `%USERPROFILE%`）。
/// 与 `node.rs` 共用，由其在 home 下定位 nvm 管理的 Node 安装。
pub(crate) fn dirs_home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 应用数据根目录（`~/.dsh-xlink`）的展示形式。
///
/// **不走 `display_short` 的中间省略**：那一档是为「实例目录太长」设计的，
/// 而根目录本来就是 `~/.dsh-xlink` —— 完整展示也才 13 个字符，省略它反而
/// 让用户看到一个截断的、看不出所以然的字符串。这里复用同一套 home 折叠与
/// 正斜杠规范化（Windows 上 `C:\Users\me\.dsh-xlink` → `~/.dsh-xlink`），
/// 但不截断。
fn display_xlink_home() -> String {
    let path = crate::shell::paths::xlink_home();
    let home = dirs_home();
    match path.strip_prefix(&home) {
        Ok(rel) if !rel.as_os_str().is_empty() => format!(
            "~/{}/",
            rel.to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/")
                .trim_matches('/')
        ),
        _ => path.display().to_string(),
    }
}

/// 把 `path` 渲染为展示形式：把 home 前缀缩短为 `~`。当路径不在用户
/// 操作系统 home 下时（例如 `DSH_HOME` 被重定向到自定义位置）回退为
/// 完整字符串；这种情况下用户已经知道路径非标准，需要原样查看。
/// Windows 上的反斜杠会规范化为正斜杠，使展示形式与文档中
/// `~/.dsh/...` 的写法一致。
fn display_short(path: &Path) -> String {
    let home = dirs_home();
    let display = if let Ok(rel) = path.strip_prefix(&home) {
        let mut out = String::from("~");
        if !rel.as_os_str().is_empty() {
            out.push('/');
            out.push_str(
                &rel.to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/"),
            );
        }
        out
    } else {
        path.display().to_string()
    };
    // 较长的 data-dir 路径（自定义 DSH_HOME、深层 app-data 回退）会撑爆
    // 概览卡片里的 kv 值列。省略路径的中间部分，保留可读的头部
    // （`~` 前缀及其后两个段）与尾部（最末 2~3 个段，这些承载目录的标识）。
    // 省略号让值仍带线索，无需展示完整字符串。
    ellipsize_middle(&display, 38)
}

/// 把 `s` 中间折叠为 `…`（当长度超过 `max_chars` 时），保留头部
/// （约前 40% 的预算）与尾部（其余）。优先以完整路径段作为切点，
/// 让结果读起来仍是真实路径，而非被截断的字符串。
fn ellipsize_middle(s: &str, max_chars: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max_chars {
        return s.to_string();
    }
    let head_budget = max_chars * 2 / 5;
    let tail_budget = max_chars - head_budget;
    // 优先切在 '/' 边界处，避免任一侧停在段中间。
    // 在 head 预算范围内倒序查找最后一个 '/'，在 tail 预算范围内
    // 正序查找第一个 '/'。
    let head_cut = (0..head_budget).rev().find(|&i| chars[i] == '/');
    let tail_start = chars.len() - tail_budget;
    let tail_cut = (tail_start..chars.len()).find(|&i| chars[i] == '/');
    let head_end = match head_cut {
        // 把 '/' 留在头部一侧（路径段读起来完整）。
        Some(i) => i + 1,
        None => head_budget,
    };
    let tail_begin = match tail_cut {
        Some(i) => i,
        None => tail_start,
    };
    let mut out: String = chars[..head_end].iter().collect();
    out.push('…');
    out.extend(chars[tail_begin..].iter());
    out
}

pub fn kernels_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("kernels")
}

pub fn kernel_dir(data_dir: &Path, version: &str) -> PathBuf {
    kernels_dir(data_dir).join(version)
}

pub fn active_file(data_dir: &Path) -> PathBuf {
    data_dir.join("active.txt")
}

/// Shell 日志目录。P1 之后所有 `<kind>-<name>-<date>.log` 形式的日志
/// 都落在 [`crate::shell::paths::shell_logs_dir`] 下；旧版 kernel data dir 下的
/// `logs/` 仅作为只读兼容路径存在，供 P6 迁移向导扫描历史日志。
///
/// `data_dir` 参数暂时保留语义：未来实例化的内核会有自己的日志目录
/// （`kernels/<family>/instances/<id>/home/logs/`），届时这个函数会
/// 被 [`crate::shell::paths`] 中新的解析函数取代。在过渡期内，让它返回当前
/// Shell 模式的路径，等同于把 release / dev 各自的日志都迁到新布局。
pub fn logs_dir(_data_dir: &Path) -> PathBuf {
    crate::shell::process::shell_logs_dir()
}

/// 读取看起来像已安装内核版本的目录名。
///
/// 判据与 `set_active` / `active_installed` 一致：**目录里必须有内核入口
/// （`KERNEL_BIN_REL`）**。只看目录名的话，pnpm 跑到一半、原生模块没编译出来的
/// 半成品也会被当成一个已安装版本列出来，用户能选中并切过去，真正撞上问题却推迟
/// 到启动内核时——报"原生模块缺失"，然后被启动看护当成疑似插件问题处理几分钟。
/// 重装失败保留的残骸正是这种形态。这里是纯 stat，不引入探针开销（`status()`
/// 每 2.5s 轮询都会调用本函数）。入口存在但原生模块缺失的**晚期**失败仍会被列出，
/// 那部分由启动前的 `verify_installed_version` 三重判定负责报错。
pub fn list_installed(data_dir: &Path) -> Vec<InstalledVersion> {
    let mut perf = crate::diagnostics::perf::PerfSample::disabled();
    list_installed_with_perf(data_dir, &mut perf)
}

/// 组装交给前端的内核发布视图：发布列表 **加上** 本机能升级到哪一版。
///
/// 「可升级到哪一版」在装内核这一侧算，不在取源那一侧算：`list_releases` 是纯
/// 网络操作、结果进 60 秒进程缓存，而这个答案取决于本机装了些什么；把按本机
/// 状态算出来的字段放进会被缓存的结构，缓存就会把上一次的答案端给下一个调用者。
///
/// 放这层而不是 `commands.rs`：已装版本本来就归本模块管，而命令层在本仓库的
/// 反棘轮预算里，只许越来越小。
///
/// 错误在这一层就转成 `String`：`commands.rs` 那条命令是纯转发，不必为转一次
/// 错误类型多留两行。
pub fn release_overview(data_dir: &Path) -> Result<crate::pkg::releases::ReleaseOverview, String> {
    let list = crate::pkg::releases::list_releases().map_err(|e| e.to_string())?;
    let installed: Vec<String> = list_installed(data_dir)
        .into_iter()
        .map(|v| v.version)
        .collect();
    Ok(crate::pkg::releases::ReleaseOverview {
        upgrade: crate::pkg::releases::newest_upgrade(&installed, &list.releases),
        releases: list.releases,
        warning: list.warning,
    })
}

fn list_installed_with_perf(
    data_dir: &Path,
    _perf: &mut crate::diagnostics::perf::PerfSample,
) -> Vec<InstalledVersion> {
    let dir = kernels_dir(data_dir);
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            if !entry.metadata().map(|m| m.is_dir()).unwrap_or(false) {
                continue;
            }
            let dir = kernel_dir(data_dir, &name);
            let Ok(size) = fs::metadata(dir.join(KERNEL_BIN_REL)).map(|m| m.len()) else {
                continue;
            };
            out.push(InstalledVersion {
                version: name,
                active: false,
                size_bytes: size,
            });
        }
    }
    out
}

/// 当前激活的版本（若有）。
pub fn read_active(data_dir: &Path) -> Option<String> {
    fs::read_to_string(active_file(data_dir))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 记录当前激活的版本。以纯文本形式持久化，便于 CLI 工具与 app 双方都能
/// 简单地检查格式。
///
/// 写入采用 temp 文件 + rename 的方式，避免写入中途崩溃留下被截断的
/// `active.txt`——读取方把空文件当作「没有激活版本」，这会静默地解除
/// 内核固定。
pub fn write_active(data_dir: &Path, version: Option<&str>) -> Result<(), AppError> {
    fs::create_dir_all(data_dir).map_err(|e| AppError::Io(e.to_string()))?;
    let target = active_file(data_dir);
    match version {
        Some(v) => atomic_write(&target, format!("{v}\n").as_bytes())
            .map_err(|e| AppError::Io(e.to_string())),
        None => match fs::remove_file(&target) {
            Ok(()) => Ok(()),
            // 删除一个不存在的文件已达到请求状态；卸载路径在部分清理时
            // 依赖此行为。
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(AppError::Io(e.to_string())),
        },
    }
}

/// 刷新每个已安装版本上的 `active` 标记。
pub fn with_active(installed: &mut [InstalledVersion], active: Option<&str>) {
    for item in installed.iter_mut() {
        item.active = Some(item.version.as_str()) == active;
    }
}

/// 组装完整的状态快照。
#[allow(dead_code, reason = "组装完整内核状态快照")]
pub fn status(data_dir: &Path, settings: &Settings) -> KernelStatus {
    let mut perf = crate::diagnostics::perf::PerfSample::disabled();
    // 调用方只给了 settings；warning 在这里补一次读。status() 走的是一次性
    // 命令路径，不在 2.5s 轮询上，这份读无关性能。
    let warning =
        crate::shell::settings::load_checked_for_shell(crate::shell::settings::current_mode()).1;
    status_with_perf(data_dir, settings, warning, &mut perf)
}

pub(crate) fn status_with_perf(
    data_dir: &Path,
    settings: &Settings,
    settings_warning: Option<String>,
    perf: &mut crate::diagnostics::perf::PerfSample,
) -> KernelStatus {
    let total_started = perf.start();
    let mut installed = list_installed_with_perf(data_dir, perf);
    let active_started = perf.start();
    let active = read_active(data_dir);
    perf.end("kernel_read_active", active_started);
    with_active(&mut installed, active.as_deref());
    let active_installed_started = perf.start();
    let active_installed = active
        .as_ref()
        .map(|v| kernel_dir(data_dir, v).join(KERNEL_BIN_REL).is_file())
        .unwrap_or(false);
    perf.end("kernel_active_installed", active_installed_started);
    let running_started = perf.start();
    let running = workbench_running(data_dir, settings);
    perf.end("kernel_workbench_running", running_started);
    let status = KernelStatus {
        installed,
        active,
        active_installed,
        running,
        port: settings.port,
        data_dir: display_short(data_dir),
        xlink_home: display_xlink_home(),
        settings_warning,
    };
    perf.end("kernel_total", total_started);
    status
}

/// 检查**本壳**的工作台是否已经停止。活动版本切换会改变下一次启动使用的内核；
/// 工作台启动或运行期间必须先停止，避免当前服务与 active 指针指向不同版本。
///
/// 这条与另一个壳无关，三条内核树动作（装 / 删 / 切）都要过：它维护的是本壳内部
/// 「运行中的服务与 `active.txt` 指向同一个版本」这条不变量。
///
/// `action` 填进提示语（「切换内核」/「删除内核版本」）——共用一条守卫但不能共用
/// 一句话：对着一个正在删除的按钮说「请先停止工作台后再切换内核」会让用户以为自己
/// 点错了地方。
pub(crate) fn ensure_own_shell_stopped(data_dir: &Path, action: &str) -> Result<(), AppError> {
    let settings = shell::settings::load_for_shell(shell::settings::current_mode());
    if workbench_running(data_dir, &settings) {
        return Err(AppError::Kernel(format!(
            "工作台正在启动或运行（端口 {}），请先点击「关闭工作台」停止工作台后再{action}",
            settings.port
        )));
    }
    Ok(())
}

/// 切换 `start` 将运行的已安装版本。只有工作台已停止时才能切换，避免
/// 运行中的服务与 `active.txt` 指向不同版本。
pub fn set_active(data_dir: &Path, version: &str) -> Result<(), AppError> {
    ensure_own_shell_stopped(data_dir, "切换内核")?;
    if !kernel_dir(data_dir, version).join(KERNEL_BIN_REL).is_file() {
        return Err(AppError::Kernel(format!(
            "版本 {version} 未安装或安装不完整"
        )));
    }
    write_active(data_dir, Some(version))
}

/// 删除一个已装版本。若该版本是当前激活版本，调用方需先停止内核。
///
/// **本壳工作台运行期间一律拒绝**，与 [`set_active`] 同一条纪律。删一个「不用」的
/// 版本看着与运行中的内核无关，实则被删的目录就在运行中内核的安装根底下：那是
/// 一个 450 MB、几万个文件的 `remove_dir_all`。所以守卫放在这里而不是命令层，
/// 任何 caller 都绕不过去。
pub fn uninstall(data_dir: &Path, version: &str) -> Result<(), AppError> {
    if read_active(data_dir).as_deref() == Some(version) {
        return Err(AppError::Kernel(format!(
            "正在使用版本 {version}，请先停止并切换到其他版本"
        )));
    }
    ensure_own_shell_stopped(data_dir, "删除内核版本")?;
    // 几十秒的 remove_dir_all：打信标，让对面壳的恢复动作（页面自愈刷新 /
    // 壳重建窗口）知道「风还没停」，别把刷新落进风暴里（2026-09-30 实测：落在
    // 风暴中的自愈刷新与自动重建都在几秒内又死一次）。看门狗的阈值放宽也走
    // 同一信标。见 package_activity 模块的文档。
    crate::kernel::package_activity::begin("删除内核版本");
    let removed = remove_kernel_dir(data_dir, version);
    crate::kernel::package_activity::end();
    removed
}

/// 真正执行删除。**与守卫、信标分开成一条**：守卫要在写盘之前跑完，信标要在
/// 写盘期间一直亮着，两者夹住这一段才对得上。
fn remove_kernel_dir(data_dir: &Path, version: &str) -> Result<(), AppError> {
    let dir = kernel_dir(data_dir, version);
    if !dir.exists() {
        return Err(AppError::Kernel(format!("版本 {version} 未安装")));
    }
    fs::remove_dir_all(&dir).map_err(|e| AppError::Io(e.to_string()))
}

/// 仅保留最新的 `KEEP` 条内核安装日志（按修改时间）以及即将写入的那一条，
/// 防止长期使用让日志目录无限膨胀。在新命名规则下，每个文件是
/// `<kind>-install-<version>-<date>.log`；过滤器同时接受这种格式与
/// 旧式的 `install-*.log` 名称，让从老版本壳升级上来的用户首次使用时就
/// 把旧安装日志清理掉。
///
/// Pnpm 自动安装日志（`<kind>-pnpm-install-<epoch>-<date>.log`）被排除：
/// 它们不是安装脚本，且 `epoch` 已经让它们在每个会话中唯一，可通过
/// 每日轮转自行清理。
///
/// Best-effort：单条删除失败会被忽略。
fn rotate_install_logs(logs: &Path, keep: &Path) {
    const KEEP: usize = 9;
    let Ok(entries) = fs::read_dir(logs) else {
        return;
    };
    let mut logs: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .filter(|p| {
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                return false;
            };
            // 新命名：<kind>-install-<version>-<date>.log
            // 旧命名：install-<version>.log
            // 两者均含子串 `install-`，排除 pnpm 自动安装。
            let has_install = name.contains("install-");
            let is_pnpm_auto = name.contains("pnpm-install-");
            has_install && !is_pnpm_auto
        })
        .filter(|p| p != keep)
        .filter_map(|p| {
            let modified = p.metadata().ok()?.modified().ok()?;
            Some((modified, p))
        })
        .collect();
    if logs.len() < KEEP {
        return;
    }
    logs.sort_by_key(|a| std::cmp::Reverse(a.0)); // 最新在前
    for (_, path) in logs.iter().skip(KEEP - 1) {
        let _ = fs::remove_file(path);
    }
}

/// 让 pnpm 把 `@deepseek-ai/dsh@<version>` 安装到对应目录。
///
/// `node_exe` 是已校验的 `node` 可执行文件路径。其**所在目录**被前置到
/// 子进程的 PATH，这样 pnpm 的 `#!/usr/bin/env node` shebang（以及任何
/// shell out 调用 `node` 的生命周期脚本）都能解析到它。若没有这一 stamp，
/// 通过 launchd-only PATH（macOS .app bundle）或仅有系统 PATH 的 Windows
/// PATH 启动的 GUI 进程，即便父进程能定位到二进制来拉起 pnpm，也会以
/// `env: node: No such file or directory` 退出。nvm 管理的 Node 尤为
/// 常见——`node` 位于 `~/.nvm/versions/node/<v>/bin`，根本不在继承的
/// PATH 中。`node_exe` 同时也是安装结束后 `smoke_load_native_modules`
/// 启动 Node 探针的入口——见该函数的 doc 注释。
///
/// `on_progress` 会收到人类可读的阶段消息以及每一条原始安装日志行，
/// 让 UI 在安装运行期间可以实时展示输出。
///
/// **工作台运行期间拒绝**，与 [`uninstall`] 同一纪律，而且理由更硬：安装会往
/// `kernels/<version>` 里落 450 MB、两万多个文件（实测 0.1.7-rc.2 的一次删除
/// 用时 34.2 s / 25643 个文件，安装只会更多）。
///
/// 跨壳惊动的机制 **2026-09-30 已实证**（当天五次装/删，对面正在服务的工作台
/// 页面全部在 4~6 秒内死掉，与 CPU / 磁盘负载无关——那次安装只跑了 9.2 秒且
/// 全部从 store 复用）：pnpm 默认把包**硬链接**进树，而 store 按**文件内容**
/// 寻址，两个壳的树与 store 里内容相同的文件是同一个 inode；NTFS 上硬链接数
/// 增减会更新 ChangeTime（mtime 不动），内核 `dsh-client-hmr` 每 500ms 对每个
/// 客户端 bundle 做一次 stat 轮询，把这些 ctime 噪声当成「bundle 重建」推给
/// **活页面**，页面在换模块的窗口里撞
/// `scope 'session-maybe' rendered without an installed adapter` 死掉。
/// 所以「装一个新内核」和「删一个旧内核」是同一个 bug 的两个入口，必须一起堵：
/// 安装用 `package-import-method=copy` 让新树不与任何路径共享 inode（见
/// [`install_version_into`] 的参数注释）。旧版硬链接树的检测与提示已随兼容清理删除。
pub fn install_version(
    family: &str,
    data_dir: &Path,
    node_exe: &Path,
    pnpm_exe: &Path,
    version: &str,
    on_progress: impl FnMut(&str),
) -> Result<(), AppError> {
    ensure_own_shell_stopped(data_dir, "安装内核版本")?;
    let mut on_progress = on_progress;
    let dir = kernel_dir(data_dir, version);
    // 全新安装失败时把目录整个删掉。
    //
    // 半成品目录（pnpm 跑到一半、原生模块没编译出来、smoke 探针失败）会被
    // `list_installed` 当成一个**已安装版本**列出来，而且允许用户切换过去；
    // 真正撞上问题是在启动内核时——报"原生模块缺失"，然后被启动看护当成
    // 疑似插件问题处理几分钟，用户完全看不出根因是这个版本压根没装完。
    // 重装（目录本来就存在）时保留残骸，让用户能对比或手动处理；残骸没有入口
    // 文件，因此不会被 `list_installed` 列出（见该函数的判据）。
    let existed_before = dir.exists();
    // Node / pnpm 都到位才值得探测 registry：探测要发真实网络请求，而「运行时
    // 缺失」是更常见、也更该先讲清的前置错误。顺带让失败路径的用例不再访问
    // 公共 registry——2026-10-28 评审发现既有用例会真的去连 npm 官方源，离线
    // 机器上要等两条候选各 5 秒，CI 也被绑上一层外部依赖。
    if !node_exe.is_file() {
        return Err(AppError::Io(format!(
            "找不到 Node.js 运行时（{}）。请在「设置 → 运行时」重新检测，或先点击「安装 Node.js」后重试。",
            node_exe.display()
        )));
    }
    if !pnpm_exe.is_file() {
        return Err(AppError::Io(format!(
            "找不到 pnpm（{}）。请在「设置 → 运行时」指定 pnpm 可执行文件路径，或先用 Node.js 安装 pnpm 后重试。",
            pnpm_exe.display()
        )));
    }
    // 版本列表与安装必须同源（2026-10-28）：列表按候选链读到哪个 registry，
    // 安装就让 pnpm 用哪个。`last_registry_base()` 是那条「最近一次真正成功
    // 取源」的记忆——有记录就直接复用，**不再二次探测**：二次探测可能探到与
    // 列表不同的源，跨源问题因此不可能发生。只有本进程还没成功取过源时才
    // 现场探测一次；探测失败仍用首选源，让 pnpm 报出真实的网络错误，不拿
    // 一次探测当闸门（`choose_install_registry` 与单测钉住这个顺序）。
    let preferred_registry = crate::pkg::registry::npm_registry_base()
        .map_err(|e| AppError::Io(format!("npm registry 配置无效：{e}")))?;
    let pnpm_registry = crate::pkg::releases::choose_install_registry(
        crate::pkg::releases::last_registry_base(crate::pkg::releases::KERNEL_REGISTRY_KEY),
        &preferred_registry,
        || crate::pkg::releases::probe_registry_base(DSH_NPM_PACKAGE),
    );
    if pnpm_registry != preferred_registry {
        on_progress(&format!(
            "本次安装使用可用的镜像源 {pnpm_registry}（首选源 {preferred_registry} 本次未使用）；\
             依赖仍按内核版本精确钉版"
        ));
    }
    // 两万个文件 + node-gyp：打信标。它的主职是让对面壳的**恢复动作**（页面自愈
    // 刷新 / 壳重建）知道「风还没停、别急着落子」（2026-09-30 实测：落在风暴中
    // 的刷新与重建都在几秒内又死一次），看门狗的阈值放宽捎带同一份信标。
    // **装包失败也必须撤**，否则壳崩在装包中途会把对面放宽到 TTL 到期。
    crate::kernel::package_activity::begin("安装内核版本");
    let outcome = install_version_into(
        family,
        data_dir,
        node_exe,
        pnpm_exe,
        version,
        &pnpm_registry,
        on_progress,
    );
    crate::kernel::package_activity::end();
    if outcome.is_err() && !existed_before {
        let _ = fs::remove_dir_all(&dir);
    }
    outcome
}

/// 官方 dsh 内核在 npm 上的包名（`@deepseek-ai` 命名空间，AGENTS.md 信任边界）。
const DSH_NPM_PACKAGE: &str = "@deepseek-ai/dsh";

/// 安装的依赖钉版策略（stub / workspace yaml 的 `overrides`、锁步错位对账、
/// 上游漏发某个精确钉版时的降级兜底）都在 [`crate::kernel::kernel_deps`]。
/// 本函数只负责把 pnpm 跑起来、并按「退出码 × 产物是否就位」判定成败。
fn install_version_into(
    family: &str,
    data_dir: &Path,
    node_exe: &Path,
    pnpm_exe: &Path,
    version: &str,
    pnpm_registry: &str,
    mut on_progress: impl FnMut(&str),
) -> Result<(), AppError> {
    let dir = kernel_dir(data_dir, version);
    fs::create_dir_all(&dir).map_err(|e| AppError::Io(e.to_string()))?;
    let stub = dir.join("package.json");
    let no_overrides = BTreeMap::new();
    kernel_deps::write_stub(&stub, version, &no_overrides)
        .map_err(|e| AppError::Io(e.to_string()))?;
    kernel_deps::write_workspace_yaml(&dir, &no_overrides)
        .map_err(|e| AppError::Io(e.to_string()))?;

    // 新命名规则下按日轮转的安装日志：实时脚本写入
    // `<kind>-install-<version>-<date>.log`。用户在日志弹窗中打开的就是
    // 当天的路径；跨日轮转防止长时间重试把单个文件撑满。这里保留旧的
    // `install-<version>.log` 轮转调用，作为一次性清理——把重命名前残留的
    // 旧文件扫掉，因为它们的旧路径已经无法通过 `list_log_files` 触达。
    let logs_root = logs_dir(data_dir);
    let log_spec = install_log_spec(family, "", version);
    let log_path = log_spec.path_for(&logs_root, &crate::shell::process::current_date_string());
    rotate_install_logs(&logs_root, &log_path);

    on_progress("正在通过 pnpm 安装内核（首次通常需要 1~3 分钟，下方为实时日志）");
    let spec = format!("{DSH_NPM_PACKAGE}@{version}");
    let prefix = dir.to_str().unwrap_or_default();
    // 内核目录自带 pnpm-workspace.yaml（见 [`kernel_deps::write_workspace_yaml`]），
    // pnpm 向上查找 workspace 根时会停在内核目录——上级目录的 workspace
    // 不会泄漏进来，因此不需要（也不能带）`--ignore-workspace`：pnpm ≥ 10
    // 会连 overrides 一起无视它。
    // `PNPM_NO_STRICT_DEP_BUILDS`（不把 ERR_PNPM_IGNORED_BUILDS
    // 视作错误，仅警告）与 `PNPM_ALLOW_ALL_BUILDS`（真正运行原生模块的
    // install / postinstall 脚本，由壳对 @deepseek-ai 命名空间的信任背书）；
    // 二者缺一则 fs-ext / node-pty 等模块只下载 JS 不编译 .node，
    // 内核启动时报 `Cannot find module './build/Release/fs_ext.node'`。
    let args = [
        "add",
        "--prefix",
        prefix,
        "--config.node-linker=hoisted",
        // **树必须与 pnpm store 不共享 inode**（2026-09-30 五次装/删全部 4~6 秒内
        // 打死对面正在服务的工作台页面，实证机制，见本函数文档注释）。store 按
        // **文件内容**寻址：两个壳的树与 store 里内容相同的文件是同一个 inode，
        // 而 NTFS 上硬链接数增减会更新 ChangeTime——内核 `dsh-client-hmr` 每
        // 500ms stat 轮询把这些 ctime 噪声当成模块重建推给**活页面**，页面在
        // 换模块的窗口里撞 `scope 'session-maybe' rendered without an installed
        // adapter` 死掉。`copy` 让树持有全新 inode，装/删从此物理上碰不到对面
        // 的任何文件；代价是每个版本真实占盘约 450 MB、安装慢几秒。
        // `scripts/check-invariants.mjs` 有机械检查钉住这个参数不得被删。
        "--config.package-import-method=copy",
        PNPM_NO_STRICT_DEP_BUILDS,
        PNPM_ALLOW_ALL_BUILDS,
        PNPM_REPORTER,
        spec.as_str(),
    ];
    // `node_exe` 的目录排在最前，使任何 shebang 或生命周期子进程看到的都是
    // 父进程使用的同一个 node，即便 pnpm 本身位于别处（例如设置里
    // 固定的 `pnpm` shim）。参见上文的 doc 注释。
    let node_dir = node_exe.parent().unwrap_or_else(|| Path::new("."));
    let pnpm_dir = pnpm_exe.parent().unwrap_or(Path::new("."));
    // 降级记录跨两轮共用：首轮钉版后若锁步对账又发现错位，重装那一轮必须
    // 带着同一份降级钉版（否则包会被重新钉回那个不存在的版本）。
    let mut pins = kernel_deps::RelaxedPins::new(version);
    let status = run_pnpm_passes(
        pnpm_exe,
        &args,
        &dir,
        version,
        &no_overrides,
        &mut pins,
        pnpm_registry,
        &logs_root,
        &log_spec,
        &[node_dir, pnpm_dir],
        &log_path,
        &mut on_progress,
    )?;
    on_progress("pnpm 已退出，正在校验安装结果");

    // pnpm ≥ 10 在存在被忽略的构建脚本（见 `pnpm approve-builds`）时会打印
    // `[ERR_PNPM_IGNORED_BUILDS]` 并以非零退出码结束，尽管安装产物已经就绪，
    // 退出码因此不能作为安装成功判据。以内核入口文件是否就位为准：
    // 退出码非零且产物缺失 → 失败；退出码非零且产物完整 → 降级为警告。
    let exit_code = status
        .code()
        .map(|c| c.to_string())
        .unwrap_or_else(|| "? (信号)".into());
    let bin_ready = dir.join(KERNEL_BIN_REL).is_file();
    if !status.success() && !bin_ready {
        return Err(AppError::Kernel(pins.describe_failure(&status, &log_path)));
    }
    if !bin_ready {
        return Err(AppError::Kernel(format!(
            "安装未产生预期的内核入口（{KERNEL_BIN_REL}），请查看日志：{}",
            log_path.display()
        )));
    }
    if !status.success() {
        on_progress(&format!(
            "注意：pnpm 以退出码 {exit_code} 结束（多为依赖构建脚本未完全成功所致），已校验后续步骤"
        ));
    }

    // 依赖锁步对账：首轮按 semver 范围浮动安装（主包直接依赖与传递依赖里
    // 的官方子包都可能浮动到比内核新的版本），扫出错位后把整个官方 dsh 子包
    // 集合钉到内核精确版本重装一遍。钉版后仍有错位说明锁步版本根本不存在
    // （发布事故），带着错位装完只会复现「启动即报 export missing」，所以
    // 直接判安装失败并把线索交给用户。
    let skew = kernel_deps::scan_lockstep_skew(&dir, version, &pins);
    if !skew.is_empty() {
        let mut examples = skew.keys().take(3).cloned().collect::<Vec<_>>();
        examples.sort();
        on_progress(&format!(
            "检测到 {} 个官方子包与内核版本 {} 错位（如 {}），正在按锁步版本重装",
            skew.len(),
            version,
            examples.join(", ")
        ));
        // 错位钉版与降级钉版**并集**：覆盖写会丢掉降级结果，重装立刻二次失败。
        let mut overrides = skew.clone();
        pins.merge_into(&mut overrides);
        kernel_deps::write_stub(&stub, version, &overrides)
            .map_err(|e| AppError::Io(e.to_string()))?;
        kernel_deps::write_workspace_yaml(&dir, &overrides)
            .map_err(|e| AppError::Io(e.to_string()))?;
        let status = run_pnpm_passes(
            pnpm_exe,
            &args,
            &dir,
            version,
            &overrides,
            &mut pins,
            pnpm_registry,
            &logs_root,
            &log_spec,
            &[node_dir, pnpm_dir],
            &log_path,
            &mut on_progress,
        )?;
        if !status.success() && !dir.join(KERNEL_BIN_REL).is_file() {
            return Err(AppError::Kernel(format!(
                "依赖锁步重装失败：{}",
                pins.describe_failure(&status, &log_path)
            )));
        }
        let residual = kernel_deps::scan_lockstep_skew(&dir, version, &pins);
        if !residual.is_empty() {
            let mut names = residual.keys().take(5).cloned().collect::<Vec<_>>();
            names.sort();
            return Err(AppError::Kernel(format!(
                "官方子包无法钉到内核版本 {version}（仍错位：{}）。\
                 该内核版本的依赖发布可能不完整：请删除此版本后重试安装，\
                 或改用其他内核版本，并把日志反馈给内核发布方：{}",
                names.join(", "),
                log_path.display()
            )));
        }
        on_progress(&format!(
            "官方子包已全部钉到内核版本 {version}，依赖锁步一致"
        ));
    }

    // 真正决定内核是否能跑的是 `*.node` 二进制是否就位：仅凭 `bin.js`
    // 与 pnpm 退出码无法判定 fs-ext / node-pty / koffi 是否真的产出了
    // 原生模块。pnpm 11 的 ignored-builds 机制会让 `.node` 静默缺失，
    // 必须显式遍历 `NATIVE_MODULE_CHECKS` 检查 build 产物；缺则直接失败，
    // 不让工作台后续启动时再撞上「Cannot find module './build/...'」一类的
    // 难以定位的错误。
    if let Err(missing) = verify_native_modules(&dir) {
        return Err(AppError::Kernel(format_native_modules_error(
            &missing, &log_path,
        )));
    }

    // 静态检查通过后再跑一次「真的把原生模块加载起来」的可执行性探针。
    // 文件存在 ≠ 可加载：fs-ext / node-addon-system 等在 Node 启动时
    // 解析不到 `.node` 会以同步异常形式抛出，pnpm 阶段却已经退出 0——
    // 这一步把那条路径在「安装完成」与「首次启动」之间提前引爆，并把
    // 真实报错（NODE_MODULE_VERSION 不匹配、optionalDependencies 没拉
    // 对平台、prebuild 文件缺失等）落到安装日志里，由 UI 立刻显示给
    // 用户，而不是留给 last-incident 的二次归因。详见
    // `smoke_load_native_modules` 的 doc 注释。
    if let Err(reason) =
        smoke_load_native_modules(node_exe, &dir, &logs_root, &log_spec, &mut on_progress)
    {
        // 探针已经把根因写进 `reason`（含它自己捕获的输出），直接放进
        // 文案；只有「怎么处理」这类通用建议需要在这里补。文案里保留日志
        // 路径，让用户能把完整 require 堆栈交给支持。
        return Err(AppError::Kernel(format!(
            "内核依赖的可加载性校验失败：{reason}。若探针输出里出现 `MISSING`（后面跟着包名与「被谁需要」），说明这个依赖根本没被下载下来，通常是安装过程被中断或网络中断（重试安装即可）；出现 `Cannot find module` 或 `NODE_MODULE_VERSION` 则说明当前平台的 prebuild 未随 optionalDependencies 下载或与本机 Node 版本不匹配（重试安装或切换到其他内核版本）；若只有退出码而没有探针输出，说明 Node 探针进程本身没能启动，日志与「设置 → 运行时」里显示的 Node 路径可用于定位。完整日志：{}",
            log_path.display()
        )));
    }
    if pins.is_empty() {
        on_progress("内核安装成功");
    } else {
        // 降级是明说的：用户必须知道这份内核不是「原样」的，以及差在哪。
        let notice = format!("内核安装成功（{}）", pins.summary());
        on_progress(&notice);
    }
    Ok(())
}

/// 跑一轮 pnpm 安装（必要时由 [`kernel_deps::run_install_passes`] 就地降级重试），
/// 并把「pnpm 根本起不来」这类基础设施失败翻译成带日志路径的文案。
///
/// 薄包装只为消掉两处调用点重复的 11 个参数与同一段 `.map_err` 文案——
/// 依赖钉版的策略全在 `kernel_deps`，这里不持有任何策略判断。
#[allow(clippy::too_many_arguments)]
fn run_pnpm_passes(
    pnpm_exe: &Path,
    args: &[&str],
    dir: &Path,
    version: &str,
    base_overrides: &BTreeMap<String, String>,
    pins: &mut kernel_deps::RelaxedPins,
    pnpm_registry: &str,
    logs_root: &Path,
    log_spec: &LogSpec,
    extra_path_dirs: &[&Path],
    log_path: &Path,
    on_progress: &mut impl FnMut(&str),
) -> Result<std::process::ExitStatus, AppError> {
    kernel_deps::run_install_passes(
        pnpm_exe,
        args,
        dir,
        version,
        base_overrides,
        pins,
        pnpm_registry,
        logs_root,
        log_spec,
        extra_path_dirs,
        on_progress,
    )
    .map_err(|e| {
        AppError::Kernel(format!(
            "无法运行 pnpm（{e}）。请确认已安装 Node.js 与 pnpm，详情见日志：{}",
            log_path.display()
        ))
    })
}

/// `--reporter=append-only`：pnpm 把每个生命周期事件以一行日志输出到 stdout，
/// 由 `run_with_progress` 流式转发到 UI 和日志文件。
pub(crate) const PNPM_REPORTER: &str = "--reporter=append-only";

/// `--config.strict-dep-builds=false`：pnpm 11+ 默认不再静默跳过
/// 间接依赖的构建脚本，会把 `ERR_PNPM_IGNORED_BUILDS` 转化为非零退出码，
/// 即便生成的依赖树本身没问题（插件经常会拉入类似 `node-pty` 这类依赖，
/// 其原生编译壳根本不需要）。传入该选项的调用方会自行校验产物
/// （内核入口、`node_modules`），而非仅依赖退出码。
pub(crate) const PNPM_NO_STRICT_DEP_BUILDS: &str = "--config.strict-dep-builds=false";

/// `--config.dangerously-allow-all-builds=true`：pnpm 10+ 默认白名单机制下，
/// 不在 `onlyBuiltDependencies` 的包的 `install` / `postinstall` 构建脚本会被
/// 静默跳过。内核依赖链里 `fs-ext`、`node-pty`、`koffi` 等原生模块需要
/// 真正执行 `node-gyp` / `cnoke` 才能产出 `*.node` 二进制，否则运行时
/// 直接报 `Cannot find module './build/Release/fs_ext.node'` 一类错误；
/// 仅仅 `strict-dep-builds=false` 只会让 pnpm 不再报错，**不会**实际运行
/// 这些脚本。这个开关在 `install_version` 内部使用，由壳对 `@deepseek-ai`
/// 命名空间的信任背书——任何被装入内核目录的依赖都已经过上游审查，再叠加
/// `--config.strict-dep-builds=false` 让 pnpm 把退出码降级为可恢复警告，
/// 后续 `verify_native_modules` 步骤会真正决定这次安装是否成功。
pub(crate) const PNPM_ALLOW_ALL_BUILDS: &str = "--config.dangerously-allow-all-builds=true";

/// 一项原生模块的就位检查：包名 + 相对 `node_modules/<pkg>` 的 `.node` 路径。
/// 安装结束后核对每一项是否真的产出了二进制——这是 pnpm 静默跳过构建脚本
/// 后唯一可靠的就位判据（`pnpm` 的退出码不再可信，`node_modules/<pkg>` 的
/// 存在只说明 JS 已就位、不说明原生模块能加载）。
///
/// 注意：该列表同时容纳「老内核的 `fs-ext`」和「新内核的
/// `@deepseek-ai/node-addon-system-*`」两个家族的入口。`verify_native_modules`
/// 在运行时只对**实际安装**的包做校验：内核依赖里没出现的包会被自动跳过，
/// 避免「0.1.5-alpha 起不再引入 fs-ext、但校验器仍要 fs_ext.node」一类
/// 的虚假缺失。两个家族分别承担不同的根因：
///
/// - `fs-ext 2.x`：dsh 0.1.3-alpha 系列直接依赖，需要 `node-gyp` 现场编译，
///   它没有预编译二进制（不像 `koffi` / `node-pty` 用 per-platform prebuilds），
///   缺 `.node` 时运行时直接报 `Cannot find module './build/Release/fs_ext.node'`，
///   是「无法确认内核工作台地址」的根因之一。
/// - `@deepseek-ai/node-addon-system-<plat>`：dsh 0.1.5-alpha 起
///   `dsh-session-persistence-jsonl` 切换到的新平台原语，靠 per-platform
///   子包（`…-darwin-x64` / `…-linux-x64` 等）携带预编译的 `bin/system.node`，
///   完全替代了 `fs-ext` 的 `flock` 角色。它没有现场编译脚本，所以 Node 版本
///   与本地构建工具链一般不会让它缺失；如果真的缺失，多半是 pnpm 的
///   `onlyBuiltDependencies` 之外的网络/磁盘问题，重装即可。
///
/// 后续如果再出现需要现场编译的新增原生依赖，请把 `(package, relative_path)`
/// 追加到该列表——但请优先确认它是否真的没有预编译产物；能 prebuild 就不要
/// 让用户的 Node 版本影响安装。
const NATIVE_MODULE_CHECKS: &[NativeCheck] = &[
    // fs-ext：0.1.3-alpha 系列内核唯一需要 node-gyp 现场编译的入口。
    NativeCheck::new("fs-ext", "build/Release/fs_ext.node"),
    // node-addon-system：0.1.5-alpha 系列内核的平台原语入口。
    // 子包以 `optionalDependencies` 形式被主包按当前 OS/arch 引入，
    // 这里把已知的 6 个目标平台全部列出，`verify_native_modules` 会跳过
    // 未安装的子包。
    NativeCheck::new(
        "@deepseek-ai/node-addon-system-darwin-x64",
        "bin/system.node",
    ),
    NativeCheck::new(
        "@deepseek-ai/node-addon-system-darwin-arm64",
        "bin/system.node",
    ),
    NativeCheck::new(
        "@deepseek-ai/node-addon-system-linux-x64",
        "bin/system.node",
    ),
    NativeCheck::new(
        "@deepseek-ai/node-addon-system-linux-arm64",
        "bin/system.node",
    ),
    NativeCheck::new(
        "@deepseek-ai/node-addon-system-win32-x64",
        "bin/system.node",
    ),
    NativeCheck::new(
        "@deepseek-ai/node-addon-system-win32-arm64",
        "bin/system.node",
    ),
];

/// 单项原生模块检查。包名用 `&'static str` 是因为整张表是静态字面量；
/// 错误文案要把 pkg/rel 拼回用户可见的字符串，所以用 owned `String` 出口。
#[derive(Clone, Copy)]
struct NativeCheck {
    pkg: &'static str,
    rel: &'static str,
}

impl NativeCheck {
    const fn new(pkg: &'static str, rel: &'static str) -> Self {
        Self { pkg, rel }
    }
}

/// 内核 install 后核对 `NATIVE_MODULE_CHECKS`：只对**实际安装**的包
/// 校验其原生二进制（`<kernel>/node_modules/<pkg>/<rel>` 必须存在）。
/// 包本身没出现在依赖树里就直接跳过——`fs-ext` 与 `node-addon-system`
/// 分属不同时代的内核，校验器不应替内核版本"二选一"。
/// 全数到齐返回 `Ok(())`；缺失包名 + 期望路径用于构造可操作的错误文案。
fn verify_native_modules(kernel_root: &Path) -> Result<(), Vec<(String, &'static str)>> {
    let mut missing: Vec<(String, &'static str)> = Vec::new();
    let nm = kernel_root.join("node_modules");
    for check in NATIVE_MODULE_CHECKS {
        // 包目录缺席意味着这条 entry 对当前内核版本根本不适用——
        // 老内核没有 node-addon-system，新内核没有 fs-ext，校验器
        // 不该为它们凭空补一条缺失记录。
        if !nm.join(check.pkg).is_dir() {
            continue;
        }
        let path = nm.join(check.pkg).join(check.rel);
        if !path.is_file() {
            missing.push((check.pkg.to_string(), check.rel));
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(missing)
    }
}

/// 把「原生模块二进制缺失」翻译成 UI 可展示的可操作文案：列出缺失包、
/// 按缺失家族给出针对性指引（`fs-ext` 走"安装 Node 24"那条已验证有效的
/// 路径；`node-addon-system-*` 因为携带 prebuild，缺二进制一般是 pnpm
/// 没把 optionalDependencies 拉下来，建议重试或回退版本），并附日志路径
/// 供用户回查。日志路径通过 `log_path` 注入，调用方负责传当日的真实路径。
fn format_native_modules_error(missing: &[(String, &'static str)], log_path: &Path) -> String {
    let list = missing
        .iter()
        .map(|(pkg, rel)| format!("- {pkg}（缺 {rel}）"))
        .collect::<Vec<_>>()
        .join("、");
    // 按缺失的家族分发建议：fs-ext 是真正的 node-gyp 现场编译依赖，
    // Node 25+ 旧 NAN C++ 头文件不兼容会导致构建失败，所以仍推荐
    // 「设置 → 运行时 → 安装 Node.js」让外壳使用内置 Node 24 LTS；
    // node-addon-system-* 自带 prebuild，缺失意味着 optionalDependency
    // 没被拉下来，重试或回退内核版本更对症。两条建议同时出现时一并给出。
    let has_fs_ext = missing.iter().any(|(pkg, _)| pkg == "fs-ext");
    let has_node_addon_system = missing
        .iter()
        .any(|(pkg, _)| pkg.starts_with("@deepseek-ai/node-addon-system-"));
    let mut hint = String::new();
    if has_fs_ext {
        hint.push_str("推荐在「设置 → 运行时」点击「安装 Node.js」，让外壳使用内置的 Node 24 LTS（fs-ext 2.x 的旧 NAN C++ 头文件与 Node 25 的 V8 ABI 不兼容，系统 Node 过新会导致构建脚本即使运行也会失败）");
    }
    if has_node_addon_system {
        if !hint.is_empty() {
            hint.push('；');
        }
        hint.push_str("node-addon-system 子包以 optionalDependencies 形式随平台拉入，缺失通常意味着 pnpm 没有把当前平台的 prebuild 下载下来，请重试安装或回退到其他内核版本");
    }
    if !hint.is_empty() {
        hint.push('。');
    }
    format!(
        "内核依赖的原生模块未构建完成：{list}。{hint}完整日志：{log}",
        log = log_path.display(),
    )
}

/// smoke-load 探针：要逐一 `require()` 的内核包名列表。挑选原则是
/// 「凡是会拉起原生模块的内核入口包」——把它们写成静态字面量是为了让
/// 单元测试可以直接 grep 字符串、验证列表不为空；不是说这些包名
/// 永远不变（实际上 `fs-ext` 在 0.1.5-alpha 起已被
/// `@deepseek-ai/node-addon-system-*` 取代，但 `dsh-fs-local` /
/// `dsh-subprocess-local` 等直接调用者无论上游怎么换底层库都会留着）。
/// `node-addon-require-builtin`（@deepseek-ai/dsh 的隐式依赖）用来
/// 验证 `@deepseek-ai/node-addon-system-darwin-x64` 这类 platform
/// 子包真的把 `bin/system.node` 解析成功，因为 require 才会触发原生
/// 模块加载——`require.resolve` 单独只能确认 JS 路径在位。
const SMOKE_LOAD_TARGETS: &[&str] = &[
    "@deepseek-ai/dsh-fs-local",
    "@deepseek-ai/dsh-subprocess-local",
    "@deepseek-ai/dsh-bash-local",
    "@deepseek-ai/dsh-pwsh-local",
    "@deepseek-ai/dsh-session-persistence-jsonl",
    "@deepseek-ai/dsh-sandbox-local",
    "@deepseek-ai/dsh-credentials-local",
    "@deepseek-ai/dsh-attachment-local",
    "@deepseek-ai/dsh-file-reference-local",
    "@deepseek-ai/dsh-spill-local",
    "node-addon-require-builtin",
];

/// 构造 smoke-load 探针的 JS 源码。设计要点：
///
/// 1. **同时跑 `require.resolve` + `require`**：前者确认 JS 入口在位，
///    后者才会真正加载原生 `.node`。`require.resolve` 通过但 `require`
///    抛 `Cannot find module './build/...'` 正是 fs-ext / node-addon-system
///    这类问题在 pnpm 安装后最普遍的表现形态。
/// 2. **不引入任何 dsh-xlink 私有的包名硬编码**：探针逻辑只问
///    「这些模块能不能 require」，「要测哪些模块」由 `SMOKE_LOAD_TARGETS`
///    这一行常量驱动，新增原生依赖时只追加常量即可，不必再改探针代码。
/// 3. **错误用结构化形式输出**：`PROBE-FAIL <pkg> <code> <message>`，
///    日志解析器（和单元测试）可以从大量堆栈里 grep 出真正失败的那一行。
///    `console.error` 而不是 `console.log`，让 pnpm / vite 风格的 reporter
///    不会吞掉它。
/// 4. **`require.resolve` 失败时立即跳到 `require` 的 catch**：某些
///    平台子包只作为 `optionalDependencies` 出现，`require.resolve` 在
///    当前平台不需要时本来就不该解析成功，探针忽略这类缺失而非报错——
///    这是平台无关的；真要测的是当前**确实应该可加载**的入口包。
fn smoke_load_probe_script() -> String {
    let targets_json = serde_json::to_string(SMOKE_LOAD_TARGETS).unwrap_or_else(|_| "[]".into());
    format!(
        r#"
const targets = {targets_json};
const fail = [];
for (const t of targets) {{
  let entry;
  try {{ entry = require.resolve(t); }}
  catch (e) {{
    // 入口不可解析等同于「内核根本没把这个包拉下来」——是安装事故，
    // 必须报错让壳知道，不允许静默跳过。
    fail.push({{ pkg: t, code: 'UNRESOLVED', message: String(e && e.message || e) }});
    console.error('PROBE-FAIL ' + t + ' UNRESOLVED ' + (e && e.code || ''));
    continue;
  }}
  try {{
    // require 是真正加载原生模块的入口；fs-ext / node-addon-system 等
    // 在这一步会同步抛 'Cannot find module ./build/Release/...'。
    require(t);
  }} catch (e) {{
    fail.push({{ pkg: t, code: 'LOAD_FAILED', message: String(e && e.message || e) }});
    console.error('PROBE-FAIL ' + t + ' LOAD_FAILED ' + (e && e.code || '') + ' ' + (e && e.message || e));
  }}
}}

// 依赖闭包检查：@deepseek-ai/* 里每个包**声明**的依赖都必须真的躺在
// `node_modules/<名字>/package.json` 上。
//
// 上面那份 targets 是手写的，测的是原生模块。纯 JS 的传递依赖没人管，于是
// 2026-09-29 撞上一次真实的漏判：dev 壳的 0.2.0-rc.1 少装了约 2400 个文件，
// `undici` 只剩一个读不出内容的悬空入口，手写清单里没有它、`verify_native_modules`
// 也只看 `.node` 文件，于是安装被判成功、版本被列成「已安装」，直到第一次启动
// 才以 `Cannot find package '…/node_modules/undici/index.js' imported from
// …/@deepseek-ai/dsh-http-proxy/lib/index.js` 的形式炸在用户面前。
//
// 从已安装的树反推要测什么，而不是再维护一份手写清单：新增依赖时不必改壳。
//
// **判存在性必须看文件系统，不能用 `require.resolve`**：内核的依赖里有相当一批
// 是 ESM-only（`@earendil-works/pi-ai`、`@deepseek-ai/dsh-web-frontend`、
// `@deepseek-ai/node-addon-system` …），它们的 `exports` 映射里只有 `import`
// 条件，CJS 的 `require` 条件查不到，于是 `require.resolve` 报
// `ERR_PACKAGE_PATH_NOT_EXPORTED`——包明明装得好好的。这个误判在第一次实跑时
// 立刻炸了出来（762 条依赖边里 4 条假阳性，把一个好安装判成了坏的）。
// hoisted node-linker 下所有顶层包平铺在 `kernel_dir/node_modules`，直接看文件
// 既绕开 exports，又能同时覆盖 scoped 与非 scoped 名字。
//
// optionalDependencies 一律跳过——平台相关子包在当前平台本来就装不上，
// 那不是安装事故（与上面 targets 的处理同一条理由）。
const fs = require('fs');
const path = require('path');
const nodeModules = path.join(process.cwd(), 'node_modules');
const scopeDir = path.join(nodeModules, '@deepseek-ai');
let scoped = [];
try {{ scoped = fs.readdirSync(scopeDir).filter((n) => n.indexOf('.') !== 0); }} catch (e) {{}}
let checkedDeps = 0;
for (const name of scoped) {{
  let manifest;
  try {{
    manifest = JSON.parse(fs.readFileSync(path.join(scopeDir, name, 'package.json'), 'utf8'));
  }} catch (e) {{ continue; }}
  const optional = manifest.optionalDependencies || {{}};
  const deps = manifest.dependencies || {{}};
  for (const dep of Object.keys(deps)) {{
    if (Object.prototype.hasOwnProperty.call(optional, dep)) continue;
    checkedDeps += 1;
    if (!fs.existsSync(path.join(nodeModules, ...dep.split('/'), 'package.json'))) {{
      const label = dep + ' (required by @deepseek-ai/' + name + ')';
      fail.push({{ pkg: dep, code: 'MISSING', message: 'node_modules 下找不到 ' + dep + '，它是 @deepseek-ai/' + name + ' 的依赖' }});
      console.error('PROBE-FAIL ' + label + ' MISSING');
    }}
  }}
}}

if (fail.length === 0) {{
  console.log('PROBE-OK ' + targets.length + ' targets, ' + checkedDeps + ' dependency edges');
  process.exit(0);
}}
console.error('PROBE-FAIL-COUNT ' + fail.length + '/' + (targets.length + checkedDeps));
process.exit(2);
"#
    )
}

/// 安装结束后跑一次 Node 探针：把所有「必装 + 必能 require」的内核包
/// 真实加载一次，把任何 `Cannot find module './build/Release/...'` 或
/// `NODE_MODULE_VERSION mismatch` 一类错误在「安装完成 → 首次启动」
/// 这条时间线上提前引爆。`verify_native_modules` 只看二进制**文件**
/// 是否就位，`smoke_load_native_modules` 看的是原生模块**能不能加载**
/// ——二者互补：前者快、能给精确的「哪个文件缺失」信息，但漏判
/// `*.node` 存在但 ABI 不兼容的罕见情况；后者慢一点（最多一秒级），
/// 但能把所有 require-time 问题一次性炸出来。
///
/// 失败的退出码 / 输出会经由 `run_with_progress` 落到 `log_path`，
/// 调用方把它转译为用户可见的错误文案（见 `install_version` 中
/// 调用点的 fallback 字符串）。
fn smoke_load_native_modules(
    node_exe: &Path,
    kernel_dir: &Path,
    logs_dir: &Path,
    log_spec: &LogSpec,
    on_progress: &mut impl FnMut(&str),
) -> Result<(), String> {
    on_progress("正在校验内核原生模块的可加载性");
    let script = smoke_load_probe_script();
    // hoisted node-linker 下 `kernel_dir/node_modules` 直接平铺了所有
    // 顶层包；NODE_PATH 把这个目录暴露给 require 解析器，让探针里的
    // `@deepseek-ai/dsh-foo` 等名称能解析到正确路径。这是 npm/yarn
    // 风格的解析，pnpm 的 `--config.node-linker=hoisted` 已经把目录
    // 布局对齐到了 npm。
    let node_dir = node_exe.parent().unwrap_or_else(|| Path::new("."));
    // 探针的失败证据必须留在内存里，而不是只依赖日志文件：日志是排障时
    // 的第二手材料，而错误文案会原样展示给用户。旧的 `PROBE-FAIL` 行以前
    // 只经由 `run_with_progress` 落到日志，UI 上只剩下「退出码 1」——探针
    // 自己的失败约定是退出码 2，所以 1 恰恰**不是**探针报出的失败，
    // 而是 node 根本没跑起来（见 `process::command_through_shell_if_needed`
    // 里那条「含空格路径被 cmd.exe 切碎」的记录）。这类事故只看退出码
    // 无从区分，必须把真实输出带出来。
    //
    // 行数上限避免把 require 失败的整段堆栈灌进进度面板；节点包名与
    // 错误首行足够定位问题，完整输出仍在日志里。
    const MAX_PROBE_DETAIL_LINES: usize = 6;
    let mut probe_detail: Vec<String> = Vec::new();
    let status = run_with_progress(
        node_exe,
        &["--no-warnings", "-e", &script],
        kernel_dir,
        logs_dir,
        log_spec,
        &[node_dir],
        |line| {
            // 把探针的关键信号往前传到 UI（PROBE-OK / PROBE-FAIL），其余
            // 噪音（Node 的 deprecation 提示等）由日志兜底。
            if line.contains("PROBE-") {
                on_progress(line);
                if probe_detail.len() < MAX_PROBE_DETAIL_LINES {
                    probe_detail.push(line.to_string());
                }
            }
        },
    )
    .map_err(|e| format!("无法启动 Node 探针：{e}"))?;
    if status.success() {
        return Ok(());
    }
    // exit code 2 是探针自己的失败约定（见脚本末尾）。其他非零退出既可能
    // 是探针没能启动（shell 分词、ABI 崩溃），也可能是被信号/看护杀掉，
    // 文案必须把两者分开，否则用户只会看到「退出码 1（详见当日日志）」
    // 这种既没有原因也没有下一步的报错。
    let code = status.code();
    let mut reason = match code {
        Some(2) => "Node 探针报告内核依赖无法加载".to_string(),
        Some(other) => format!(
            "Node 探针以退出码 {other} 结束（探针自身的失败约定是退出码 2，因此这通常意味着 node 可执行文件没能真正跑起来，例如路径中含空格被命令解释器切碎、或该 node 与内核的 prebuild ABI 不匹配）"
        ),
        None => "Node 探针被信号终止".to_string(),
    };
    if !probe_detail.is_empty() {
        reason.push_str("；探针输出：");
        reason.push_str(&probe_detail.join(" | "));
    }
    Err(reason)
}

/// 内核日志文件的逻辑名（不含构建类型前缀和日期戳）。完整的文件名在
/// 写入时按 `<kind>-KERNEL_LOG_NAME-<date>.log` 拼装，从而在本地
/// 午夜自动滚动到新文件。
pub const KERNEL_LOG_NAME: &str = "kernel";

/// 为运行中的内核构造按日轮转的日志 spec。进程内的每个轮转槽位
/// （start、run_pnpm、ensure_pnpm）都使用同一 spec，这样在某个标签页
/// tail 时始终跟踪同一个内核会话。
///
/// `family` / `instance_id` 写入文件名（dev plan §4 release threshold），
/// 多实例下同 family / version 不会写到同一日志文件。
pub fn kernel_log_spec(family: &str, instance_id: &str) -> LogSpec {
    LogSpec::new(build_log_kind(), KERNEL_LOG_NAME).with_instance(family, instance_id)
}

/// 为内核安装构造按日轮转的日志 spec。版本嵌入逻辑名中，因此同一版本的
/// 多次安装尝试会落到同一个每日文件里（重试之间以追加方式累积）。
pub fn install_log_spec(family: &str, instance_id: &str, version: &str) -> LogSpec {
    LogSpec::new(build_log_kind(), format!("install-{version}")).with_instance(family, instance_id)
}

/// 便捷函数：获取给定日志目录下当天的内核日志路径。由需要最近一天证据的调用方
/// 使用：启动防护的归因（`guard::kernel_log_path`）、从日志里找回工作台地址
/// （`commands::kernel_workbench_url_from_log`）以及通知面板引用日志路径。
pub fn current_kernel_log_path(data_dir: &Path, family: &str, instance_id: &str) -> PathBuf {
    let logs = logs_dir(data_dir);
    let today = crate::shell::process::current_date_string();
    kernel_log_spec(family, instance_id).path_for(&logs, &today)
}

/// 用给定参数启动 pnpm 一次，将合并的 stdout+stderr 按行同时管道到
/// 滚动日志和 `on_progress`。这是共享助手 `run_with_progress` 的轻量包装，
/// 后者已经处理 Windows 上 `.cmd` 路由、双流 drain 以及静默期心跳——这些
/// 正是 pnpm 安装需要透传到 UI 的能力。`extra_path_dirs` 透传进去，使
/// 子进程能在其 PATH 上找到已校验的 `node`——原因参见
/// `process::run_with_progress` 中关于 macOS 启动的 `.app` bundle 上
/// pnpm spawn 环境为空的说明。
///
/// `pnpm_registry` 是本次安装实际使用的 npm registry：内核安装入口探测
/// 「官方可达还是只能走镜像」之后传进来，保证 pnpm 解析的源与版本列表读到
/// 的源是同一个（见 [`install_version`]）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_pnpm(
    pnpm_exe: &Path,
    args: &[&str],
    cwd: &Path,
    logs_dir: &Path,
    log_spec: &LogSpec,
    extra_path_dirs: &[&Path],
    pnpm_registry: &str,
    on_progress: impl FnMut(&str),
) -> io::Result<std::process::ExitStatus> {
    crate::shell::process::run_with_progress_with_registry(
        pnpm_exe,
        args,
        cwd,
        logs_dir,
        log_spec,
        extra_path_dirs,
        pnpm_registry,
        on_progress,
    )
}

/// `run_pnpm` 的路径固定版本。用于一次性脚本（例如插件自身目录下的
/// per-plugin 构建日志等），由调用方完全拥有；输出原样写入 `log_path`，
/// 不打构建类型戳，也不按日轮转。基于大小的轮转仍然生效，防止失控的
/// 构建超出磁盘配额。
pub(crate) fn run_pnpm_at(
    pnpm_exe: &Path,
    args: &[&str],
    cwd: &Path,
    log_path: &Path,
    extra_path_dirs: &[&Path],
    on_progress: impl FnMut(&str),
) -> io::Result<std::process::ExitStatus> {
    run_with_progress_at(pnpm_exe, args, cwd, log_path, extra_path_dirs, on_progress)
}

/// 检查 `127.0.0.1:port` 上是否已有进程在监听。
///
/// Windows 走 TCP 监听表（`win_probe::tcp_listener_pid`，微秒级、不发包）：
/// 2026-10-08 的 perf 采样发现 `TcpStream::connect_timeout` 在部分机器上不是
/// 「立即拒绝」而是**等满超时**——防火墙对无监听者的回环端口静默丢包而不是
/// 回 RST，于是「确认没在跑」这一步每 2.5s 白烧 400ms（实测 dev 壳 3 小时
/// 564 次轮询次次卡在 403–415ms）。macOS / Linux 的回环会立即 RST，connect
/// 判据依旧准确，维持原样。
pub fn port_open(port: u16) -> bool {
    #[cfg(windows)]
    {
        crate::kernel::win_probe::tcp_listener_pid(port).is_some()
    }
    #[cfg(not(windows))]
    {
        use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};
        use std::time::Duration;
        let addr: SocketAddr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(127, 0, 0, 1), port));
        TcpStream::connect_timeout(&addr, Duration::from_millis(400)).is_ok()
    }
}

/// 对回环端口做一次「连接 + HTTP 应答」复探的结论。
///
/// 只看有没有拿到任何 HTTP 响应字节：内核即使返回 404 / 401 也说明事件循环还在跑
/// （Responsive）；连接超时、连接被拒绝、连上后读不到任何字节才是无应答。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KernelProbe {
    Responsive,
    ConnectTimeout,
    ConnectionRefused,
    ReadTimeout,
    Closed,
    Error,
}

impl KernelProbe {
    pub fn is_responsive(self) -> bool {
        matches!(self, Self::Responsive)
    }
}

/// 复探一个可能处于慢启动或挂死的内核端口。`timeout` 同时约束连接与读取，
/// 且只在显式重启 / 重启前复探时调用，不进 2.5s 状态轮询。
pub(crate) fn probe_http(port: u16, timeout: std::time::Duration) -> KernelProbe {
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};
    let addr: SocketAddr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(127, 0, 0, 1), port));
    let mut stream = match TcpStream::connect_timeout(&addr, timeout) {
        Ok(stream) => stream,
        Err(error) => {
            return match error.kind() {
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => {
                    KernelProbe::ConnectTimeout
                }
                std::io::ErrorKind::ConnectionRefused => KernelProbe::ConnectionRefused,
                _ => KernelProbe::Error,
            }
        }
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let request = format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    if stream.write_all(request.as_bytes()).is_err() {
        return KernelProbe::Closed;
    }
    let mut buf = [0u8; 64];
    match stream.read(&mut buf) {
        Ok(0) => KernelProbe::Closed,
        Ok(_) => KernelProbe::Responsive,
        Err(error) => match error.kind() {
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => {
                KernelProbe::ReadTimeout
            }
            _ => KernelProbe::Closed,
        },
    }
}

/// 显式重启前对现有实例身份的判定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RestartIdentity {
    /// pid 命令行 + 端口 + 实例 pid 文件与账本吻合，且 launch nonce 非空。
    SameInstance,
    /// 进程已不在，或 pid 已被非本内核进程复用：按「没有可停止实例」处理，
    /// 交给启动前对账清理/上报上一轮崩溃。
    Gone,
    /// 进程仍在但身份无法确认（查询失败、pid 文件不一致等）：保守拒绝强制替换。
    Unknown,
}

/// 显式重启前的复探摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RestartCandidate {
    pub pid: u32,
    pub port: u16,
    pub launch_nonce: String,
    pub identity: RestartIdentity,
    pub responsive: bool,
    pub recently_active: bool,
    /// 本次启动时间戳：restart 活性判定与 ActivityWait 的总等待上限都以它为起点。
    pub started_at_ms: u64,
}

/// 显式重启时对现有实例采取的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RestartPlan {
    StartFresh,
    RestartNow { pid: u32 },
    KeepSlowStart { pid: u32 },
    RefuseUnknown { pid: u32 },
}

/// 进程创建时刻证据：
/// - 账本本来没有记录 `process_start_id`（旧版本账本或启动时读取失败）→ `None`，
///   表示按旧证据（pid + 端口 + pid 文件 + launch nonce + 响应者 pid）降级放行；
/// - 有记录时，当前必须可读且相等 → `Some(true)`；查不到或不等 → `Some(false)`
///   （pid 被另一同端口 dsh 内核复用，或当前无法校验，保守拒绝强制替换）。
pub(crate) fn process_start_evidence(recorded: Option<u64>, current: Option<u64>) -> Option<bool> {
    recorded.map(|expected| current == Some(expected))
}

/// 把进程身份四态映射成重启候选身份。纯函数，便于穷举 Gone / NotOurs /
/// Unknown、pid 文件不一致与进程创建时刻（匹配 / 不匹配 / 旧账本缺失）等组合。
pub(crate) fn restart_identity_of(
    identity: &PidIdentity,
    pid_file_matches: bool,
    has_launch_nonce: bool,
    process_start_matches: Option<bool>,
) -> RestartIdentity {
    match identity {
        PidIdentity::Gone | PidIdentity::NotOurs => RestartIdentity::Gone,
        PidIdentity::Unknown(_) => RestartIdentity::Unknown,
        PidIdentity::Ours => {
            // launch nonce 只写在账本里、不在进程上；有创建时刻记录时必须与
            // 账本绑定，挡住 pid 被另一个同端口 dsh 内核复用后冒充同一实例。
            // 旧账本没有该字段（None）时保留明确日志后按旧证据降级放行。
            if pid_file_matches && has_launch_nonce && process_start_matches != Some(false) {
                RestartIdentity::SameInstance
            } else {
                RestartIdentity::Unknown
            }
        }
    }
}

/// 纯判定：Gone → 直接按新鲜启动处理；身份不明 → 拒绝；同实例响应中 → 正常重启；
/// 无应答但仍在完整就绪窗口 / 日志仍有写入 → 保留慢启动；否则才判挂死替换。
pub(crate) fn plan_restart_probe(candidate: Option<&RestartCandidate>) -> RestartPlan {
    let Some(candidate) = candidate else {
        return RestartPlan::StartFresh;
    };
    match candidate.identity {
        RestartIdentity::Gone => RestartPlan::StartFresh,
        RestartIdentity::Unknown => RestartPlan::RefuseUnknown { pid: candidate.pid },
        RestartIdentity::SameInstance => {
            if candidate.responsive || !candidate.recently_active {
                RestartPlan::RestartNow { pid: candidate.pid }
            } else {
                RestartPlan::KeepSlowStart { pid: candidate.pid }
            }
        }
    }
}

/// 显式重启 / 替换前的单次复探。调用方拿到摘要后再跑 [`plan_restart_probe`]。
pub(crate) fn inspect_restart_candidate(
    family: &str,
    instance_id: &str,
    log_path: &Path,
) -> Option<RestartCandidate> {
    inspect_restart_candidate_with(
        family,
        instance_id,
        log_path,
        &|pid, port| pid_identity(pid, port),
        &|pid| crate::skills::store_owner::process_start_id(pid),
        &|port| probe_http(port, std::time::Duration::from_millis(800)).is_responsive(),
        &|port| port_listen_pid(port),
    )
}

/// 复探的可注入实现（探测/进程读取替身供测试覆盖旧账本与读取失败路径）。
fn inspect_restart_candidate_with(
    family: &str,
    instance_id: &str,
    log_path: &Path,
    identity_of_pid: &dyn Fn(u32, Option<u16>) -> PidIdentity,
    process_start_of_pid: &dyn Fn(u32) -> Option<u64>,
    http_ready: &dyn Fn(u16) -> bool,
    listener_of_port: &dyn Fn(u16) -> Option<u32>,
) -> Option<RestartCandidate> {
    let record = lifecycle_state::read_record(family, instance_id)?;
    let pid_file_matches = shell::instance::read_pid(family, instance_id)
        .map(|pid| pid.pid == record.pid)
        .unwrap_or(true);
    let process_start_matches =
        process_start_evidence(record.process_start_id, process_start_of_pid(record.pid));
    let mut identity = restart_identity_of(
        &identity_of_pid(record.pid, Some(record.port)),
        pid_file_matches,
        !record.launch_nonce.trim().is_empty(),
        process_start_matches,
    );
    if record.process_start_id.is_none() && identity == RestartIdentity::SameInstance {
        crate::shell::shell_events::record(
            "kernel-lifecycle",
            &format!(
                "显式重启复探：实例 {family}/{instance_id} 的账本缺少 process_start_id（旧版本账本或启动时读取失败），按 pid + 端口 + pid 文件 + launch nonce 旧证据降级放行"
            ),
        );
    }
    let recently_active = restart_recently_active_from_ms(record.started_at_ms, log_path);
    let responsive = if identity == RestartIdentity::SameInstance {
        if http_ready(record.port) {
            // 端口应答必须确实是本实例 pid 在监听；被其它监听者冒答时不能把它
            // 当成同一实例的证据。
            match listener_of_port(record.port) {
                Some(listener) if listener != record.pid => {
                    identity = RestartIdentity::Unknown;
                    false
                }
                _ => true,
            }
        } else {
            false
        }
    } else {
        false
    };
    Some(RestartCandidate {
        pid: record.pid,
        port: record.port,
        launch_nonce: record.launch_nonce,
        identity,
        responsive,
        recently_active,
        started_at_ms: record.started_at_ms,
    })
}

/// 重启判定使用的完整就绪窗口（与启动看门狗初始静默窗口一致，120 秒），
/// 以及从启动时刻起的总保留上限（15 分钟 / 最多 12 次延长）。持续周期写日志
/// 的挂死实例到总上限后仍必须允许替换，不能被 restart 活性无限 KeepSlowStart。
const RESTART_ACTIVITY_WINDOW_MS: u64 = 120_000;
const RESTART_TOTAL_LIMIT: std::time::Duration = std::time::Duration::from_secs(15 * 60);
const RESTART_MAX_EXTENSIONS: u32 = 12;

#[cfg(test)]
pub(crate) fn within_restart_activity_window(started_at_ms: u64, now_ms: u64) -> bool {
    now_ms.saturating_sub(started_at_ms) < RESTART_ACTIVITY_WINDOW_MS
}

/// 纯判定：给定启动时刻、当前时刻、最近一次日志写入时刻，是否仍算启动活性。
/// 复用 `ActivityWait`：静默窗口 120 秒 + 总上限 15 分钟 + 最多 12 次延长。
pub(crate) fn restart_progress_active_at(
    started_at_ms: u64,
    now_ms: u64,
    latest_log_write_ms: Option<u64>,
) -> bool {
    let mut wait = lifecycle_state::ActivityWait::with_limits(
        std::time::Duration::from_millis(RESTART_ACTIVITY_WINDOW_MS),
        Some(RESTART_TOTAL_LIMIT),
        RESTART_MAX_EXTENSIONS,
        started_at_ms,
    );
    let recent_log = latest_log_write_ms
        .is_some_and(|mtime| now_ms.saturating_sub(mtime) < RESTART_ACTIVITY_WINDOW_MS);
    wait.observe(now_ms, recent_log);
    !wait.stalled(now_ms)
}

/// 完整就绪窗口内启动，或日志（含轮转备份 / 跨日同实例日志）近期仍有写入，
/// 且总等待未超过上限 → 仍处于慢启动 / 工作阶段，不能仅凭一次连接失败判挂死。
pub(crate) fn restart_recently_active_from_ms(started_at_ms: u64, log_path: &Path) -> bool {
    restart_progress_active_at(
        started_at_ms,
        crate::shell::process::epoch_millis(),
        latest_log_write_epoch_ms(log_path),
    )
}

#[cfg(test)]
pub(crate) fn restart_recently_active(
    record: &lifecycle_state::LaunchRecord,
    log_path: &Path,
) -> bool {
    restart_recently_active_from_ms(record.started_at_ms, log_path)
}

/// 对无应答的候选再做一次复探（与第一次间隔 250ms，给慢启动 / 刚恢复的服务
/// 一个应答窗口）。第二次拿到响应时按「正常重启」处理，不再记为挂死；活性
/// 重新按完整 `ActivityWait` 上限计算，不能把超过总上限的候选翻身成 active。
pub(crate) fn reprobe_restart_candidate(
    mut candidate: RestartCandidate,
    log_path: &Path,
) -> RestartCandidate {
    if candidate.identity == RestartIdentity::SameInstance && !candidate.responsive {
        std::thread::sleep(std::time::Duration::from_millis(250));
        candidate.responsive =
            probe_http(candidate.port, std::time::Duration::from_millis(800)).is_responsive();
        candidate.recently_active =
            restart_recently_active_from_ms(candidate.started_at_ms, log_path);
    }
    candidate
}

/// 最近一次日志写入时刻（epoch 毫秒），覆盖当天路径、.1/.2 轮转备份与同目录
/// 共享同一文件名前缀的其它日期文件。
pub(crate) fn latest_log_write_epoch_ms(log_path: &Path) -> Option<u64> {
    let mut candidates: Vec<PathBuf> = vec![
        log_path.to_path_buf(),
        crate::shell::process::rotated_log_path(log_path, 1),
        crate::shell::process::rotated_log_path(log_path, 2),
    ];
    if let (Some(parent), Some(name)) = (
        log_path.parent(),
        log_path.file_name().and_then(|name| name.to_str()),
    ) {
        if let Some(prefix) = log_prefix_without_date(name) {
            if let Ok(entries) = std::fs::read_dir(parent) {
                for entry in entries.flatten() {
                    let file_name = entry.file_name();
                    let file_name = file_name.to_string_lossy();
                    // 候选文件自己的前缀必须与本实例完全相同：只按前缀开头匹配
                    // 会把 id 以本实例名开头的另一个实例（如 `foo` 与 `foo-kernel`）
                    // 的日志写入算成本实例的进度。
                    if log_prefix_without_date(&file_name) == Some(prefix) {
                        candidates.push(entry.path());
                    }
                }
            }
        }
    }
    candidates
        .into_iter()
        .filter_map(|path| {
            std::fs::metadata(&path)
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|modified| {
                    modified
                        .duration_since(std::time::UNIX_EPOCH)
                        .ok()
                        .map(|duration| duration.as_millis() as u64)
                })
        })
        .max()
}

/// 从 `<kind>-<family>-<instance>-<name>-YYYY-MM-DD.log` 取出日期前的稳定前缀。
fn log_prefix_without_date(name: &str) -> Option<&str> {
    let stem = name.strip_suffix(".log")?;
    if stem.len() < 11 {
        return None;
    }
    let (prefix, date) = stem.split_at(stem.len() - 11);
    let date = date.strip_prefix('-')?;
    let bytes = date.as_bytes();
    if bytes.len() != 10
        || !bytes.iter().enumerate().all(|(index, byte)| {
            if index == 4 || index == 7 {
                *byte == b'-'
            } else {
                byte.is_ascii_digit()
            }
        })
    {
        return None;
    }
    Some(prefix)
}

// 旧的单 data dir 启动路径（`start` / `start_maybe`，不注入 `DSH_HOME`）已
// 删除：内核唯一拉起路径是下面的 [`start_instance`]。保留旧的
// `workbench_running` / pid 文件判据——壳崩溃后由它们把存量内核识别为
// 「已在运行」，避免同一数据目录双内核。

// ─── P2：按实例寻址的启动 / 停止 / 状态查询 ────────────────────────────────
//
// 旧接口（`start_maybe` / `stop_kernel` / `workbench_pid`）仍以单个 data dir 为
// 视角，但内部已切到 instance 抽象；新接口（`start_instance` 等）显式接
// `(family, id, kernel_install_root)`，由 commands.rs 直接调用。
//
// `kernel_install_root` 在 P2 阶段仍是 legacy `<dsh_home>/desktop[-dev]/`：
// 内核二进制 `kernels/<version>/` 还没搬到 `kernels/<family>/versions/<...>`，
// 那是 P3 的活儿。P2 只把壳侧的 pid / port / 状态 / 锁切到按实例寻址。

/// 启动指定实例的返回报告（命令层传输用，必须 Serialize）。
///
/// `started = false` 表示端口已有响应且监听者是本实例的内核（幂等启动）；
/// `started = true` 表示本次新拉起了进程。`warning` 携带非致命异常
/// （路径权限、log drainer 接管失败等），UI 应当把它显示出来。
///
/// **不直接持有 `Child`**——`Child` 不 `Serialize`，也不该跨 IPC 通道传。
/// 调用方在收到 `started = true` 后应自行拿 `started_at_ms` 与
/// `port` 写 runtime 状态，并由 `kernel::register_started_child`
/// 之类的 helper 把 Child 注册到 `state.running`。
#[derive(Debug, serde::Serialize)]
pub struct InstanceStartReport {
    pub instance_id: String,
    pub started: bool,
    pub warning: Option<String>,
}

/// 启动指定实例的内核。
///
/// - `family` / `id` 寻址实例目录与 instance.json；
/// - `kernel_install_root` 是 `kernels/<version>/` 所在的根目录（P2 仍为
///   legacy data_dir）；
/// - `node` 是 `node` 可执行文件路径；`settings` 是壳侧权威设置（端口 /
///   接线 profile），启动前同步进实例记录，见 [`resolve_instance_record`]。
///
/// 返回 `Ok(None)` 表示端口已有响应、且监听者是本实例的内核（幂等启动）；
/// `Ok(Some(child))` 是新拉起的进程；`Err` 报端口冲突或版本未安装。
///
/// 这是**唯一的**内核拉起路径：适配器负责设置 `DSH_HOME` / `DSH_PROFILE`
/// 与 workspace cwd——漏掉 `DSH_HOME` 内核会回退默认 `~/.dsh`，插件接线
/// 与用户数据全部落空（2026-09 多内核改造后主路径漏走本函数导致的事故）。
#[allow(
    dead_code,
    reason = "公共启动入口包装：命令层走 detailed，本函数供兼容调用与测试"
)]
pub fn start_instance(
    family: &str,
    id: &str,
    kernel_install_root: &Path,
    node: &Path,
    settings: &shell::settings::Settings,
) -> Result<Option<Child>, AppError> {
    start_instance_detailed(family, id, kernel_install_root, node, settings).map_err(|failure| {
        failure.record();
        AppError::Kernel(failure.detail)
    })
}

/// 启动实例并在失败时返回**结构化**失败（含阶段与稳定原因码）。记录日志由
/// 唯一调用层负责：`guard::boot_once` 用返回的失败直接构造事故，不重复落
/// `kernel-start-failure`，也不靠字符串二次猜测阶段。
pub(crate) fn start_instance_detailed(
    family: &str,
    id: &str,
    kernel_install_root: &Path,
    node: &Path,
    settings: &shell::settings::Settings,
) -> Result<Option<Child>, StartFailure> {
    let context = |failure: StartFailure| failure.with_context(family, id, None);
    let record =
        resolve_instance_record(family, id, kernel_install_root, settings).map_err(|e| {
            context(StartFailure::new(
                StartStage::PrepareInstance,
                StartFailureCode::InstancePrepareFailed,
                e.to_string(),
            ))
        })?;
    let version = record.kernel_version.clone();
    let with_version = |stage: StartStage, code: StartFailureCode, detail: String| {
        StartFailure::new(stage, code, detail).with_context(family, id, version.as_deref())
    };
    let port = record.port;
    if port_open(port) {
        if instance_workbench_running(family, id, port) {
            return Ok(None);
        }
        let owner = port_listen_pid(port)
            .map(|pid| format!("，占用者 pid {pid}"))
            .unwrap_or_default();
        return Err(with_version(
            StartStage::HealthCheck,
            StartFailureCode::PortBusy,
            format!(
                "端口 {port} 已被其它进程占用{owner}，无法启动工作台。请在设置页改用其它端口，或先释放该端口"
            ),
        ));
    }
    // 本壳记录里仍有该实例的内核身份（上次停止 / 孤儿回收没完成，或内核卡住
    // 不再监听端口）：继续启动会让同一实例同时跑两个内核（OPT-05）。
    if let Some(pid) = instance_workbench_pid(family, id, record.port) {
        return Err(with_version(
            StartStage::HealthCheck,
            StartFailureCode::OrphanProcessRunning,
            format!(
                "实例 {family}/{id} 仍有一个遗留内核进程（pid {pid}，端口 {}）：上次停止或孤儿回收没有完成。继续启动会让同一实例同时跑两个内核；请先结束该进程再重试，孤儿回收记录见「查看日志」。",
                record.port
            ),
        ));
    }
    if record.kernel_version.is_none() {
        return Err(with_version(
            StartStage::ResolveInstance,
            StartFailureCode::KernelVersionUnset,
            "实例尚未指定内核版本，请先在「内核版本」页安装并切换到某一版本".into(),
        ));
    }
    // P3：调用 DshAdapter 而不是直接拼内核入口——adapter 设置 DSH_HOME
    // / DSH_PROFILE / workspace cwd，并负责 profile/package.json 与
    // cordis.patch.yml 的创建。
    let adapter = kernel_adapter::lookup(family).ok_or_else(|| {
        with_version(
            StartStage::ResolveInstance,
            StartFailureCode::AdapterUnavailable,
            format!("内核族 {family} 暂无可用适配器"),
        )
    })?;
    adapter.prepare_instance(&record).map_err(|e| {
        let (stage, code) = start_failure::classify_adapter_error(StartStage::PrepareInstance, &e);
        with_version(stage, code, format!("准备实例目录失败：{e}"))
    })?;
    let install_root = adapter
        .resolve_install_dir(record.kernel_version.as_deref().unwrap_or(""))
        .unwrap_or_else(|| {
            // legacy 兜底：调用方传入的 `kernel_install_root`（dsh 旧目录）
            // 在 P3 仍承担 kernels/<version>/ 的解析。
            kernel_install_root
                .join("kernels")
                .join(record.kernel_version.as_deref().unwrap_or(""))
        });
    // 内核 stdout/stderr 落 [`logs_dir`]（= `paths::shell_logs_dir`，按构建
    // 模式分目录）——日志面板（`read_log_file_list`）只扫这一处；适配器里
    // 默认的 shell 日志目录与这里是同一路径，显式传参只为不依赖该默认值。
    crate::shell::global_agents::apply_before_start(family, id).map_err(|e| {
        with_version(
            StartStage::PrepareInstance,
            StartFailureCode::GlobalAgentsFailed,
            format!("全局规则未应用：{e}"),
        )
    })?;
    let child = match adapter.start(&record, &install_root, node, &logs_dir(kernel_install_root)) {
        Ok(child) => child,
        Err(error) => {
            // 适配器在返回错误前可能已经起过桥（launch 不阻断启动）；这里回收
            // 本轮新建的桥，避免留下一个没有内核的监听端口与凭据（OPT-03）。
            crate::plugins::builtin::bridge::shutdown(&crate::plugins::builtin::bridge::scope_key(
                family, id,
            ));
            let (stage, code) = start_failure::classify_adapter_error(StartStage::Spawn, &error);
            return Err(with_version(stage, code, error.to_string()));
        }
    };
    // 把 pid 写到 instance_pid_file，便于后续 status / stop 寻址。
    let _ = shell::instance::write_pid_with_profile(
        family,
        id,
        child.id(),
        record.port,
        Some(&record.profile),
    );
    // 启动凭据：后续停止 / 退出写预期标记，下次启动与实时看护据此区分预期 teardown
    // 与真正的意外退出。
    let _nonce =
        lifecycle_state::record_launch(family, id, child.id(), record.port, version.as_deref());
    Ok(Some(child))
}

/// 停止指定实例的内核（按 instance.json 与 pid 文件识别）。
///
/// 与主实例 `stop_kernel` 采用同一套停止语义（FIX-04）：只有确认进程已退出才
/// 清 pid 记录、写 `Stopped`、撤销桥接代次；`StillAlive` / `Unknown` 保留全部
/// 重试依据并如实返回可操作的错误。
pub fn stop_instance(family: &str, id: &str) -> Result<(), AppError> {
    stop_instance_with_reason(family, id, ExpectedExitReason::UserStop)
}

/// 按指定原因停止实例：主动停止 / 重启 / 退出应用在动手前写入对应的预期退出标记，
/// 下次启动对账时据此不产生崩溃报告。
pub(crate) fn stop_instance_with_reason(
    family: &str,
    id: &str,
    reason: ExpectedExitReason,
) -> Result<(), AppError> {
    if shell::instance::load_record_from_disk(family, id).is_none() {
        return Err(AppError::Kernel(format!(
            "实例 {family}/{id} 不存在或已被删除"
        )));
    }
    let pid_record = shell::instance::read_pid(family, id);
    // 启动端口以 pid 文件为准（它记录的是内核实际绑定的端口）；旧格式没有
    // 端口时不带端口校验，仍要求命令行是本程序的 dsh 内核。
    if let Some(pid_record) = pid_record {
        // 只有确认这个 pid 此刻确实是本实例的内核才写预期标记：对已经消失 /
        // 被别的进程复用的 pid 写标记会把真正的崩溃掩盖成「主动停止」。
        let marked =
            mark_expected_exit_if_kernel(family, id, pid_record.pid, pid_record.port, reason);
        let outcome = stop_with_expected_exit(family, id, pid_record.pid, marked, || {
            let outcome = stop_tracked_pid(pid_record.pid, pid_record.port);
            outcome.failure(pid_record.pid).map_or(Ok(()), Err)
        });
        if let Err(message) = outcome {
            // 停止失败（StillAlive / Unknown）已在 helper 内回滚预期退出标记，
            // 保留启动凭据与 pid 文件作为下一次重试依据，桥也不撤。
            return Err(AppError::Kernel(message));
        }
    }
    let _ = std::fs::remove_file(crate::shell::paths::instance_pid_file(family, id));
    // 确认退出后才清理 runtime 状态。
    let now_ms = crate::shell::process::epoch_millis();
    let _ = shell::instance::save_runtime(family, id, &InstanceRuntime::stopped(now_ms));
    // 只有确认内核真的不在了才撤销桥接代次：pid 被复用 / 杀不掉时保留桥与
    // 凭据，作为仍在运行内核的通信与恢复依据（OPT-03）。
    crate::plugins::builtin::bridge::shutdown(&crate::plugins::builtin::bridge::scope_key(
        family, id,
    ));
    Ok(())
}

/// 判断指定实例的工作台是否真的在运行（按 pid 文件 + 身份校验）。
pub fn instance_workbench_pid(family: &str, id: &str, port: u16) -> Option<u32> {
    let pid = shell::instance::read_pid(family, id).map(|r| r.pid)?;
    if !pid_is_kernel_identity(pid, Some(port)) {
        return None;
    }
    Some(pid)
}

/// [`instance_workbench_pid`] 的布尔形式。
pub fn instance_workbench_running(family: &str, id: &str, port: u16) -> bool {
    instance_workbench_pid(family, id, port).is_some()
}

/// 读取实例当前指向的内核版本。
pub fn instance_active_version(family: &str, id: &str) -> Option<String> {
    shell::instance::load_record_from_disk(family, id).and_then(|r| r.kernel_version)
}

/// 切换实例的内核版本。仅在实例未运行时允许切换。
#[allow(dead_code, reason = "「切换实例的内核版本，仅在未运行时允许」")]
pub fn set_instance_active_version(
    family: &str,
    id: &str,
    version: &str,
    kernel_install_root: &Path,
    settings: &shell::settings::Settings,
) -> Result<(), AppError> {
    let mut record = resolve_instance_record(family, id, kernel_install_root, settings)?;
    if !kernel_dir(kernel_install_root, version)
        .join(KERNEL_BIN_REL)
        .is_file()
    {
        return Err(AppError::Kernel(format!(
            "版本 {version} 未安装或安装不完整"
        )));
    }
    if instance_workbench_running(family, id, record.port) {
        return Err(AppError::Kernel(format!(
            "实例 {id} 工作台正在启动或运行（端口 {}），请先点击「关闭工作台」停止工作台后再切换内核",
            record.port
        )));
    }
    record.kernel_version = Some(version.to_string());
    shell::instance::save_record_to_disk(&record)
        .map_err(|e| AppError::Io(format!("无法写入实例记录：{e}")))?;
    Ok(())
}

/// 加载实例记录；若记录不存在，按壳默认设置派生一份并落盘，保证后续
/// 操作有据可查。
///
/// 无论记录是否新派生，都会把**壳侧权威状态**同步进记录并落盘——实例
/// 记录是启动的执行依据，任何一项滞后都会让实例跑在错误的状态上：
///
/// - `port` / `profile` 以 shell settings 为准（`save_settings` 只允许在
///   工作台停止时改端口，这里读到的一定是可安全生效的值）；
/// - `kernel_version` 以 `active.txt` 为准（「内核版本」页的「切换」写它，
///   旧路径只更新 active.txt 不同步记录）。
fn resolve_instance_record(
    family: &str,
    id: &str,
    kernel_install_root: &Path,
    settings: &shell::settings::Settings,
) -> Result<InstanceRecord, AppError> {
    let mut record = match shell::instance::load_record_from_disk(family, id) {
        Some(record) => record,
        None => {
            // 派生默认记录：端口从 shell settings 拿，profile 默认。
            let now_ms = crate::shell::process::epoch_millis();
            let record = InstanceRecord::new(id, family, settings.port, now_ms);
            shell::instance::ensure_instance_dirs(&record)
                .map_err(|e| AppError::Io(format!("无法准备实例目录：{e}")))?;
            record
        }
    };
    record.port = settings.port;
    record.profile = settings.profile.clone();
    if let Some(active) = read_active(kernel_install_root) {
        record.kernel_version = Some(active);
    }
    shell::instance::save_record_to_disk(&record)
        .map_err(|e| AppError::Io(format!("无法写入实例记录：{e}")))?;
    Ok(record)
}

/// 本壳启动时回收遗留内核的结果。只记录事实；failed / uncertain 都不是「已停止」。
#[derive(Debug, Default)]
pub struct OrphanRecovery {
    pub recovered: Vec<(String, u32)>,
    /// 确认已退出（或 pid 已被复用）后清理的陈旧 pid 记录——没有发信号，
    /// 也没有可「回收」的进程，与 `recovered` 分开记账。
    pub stale: Vec<(String, u32)>,
    pub failed: Vec<(String, u32, String)>,
    pub uncertain: Vec<(String, u32, String)>,
    pub skipped_other_shell: Vec<(String, u32)>,
}

impl OrphanRecovery {
    pub fn is_empty(&self) -> bool {
        self.recovered.is_empty()
            && self.stale.is_empty()
            && self.failed.is_empty()
            && self.uncertain.is_empty()
            && self.skipped_other_shell.is_empty()
    }

    pub fn summary(&self) -> String {
        format!(
            "回收 {} 个，清理陈旧记录 {} 个，失败 {} 个，来源待确认 {} 个，跳过其它壳 {} 个",
            self.recovered.len(),
            self.stale.len(),
            self.failed.len(),
            self.uncertain.len(),
            self.skipped_other_shell.len()
        )
    }
}

/// 孤儿候选的处置决定（FIX-05）。**纯函数**：Unix 回收循环只负责查询证据并
/// 执行；判定本身在非 Unix 上也编译、可单测（回收循环是 Unix 专属）。
#[cfg_attr(
    not(unix),
    allow(
        dead_code,
        reason = "判定只服务于 Unix 孤儿回收，Windows 无 reap_orphans"
    )
)]
#[derive(Debug, PartialEq, Eq)]
enum OrphanVerdict {
    /// pid 记录属于另一个壳：不动进程，也不动记录。
    SkipOtherShell,
    /// 进程确认已退出 / pid 已被别的进程复用：只清理陈旧 pid 记录，不发信号。
    Stale,
    /// 身份或归属无法确认：保留 pid 记录与证据，不发信号。
    Uncertain(String),
    /// 身份与工作目录都可证明属于本壳该实例：发信号并等待退出。
    Reap,
}

/// 依据「查询到的身份 + 启动壳归属 + 工作目录证据」决定孤儿怎么处置。
/// 未知不是退出：`Unknown` 一律走 Uncertain，绝不清理记录、绝不发信号。
#[cfg_attr(
    not(unix),
    allow(
        dead_code,
        reason = "判定只服务于 Unix 孤儿回收，Windows 无 reap_orphans"
    )
)]
fn orphan_verdict(
    owner: Option<&str>,
    mode: &str,
    identity: &PidIdentity,
    workspace: Option<bool>,
) -> OrphanVerdict {
    match identity {
        // 谁也不属于我们了：进程已退出，或 pid 已被复用——都没有可杀的对象。
        PidIdentity::Gone | PidIdentity::NotOurs => OrphanVerdict::Stale,
        PidIdentity::Unknown(reason) => OrphanVerdict::Uncertain(format!(
            "无法确认进程身份（{reason}）；保留 pid 记录，未发送信号"
        )),
        PidIdentity::Ours => match owner {
            Some(owner) if owner == mode => match workspace {
                Some(true) => OrphanVerdict::Reap,
                Some(false) => OrphanVerdict::Uncertain(
                    "命令行匹配但工作目录不属于该实例；身份不足，未处置".to_string(),
                ),
                None => {
                    OrphanVerdict::Uncertain("无法读取进程工作目录；身份不足，未处置".to_string())
                }
            },
            Some(_) => OrphanVerdict::SkipOtherShell,
            None => {
                OrphanVerdict::Uncertain("pid 文件缺少启动壳记录；来源待确认，未处置".to_string())
            }
        },
    }
}

/// 读取进程工作目录：Linux 读 /proc，macOS 用 lsof。读不到返回 None——
/// 身份判据宁可停在「来源待确认」，也不拿一个猜出来的路径发信号。
#[cfg(unix)]
fn process_cwd(pid: u32) -> Option<PathBuf> {
    if let Ok(cwd) = std::fs::read_link(format!("/proc/{pid}/cwd")) {
        return Some(cwd);
    }
    let pid_arg = pid.to_string();
    let (success, stdout, _) = crate::shell::process::run_capture_output(
        "lsof",
        &["-a", "-p", &pid_arg, "-d", "cwd", "-Fn"],
    )
    .ok()?;
    if !success {
        return None;
    }
    stdout
        .lines()
        .find_map(|line| line.strip_prefix('n').map(PathBuf::from))
}

#[cfg(unix)]
fn same_path(left: &Path, right: &Path) -> bool {
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

/// 实例记录里的 workspace；旧记录为空时退回实例默认 workspace。
#[cfg(unix)]
fn instance_workspace(record: &crate::shell::instance::InstanceRecord) -> PathBuf {
    let configured = record.workspace.trim();
    if configured.is_empty() {
        crate::shell::paths::instance_dir(&record.kernel_family, &record.id).join("workspace")
    } else {
        PathBuf::from(configured)
    }
}

/// 进程 cwd 是否就是该实例的 workspace；读不到 cwd 时返回 None（身份不足）。
#[cfg(unix)]
fn instance_workspace_matches(
    record: &crate::shell::instance::InstanceRecord,
    pid: u32,
) -> Option<bool> {
    let cwd = process_cwd(pid)?;
    Some(same_path(&cwd, &instance_workspace(record)))
}

/// 进程是否已经退出（僵尸也算退出：内核已经不再执行）。
fn process_is_gone_or_zombie(pid: u32) -> bool {
    if process_state(pid) == ProcessState::Gone {
        return true;
    }
    #[cfg(unix)]
    {
        if let Ok((true, stat)) =
            crate::shell::process::run_capture("ps", &["-p", &pid.to_string(), "-o", "stat="])
        {
            return stat.trim_start().starts_with('Z');
        }
    }
    false
}

#[cfg(unix)]
fn record_recovery(line: &str) {
    crate::shell::shell_events::record("kernel-orphan-recovery", line);
}

/// 回收本壳实例遗留的内核（2026-11-01 OPT-05，FIX-05 四态改造）。
///
/// 候选来自实例目录里的 pid 记录，不再用「进程 cwd == data_dir」扫描：现役
/// 内核的 cwd 是实例 workspace（可被用户改成任意路径），旧判据一个都命中不了。
/// 身份按四层确认：pid 记录属于**本壳模式**、命令行仍是 dsh 内核、记录里的
/// 启动端口一致、进程 cwd 等于该实例 workspace。
///
/// 处置按四态分流（[`PidIdentity`]）：`Gone` / `NotOurs` 只清理陈旧 pid 记录、
/// **不发信号**；`Unknown`（权限、查询工具异常、命令行无法解析）保留 pid 记录
/// 与证据并记 `uncertain`，**不得**记 recovered；只有 `Ours` 且工作目录可证明
/// 属于本实例时才发信号。发信号后有界等待，未确认退出的一律不删记录。
#[cfg_attr(not(unix), allow(unused_variables))]
pub fn reap_orphans(family: &str) -> OrphanRecovery {
    // Unix 的回收循环会改这个报告；Windows 没有回收循环，`mut` 会触发 unused_mut。
    #[cfg_attr(not(unix), allow(unused_mut, reason = "Windows 无孤儿回收循环"))]
    let mut report = OrphanRecovery::default();
    #[cfg(unix)]
    {
        let mode = crate::shell::settings::current_mode().as_str();
        let Ok(entries) = std::fs::read_dir(crate::shell::paths::kernel_instances_dir(family))
        else {
            return report;
        };
        for entry in entries.flatten() {
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if !is_dir {
                continue;
            }
            let id = entry.file_name().to_string_lossy().to_string();
            let Some(record) = crate::shell::instance::load_record_from_disk(family, &id) else {
                continue;
            };
            let Some(pid_record) = crate::shell::instance::read_pid(family, &id) else {
                // 只有 runtime 记录：能证明「仍是这个实例的内核」也不具备壳归属，
                // 不动进程，只如实标记。
                let runtime = crate::shell::instance::load_runtime(family, &id);
                if runtime.status == crate::shell::instance::InstanceStatus::Running {
                    if let Some(pid) = runtime.pid {
                        let port = runtime.port.unwrap_or(record.port);
                        match pid_identity(pid, Some(port)) {
                            PidIdentity::Ours => {
                                if instance_workspace_matches(&record, pid).unwrap_or(false) {
                                    report.uncertain.push((
                                        id,
                                        pid,
                                        "只有 runtime 记录，缺少启动壳归属；未处置".to_string(),
                                    ));
                                }
                            }
                            PidIdentity::Unknown(reason) => report.uncertain.push((
                                id,
                                pid,
                                format!(
                                    "只有 runtime 记录，且无法确认进程身份（{reason}）；保留证据，未处置"
                                ),
                            )),
                            PidIdentity::Gone | PidIdentity::NotOurs => {}
                        }
                    }
                }
                continue;
            };
            let port = pid_record.port.unwrap_or(record.port);
            // 另一个壳的记录：不动进程也不动记录（跨壳并行是允许的）。
            if matches!(pid_record.shell, Some(owner) if owner != mode) {
                report.skipped_other_shell.push((id, pid_record.pid));
                continue;
            }
            let identity = pid_identity(pid_record.pid, Some(port));
            // 工作目录只在「命令行已证明是本壳内核」时才查：别的态不需要它。
            let workspace = if identity == PidIdentity::Ours && pid_record.shell.is_some() {
                instance_workspace_matches(&record, pid_record.pid)
            } else {
                None
            };
            let pid = pid_record.pid;
            match orphan_verdict(pid_record.shell, mode, &identity, workspace) {
                OrphanVerdict::SkipOtherShell => report.skipped_other_shell.push((id, pid)),
                OrphanVerdict::Stale => {
                    let _ =
                        std::fs::remove_file(crate::shell::paths::instance_pid_file(family, &id));
                    report.stale.push((id, pid));
                }
                OrphanVerdict::Uncertain(reason) => report.uncertain.push((id, pid, reason)),
                OrphanVerdict::Reap => {
                    // 回收前写 OrphanRecovery 预期标记：这是本壳主动清理遗留内核，
                    // 下一次启动对账不能把同一次退出再报成 UnexpectedCrash。
                    let _ = begin_orphan_recovery(family, &id, pid);
                    kill_pid(pid, Some(port));
                    match wait_pid_identity(pid, Some(port), ORPHAN_STOP_TIMEOUT) {
                        PidIdentity::Gone | PidIdentity::NotOurs => {
                            let _ = std::fs::remove_file(crate::shell::paths::instance_pid_file(
                                family, &id,
                            ));
                            report.recovered.push((id, pid));
                        }
                        PidIdentity::Ours => {
                            rollback_orphan_recovery(family, &id, pid);
                            report
                                .failed
                                .push((id, pid, "已发送终止信号但内核仍存活".to_string()))
                        }
                        PidIdentity::Unknown(reason) => {
                            rollback_orphan_recovery(family, &id, pid);
                            report.uncertain.push((
                                id,
                                pid,
                                format!("无法确认进程是否已退出（{reason}）；保留 pid 记录"),
                            ))
                        }
                    }
                }
            }
        }
        for (id, pid) in &report.recovered {
            record_recovery(&format!("已回收实例 {id} 的遗留内核（pid {pid}）"));
        }
        for (id, pid) in &report.stale {
            record_recovery(&format!(
                "实例 {id} 的 pid 记录已陈旧（pid {pid} 确认已不是本壳内核），已清理，未发送信号"
            ));
        }
        for (id, pid, reason) in &report.failed {
            record_recovery(&format!(
                "实例 {id} 的遗留内核回收失败（pid {pid}）：{reason}"
            ));
        }
        for (id, pid, reason) in &report.uncertain {
            record_recovery(&format!(
                "实例 {id} 的遗留内核未处置（pid {pid}）：{reason}"
            ));
        }
    }
    report
}

/// 一次停止尝试的结论（FIX-04 统一语义）。只有 `Stopped` 才允许调用方清理
/// Child / PID / 实例记录 / 桥资源；`StillAlive` / `Unknown` 必须保留重试依据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StopOutcome {
    Stopped,
    StillAlive,
    Unknown(String),
}

impl StopOutcome {
    fn from_group(outcome: crate::shell::process::GroupStopOutcome) -> Self {
        use crate::shell::process::GroupStopOutcome;
        match outcome {
            GroupStopOutcome::Stopped => Self::Stopped,
            GroupStopOutcome::StillAlive => Self::StillAlive,
            GroupStopOutcome::Unknown(reason) => Self::Unknown(reason),
        }
    }

    /// 用户可操作的中文失败原因；`Stopped` 返回 `None`。
    pub(crate) fn failure(&self, pid: u32) -> Option<String> {
        match self {
            Self::Stopped => None,
            Self::StillAlive => Some(format!(
                "无法停止内核进程 {pid}：已发送终止信号，但它或它派生的进程仍在运行（可能被系统或安全软件保护）。请在任务管理器里结束它后重试；不确定时先用「查看日志」确认它是否仍在服务"
            )),
            Self::Unknown(reason) => Some(format!(
                "无法确认内核进程 {pid} 是否已停止：{reason}。停止记录已保留，请稍后重试；也可先用「查看日志」确认它是否仍在服务"
            )),
        }
    }
}

/// 停止正在运行的内核子进程，在支持的平台上回收整个进程组。
///
/// **有界**：底层 [`crate::shell::process::terminate_process_group`] 的所有等待
/// 都有上限；查不到结论时返回 [`StopOutcome::Unknown`] 而不是无界 `wait()`。
pub(crate) fn stop(child: &mut Child) -> StopOutcome {
    StopOutcome::from_group(crate::shell::process::terminate_process_group(child))
}

/// 有上界的轮询：身份落到「不再是我们的内核」立即返回；超过 timeout 后
/// 返回最后一次结论（`Unknown` 不会被当成退出）。
fn wait_until<F>(timeout: std::time::Duration, mut probe: F) -> PidIdentity
where
    F: FnMut() -> PidIdentity,
{
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let state = probe();
        if !matches!(state, PidIdentity::Ours | PidIdentity::Unknown(_)) {
            return state;
        }
        if std::time::Instant::now() >= deadline {
            return state;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// 有界等待 pid 退出。`NotOurs` 也算退出（pid 被复用，原进程已不在）；
/// `Unknown` 只会在超时后仍然查不到时返回——保留证据，不假装成功。
pub(crate) fn wait_pid_identity(
    pid: u32,
    port: Option<u16>,
    timeout: std::time::Duration,
) -> PidIdentity {
    wait_until(timeout, || {
        let state = pid_identity(pid, port);
        // 僵尸不算「仍在运行」：内核已退出，只是还没被收尸。不识别它会让
        // 正常停止被误报成 StillAlive。
        if state == PidIdentity::Ours && process_is_gone_or_zombie(pid) {
            return PidIdentity::Gone;
        }
        state
    })
}

/// 仅在 `pid` 此刻仍是本实例的内核时写预期退出标记。对已经消失 / 被复用 /
/// 无法确认的 pid 不写，避免把真正的崩溃掩盖成「主动停止」。
pub(crate) fn mark_expected_exit_if_kernel(
    family: &str,
    id: &str,
    pid: u32,
    port: Option<u16>,
    reason: ExpectedExitReason,
) -> bool {
    if pid_identity(pid, port) != PidIdentity::Ours {
        return false;
    }
    lifecycle_state::mark_expected_exit(family, id, Some(pid), reason)
}

/// 孤儿回收开始：按已确认的 Ours 身份写 `orphan_recovery` 预期退出标记。
#[cfg_attr(
    not(unix),
    allow(dead_code, reason = "Unix 孤儿回收使用；跨平台测试覆盖回滚语义")
)]
pub(crate) fn begin_orphan_recovery(family: &str, id: &str, pid: u32) -> bool {
    lifecycle_state::mark_expected_exit(family, id, Some(pid), ExpectedExitReason::OrphanRecovery)
}

/// 孤儿回收失败（进程仍存活 / 状态未知）时回滚预期标记，保留后续崩溃归因。
#[cfg_attr(
    not(unix),
    allow(dead_code, reason = "Unix 孤儿回收使用；跨平台测试覆盖回滚语义")
)]
pub(crate) fn rollback_orphan_recovery(family: &str, id: &str, pid: u32) {
    let _ = lifecycle_state::clear_expected_exit(family, id, Some(pid));
}

/// 按「写入预期退出标记 → 停止 → 失败回滚」执行一次停止。
///
/// `marked` 是调用方确认目标仍存活后实际写入的标记（`mark_expected_exit` /
/// `mark_expected_exit_if_kernel` 的返回值）。`stop` 返回 `Err` 表示停止未确认
/// （StillAlive / Unknown 等），必须回滚本次写入的标记并保留启动凭据，让随后
/// 真实崩溃仍按 UnexpectedCrash 上报。所有停止入口（`stop_kernel` /
/// `stop_instance_with_reason` / 退出清理 / MiniMax `stop_inner`）共用这一份，
/// 避免某条失败分支漏掉 `clear_expected_exit`。
pub(crate) fn stop_with_expected_exit<T, E>(
    family: &str,
    id: &str,
    pid: u32,
    marked: bool,
    stop: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    let result = stop();
    if result.is_err() && marked {
        let _ = lifecycle_state::clear_expected_exit(family, id, Some(pid));
    }
    result
}

/// 停止一个**按 pid 记录追踪**的内核（内存里没有 Child 的路径：壳重启后、
/// 指定实例、孤儿回收）。先按四态确认身份，身份不认识就不发信号；发信号后
/// 有界等待并如实返回结论。
pub(crate) fn stop_tracked_pid(pid: u32, port: Option<u16>) -> StopOutcome {
    match pid_identity(pid, port) {
        // 已退出 / pid 已被复用：没有可杀的对象，记录可以清理。
        PidIdentity::Gone | PidIdentity::NotOurs => StopOutcome::Stopped,
        PidIdentity::Unknown(reason) => StopOutcome::Unknown(reason),
        PidIdentity::Ours => {
            kill_pid(pid, port);
            match wait_pid_identity(pid, port, STOP_VERIFY_TIMEOUT) {
                PidIdentity::Gone | PidIdentity::NotOurs => StopOutcome::Stopped,
                PidIdentity::Ours => StopOutcome::StillAlive,
                PidIdentity::Unknown(reason) => StopOutcome::Unknown(reason),
            }
        }
    }
}

/// 停止后等待进程退出的单次上界。与孤儿回收同量级：够内核处理 SIGTERM /
/// taskkill 完成，又不会把「关闭工作台」拖成几十秒。
const STOP_VERIFY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
/// 孤儿回收等待内核退出的上限。
#[cfg_attr(
    not(unix),
    allow(dead_code, reason = "孤儿回收是 Unix 专属，Windows 无 reap_orphans")
)]
const ORPHAN_STOP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

// --- pid 跟踪 ---------------------------------------------------------------
//
// 壳自身的内存中 `running` 子进程在壳重启时会丢失。pid 文件让稍后的
// 「停止内核」操作仍然能够回收内核。

// --- 基于端口的 pid 查询 -----------------------------------------------------
//
// 当 dev 与 release 壳并列运行时（参见 `data_dir` + `DEFAULT_PORT` 中的
// data dir 隔离），release 壳的 `kernel.pid` 与 dev 壳无关，反之亦然。
// dev 壳还可能在它启动的内核仍在运行时被重启——此时内存中 `state.running`
// 句柄已经消失，`start_maybe` 调用因为端口已被占用而跳过启动，因此 dev 壳
// 永远不会写出自己的 pid 文件。此时 Stop 没有可 kill 的 pid；内核继续存活，
// UI 把端口读作「运行中」。通过监听端口反查 pid 可以恢复这一场景下的
// pid——dev 壳、release 壳，以及任何想要接管一个非自己启动的内核的后续
// 壳，都可以用这种方式回收运行中的进程。

/// 返回当前正在监听 `127.0.0.1:port` 的进程 pid；若端口空闲或
/// 平台特定的查询失败，返回 `None`。作为内核 pid 文件缺失或指向
/// 陈旧进程时的回退。
#[cfg(unix)]
pub(crate) fn port_listen_pid(port: u16) -> Option<u32> {
    // lsof 最具可移植性：macOS 默认自带，绝大多数 Linux 发行版的
    // base 包中也包含。
    // `-nP` 跳过 DNS 与服务名解析（更快、输出更确定）；
    // `-iTCP:PORT -sTCP:LISTEN -t` 过滤出我们想要的那一个 pid——
    // 首行就是监听者的 pid。
    if let Some(pid) = port_listen_pid_lsof(port) {
        return Some(pid);
    }
    // 没有 lsof 的 Linux 系统回退到 `ss`。
    port_listen_pid_ss(port)
}

#[cfg(unix)]
pub(crate) fn port_listen_pid_lsof(port: u16) -> Option<u32> {
    let args = lsof_tcp_args(port);
    let borrowed: Vec<&str> = args.iter().map(String::as_str).collect();
    let (success, stdout, _) = crate::shell::process::run_capture_output("lsof", &borrowed).ok()?;
    if !success {
        return None;
    }
    stdout.lines().next().and_then(|s| s.trim().parse().ok())
}

/// lsof 查 TCP 监听者的完整参数表，其中**端口必须与协议连写**（`-iTCP:3090`），
/// 不能拆成 `-iTCP` 与 `3090` 两个参数。
///
/// 2026-10-01 实测：拆开传时 lsof 把 `3090` 当成 **文件名**（`names` 参数），
/// 于是它照扫全表、给三个不存在的路径各报一次 status error、再把 usage 打到
/// stderr，最后以退出码 1 结束——**恒定返回 `None`**。后果不是"慢一点"，
/// 而是 macOS 上 [`pid_is_kernel`] 的第三层（端口活体验证）从未真正生效过：
/// `ss` 在 macOS 不存在，兜底也拿不到 pid，整条第三层形同虚设，而
/// `ensure_own_shell_stopped` 这类守卫正是靠它挡 pid 复用。
#[cfg(unix)]
fn lsof_tcp_args(port: u16) -> [String; 4] {
    [
        "-nP".to_string(),
        format!("-iTCP:{port}"),
        "-sTCP:LISTEN".to_string(),
        "-t".to_string(),
    ]
}

#[cfg(unix)]
pub(crate) fn port_listen_pid_ss(port: u16) -> Option<u32> {
    let filter = format!("sport = :{port}");
    let (success, stdout, _) =
        crate::shell::process::run_capture_output("ss", &["-lntp", &filter]).ok()?;
    if !success {
        return None;
    }
    // ss 行格式：
    //   LISTEN 0 128  127.0.0.1:3091  127.0.0.1:*  users:(("node",pid=1762,fd=22))
    // pid 位于 users:(("…",pid=NUMBER,fd=NUMBER)) 元组中；
    // 无需解析周围文本——只需取第一段 "pid=NUMBER"。
    stdout
        .lines()
        .filter_map(|line| {
            let idx = line.find("pid=")?;
            let after = &line[idx + 4..];
            let end = after
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(after.len());
            after[..end].parse().ok()
        })
        .next()
}

// 从 `netstat -ano` 按列解析监听者 pid 的实现已随 2026-10-08 的 Windows
// 原生化删除：派生 netstat（50–200ms）被 GetExtendedTcpTable 的表查询
// （微秒级）取代。与旧解析唯一的刻意差异：不再把 `[::1]` 的 IPv6 监听
// 算作 v4 回环端口的占用者——旧 `port_open` 的 connect 判据本来也判不出
// 它，改表查询后两个判据从此一致（详见 `win_probe` 模块说明）。
#[cfg(windows)]
pub(crate) fn port_listen_pid(port: u16) -> Option<u32> {
    crate::kernel::win_probe::tcp_listener_pid(port)
}

/// 上次壳启动的内核的 PID 文件：`<data_dir>/kernel.pid`。
fn pid_path(data_dir: &Path) -> PathBuf {
    data_dir.join("kernel.pid")
}

/// 记录已启动内核的 pid 与它绑定的端口（best-effort）。
///
/// 端口必须一起记：只记 pid 时"这个 pid 还是我们那个内核"与"OS 把同一个 pid
/// 复用给了另一个 dsh 内核"无法区分，而后者会让「关闭工作台」对另一个实例的
/// 内核（dev/release 双开、另一个 data dir、CLI 直跑的 `dsh web`）发
/// SIGTERM/SIGKILL（P2-1）。
pub fn write_pid(data_dir: &Path, pid: u32, port: u16) {
    let _ = atomic_write(&pid_path(data_dir), format!("{pid} {port}\n").as_bytes());
}

/// 内核身份记录：pid + 启动时绑定的端口。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PidRecord {
    pub pid: u32,
    /// 旧格式（rc.20 及更早只写 pid）为 `None`；下一次启动会重写成带端口的形态。
    pub port: Option<u16>,
}

/// 读取 pid 记录（兼容只写 pid 的旧格式）。
pub fn read_pid_record(data_dir: &Path) -> Option<PidRecord> {
    let text = fs::read_to_string(pid_path(data_dir)).ok()?;
    let mut parts = text.split_whitespace();
    let pid = parts.next()?.parse().ok()?;
    let port = parts.next().and_then(|value| value.parse::<u16>().ok());
    Some(PidRecord { pid, port })
}

/// 记录里那个内核启动时绑定的端口（若有）。用于在按 pid 终止它之前把完整的
/// 身份证据交给 [`kill_pid`]。
pub fn recorded_kernel_port(data_dir: &Path) -> Option<u16> {
    read_pid_record(data_dir).and_then(|record| record.port)
}

/// 在成功停止后清除 pid 记录。
pub fn clear_pid(data_dir: &Path) {
    let _ = fs::remove_file(pid_path(data_dir));
}

/// 进程命令行查询缓存：Windows 上每次查询都要派生一次 PowerShell + CIM 查询
/// （经验耗时 0.3–1 秒 CPU），而状态轮询每 2.5 秒就会问一次——只要 pid 文件还在
/// （哪怕已经陈旧），就是每分钟约 24 次子进程与 WMI 查询，常驻托盘时是持续性
/// 后台负载（P2-9）。
///
/// 缓存 3 秒（略大于一个轮询周期）：身份判据里其余部分仍然是实时查询——端口
/// 监听活体（`port_listen_pid`）与进程存活（`process_state`）都直接问 OS，因此
/// "内核刚启动/刚退出"最多被延迟一个周期，不会改变启停判定。查询失败（命令跑不
/// 起来）不进缓存，避免把一次偶发失败固化 3 秒。
#[cfg(windows)]
mod command_cache {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    /// 缓存有效期。取值权衡：越大越省 PowerShell，越大越可能用到过期的身份。
    const TTL: Duration = Duration::from_secs(3);

    static CACHE: Mutex<Option<(u32, Instant, Option<String>)>> = Mutex::new(None);

    pub(super) fn get(pid: u32) -> Option<Option<String>> {
        let guard = CACHE.lock().ok()?;
        let (cached_pid, at, value) = guard.as_ref()?;
        (*cached_pid == pid && at.elapsed() < TTL).then(|| value.clone())
    }

    pub(super) fn put(pid: u32, value: Option<String>) {
        if value.is_none() {
            return;
        }
        if let Ok(mut guard) = CACHE.lock() {
            *guard = Some((pid, Instant::now(), value));
        }
    }
}

/// 返回某个进程的命令行；查不到（含「查不了」、空输出）一律 `None`。
///
/// 需要区分「确认已退出」与「查询失败」的调用方走 [`query_process_command`]：
/// 本函数只服务于「拿命令行做身份比对」的宽松路径。
///
/// 平台分工（同一个问题的三份代价账，2026-10-01 定案）：
/// - **macOS**：先走 [`process_command_procargs`] 的 sysctl 快路径（一次系统调用，
///   实测 ~20µs），失败才回退 `ps`。不能让轮询路径派生 `ps`：壳进程内嵌
///   WKWebView 后持有 ~4900 个 VM 区域，而 `isolate_process` 的 `setsid` 走
///   `pre_exec`，会强制 std 放弃 posix_spawn 改走 fork+exec——xnu 的 fork 要
///   逐区域复制地址空间结构，实测一次派生 ~280ms。修完子进程等待循环后
///   `kernel_workbench_running` p50 仍卡在 279ms，`vmmap` 数出 4874 个区域
///   才对上账；换 sysctl 后该段回到微秒级。
/// - **Linux**：`ps` 派生（本仓库不发布 Linux，仅开发自用；fork 在 Linux 上
///   没有这笔逐区域复制的账）。
/// - **Windows**：原生读 PEB 的 CommandLine（`win_probe`，2026-10-08），
///   失败才回退 `Get-CimInstance` 派生 + 几秒缓存（P2-9）——与 macOS 的
///   sysctl 是同一类"别在轮询路径上派生子进程"的对策。perf 采样实测
///   PowerShell 单次 ~350ms、缓存 TTL 3s 对 2.5s 轮询只能隔次命中，内核
///   运行期间每分钟约派生 13 个 PowerShell 进程，正是状态轮询 p50 404ms
///   的全部来源（详见 `win_probe` 模块说明）。
fn process_command(pid: u32) -> Option<String> {
    match query_process_command(pid) {
        ProcessCommand::Found(command) => Some(command),
        _ => None,
    }
}

/// 一次进程命令行查询的三态结果（FIX-05）。`Gone` 只在查询**成功**且确认
/// 没有这个进程时出现；`ps` 跑不起来、权限不足、命令行布局无法解析都是
/// [`ProcessCommand::Unknown`]，绝不能当成「已退出」。
enum ProcessCommand {
    Found(String),
    Gone,
    Unknown(String),
}

/// 查询进程命令行，区分「查到了 / 确认没了 / 查不了」。
fn query_process_command(pid: u32) -> ProcessCommand {
    #[cfg(target_os = "macos")]
    {
        // sysctl 快路径只许快、不许改变语义：读不到仍回退 ps 再判定。
        if let Some(command) = process_command_procargs(pid) {
            return ProcessCommand::Found(command);
        }
    }
    #[cfg(unix)]
    {
        match crate::shell::process::run_capture("ps", &["-p", &pid.to_string(), "-o", "command="])
        {
            Ok((success, output)) => {
                // ps 对不存在的 pid 以非 0 退出；成功但空输出同样说明进程不在了。
                if output.trim().is_empty() {
                    ProcessCommand::Gone
                } else if success {
                    ProcessCommand::Found(output)
                } else {
                    ProcessCommand::Unknown(format!("查询进程 {pid} 的命令行失败（ps 退出码非 0）"))
                }
            }
            Err(error) => ProcessCommand::Unknown(format!("无法查询进程 {pid} 的命令行：{error}")),
        }
    }
    #[cfg(windows)]
    {
        match crate::kernel::win_probe::process_command_line_state(pid) {
            Some(crate::kernel::win_probe::ProbeCommand::Found(command)) => {
                ProcessCommand::Found(command)
            }
            Some(crate::kernel::win_probe::ProbeCommand::Gone) => ProcessCommand::Gone,
            Some(crate::kernel::win_probe::ProbeCommand::Unknown(reason)) => {
                ProcessCommand::Unknown(reason)
            }
            // 原生路整体不可用（非 x64）：回退 PowerShell + 3s 缓存。
            None => {
                if let Some(Some(command)) = command_cache::get(pid) {
                    return ProcessCommand::Found(command);
                }
                let filter = format!(
                    "(Get-CimInstance Win32_Process -Filter 'ProcessId = {pid}').CommandLine"
                );
                let captured = crate::shell::process::run_capture(
                    "powershell.exe",
                    &["-NoProfile", "-NonInteractive", "-Command", &filter],
                );
                match captured {
                    Ok((true, output)) if !output.trim().is_empty() => {
                        command_cache::put(pid, Some(output.clone()));
                        ProcessCommand::Found(output)
                    }
                    // 与旧 `process_state` 同口径：查询成功但空输出 = 没有这个 pid。
                    Ok((true, _)) => ProcessCommand::Gone,
                    Ok((false, _)) => {
                        ProcessCommand::Unknown(format!("PowerShell 查询进程 {pid} 的命令行失败"))
                    }
                    Err(error) => {
                        ProcessCommand::Unknown(format!("无法查询进程 {pid} 的命令行：{error}"))
                    }
                }
            }
        }
    }
}

/// macOS 上用 `sysctl(KERN_PROCARGS2)` 读目标进程的 argv——`ps` 自己内部就是
/// 这么实现的，所以这不是"换一种判据"，只是把它派生进程的那层壳剥掉。
///
/// 失败（进程不存在、权限、缓冲区形状不认识）返回 `None`，调用方回退 `ps`：
/// 快路径只许快、不许改变语义。
#[cfg(target_os = "macos")]
fn process_command_procargs(pid: u32) -> Option<String> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::pid_t];
    let mut len = 0usize;
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 || len < 4 {
        return None;
    }
    let mut buf = vec![0u8; len];
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return None;
    }
    parse_procargs(&buf[..len])
}

/// 解析 `KERN_PROCARGS2` 缓冲区为空格连接的命令行（与 `ps -o command=` 同形）。
///
/// 布局（2026-10-01 对真机 node 进程逐字节核对）：`[argc: i32 本机序]` 之后先
/// 存**一份可执行文件路径**，再跟 argc 个 argv 字符串，然后才是环境变量——路径
/// 与 argv[0] 相同（绝大多数 spawn）时它会重复出现，直接取前 argc 个会把最后一个
/// 参数吃掉（实测正好丢了 `--port 3090` 的 `3090`）。`ps` 的输出取的是 argv 本尊，
/// 所以字符串数 ≥ argc+1 时丢掉首个。老系统可能没有那份路径前缀，此时串数恰好
/// 等于 argc，按原样取——两种形状都认，任何别的形状都返回 `None` 走 `ps` 兜底。
#[cfg(target_os = "macos")]
fn parse_procargs(buf: &[u8]) -> Option<String> {
    if buf.len() < 4 {
        return None;
    }
    let argc = u32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    // 合法 argv 数量的常识上界：真进程到不了，垃圾数据到得了。
    if argc == 0 || argc > 1024 {
        return None;
    }
    let mut strings: Vec<String> = Vec::with_capacity(argc + 1);
    let mut pos = 4;
    while pos < buf.len() && strings.len() <= argc {
        while pos < buf.len() && buf[pos] == 0 {
            pos += 1;
        }
        let start = pos;
        while pos < buf.len() && buf[pos] != 0 {
            pos += 1;
        }
        if pos == start {
            break;
        }
        // 与 ps 路径同口径：非法 UTF-8 按替换字符处理，而不是整体失败。
        strings.push(String::from_utf8_lossy(&buf[start..pos]).into_owned());
    }
    let argv: &[String] = if strings.len() > argc {
        &strings[1..1 + argc]
    } else if strings.len() == argc {
        &strings[..]
    } else {
        return None;
    };
    let joined = argv.join(" ");
    (!joined.trim().is_empty()).then_some(joined)
}

/// 进程存活探测的三态结果。
///
/// 必须区分 [`ProcessState::Gone`] 与 [`ProcessState::Unknown`]：`ps` 明确报告
/// "没有这个 pid"（退出码非 0）说明进程确实没了；而 `ps` 自己跑不起来（被沙盒
/// 挡住、二进制缺失）时我们**什么都不知道**。把后者当成"还活着"会让 [`stop`]
/// 在一切正常时报告失败，反过来当成"已死"又会让杀死失败的场景静默通过。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProcessState {
    Alive,
    Gone,
    Unknown,
}

/// 这个 pid 是否**确定**已经不在了。
///
/// 只在「明确死」时返回 `true`：查询工具本身跑不起来（沙盒挡住、二进制缺失）时
/// 返回 `false`——我们什么都不知道，不能把「不知道」当成「没了」。调用方
/// （[`crate::kernel::package_activity`]）据此提前作废跨壳信标，而到期时刻仍然兜着底，
/// 所以这里的保守方向代价很小：最多多放宽一次看门狗。
pub(crate) fn process_is_definitely_gone(pid: u32) -> bool {
    process_state(pid) == ProcessState::Gone
}

/// 供退出账本 / 看门狗使用的三态存活结论（不是 DSH 内核进程，例如 MiniMax）。
pub(crate) fn process_liveness(pid: u32, _port: u16) -> Liveness {
    match process_state(pid) {
        ProcessState::Alive => Liveness::Alive,
        ProcessState::Gone => Liveness::Gone,
        ProcessState::Unknown => Liveness::Unknown,
    }
}

/// 供退出账本 / 看门狗使用的 DSH 内核存活结论：命令行 + 端口都要对上，
/// 避免把被复用给其它进程的 pid 当成仍在运行的内核。
pub(crate) fn dsh_kernel_liveness(pid: u32, port: u16) -> Liveness {
    match pid_identity(pid, Some(port)) {
        PidIdentity::Ours => Liveness::Alive,
        PidIdentity::Gone | PidIdentity::NotOurs => Liveness::Gone,
        PidIdentity::Unknown(_) => Liveness::Unknown,
    }
}

/// 查询进程存活状态（尽力而为，不猜）。与身份查询共用同一条三态查询：
/// 「查到命令行为空」与「查询工具失败」必须落成不同结论。
fn process_state(pid: u32) -> ProcessState {
    match query_process_command(pid) {
        ProcessCommand::Found(_) => ProcessState::Alive,
        ProcessCommand::Gone => ProcessState::Gone,
        ProcessCommand::Unknown(_) => ProcessState::Unknown,
    }
}

/// 命令行是否属于 dsh 内核（`@deepseek-ai/dsh/lib/bin.js`）。大小写与
/// Windows 的反斜杠路径都要能命中。
fn command_is_kernel(command: &str) -> bool {
    command
        .to_ascii_lowercase()
        .replace('\\', "/")
        .contains("@deepseek-ai/dsh/lib/bin.js")
}

/// 监听某个端口的进程是什么身份。区分 [`ListenerIdentity::Unknown`] 是有必要
/// 的：读不到命令行（权限不足、进程刚退出）不等于"它不是内核"，调用方在
/// Unknown 时应保持原来的宽松行为，否则会把正常场景挡在门外。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListenerIdentity {
    Kernel,
    NotKernel,
    Unknown,
}

/// 反查监听 `port` 的进程身份。端口空闲、平台查询失败或命令行不可读时
/// 返回 [`ListenerIdentity::Unknown`]。
pub(crate) fn port_listener_identity(port: u16) -> ListenerIdentity {
    let Some(pid) = port_listen_pid(port) else {
        return ListenerIdentity::Unknown;
    };
    match process_command(pid) {
        Some(command) if command_is_kernel(&command) => ListenerIdentity::Kernel,
        Some(_) => ListenerIdentity::NotKernel,
        None => ListenerIdentity::Unknown,
    }
}

/// 判断 `pid` 是否是服务于指定端口的 dsh 内核，且**当前确实在监听那个端口**。
/// 三层防护，语义见 [`pid_is_kernel_identity`] 的第 1、2 层加下面这第 3 层：
/// 给定端口时再向 OS 反查一次监听该端口的 pid，必须等于本 pid，挡住 pid 文件
/// 陈旧、内核早已退出但 OS 把 pid 复用给另一个进程的情况——单看命令行残留
/// 无法区分这一类，端口活体验证是唯一可信的"这还是不是同一个内核"判据。
///
/// **只在马上要按 pid 发信号时用它**（[`kill_pid`]）：第 3 层要派生一次
/// `lsof`（macOS 上要遍历内核进程表，2026-10-01 perf 采样实测占单次状态轮询
/// 469ms 里的绝大部分），而每 2.5 秒跑一次的状态观察路径不需要它——见
/// [`pid_is_kernel_identity`]。
///
/// 传 `None` 时跳过第 2、3 层，只保留"这个 pid 现在是否仍是一个 dsh web 内核"
/// 的身份与存活校验。调用方在已经持有更强证据时（例如 pid 文件属于本 data dir、
/// 或已用 cwd 精确匹配过）应当传 `None`——端口会随用户的设置变化，把它当成
/// 身份的一部分会让改过端口的内核彻底失去追踪，见 [`workbench_pid`]。
pub(crate) fn pid_is_kernel(pid: u32, port: Option<u16>) -> bool {
    if !pid_is_kernel_identity(pid, port) {
        return false;
    }
    // 查询失败（lsof / ss / netstat 缺失或沙盒阻断）时不要把已
    // 经命令行验证过的内核误判为不可信——让 stop_kernel 的端口反查
    // 兜底接手。
    match port.and_then(port_listen_pid) {
        Some(listener_pid) => listener_pid == pid,
        None => true,
    }
}

/// 判断 `pid` 是否是 dsh 内核，命令行里的 `--port` 与给定端口一致。前两层：
/// 1. 命令行必须含 `@deepseek-ai/dsh/lib/bin.js`，挡住被复用 pid 的无关进程；
/// 2. 命令行 `--port` 必须等于给定端口，挡住跨 profile（dev 3091 / release 3090）
///    的壳误把对方的内核认作自己。
///
/// **状态轮询走这条而不是 [`pid_is_kernel`]**：第 3 层的端口活体反查每 2.5 秒
/// 一次，每次派生 `lsof`，而 2026-10-01 的 perf 采样实测整段
/// `kernel_workbench_running` p50 就是 469ms——其中绝大部分是子进程等待循环
/// 的固定 50ms 睡眠与 lsof 全表扫描，不是任何真实的判据成本。
///
/// 去掉第 3 层**不是把判据放松到危险的方向**，理由三条：
/// - 少一条判据只能让本函数**更倾向于返回 true**（"还在跑"）。所有拿它当
///   守卫的路径——装 / 删 / 切内核的 [`ensure_own_shell_stopped`]、找回历史
///   会话与恢复配置的 `instance_kernel_running`——误判方向都是"多挡一次用户
///   操作"，不是"在两个内核同时服务同一 data dir 时放行"；
/// - 真正会发信号的那条路径不受影响：[`kill_pid`] 内部自己再跑一遍完整的
///   [`pid_is_kernel`]（含第 3 层），被复用给别的实例的 pid 到那里仍然是 no-op；
/// - pid 被复用给**另一个 dsh 内核**这个唯一会骗过前两层的场景，需要那个内核
///   恰好抢到同一个 pid、同一个 `--port`，且本壳的 pid 文件同时陈旧；此时
///   本壳读到的是"另一个实例的内核在跑"，动作仍然停在守卫上（保守方向），
///   而 [`workbench_pid`] 的第二层兜底会在端口上重新定位真正的监听者。
pub(crate) fn pid_is_kernel_identity(pid: u32, port: Option<u16>) -> bool {
    pid_identity(pid, port) == PidIdentity::Ours
}

/// 进程身份的四态结论（FIX-05）。
///
/// 旧实现只有一个 `bool`：身份查询失败也返回 `false`，与「进程已退出」无法
/// 区分，孤儿回收因此会把「查不到」当成「已退出」并清理 PID 记录。四态要求
/// 调用方：只有 `Gone` 才是确认退出；`Unknown` 必须保留 PID 与证据、不得发
/// 信号、不得记录恢复成功。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PidIdentity {
    /// 确认进程已不存在（查询成功且没有任何该 pid 的行）。
    Gone,
    /// 命令行仍是本程序的 dsh 内核；给定端口时命令行 `--port` 也一致。
    Ours,
    /// 进程存在，但不是 dsh 内核（或内核的端口与记录不一致）：PID 已被复用。
    NotOurs,
    /// 查询失败（权限 / 工具异常 / 命令行布局无法解析）：什么都不知道。
    Unknown(String),
}

/// 命令行身份归类（纯函数）：四态与端口判据都在这里，便于穷举单测。
fn identity_from_command(query: ProcessCommand, port: Option<u16>) -> PidIdentity {
    match query {
        ProcessCommand::Gone => PidIdentity::Gone,
        ProcessCommand::Unknown(reason) => PidIdentity::Unknown(reason),
        ProcessCommand::Found(command) => {
            if !command_is_kernel(&command) {
                return PidIdentity::NotOurs;
            }
            let Some(port) = port else {
                return PidIdentity::Ours;
            };
            let command = command.to_ascii_lowercase().replace('\\', "/");
            let port_str = port.to_string();
            let mut args = command.split_whitespace();
            while let Some(arg) = args.next() {
                let arg = arg.trim_matches('"');
                if arg == "--port" {
                    return if args
                        .next()
                        .map(|value| value.trim_matches('"') == port_str)
                        .unwrap_or(false)
                    {
                        PidIdentity::Ours
                    } else {
                        PidIdentity::NotOurs
                    };
                }
                if let Some(value) = arg.strip_prefix("--port=") {
                    return if value == port_str {
                        PidIdentity::Ours
                    } else {
                        PidIdentity::NotOurs
                    };
                }
            }
            // 命令行是内核但没有端口参数：端口未知，不能认领。
            PidIdentity::NotOurs
        }
    }
}

/// 查询 `pid` 此刻的身份四态。这是「能不能对 pid 发信号 / 能不能清记录」的
/// 唯一判据入口；**绝不只凭 PID 数字**做决定。
pub(crate) fn pid_identity(pid: u32, port: Option<u16>) -> PidIdentity {
    identity_from_command(query_process_command(pid), port)
}

/// 本 data dir 的内核当前是否真的在运行，并返回它的 pid。
///
/// **判据与配置端口解耦**，这是这个函数存在的理由：用户可以在内核运行期间
/// 把端口从 3090 改成 3091，此后配置端口空闲而内核仍在服务。若把「配置端口
/// 有监听者」当作"在工作台在跑"的唯一判据，状态页会读成「未运行」，用户点
/// 一次「启动工作台」就会在同一 data dir 上拉起第二个内核——两个内核写同一
/// 份会话日志，正是 [`reap_orphans`] 注释里描述的 `seq gap` 损坏。
///
/// 证据优先级：
/// 1. `kernel.pid`（本壳或上一次壳启动内核时写入）+ [`pid_is_kernel`] 的实时
///    身份校验。后者会重新查询进程是否存在，所以内核已退出、pid 被复用给别
///    的进程时这里同样返回 `None`——僵尸检测与存活检测是同一件事。
///    记录里带着启动端口时做完整三层校验；只有 pid 的旧格式退回宽松判据。
/// 2. 配置端口上的监听者，仅在 pid 文件缺失或失效时兜底（例如内核由上一个壳
///    启动，而那个壳因端口已被占用而跳过了启动、从未写出 pid 文件）。兜底同样
///    要求监听者通过身份校验，因此无关进程占用端口不会再被误报成「工作台在
///    运行」。
pub fn workbench_pid(data_dir: &Path, settings: &Settings) -> Option<u32> {
    if let Some(record) = read_pid_record(data_dir) {
        // 记录里带端口时查命令行里的 `--port` 是否一致——pid 被复用给另一个 dsh
        // 内核时这一层会挡住它：那是另一个实例的内核，不属于本 data dir，更不能
        // 被我们杀掉（P2-1）。端口活体那一层不在这里跑，理由见
        // `pid_is_kernel_identity`；真正发信号前 `kill_pid` 会自己再跑一遍。
        if pid_is_kernel_identity(record.pid, record.port) {
            return Some(record.pid);
        }
    }
    if port_open(settings.port) {
        if let Some(pid) = port_listen_pid(settings.port) {
            // 这里的 pid **就是**从 `settings.port` 上反查出来的监听者，端口活体
            // 那一层按定义已经成立，重复再问一次只会多派生一个 lsof。
            if pid_is_kernel_identity(pid, Some(settings.port)) {
                return Some(pid);
            }
        }
    }
    None
}

/// [`workbench_pid`] 的布尔形式：工作台是否正在运行。
pub fn workbench_running(data_dir: &Path, settings: &Settings) -> bool {
    workbench_pid(data_dir, settings).is_some()
}

/// 按 pid 杀掉被追踪出的内核：先给进程组发 TERM，再 KILL 任何幸存者。
/// 当 pid 已不存在或与本壳记录的内核命令及可选端口不匹配时为 no-op。
pub fn kill_pid(pid: u32, port: Option<u16>) {
    if !pid_is_kernel(pid, port) {
        return;
    }
    #[cfg(unix)]
    {
        let pgid = pid as i32; // start() 会调用 setsid()，因此子进程是其进程组的领头
        unsafe {
            libc::kill(-pgid, libc::SIGTERM);
        }
        for _ in 0..10 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            let alive = unsafe { libc::kill(-pgid, 0) } == 0;
            if !alive {
                return;
            }
        }
        unsafe {
            libc::kill(-pgid, libc::SIGKILL);
        }
    }
    #[cfg(windows)]
    {
        crate::shell::process::kill_process_tree_windows(pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// lsof / ss 至少有一个能用。两者都没有的精简镜像里，涉及"OS 反查端口
    /// 监听者"的断言会被跳过，而不是让 CI 假红——但形状检查（`lsof_tcp_filter`）
    /// 永远跑，它才是这次修复真正要钉住的东西。
    #[cfg(unix)]
    fn port_probe_available() -> bool {
        ["lsof", "ss"].iter().any(|tool| {
            crate::shell::process::run_capture(tool, &["-h"]).is_ok()
                || std::path::Path::new(&format!("/usr/bin/{tool}")).exists()
                || std::path::Path::new(&format!("/bin/{tool}")).exists()
        })
    }

    /// lsof 的端口过滤必须与协议**连写成一个参数**。
    ///
    /// 拆成 `["-iTCP", "3090"]` 时 lsof 把 `3090` 当成文件名（`names` 参数）：
    /// 照扫全表、给三个不存在的路径各报一次 status error、usage 打到 stderr，
    /// 最后以退出码 1 结束。实测结果是恒 `None`，于是 macOS 上 `pid_is_kernel`
    /// 的第三层（端口活体验证）**从未真正生效过**。
    #[cfg(unix)]
    #[test]
    fn lsof_tcp_args_keep_the_port_attached_to_the_protocol() {
        let args = lsof_tcp_args(3090);
        assert_eq!(
            args[1], "-iTCP:3090",
            "端口必须与协议连写成一个参数：{args:?}"
        );
        assert!(
            !args.iter().any(|arg| arg == "3090"),
            "端口单独成一个参数会被 lsof 当成文件名（names），整条命令恒定失败：{args:?}"
        );
    }

    /// `KERN_PROCARGS2` 缓冲区在 argc 之后带**可执行路径前缀**（与 argv[0] 相同
    /// 时重复出现）。直接取前 argc 个字符串会把最后一个参数吃掉——2026-10-01
    /// 实测正好丢掉 `--port 3090` 的 `3090`，那会让身份判据永远认不出内核。
    /// 解析必须：串数 > argc 时丢首个、== argc 时原样取、不足时整体拒绝。
    #[cfg(target_os = "macos")]
    #[test]
    fn procargs_layout_drops_the_duplicated_exec_path() {
        fn build(argc: u32, strings: &[&str]) -> Vec<u8> {
            let mut buf = argc.to_ne_bytes().to_vec();
            for s in strings {
                buf.extend_from_slice(s.as_bytes());
                buf.push(0);
            }
            buf
        }
        // 真机形状（vmmap 对着 node 进程逐字节核对过）：路径 + argv，共 argc+1 串。
        let dup = build(
            3,
            &[
                "/bin/sh",
                "/bin/sh",
                "-c",
                "sleep 5; true @deepseek-ai/dsh --port 3090",
            ],
        );
        assert_eq!(
            parse_procargs(&dup).as_deref(),
            Some("/bin/sh -c sleep 5; true @deepseek-ai/dsh --port 3090"),
            "带路径前缀的布局必须丢首个串，否则末参被吃掉"
        );
        // 老系统形状：恰好 argc 串，没有路径前缀。
        let plain = build(2, &["/bin/ps", "-p 123"]);
        assert_eq!(
            parse_procargs(&plain).as_deref(),
            Some("/bin/ps -p 123"),
            "无前缀布局按原样取 argc 串"
        );
        // 不足 argc 串（缓冲区被截断 / 垃圾数据）：拒绝，走 ps 兜底。
        let truncated = build(4, &["only", "two"]);
        assert!(
            parse_procargs(&truncated).is_none(),
            "串数不足必须返回 None"
        );
        assert!(parse_procargs(&[]).is_none(), "空缓冲区必须返回 None");
    }

    /// 端到端：sysctl 快路径必须能读出**本测试进程自己**的命令行。
    ///
    /// 这是上面布局测试的行为版——解析规则写对了，但 sysctl 调用本身坏了
    ///（mib 顺序、长度两段式）时只有这条会红。回退 `ps` 能掩盖这条的另一半
    /// 故障面，所以这里直接测 `process_command_procargs` 而不是 `process_command`。
    #[cfg(target_os = "macos")]
    #[test]
    fn procargs_reads_this_process_command_line() {
        let exe = std::env::current_exe().expect("current_exe");
        let name = exe
            .file_name()
            .and_then(|n| n.to_str())
            .expect("测试二进制名");
        let command =
            process_command_procargs(std::process::id()).expect("sysctl 必须能读本进程 argv");
        assert!(
            command.contains(name),
            "本进程命令行应含测试二进制名 {name}，实际：{command}"
        );
    }

    /// 端到端：真的绑一个监听 socket，让 lsof 把它认出来。
    ///
    /// 这是上面那条形状检查的**行为版**——改回拆分参数时它会红（返回 None），
    /// 而形状检查只保证参数长得对、不保证 lsof 真认得。
    #[cfg(unix)]
    #[test]
    fn port_listen_pid_lsof_finds_this_process_on_a_real_socket() {
        if !port_probe_available() {
            eprintln!("跳过：lsof 与 ss 都不在");
            return;
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind 监听 socket");
        let port = listener.local_addr().expect("local_addr").port();
        assert_eq!(
            port_listen_pid_lsof(port),
            Some(std::process::id()),
            "lsof 必须能认出本进程在 {port} 上的监听 socket"
        );
        drop(listener);
    }

    /// 两层判据与三层判据的分工：观察路径（[`workbench_pid`] /
    /// [`instance_workbench_pid`] / `instance_kernel_running`）只查身份，
    /// 真正要按 pid 发信号前（[`kill_pid`]）仍然要求端口活体验证。
    ///
    /// 诱饵进程在命令行里声称 `--port <本测试自己占着的端口>`——命令行对得上，
    /// 但那个端口的监听者是测试进程而不是诱饵。少一条判据只能让判据**更倾向于
    /// 认**，这正是"观察路径走两层、发信号路径走三层"能成立的前提。
    #[cfg(unix)]
    #[test]
    fn identity_skips_port_liveness_while_the_strict_check_still_enforces_it() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let mut child = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                &format!("sleep 5; true @deepseek-ai/dsh/lib/bin.js --port {port}"),
            ])
            .spawn()
            .expect("spawn decoy");
        let pid = child.id();
        let mut identity = false;
        for _ in 0..40 {
            if pid_is_kernel_identity(pid, Some(port)) {
                identity = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(
            identity,
            "诱饵的身份两层应当成立：{:?}",
            process_command(pid)
        );
        if port_probe_available() {
            assert!(
                !pid_is_kernel(pid, Some(port)),
                "端口活体验证仍必须挡住「命令行声称这个端口、但监听者是别人」"
            );
        }
        let _ = child.kill();
        let _ = child.wait();
        drop(listener);
    }

    #[test]
    fn kernel_command_identity_accepts_real_forms_and_rejects_near_misses() {
        // `port_listener_identity` 只有在这条判据成立时才敢说"监听者是内核"。
        assert!(command_is_kernel(
            "/usr/local/bin/node /Users/u/.dsh/desktop/kernels/0.1.5/lib/node_modules/@deepseek-ai/dsh/lib/bin.js --port 3090"
        ));
        // Windows 命令行用反斜杠，且大小写不固定。
        assert!(command_is_kernel(
            r"C:\nodejs\node.exe C:\Users\u\.dsh\desktop\kernels\0.1.5\node_modules\@DeepSeek-AI\dsh\lib\bin.js --port 3090"
        ));
        // 近失：同命名空间下的另一个包、以及占用了端口的无关进程。
        assert!(!command_is_kernel(
            "/usr/bin/node /p/node_modules/@deepseek-ai/dsh-tools/lib/bin.js"
        ));
        assert!(!command_is_kernel("/usr/bin/python3 -m http.server 3090"));
        assert!(!command_is_kernel(""));
    }

    #[test]
    fn refuses_to_change_active_version_while_workbench_is_serving() {
        let root = std::env::temp_dir().join(format!(
            "dsh-active-version-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let _xlink_home = scoped_xlink_home(&root);
        // 端口留空（0）：这个用例只验证 pid 记录这条证据链，不依赖端口。
        let settings = Settings {
            port: 0,
            ..Settings::default()
        };
        save_settings_both(&root, &settings);

        // 「工作台在运行」现在由内核身份决定（命令行含内核入口），而不是
        // "某个进程恰好占着配置端口"。因此这里派生一个命令行里带该标识的
        // 占位进程，不需要真的能跑内核；`; :` 用来阻止 sh 把自身优化成对
        // sleep 的 exec（那样会丢掉我们塞进 argv 的标识）。
        #[cfg(unix)]
        let mut placeholder = std::process::Command::new("sh")
            .arg("-c")
            .arg("sleep 30; :")
            .arg("@deepseek-ai/dsh/lib/bin.js")
            .arg("web")
            .arg("--port")
            .arg("3090")
            .spawn()
            .expect("spawn placeholder kernel");
        #[cfg(windows)]
        let mut placeholder = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 30 # @deepseek-ai/dsh/lib/bin.js --port 3090",
            ])
            .spawn()
            .expect("spawn placeholder kernel");
        // 记录里带端口，占位进程的命令行也必须带同一个端口：真实内核由
        // `kernel::start` 以 `--port <port>` 启动，`workbench_pid` 的第 2 层正是
        // 靠这个参数把"另一个实例的内核"排除在外（P2-1）。
        write_pid(&root, placeholder.id(), 3090);

        let error = set_active(&root, "0.1.2").expect_err("running workbench must block switch");
        assert!(error
            .to_string()
            .contains("请先点击「关闭工作台」停止工作台后再切换内核"));

        let _ = placeholder.kill();
        let _ = placeholder.wait();
        clear_pid(&root);
        fs::remove_dir_all(&root).expect("remove test data");
    }

    /// 反向断言：端口上的**无关**监听者不再被当作"工作台在运行"，因此
    /// 不会错误地阻止切换内核版本。
    #[test]
    fn switching_active_version_is_allowed_when_only_an_unrelated_listener_holds_the_port() {
        let root = std::env::temp_dir().join(format!(
            "dsh-active-version-unrelated-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        // **必须持住这个 guard 到用例结束**（2026-10-08）：下面那句
        // `save_for_shell(current_mode(), …)` 走的是 **shell 自己的** settings 路径，
        // 它按 `xlink_home()` 解析，**不看本用例的 `root`**。不持 guard 的话这条
        // 用例会写进用户真实的 `~/.dsh-xlink`，而别的用例正持着同一把 env 锁时
        // 就抢同一个文件 —— 表现为这条间歇性红在 `.expect("save shell settings")`
        // 上，此前一直当成 flaky。`save(&root, …)` 那句是安全的，漏的是 shell 那句。
        let _guard = crate::tests::scoped_xlink_home(&root);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind port");
        let port = listener.local_addr().expect("listener addr").port();
        shell::settings::save(
            &root,
            &Settings {
                port,
                ..Settings::default()
            },
        )
        .expect("save test settings");
        // P1：生产代码从 shell settings 读，再写到 shell 路径一份。
        shell::settings::save_for_shell(
            shell::settings::current_mode(),
            &Settings {
                port,
                ..Settings::default()
            },
        )
        .expect("save shell settings");

        // 没有内核在跑，所以守卫放行；随后因为版本未安装而失败——
        // 错误信息应当是"未安装"，而不是"工作台正在运行"。
        let error = set_active(&root, "0.1.2").expect_err("missing version must still fail");
        let text = error.to_string();
        assert!(
            !text.contains("工作台正在启动或运行"),
            "无关监听者不应阻止切换内核，实际：{text}"
        );
        assert!(
            text.contains("未安装"),
            "应当因为版本未安装而失败，实际：{text}"
        );

        drop(listener);
        fs::remove_dir_all(&root).expect("remove test data");
    }

    /// `display_short` 是 UI 显示在「打开」按钮旁的文本；
    /// 按钮必须打开与标签同名的目录，否则用户会落到下一级而疑惑
    /// 为何路径对不上。home 前缀的替换在 Windows 上还要在正斜杠 /
    /// 反斜杠边界处保持一致。
    #[test]
    fn display_short_substitutes_home_with_tilde() {
        let home = dirs_home();
        let nested = home.join(".dsh").join("desktop");
        assert_eq!(display_short(&nested), "~/.dsh/desktop");
    }

    #[test]
    fn display_short_falls_back_to_full_path_outside_home() {
        // 自定义 DSH_HOME 目标位于 $HOME 之外；原样展示，
        // 让布局非标准的用户能核对自己的壳数据实际写到哪。
        let outside = PathBuf::from("/custom/redirect/.dsh/desktop");
        assert_eq!(display_short(&outside), outside.display().to_string());
    }

    #[test]
    fn display_short_keeps_tilde_only_when_path_equals_home() {
        // 边界情形：data_dir 解析到 home 本身（没有 `.dsh/desktop`
        // 后缀）。输出仍应为单个 `~`，而不是 `~/`。
        let home = dirs_home();
        assert_eq!(display_short(&home), "~");
    }

    /// 应用数据根目录的展示形式：`~/.dsh-xlink/`——**完整展示，不做中间省略**。
    /// 省略号是给实例目录（`~/.dsh-xlink/<family>/desktop/`，38 字预算）用的，
    /// 根目录本来就只有十来个字符，省略它反而让用户看到一个截断的字符串。
    #[test]
    fn display_xlink_home_is_the_full_root_without_ellipsis() {
        // 走「env 缺失」的默认值而不是把 DSH_XLINK_HOME 指到真实 ~/.dsh-xlink：
        // 本函数只读不写，但让夹具指向用户真实数据目录这件事本身就是该避免的。
        let _guard = crate::tests::scoped_xlink_home_unset();
        assert_eq!(display_xlink_home(), "~/.dsh-xlink/");
    }

    #[test]
    fn display_xlink_home_falls_back_to_full_path_outside_home() {
        // DSH_XLINK_HOME 指向 home 之外时原样展示，让布局非标准的用户能核对
        // 自己的数据实际写到哪。与 display_short 同一条纪律。
        //
        // 样本必须是**真的**在 home 之外：`dirs_home().join("..")` 这种写法
        // 词法上仍是 home 的前缀，`strip_prefix` 会成功，于是测到的还是 `~/..`
        // 那一支（第一版就是这么写的，红的是样本而不是代码）。
        //
        // **用字面量路径，不用 `std::env::temp_dir()`**：Windows 上 `%TEMP%`
        // 通常就落在 `%USERPROFILE%` 底下（`C:\Users\<我>\AppData\Local\Temp`），
        // 那不是「home 之外」。`display_xlink_home()` 只读路径、不碰文件系统，
        // 样本不需要真实存在——兄弟用例 `display_short_falls_back_to_full_path_outside_home`
        // 同样用字面量。
        let outside = PathBuf::from("/custom/redirect/.dsh-xlink");
        assert!(
            !outside.starts_with(dirs_home()),
            "样本必须在 home 之外，否则这条测试测的是 ~/.. 那一支"
        );
        let _guard = crate::tests::scoped_xlink_home(&outside);
        assert_eq!(display_xlink_home(), outside.display().to_string());
    }

    /// `data_dir` 恒在 `xlink_home` 之下 —— **没有平台分支**。
    ///
    /// 2026-10-08 撤掉了 `app.path().app_data_dir()` 兜底：它让 macOS 落到
    /// `~/Library/Application Support/<id>`、Windows 落到 `%APPDATA%\<id>`，
    /// 「数据目录在 ~/.dsh-xlink」这条承诺在两个平台上并不同时成立。
    /// 这条测试只钉「返回值在 xlink_home 下」；`check-invariants.mjs` 的
    /// `data-dir-platform-branch` 另外钉住「生产代码里不再出现 app_data_dir」。
    #[test]
    fn data_dir_is_always_under_xlink_home() {
        let root = std::env::temp_dir().join(format!(
            "dsh-xlink-datadir-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _guard = crate::tests::scoped_xlink_home(&root);
        let family = "dsh";
        let dir = data_dir(family);
        assert!(
            dir.starts_with(&root),
            "data_dir {} 必须落在 xlink_home {} 之下",
            dir.display(),
            root.display()
        );
        assert!(
            dir.ends_with("desktop") || dir.ends_with("desktop-dev"),
            "data_dir 应是族目录下的 desktop[-dev]，实际是 {}",
            dir.display()
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// 当内核目录缺少 `fs-ext/build/Release/fs_ext.node`（pnpm 跳过构建
    /// 脚本、Node 版本过新无法编译等情形都会导致此状态），`verify_native_modules`
    /// 必须显式报告缺失，不能让 install 静默成功——后续启动会撞上
    /// `Cannot find module './build/Release/fs_ext.node'`，UI 端表现为
    /// 「无法确认内核工作台地址」，根因却被吞掉。
    #[test]
    fn verify_native_modules_flags_missing_fs_ext_binary() {
        let root = std::env::temp_dir().join(format!(
            "dsh-native-check-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let pkg_root = root.join("node_modules").join("fs-ext");
        fs::create_dir_all(pkg_root.join("build/Release")).unwrap();
        // 不写 .node 文件——模拟原生模块未构建的状态。
        let missing = verify_native_modules(&root).expect_err("应报告缺失");
        assert!(
            missing.iter().any(|(pkg, _)| pkg == "fs-ext"),
            "missing list 必须包含 fs-ext：{:?}",
            missing
        );
        // 错误文案应当把缺失的相对路径与「安装 Node.js」指引同时给出，
        // 让用户有可操作的下一步，而不是仅仅说"内核依赖未完整安装"。
        let log = root.join("install.log");
        let rendered = format_native_modules_error(&missing, &log);
        assert!(rendered.contains("fs-ext"), "渲染文案：{rendered}");
        assert!(
            rendered.contains("设置"),
            "应提示到设置页安装运行时：{rendered}"
        );
        fs::remove_dir_all(&root).unwrap();
    }

    /// 全部原生模块就位时 `verify_native_modules` 必须返回 `Ok`，
    /// 即便内核目录本身只是个最小可启动 stub——验证逻辑只看 `*.node`
    /// 是否存在，不依赖其它安装产物。
    #[test]
    fn verify_native_modules_passes_when_binary_exists() {
        let root = std::env::temp_dir().join(format!(
            "dsh-native-check-pass-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let release = root
            .join("node_modules")
            .join("fs-ext")
            .join("build/Release");
        fs::create_dir_all(&release).unwrap();
        fs::write(release.join("fs_ext.node"), b"stub").unwrap();
        verify_native_modules(&root).expect("fs_ext.node 在位时必须通过");
        fs::remove_dir_all(&root).unwrap();
    }

    /// 0.1.5-alpha 系列内核（fs-ext 已不再被依赖，改为
    /// `@deepseek-ai/node-addon-system-<plat>`）：校验器必须接受「fs-ext
    /// 不在依赖树里、node-addon-system 子包的 prebuild 已就位」的状态，
    /// 否则 0.1.5-alpha 的全新安装永远过不了关——而实际上 fs_ext.node 本来
    /// 就不该被期望存在。这是 commit 4c8da01 引入 strict 校验后唯一漏掉的
    /// 路径。
    #[test]
    fn verify_native_modules_passes_when_node_addon_system_present_and_fs_ext_absent() {
        let root = std::env::temp_dir().join(format!(
            "dsh-native-check-nas-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        // 模拟新内核：只装 node-addon-system-darwin-x64，并写好其 prebuild。
        // 注意：刻意不创建 fs-ext 目录——它在新内核里就不该存在。
        let bin = root
            .join("node_modules")
            .join("@deepseek-ai/node-addon-system-darwin-x64")
            .join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("system.node"), b"stub").unwrap();
        verify_native_modules(&root)
            .expect("fs-ext 缺席但 node-addon-system prebuild 就位时必须通过");
        fs::remove_dir_all(&root).unwrap();
    }

    /// 新内核的 node-addon-system 子包目录虽然存在，但 prebuild 文件缺失：
    /// 校验器应当把这一项报为缺失，让 UI 引导用户重试，而不是放过错误状态。
    #[test]
    fn verify_native_modules_flags_missing_node_addon_system_binary() {
        let root = std::env::temp_dir().join(format!(
            "dsh-native-check-nas-missing-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let pkg = root
            .join("node_modules")
            .join("@deepseek-ai/node-addon-system-darwin-x64");
        fs::create_dir_all(pkg.join("bin")).unwrap();
        // 不写 system.node——模拟 prebuild 下载失败。
        let missing = verify_native_modules(&root).expect_err("应报告缺失");
        assert!(
            missing
                .iter()
                .any(|(pkg, _)| pkg == "@deepseek-ai/node-addon-system-darwin-x64"),
            "missing list 必须包含 node-addon-system-darwin-x64：{:?}",
            missing
        );
        // 错误文案应当对 node-addon-system 给出针对性的重试建议，
        // 而不是把「安装 Node 24」套到它头上。
        let log = root.join("install.log");
        let rendered = format_native_modules_error(&missing, &log);
        assert!(
            rendered.contains("node-addon-system"),
            "渲染文案：{rendered}"
        );
        assert!(
            !rendered.contains("Node 25"),
            "不应把 Node 版本建议强加给 node-addon-system 缺失：{rendered}"
        );
        fs::remove_dir_all(&root).unwrap();
    }

    /// 文案分支：fs-ext 缺失与 node-addon-system 缺失同时出现时，
    /// 两条建议都要出现，且按 fs-ext 在前、node-addon-system 在后的
    /// 固定顺序串联（错误文案要给「重试」类用户与「换 Node」类用户
    /// 都能用上的指引）。
    #[test]
    fn format_native_modules_error_combines_hints_for_both_families() {
        let log = Path::new("/tmp/dsh-install-test.log");
        let missing = vec![
            ("fs-ext".to_string(), "build/Release/fs_ext.node"),
            (
                "@deepseek-ai/node-addon-system-linux-x64".to_string(),
                "bin/system.node",
            ),
        ];
        let rendered = format_native_modules_error(&missing, log);
        assert!(rendered.contains("设置"), "应给出 Node 24 建议：{rendered}");
        assert!(
            rendered.contains("optionalDependencies"),
            "应给出 node-addon-system 重试建议：{rendered}"
        );
        let settings_pos = rendered.find("设置").unwrap();
        let optional_pos = rendered.find("optionalDependencies").unwrap();
        assert!(
            settings_pos < optional_pos,
            "Node 建议应排在 node-addon-system 建议之前：{rendered}"
        );
    }

    /// smoke-load 探针脚本必须包含至少一个会拉起原生模块的入口包，
    /// 且必须同时调用 `require.resolve` 与 `require`——前者只确认
    /// JS 路径在位，后者才真正加载 `.node`。如果未来有人把 `require`
    /// 替换成 `require.resolve`，fs-ext / node-addon-system 缺失这种
    /// 形态会被这条测试抓住，立刻挂掉。
    #[test]
    fn smoke_load_probe_script_requires_real_native_loading() {
        let script = smoke_load_probe_script();
        assert!(
            script.contains("require.resolve"),
            "探针必须先 require.resolve 再 require：{script}"
        );
        assert!(
            script.contains("\n    require(t);") || script.contains("\n    require("),
            "探针必须对每个目标真实 require 一次（不是仅解析）：{script}"
        );
        // SMOKE_LOAD_TARGETS 必须非空、且至少包含一个能拉起原生模块的
        // 入口；上一版 0.1.3-alpha 的 fs-ext 守护已经被
        // node-addon-system 替代，但 session-persistence-jsonl 在两个
        // 版本里都必装——是回归测试的稳定锚点。
        assert!(
            !SMOKE_LOAD_TARGETS.is_empty(),
            "SMOKE_LOAD_TARGETS 不能为空"
        );
        assert!(
            SMOKE_LOAD_TARGETS.contains(&"@deepseek-ai/dsh-session-persistence-jsonl"),
            "探针目标里必须包含 dsh-session-persistence-jsonl：{:?}",
            SMOKE_LOAD_TARGETS
        );
        // 失败约定：PROBE-FAIL 行 + exit 2。字符串直接 grep，避免重构时
        // 漏改约定。
        assert!(
            script.contains("PROBE-FAIL"),
            "缺少 PROBE-FAIL 约定：{script}"
        );
        assert!(
            script.contains("process.exit(2)"),
            "缺少 exit(2) 约定：{script}"
        );
    }

    /// smoke-load 真实跑通路径：构造一个**空的**内核目录（连 dsh 包都
    /// 没装），让探针发现所有目标都不可解析，应当以非零退出码失败。
    /// 这是把 smoke-load 接入 install_version 后的端到端防线——避免
    /// `verify_native_modules` 通过但运行时 require 失败的旧坑再次
    /// 漏过。
    #[test]
    fn smoke_load_native_modules_fails_when_target_unresolved() {
        // 用 rustc 自带的 rust-script 跑不起 Node，但 `node` 在 CI 上一般
        // 存在；本地 macOS 上没装 Node 的环境，跳过该测试。`#[ignore]` 给
        // 默认运行兜底，CI 可以单独跑。
        let Some(node) = find_system_node() else {
            eprintln!(
                "smoke_load_native_modules_fails_when_target_unresolved: 跳过（未找到 node）"
            );
            return;
        };
        let root = std::env::temp_dir().join(format!(
            "dsh-smoke-load-fail-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        fs::create_dir_all(root.join("node_modules")).unwrap();
        let logs_dir = root.join("logs");
        fs::create_dir_all(&logs_dir).unwrap();
        let log_spec = install_log_spec(KERNEL_FAMILY_DSH, "", "smoke-fail");
        let mut captured = Vec::<String>::new();
        let result = smoke_load_native_modules(&node, &root, &logs_dir, &log_spec, &mut |line| {
            captured.push(line.to_string())
        });
        fs::remove_dir_all(&root).unwrap();
        assert!(
            result.is_err(),
            "空内核目录必须被探针报错：captured={captured:?}"
        );
        let err = result.unwrap_err();
        assert!(err.contains("探针"), "错误文案应当提到探针：{err}");
    }

    /// 2026-09-29 真实漏判的回归：dev 壳的 0.2.0-rc.1 少装了约 2400 个文件，
    /// `undici` 只剩一个读不出内容的悬空入口。手写的 smoke targets 里没有它，
    /// `verify_native_modules` 也只看 `.node` 文件——于是安装被判成功、版本被列成
    /// 2026-09-29 真实漏判的回归：dev 壳的 0.2.0-rc.1 少装了约 2400 个文件，
    /// `undici` 只剩一个读不出内容的悬空入口。手写的 smoke targets 里没有它，
    /// `verify_native_modules` 也只看 `.node` 文件——于是安装被判成功、版本被列成
    /// 「已安装」，直到启动时才炸。这里钉住「作用域包的纯 JS 依赖不存在必须报错」，
    /// 错误信息里还要带上**是谁**需要它，否则用户仍然无从下手。
    ///
    /// 同时钉住反面：ESM-only 的包**不得**被误判。内核有一批依赖的 `exports` 里
    /// 只有 `import` 条件（`@earendil-works/pi-ai`、`@deepseek-ai/dsh-web-frontend`、
    /// `@deepseek-ai/node-addon-system` …），第一版用 `require.resolve` 判存在性，
    /// 实跑立刻报出 4 条 `ERR_PACKAGE_PATH_NOT_EXPORTED` 假阳性，把好安装判成坏的。
    /// 所以这一条必须是「包在位、探针放过」。
    #[test]
    fn smoke_load_flags_a_missing_ordinary_dependency_but_not_an_esm_only_one() {
        let Some(node) = find_system_node() else {
            eprintln!("smoke_load_flags_a_missing_ordinary_dependency_but_not_an_esm_only_one: 跳过（未找到 node）");
            return;
        };
        let root = std::env::temp_dir().join(format!(
            "dsh-smoke-load-depgraph-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let node_modules = root.join("node_modules");
        let scoped = node_modules.join("@deepseek-ai").join("dsh-http-proxy");
        fs::create_dir_all(&scoped).unwrap();
        fs::write(
            scoped.join("package.json"),
            r#"{"name":"@deepseek-ai/dsh-http-proxy","version":"0.0.0","dependencies":{"dsh-nonexistent-pkg":"1.0.0","dsh-esm-only-pkg":"1.0.0","dsh-platform-optional":"1.0.0"},"optionalDependencies":{"dsh-platform-optional":"1.0.0"}}"#,
        )
        .unwrap();
        // ESM-only：exports 只有 import 条件，require.resolve 必然报
        // ERR_PACKAGE_PATH_NOT_EXPORTED。包在位就不该被判成缺失。
        let esm = node_modules.join("dsh-esm-only-pkg");
        fs::create_dir_all(&esm).unwrap();
        fs::write(
            esm.join("package.json"),
            r#"{"name":"dsh-esm-only-pkg","version":"1.0.0","type":"module","exports":{".":{"import":"./index.mjs"}}}"#,
        )
        .unwrap();
        fs::write(esm.join("index.mjs"), "export default 1;\n").unwrap();
        let logs_dir = root.join("logs");
        fs::create_dir_all(&logs_dir).unwrap();
        let log_spec = install_log_spec(KERNEL_FAMILY_DSH, "", "smoke-depgraph");
        let mut captured = Vec::<String>::new();
        let outcome = smoke_load_native_modules(&node, &root, &logs_dir, &log_spec, &mut |line| {
            captured.push(line.to_string())
        });

        assert!(
            outcome.is_err(),
            "装不出来的传递依赖必须让安装失败，而不是留到启动时"
        );
        let all = captured.join("\n");
        assert!(
            all.contains("PROBE-FAIL")
                && all.contains("dsh-nonexistent-pkg")
                && all.contains("dsh-http-proxy"),
            "报错必须点名缺失的包与它的依赖方：{all}"
        );
        assert!(
            !all.contains("dsh-esm-only-pkg"),
            "ESM-only 的包在位就不该被判成缺失（exports 只有 import 条件）：{all}"
        );
        assert!(
            !all.contains("dsh-platform-optional"),
            "optionalDependencies 在当前平台装不上是正常的，不该报错：{all}"
        );
        fs::remove_dir_all(&root).unwrap();
    }

    /// smoke-load 通过路径：构造一个让探针「至少不报 UNRESOLVED」的场景，
    /// 即提供一个空 module 让 `@deepseek-ai/dsh-session-persistence-jsonl`
    /// 解析到但 `require` 抛错（这里用一个空目录 + 占位 package.json
    /// 模拟）。这个测试只验证探针**真正启动 Node 并执行**，完整的
    /// 成功路径需要在真实内核上验证——这里覆盖的是「探针进程能起来」
    /// 这一最基本的前提。
    #[test]
    fn smoke_load_native_modules_invokes_node() {
        let Some(node) = find_system_node() else {
            eprintln!("smoke_load_native_modules_invokes_node: 跳过（未找到 node）");
            return;
        };
        let root = std::env::temp_dir().join(format!(
            "dsh-smoke-load-invoke-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        fs::create_dir_all(root.join("node_modules")).unwrap();
        let logs_dir = root.join("logs");
        fs::create_dir_all(&logs_dir).unwrap();
        let log_spec = install_log_spec(KERNEL_FAMILY_DSH, "", "smoke-invoke");
        let mut captured = Vec::<String>::new();
        // 探针应当被调用并以非零退出码结束（因为内核里啥都没装）。
        let _ = smoke_load_native_modules(&node, &root, &logs_dir, &log_spec, &mut |line| {
            captured.push(line.to_string())
        });
        // 关键信号必须出现在 on_progress 通道里（PROBE-FAIL-COUNT）。
        assert!(
            captured.iter().any(|l| l.contains("PROBE-")),
            "on_progress 必须收到 PROBE-* 标记：{captured:?}"
        );
        fs::remove_dir_all(&root).unwrap();
    }

    /// 在 PATH / `command_with_path` 的合并路径下找一个可用的 `node`。
    /// 测试环境若没装 Node 就跳过（不阻塞常规 CI）。
    fn find_system_node() -> Option<PathBuf> {
        let candidates: &[&str] = if cfg!(windows) {
            &["node.exe"]
        } else {
            &["node"]
        };
        for c in candidates {
            if let Ok(p) = which_first(c) {
                return Some(p);
            }
        }
        None
    }

    fn which_first(name: &str) -> std::io::Result<PathBuf> {
        // 简化版 which：从 PATH 与 crate::shell::env::merged_path() 之外的常用
        // 位置查找。Windows 上 PATH 由 command_with_path 合并过；这里
        // 直接 std::env::var 后 split，不必再走 merged_path。
        let path_var = std::env::var_os("PATH")
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "PATH not set"))?;
        for entry in std::env::split_paths(&path_var) {
            let full = entry.join(name);
            if full.is_file() {
                return Ok(full);
            }
        }
        // 兜底：典型 macOS Homebrew / Linux 系统 Node 路径。
        for hint in [
            "/usr/local/bin/node",
            "/opt/homebrew/bin/node",
            "/usr/bin/node",
        ] {
            let p = PathBuf::from(hint);
            if p.is_file() {
                return Ok(p);
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("node not found on PATH: {name}"),
        ))
    }

    use crate::shell::paths::test_helpers::{temp_dir as workbench_test_dir, TempDir};

    /// 一次性配置：把 `DSH_XLINK_HOME` 指向给定路径，离开作用域时还原。
    /// P1 之后生产代码读 Shell 设置走 shell-aware API，测试如果不希望污染
    /// 当前用户真正的 shell 目录，就要靠这个 RAII 把 env 临时指向测试目录。
    ///
    /// **全进程 Mutex 串行化**：env 是共享的，并行跑的测试同时改它会相互覆盖。
    /// 共享 [`crate::tests::scoped_xlink_home`] 实现，避免每个模块各写一份
    /// 维护成本。
    fn scoped_xlink_home(home: &Path) -> crate::tests::EnvGuard {
        crate::tests::scoped_xlink_home(home)
    }

    /// 同时写入 legacy data_dir 与新 Shell 设置：测试要求生产代码既能看到
    /// shell-aware 路径下的设置，也能让旧路径的 kernel 数据（active.txt、
    /// kernel.pid 等）保持一致。P6 迁移向导落地后只保留 Shell 路径即可。
    fn save_settings_both(data_dir: &Path, settings: &Settings) {
        shell::settings::save(data_dir, settings).expect("save legacy settings");
        shell::settings::save_for_shell(shell::settings::current_mode(), settings)
            .expect("save shell settings");
    }

    fn load_settings_for_test(data_dir: &Path) -> Settings {
        // 优先 Shell 路径：生产代码现在也只走这里。legacy 路径作为兜底，
        // 保证没有 Shell 文件时仍能拿到值。
        let shell = shell::settings::load_for_shell(shell::settings::current_mode());
        let shell_file = crate::shell::paths::shell_settings_file(shell::settings::current_mode());
        if shell_file.exists() {
            return shell;
        }
        shell::settings::load(data_dir)
    }

    /// 端口被**无关进程**占用时，不能报「工作台在运行」，启动路径也必须明确
    /// 报出端口冲突。
    ///
    /// 修复前这两个判据都以"配置端口上有监听者"为准：面板显示「运行中」，
    /// `start_maybe` 静默返回 `Ok(None)`（当作"已在运行"），而内核根本没起来
    /// ——用户接着点「打开工作台」，打开的其实是那个无关进程。
    #[test]
    fn unrelated_listener_on_the_port_is_not_a_running_workbench() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind port");
        let port = listener.local_addr().expect("listener addr").port();
        let root = workbench_test_dir("unrelated-listener");
        let _xlink_home = scoped_xlink_home(&root);
        save_settings_both(
            &root,
            &Settings {
                port,
                ..Settings::default()
            },
        );
        let current = load_settings_for_test(&root);

        // 监听者是本测试进程，命令行不含内核标识。
        assert!(
            !workbench_running(&root, &current),
            "无关进程占用的端口不能被判成正在运行的工作台"
        );
        assert!(
            !status(&root, &current).running,
            "状态快照同样不能把无关监听者报成运行中"
        );

        let error = start_instance(
            shell::instance::KERNEL_FAMILY_DSH,
            crate::shell::instance::DEFAULT_INSTANCE_ID,
            &root,
            Path::new("/nonexistent/node"),
            &current,
        )
        .expect_err("端口被无关进程占用时必须报错，而不是静默认为已在运行");
        assert!(
            error.to_string().contains("已被其它进程占用"),
            "错误信息应说明端口冲突，实际：{error}"
        );

        drop(listener);
    }

    #[test]
    fn start_instance_leaves_legacy_kernel_manifest_untouched() {
        let root = workbench_test_dir("legacy-kernel");
        let _home = scoped_xlink_home(&root);
        let dir = root.join("kernels/0.1.5");
        fs::create_dir_all(&dir).unwrap();
        let stub = dir.join("package.json");
        let original = r#"{"name":"dsh-kernel-0_1_5","private":true}"#;
        fs::write(&stub, original).unwrap();
        write_active(&root, Some("0.1.5")).unwrap();

        // 缺少内核入口，走到适配器的安装检查就返回，无需启动真实内核。
        let settings = Settings {
            port: 0,
            ..Settings::default()
        };
        let error = start_instance(
            KERNEL_FAMILY_DSH,
            shell::instance::DEFAULT_INSTANCE_ID,
            &root,
            &root.join("unused-node"),
            &settings,
        )
        .unwrap_err();
        assert!(error.to_string().contains("未安装或安装不完整"), "{error}");
        assert_eq!(fs::read_to_string(stub).unwrap(), original);
    }

    #[test]
    fn pnpm_runners_preserve_plugin_manifest_with_kernel_prefix() {
        let root = workbench_test_dir("plugin-pnpm");
        let _home = scoped_xlink_home(&root);
        let manifest = root.join("package.json");
        let original = r#"{"name":"dsh-kernel-helper","packageManager":"pnpm@9.0.0"}"#;
        fs::write(&manifest, original).unwrap();
        // 用测试程序的帮助命令替代 pnpm，隔离子进程自身对清单的影响。
        let exe = std::env::current_exe().unwrap();
        let args = ["--help"];
        let status = run_pnpm(
            &exe,
            &args,
            &root,
            &root,
            &LogSpec::new(build_log_kind(), "plugin"),
            &[],
            "https://registry.invalid/",
            |_| {},
        )
        .unwrap();
        assert!(status.success());
        assert_eq!(fs::read_to_string(&manifest).unwrap(), original);
        let status = run_pnpm_at(&exe, &args, &root, &root.join("build.log"), &[], |_| {}).unwrap();
        assert!(status.success());
        assert_eq!(fs::read_to_string(manifest).unwrap(), original);
    }

    /// 全新安装失败后不得留下半成品目录。
    ///
    /// 半成品目录只要带着内核入口就会被 `list_installed` 列成已安装版本、允许
    /// 切换过去，真正的失败推迟到启动内核时才发生（原生模块缺失），随后被启动看护
    /// 当成疑似插件问题处理几分钟——用户完全看不出根因是这个版本没装完。
    #[test]
    fn failed_fresh_install_leaves_no_half_built_version() {
        let root = workbench_test_dir("failed-install");
        let version = "0.9.9";

        let error = install_version(
            KERNEL_FAMILY_DSH,
            &root,
            Path::new("/nonexistent/node"),
            Path::new("/nonexistent/pnpm"),
            version,
            |_| {},
        )
        .expect_err("pnpm 不存在时必须失败");
        assert!(!error.to_string().is_empty());

        assert!(
            !kernel_dir(&root, version).exists(),
            "失败的全新安装不得留下半成品目录"
        );
        assert!(
            !list_installed(&root).iter().any(|v| v.version == version),
            "半成品不得出现在已安装列表里"
        );
    }

    /// 没有内核入口的目录不得被列成「已安装版本」。
    ///
    /// 重装（目录已存在）失败时残骸是**故意保留**的，让用户能对比或手动处理；
    /// 但它没有 `KERNEL_BIN_REL`，永远启动不了。只看目录名的话它会被列进面板、
    /// 允许切换过去，真正的失败推迟到启动内核时才发生（原生模块缺失），随后被
    /// 启动看护当成疑似插件问题处理几分钟——用户完全看不出根因是这个版本没装完。
    #[test]
    fn list_installed_skips_directories_without_the_kernel_entry() {
        let root = workbench_test_dir("list-installed-entry");
        let complete = kernel_dir(&root, "0.9.8");
        let residue = kernel_dir(&root, "0.9.9");
        fs::create_dir_all(complete.join(KERNEL_BIN_REL).parent().unwrap()).unwrap();
        fs::write(complete.join(KERNEL_BIN_REL), b"// kernel entry\n").unwrap();
        fs::create_dir_all(residue.join("node_modules/@deepseek-ai/dsh/lib")).unwrap();

        let listed: Vec<String> = list_installed(&root)
            .into_iter()
            .map(|v| v.version)
            .collect();
        assert_eq!(
            listed,
            vec!["0.9.8".to_string()],
            "只有带内核入口的目录才算已安装，残骸必须被跳过"
        );

        // 残骸本身仍留在磁盘上（保留证据 + 用户可手动处理），只是不再冒充已安装。
        assert!(residue.exists(), "重装残骸应保留，不应被列表判据顺手删掉");
    }

    /// `kernel.pid` 指向一个已经不存在（或已被复用给无关进程）的 pid 时，
    /// 判据必须回落到「没有内核在运行」。
    ///
    /// 这也是"僵尸句柄"检测：内核自行退出后 pid 记录会留在磁盘上，只看
    /// "记录存在"会让壳一直认为工作台活着。
    #[test]
    fn stale_pid_record_is_not_a_running_workbench() {
        let root = workbench_test_dir("stale-pid");
        let _xlink_home = scoped_xlink_home(&root);
        // 端口留空（0）使这个用例只走 pid 文件分支，不触发端口兜底——
        // 否则本机恰好在默认端口上跑着内核时这个断言会失真。
        save_settings_both(
            &root,
            &Settings {
                port: 0,
                ..Settings::default()
            },
        );
        let current = load_settings_for_test(&root);

        assert!(
            !workbench_running(&root, &current),
            "没有 pid 记录时不应报告工作台在运行"
        );

        write_pid(&root, u32::MAX, 3090);
        assert!(
            !workbench_running(&root, &current),
            "陈旧的 pid 记录不能被判成正在运行的工作台"
        );
    }

    /// P2-1：`kernel.pid` 里的身份记录必须带启动端口，并两种格式都能读。
    #[test]
    fn pid_record_carries_the_start_port_and_accepts_the_legacy_format() {
        let root = workbench_test_dir("pid-record");
        write_pid(&root, 4321, 3091);
        assert_eq!(
            read_pid_record(&root),
            Some(PidRecord {
                pid: 4321,
                port: Some(3091)
            })
        );
        assert_eq!(recorded_kernel_port(&root), Some(3091));

        // 旧格式（rc.20 及更早只写一个数字）继续可读，端口为 None。
        fs::write(pid_path(&root), "4321\n").expect("legacy pid file");
        assert_eq!(
            read_pid_record(&root),
            Some(PidRecord {
                pid: 4321,
                port: None
            })
        );
        assert_eq!(recorded_kernel_port(&root), None);

        // 坏内容不算记录。
        fs::write(pid_path(&root), "not-a-pid\n").expect("garbage pid file");
        assert_eq!(read_pid_record(&root), None);
    }

    /// P2-2：存活探测必须区分"查到了""确实没了""查不了"。
    ///
    /// `stop()` 只在有正面证据（仍能查到该 pid）时才报告停止失败；把"查不了"
    /// 当成"还活着"会让受限环境里每一次正常停止都报错。
    #[cfg(unix)]
    #[test]
    fn process_state_distinguishes_gone_from_unknown() {
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "sleep 5"])
            .spawn()
            .expect("spawn probe child");
        let pid = child.id();
        assert_eq!(process_state(pid), ProcessState::Alive, "活着的子进程");

        let _ = child.kill();
        let _ = child.wait();
        // 已被回收：`ps -p <pid>` 退出码非 0（进程不存在），必须是 Gone 而不是 Unknown。
        assert_eq!(process_state(pid), ProcessState::Gone, "已回收的 pid");

        // 一个几乎不可能存在的 pid 同样是 Gone。
        assert_eq!(process_state(u32::MAX), ProcessState::Gone);
    }

    /// P2-1：记录端口与进程实际端口不一致时不得认领。
    ///
    /// 用一个命令行里同时含内核标记与 `--port` 的真实进程模拟"另一个实例的内核"：
    /// 它的 pid 落在本 data dir 的记录里（端口写成另一个值）时，旧判据
    /// （`pid_is_kernel(pid, None)`，只看"这个 pid 现在是不是某个 dsh 内核"）会
    /// 认领它，于是「关闭工作台」对它发 SIGTERM/SIGKILL——杀掉的是另一个实例正在
    /// 服务的会话。带端口的完整判据必须拒绝，同时在端口一致时仍然认领。
    #[cfg(unix)]
    #[test]
    fn recorded_port_mismatch_is_not_our_workbench() {
        let root = workbench_test_dir("pid-port-mismatch");
        let _xlink_home = scoped_xlink_home(&root);
        // 端口留空（0）让这个用例只走 pid 文件分支，避免本机恰好在默认端口上有
        // 内核时干扰断言。
        save_settings_both(
            &root,
            &Settings {
                port: 0,
                ..Settings::default()
            },
        );
        let current = load_settings_for_test(&root);

        // 诱饵必须让内核标记与 `--port` 留在**自己**的命令行里：`sh -c 'sleep 30'`
        // 会被 shell 优化成 exec sleep，多余参数随之消失（第一版诱饵就是这么失真的），
        // 所以这里用两条命令的脚本来保证 shell 一直活着；端口参数还必须放在脚本
        // 末尾——`--port 45231;` 会被分号粘成一个 token，`pid_is_kernel` 的第 2 层
        // 是按空格切分后逐 token 比对的。
        let mut child = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                "sleep 5; true @deepseek-ai/dsh/lib/bin.js --port 45231",
            ])
            .spawn()
            .expect("spawn decoy kernel");
        let pid = child.id();
        let mut ready = false;
        for _ in 0..40 {
            if pid_is_kernel(pid, None) {
                ready = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(
            ready,
            "诱饵进程的命令行应当含内核标记：{:?}",
            process_command(pid)
        );
        assert!(
            !pid_is_kernel(pid, Some(45232)),
            "端口不一致必须被拒绝（旧判据在这里返回 true）"
        );

        write_pid(&root, pid, 45232);
        assert!(
            !workbench_running(&root, &current),
            "记录端口与内核实际端口不一致时不得认领（P2-1）"
        );

        // 端口一致时仍然认领——修复不能做成"永远不认"。
        write_pid(&root, pid, 45231);
        assert_eq!(workbench_pid(&root, &current), Some(pid));

        let _ = child.kill();
        let _ = child.wait();
    }

    // ─── P2：按实例寻址的内核生命周期测试 ───────────────────────────────

    /// `resolve_instance_record` 必须把壳侧权威状态同步进实例记录：
    /// 端口 / profile 跟 settings，内核版本跟 active.txt。记录滞后会让
    /// 实例跑在旧端口 / 旧版本 / 旧 profile 上——「内核版本」页的切换
    /// 只写 active.txt，不同步这条规则就会启动旧版本。
    #[test]
    fn resolve_instance_record_syncs_shell_authoritative_state() {
        let _guard = scoped_xlink_home_for_test();
        let install_root = workbench_test_dir("inst-resolve-sync");
        let mut record = InstanceRecord::new(
            crate::shell::instance::DEFAULT_INSTANCE_ID,
            shell::instance::KERNEL_FAMILY_DSH,
            3000,
            1700000000000,
        );
        record.profile = "old-profile".into();
        record.kernel_version = Some("0.0.1-stale".into());
        shell::instance::ensure_instance_dirs(&record).expect("ensure dirs");
        shell::instance::save_record_to_disk(&record).expect("save record");

        // active.txt 指向新版本（「内核版本」页「切换」的落点）。
        write_active(&install_root, Some("0.1.5-rc.1")).expect("write active");

        let settings = Settings {
            port: 3091,
            ..Settings::default()
        };
        let synced = resolve_instance_record(
            shell::instance::KERNEL_FAMILY_DSH,
            crate::shell::instance::DEFAULT_INSTANCE_ID,
            &install_root,
            &settings,
        )
        .expect("resolve");

        assert_eq!(synced.port, 3091, "端口必须跟 settings");
        assert_eq!(synced.profile, "web", "profile 必须跟 settings 默认值");
        assert_eq!(
            synced.kernel_version.as_deref(),
            Some("0.1.5-rc.1"),
            "内核版本必须跟 active.txt"
        );

        // 同步结果必须落盘：后续读盘的调用方拿到的也是新值。
        let persisted = shell::instance::load_record_from_disk(
            shell::instance::KERNEL_FAMILY_DSH,
            crate::shell::instance::DEFAULT_INSTANCE_ID,
        )
        .expect("record persisted");
        assert_eq!(persisted.port, 3091);
        assert_eq!(persisted.kernel_version.as_deref(), Some("0.1.5-rc.1"));
    }

    /// `set_instance_active_version` 在版本未安装时必须报错且不让 instance.json
    /// 出现虚假的 `kernel_version`。
    #[test]
    fn set_instance_active_version_rejects_uninstalled_version() {
        let _guard = scoped_xlink_home_for_test();
        let install_root = workbench_test_dir("inst-set-active-missing");
        // 准备好实例目录与一份空白 instance.json。
        let record = shell::instance::InstanceRecord::new(
            crate::shell::instance::DEFAULT_INSTANCE_ID,
            shell::instance::KERNEL_FAMILY_DSH,
            3195,
            1700000000000,
        );
        shell::instance::ensure_instance_dirs(&record).expect("ensure dirs");
        shell::instance::save_record_to_disk(&record).expect("save record");
        let error = set_instance_active_version(
            shell::instance::KERNEL_FAMILY_DSH,
            crate::shell::instance::DEFAULT_INSTANCE_ID,
            "0.1.2-not-installed",
            &install_root,
            &crate::shell::settings::Settings::default(),
        )
        .expect_err("missing version must fail");
        assert!(
            error.to_string().contains("未安装"),
            "expected '未安装' in error, got: {error}"
        );
        // instance.json 不应被写脏：保留为 None。
        let restored = shell::instance::load_record_from_disk(
            shell::instance::KERNEL_FAMILY_DSH,
            crate::shell::instance::DEFAULT_INSTANCE_ID,
        )
        .expect("load");
        assert!(
            restored.kernel_version.is_none(),
            "失败路径不应写脏 instance.json"
        );
    }

    /// `instance_workbench_pid` 在没有 pid 文件时必须返回 None，不读盘之外
    /// 的副作用。
    #[test]
    fn instance_workbench_pid_returns_none_without_pid_file() {
        let _guard = scoped_xlink_home_for_test();
        let record = shell::instance::InstanceRecord::new(
            "alpha",
            shell::instance::KERNEL_FAMILY_DSH,
            3196,
            1700000000000,
        );
        shell::instance::ensure_instance_dirs(&record).expect("ensure dirs");
        let pid = instance_workbench_pid(shell::instance::KERNEL_FAMILY_DSH, "alpha", record.port);
        assert!(pid.is_none(), "无 pid 文件时应返回 None");
    }

    /// `set_instance_active_version` 写入合法版本后必须把 instance.json 同步。
    /// 在 `<install_root>/kernels/<version>/node_modules/@deepseek-ai/dsh/lib/bin.js`
    /// 放一个占位文件，模拟 pnpm 安装后的目录布局。
    #[test]
    fn set_instance_active_version_writes_record() {
        let _guard = scoped_xlink_home_for_test();
        let install_root = workbench_test_dir("inst-set-active-ok");
        let record = shell::instance::InstanceRecord::new(
            crate::shell::instance::DEFAULT_INSTANCE_ID,
            shell::instance::KERNEL_FAMILY_DSH,
            3197,
            1700000000000,
        );
        shell::instance::ensure_instance_dirs(&record).expect("ensure dirs");
        shell::instance::save_record_to_disk(&record).expect("save");

        let version = "0.1.5-rc.1";
        let bin = kernel_dir(&install_root, version).join(KERNEL_BIN_REL);
        fs::create_dir_all(bin.parent().expect("bin parent")).expect("create kernel dir");
        fs::write(&bin, b"// stub kernel").expect("write bin stub");

        set_instance_active_version(
            shell::instance::KERNEL_FAMILY_DSH,
            crate::shell::instance::DEFAULT_INSTANCE_ID,
            version,
            &install_root,
            &crate::shell::settings::Settings::default(),
        )
        .expect("set active version");
        let restored = shell::instance::load_record_from_disk(
            shell::instance::KERNEL_FAMILY_DSH,
            crate::shell::instance::DEFAULT_INSTANCE_ID,
        )
        .expect("load");
        assert_eq!(restored.kernel_version.as_deref(), Some(version));
    }

    /// 跨实例的 workbench_pid 必须互不感知：A 实例的 pid 文件不影响 B
    /// 实例的状态查询。
    #[test]
    fn instance_workbench_pid_is_scoped_per_instance() {
        let _guard = scoped_xlink_home_for_test();
        for id in ["a", "b"] {
            let record = shell::instance::InstanceRecord::new(
                id,
                shell::instance::KERNEL_FAMILY_DSH,
                3198,
                1700000000000,
            );
            shell::instance::ensure_instance_dirs(&record).expect("ensure dirs");
            shell::instance::save_record_to_disk(&record).expect("save");
        }
        // 给 a 写一个显然不存在的 pid：即使有 pid 文件，pid_is_kernel
        // 会判 false，workbench_pid 应返回 None。B 完全不受影响。
        shell::instance::write_pid(shell::instance::KERNEL_FAMILY_DSH, "a", u32::MAX, 3198)
            .expect("write pid a");
        assert!(
            instance_workbench_pid(shell::instance::KERNEL_FAMILY_DSH, "a", 3198,).is_none(),
            "a 的 pid 必须是僵尸（pid 不存在）"
        );
        assert!(
            instance_workbench_pid(shell::instance::KERNEL_FAMILY_DSH, "b", 3198,).is_none(),
            "b 完全没 pid 文件，pid 查询应返回 None"
        );
    }

    /// 测试内复用 lib.rs 的 RAII，但接受一个默认 home 的便利封装。
    fn scoped_xlink_home_for_test() -> (crate::tests::EnvGuard, TempDir) {
        let dir = workbench_test_dir("kernel-p2");
        (crate::tests::scoped_xlink_home(&dir), dir)
    }

    /// 端到端：`current_kernel_log_path(data_dir, family, id)` 真的产出
    /// 实例感知文件名——dev plan §4 release threshold 修复的回归保险。
    /// 同 family / 同 version 但不同 instance_id 必须落到不同文件。
    #[test]
    fn current_kernel_log_path_distinguishes_instances() {
        let _xlink = scoped_xlink_home_for_test();
        let today = crate::shell::process::current_date_string();
        let data_dir = Path::new("."); // logs_dir 不依赖 data_dir 内容，只看 shell mode
        let path_a = current_kernel_log_path(data_dir, KERNEL_FAMILY_DSH, "default");
        let path_b = current_kernel_log_path(data_dir, KERNEL_FAMILY_DSH, "work");
        let path_c =
            current_kernel_log_path(data_dir, shell::instance::KERNEL_FAMILY_MCODE, "default");

        let name_a = path_a.file_name().and_then(|n| n.to_str()).expect("name_a");
        let name_b = path_b.file_name().and_then(|n| n.to_str()).expect("name_b");
        let name_c = path_c.file_name().and_then(|n| n.to_str()).expect("name_c");

        assert_eq!(
            name_a,
            format!(
                "{}-{}-default-kernel-{today}.log",
                build_log_kind(),
                KERNEL_FAMILY_DSH
            )
        );
        assert_eq!(
            name_b,
            format!(
                "{}-{}-work-kernel-{today}.log",
                build_log_kind(),
                KERNEL_FAMILY_DSH
            )
        );
        assert_eq!(
            name_c,
            format!(
                "{}-{}-default-kernel-{today}.log",
                build_log_kind(),
                shell::instance::KERNEL_FAMILY_MCODE
            )
        );
        // 三条文件名两两不同——多实例下不会互相覆盖
        assert_ne!(name_a, name_b);
        assert_ne!(name_a, name_c);
        assert_ne!(name_b, name_c);
    }

    /// 家族命名空间迁移：平铺旧目录（`<xlink_home>/desktop[-dev]/`）存在时，
    /// 解析 data_dir 必须把它整体改名搬进 `<family>/`——active.txt、内核
    /// 安装产物一起过去，旧位置不再残留。
    #[test]
    fn family_runtime_dir_migrates_flat_layout_once() {
        let home = std::env::temp_dir().join(format!(
            "dsh-family-migrate-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let _xlink_home = crate::tests::scoped_xlink_home(&home);
        let mode = paths::ShellMode::current();
        let legacy = paths::legacy_runtime_dir(mode);
        let expected = paths::family_runtime_dir(shell::instance::KERNEL_FAMILY_DSH, mode);
        fs::create_dir_all(legacy.join("kernels/0.1.6-alpha.2")).expect("legacy tree");
        fs::write(legacy.join("active.txt"), "0.1.6-alpha.2").expect("write active");

        let dir =
            resolve_family_runtime_dir(shell::instance::KERNEL_FAMILY_DSH).expect("resolvable");

        assert_eq!(dir, expected, "data_dir 必须落在 <family>/desktop[-dev]");
        assert_eq!(
            fs::read_to_string(expected.join("active.txt")).expect("read active"),
            "0.1.6-alpha.2",
            "旧目录内容必须随 rename 一起过去"
        );
        assert!(expected.join("kernels/0.1.6-alpha.2").is_dir());
        assert!(!legacy.exists(), "平铺旧目录必须整体搬走，不得残留");

        fs::remove_dir_all(&home).ok();
    }

    /// 全新安装（平铺旧目录从未存在）：直接创建族目录，不得顺手把平铺
    /// 位置建出来。
    #[test]
    fn family_runtime_dir_creates_fresh_dir_without_legacy() {
        let home = std::env::temp_dir().join(format!(
            "dsh-family-fresh-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let _xlink_home = crate::tests::scoped_xlink_home(&home);
        let mode = paths::ShellMode::current();
        let legacy = paths::legacy_runtime_dir(mode);

        let dir =
            resolve_family_runtime_dir(shell::instance::KERNEL_FAMILY_DSH).expect("resolvable");

        assert_eq!(
            dir,
            paths::family_runtime_dir(shell::instance::KERNEL_FAMILY_DSH, mode)
        );
        assert!(dir.is_dir());
        assert!(!legacy.exists(), "全新安装不得创建平铺旧目录");

        fs::remove_dir_all(&home).ok();
    }

    /// 新旧并存（上次搬迁中断或用户手动恢复过）：族目录优先，两侧内容都
    /// 不被破坏——任何一侧的覆盖都是数据丢失。
    #[test]
    fn family_runtime_dir_prefers_family_dir_when_both_exist() {
        let home = std::env::temp_dir().join(format!(
            "dsh-family-both-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let _xlink_home = crate::tests::scoped_xlink_home(&home);
        let mode = paths::ShellMode::current();
        let legacy = paths::legacy_runtime_dir(mode);
        let family_dir = paths::family_runtime_dir(shell::instance::KERNEL_FAMILY_DSH, mode);
        fs::create_dir_all(&legacy).expect("legacy dir");
        fs::write(legacy.join("legacy-marker"), "old").expect("write legacy marker");
        fs::create_dir_all(&family_dir).expect("family dir");
        fs::write(family_dir.join("family-marker"), "new").expect("write family marker");

        let dir =
            resolve_family_runtime_dir(shell::instance::KERNEL_FAMILY_DSH).expect("resolvable");

        assert_eq!(dir, family_dir, "并存时必须以族目录为准");
        assert!(
            family_dir.join("family-marker").is_file(),
            "族目录内容不得被搬迁破坏"
        );
        assert!(
            legacy.join("legacy-marker").is_file(),
            "旧目录必须原样保留，等用户手动清理"
        );

        fs::remove_dir_all(&home).ok();
    }

    // ─── FIX-04 / FIX-05：停止状态机与四态身份 ───────────────────────────

    /// 一个与本项目无关的长驻进程：用于「pid 被复用不得误杀」与
    /// 「停止只对确认属于我们的进程发信号」。直接派生 ping 本身而不是
    /// `cmd /c ping`：杀掉 cmd 只会留下孤儿 ping，测试会被它的 30 秒拖住。
    fn spawn_unrelated_sleeper() -> std::process::Child {
        #[cfg(windows)]
        {
            std::process::Command::new("ping")
                .args(["-n", "30", "127.0.0.1"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("spawn sleeper")
        }
        #[cfg(unix)]
        {
            std::process::Command::new("/bin/sh")
                .args(["-c", "sleep 30"])
                .spawn()
                .expect("spawn sleeper")
        }
    }

    /// 确认已退出的 pid 是 Gone，而不是 Unknown。
    #[test]
    fn pid_identity_reports_gone_for_missing_pid() {
        assert_eq!(pid_identity(u32::MAX, None), PidIdentity::Gone);
    }

    /// 活着的无关进程：存在但不是内核 → NotOurs（不得当成「没在跑」发信号，
    /// 也不得当成「我们的进程」误杀）。
    #[test]
    fn pid_identity_reports_not_ours_for_an_unrelated_process() {
        assert_eq!(
            pid_identity(std::process::id(), None),
            PidIdentity::NotOurs,
            "测试进程不是 dsh 内核"
        );
    }

    /// 四态与端口判据的纯函数穷举（不依赖真实内核进程）。
    #[test]
    fn pid_identity_maps_query_results_to_four_states() {
        use ProcessCommand as Query;
        let kernel = "node /x/node_modules/@deepseek-ai/dsh/lib/bin.js web --port 3090";
        assert_eq!(
            identity_from_command(Query::Found(kernel.into()), None),
            PidIdentity::Ours
        );
        assert_eq!(
            identity_from_command(Query::Found(kernel.into()), Some(3090)),
            PidIdentity::Ours,
            "端口一致才是我们的内核"
        );
        assert_eq!(
            identity_from_command(Query::Found(kernel.into()), Some(3091)),
            PidIdentity::NotOurs,
            "端口不一致说明 pid 被另一个内核复用"
        );
        assert_eq!(
            identity_from_command(
                Query::Found("python3 -m http.server 3090".into()),
                Some(3090)
            ),
            PidIdentity::NotOurs
        );
        assert_eq!(
            identity_from_command(Query::Gone, Some(3090)),
            PidIdentity::Gone
        );
        assert_eq!(
            identity_from_command(Query::Unknown("没有权限".into()), Some(3090)),
            PidIdentity::Unknown("没有权限".into()),
            "查询失败必须原样保留为 Unknown"
        );
        // 命令行无法解析 / 为空：不可能认领成我们的内核，保守方向是不发信号。
        assert_eq!(
            identity_from_command(Query::Found(String::new()), None),
            PidIdentity::NotOurs
        );
    }

    /// 有界等待：查询一直失败时按 Unknown 返回，绝不无限循环。
    #[test]
    fn wait_until_is_bounded_when_identity_never_settles() {
        let started = std::time::Instant::now();
        let state = wait_until(std::time::Duration::from_millis(150), || {
            PidIdentity::Unknown("查询工具异常".into())
        });
        assert!(matches!(state, PidIdentity::Unknown(_)), "{state:?}");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(3),
            "等待必须有界：{:?}",
            started.elapsed()
        );
    }

    /// 首次查询失败、第二次成功：重试必须继续，不能被第一次的 Unknown 卡死。
    #[test]
    fn wait_until_retries_after_a_failed_probe() {
        let mut probes = 0;
        let state = wait_until(std::time::Duration::from_secs(2), || {
            probes += 1;
            match probes {
                1 => PidIdentity::Unknown("首次查询失败".into()),
                2 => PidIdentity::Ours,
                _ => PidIdentity::Gone,
            }
        });
        assert_eq!(state, PidIdentity::Gone);
        assert_eq!(probes, 3, "首次失败后必须继续重试");
    }

    /// 已退出但句柄仍开着（测试仍持有 Child、不 drop）：必须是 Gone，不能报
    /// Unknown——否则每次正常停止都会被当成「无法确认」。
    #[test]
    fn exited_child_with_open_handle_is_gone_not_unknown() {
        let mut child = spawn_unrelated_sleeper();
        let pid = child.id();
        let _ = child.kill();
        // wait 只取退出状态，Child 仍持有进程句柄（std 在 Drop 时才关）。
        let _ = child.wait();
        assert_eq!(
            wait_pid_identity(pid, None, std::time::Duration::from_secs(2)),
            PidIdentity::Gone
        );
        drop(child);
    }

    /// 正常停止：内存中的 Child 有界收尾并返回 Stopped。
    #[test]
    fn stop_reports_stopped_for_a_live_child() {
        let mut child = spawn_unrelated_sleeper();
        assert_eq!(stop(&mut child), StopOutcome::Stopped);
    }

    /// PID 被无关进程复用时 `kill_pid` 必须是 no-op：不得只凭 PID 数字发信号。
    #[test]
    fn kill_pid_never_signals_a_reused_pid() {
        let mut decoy = spawn_unrelated_sleeper();
        let pid = decoy.id();
        kill_pid(pid, None);
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert!(
            decoy.try_wait().expect("try_wait").is_none(),
            "kill_pid 对非内核进程发信号了（pid {pid}）"
        );
        let _ = decoy.kill();
        let _ = decoy.wait();
    }

    /// pid 记录指向无关进程时 `stop_tracked_pid` 只清记录，不发信号、不误杀。
    #[test]
    fn stop_tracked_pid_leaves_a_reused_pid_alone() {
        let mut decoy = spawn_unrelated_sleeper();
        let pid = decoy.id();
        assert_eq!(stop_tracked_pid(pid, None), StopOutcome::Stopped);
        assert!(
            decoy.try_wait().expect("try_wait").is_none(),
            "被复用的 pid 不得被停止"
        );
        let _ = decoy.kill();
        let _ = decoy.wait();
    }

    /// 已退出的 pid：停止结论是「已停止」，无需信号。
    #[test]
    fn stop_tracked_pid_reports_stopped_for_a_dead_pid() {
        assert_eq!(stop_tracked_pid(u32::MAX, None), StopOutcome::Stopped);
    }

    /// 失败文案要能指导用户重试，并保留「记录已保留」这一事实。
    #[test]
    fn stop_failure_messages_are_actionable_and_keep_retry_evidence() {
        assert!(StopOutcome::Stopped.failure(1).is_none());
        let alive = StopOutcome::StillAlive.failure(42).expect("失败文案");
        assert!(alive.contains("42") && alive.contains("重试"), "{alive}");
        let unknown = StopOutcome::Unknown("没有权限".into())
            .failure(7)
            .expect("失败文案");
        assert!(
            unknown.contains("没有权限") && unknown.contains("保留"),
            "{unknown}"
        );
    }

    /// 进程组结果到停止结论的映射必须逐态保留：StillAlive / Unknown 不能被
    /// 折成「已停止」，否则调用方会误清 Child / PID / 桥。
    #[test]
    fn stop_outcome_preserves_group_stop_semantics() {
        use crate::shell::process::GroupStopOutcome;
        assert_eq!(
            StopOutcome::from_group(GroupStopOutcome::Stopped),
            StopOutcome::Stopped
        );
        assert_eq!(
            StopOutcome::from_group(GroupStopOutcome::StillAlive),
            StopOutcome::StillAlive
        );
        assert_eq!(
            StopOutcome::from_group(GroupStopOutcome::Unknown("没有权限".into())),
            StopOutcome::Unknown("没有权限".into())
        );
    }

    /// FIX-05 判定表：Unknown 保留证据、Gone/NotOurs 只清陈旧、其它壳跳过、
    /// 只有本壳 + 身份 + 工作目录三者齐全才发信号。
    #[test]
    fn orphan_verdict_keeps_evidence_unless_reaping_is_proven() {
        assert_eq!(
            orphan_verdict(Some("release"), "release", &PidIdentity::Gone, None),
            OrphanVerdict::Stale
        );
        assert_eq!(
            orphan_verdict(Some("release"), "release", &PidIdentity::NotOurs, None),
            OrphanVerdict::Stale
        );
        assert_eq!(
            orphan_verdict(Some("release"), "release", &PidIdentity::Ours, Some(true)),
            OrphanVerdict::Reap
        );
        assert_eq!(
            orphan_verdict(Some("dev"), "release", &PidIdentity::Ours, Some(true)),
            OrphanVerdict::SkipOtherShell
        );

        // Unknown（权限 / 查询工具异常 / 命令行无法解析）：一律不处置、保留记录。
        for reason in ["权限不足", "查询工具异常", "命令行布局无法解析"] {
            let verdict = orphan_verdict(
                Some("release"),
                "release",
                &PidIdentity::Unknown(reason.to_string()),
                None,
            );
            assert!(
                matches!(&verdict, OrphanVerdict::Uncertain(message) if message.contains(reason)),
                "{reason} 必须落成 Uncertain：{verdict:?}"
            );
        }
        // 归属不足的三种情形：工作目录不匹配 / 读不到 / 旧格式缺启动壳记录。
        for workspace in [Some(false), None] {
            assert!(matches!(
                orphan_verdict(Some("release"), "release", &PidIdentity::Ours, workspace),
                OrphanVerdict::Uncertain(_)
            ));
        }
        assert!(matches!(
            orphan_verdict(None, "release", &PidIdentity::Ours, Some(true)),
            OrphanVerdict::Uncertain(_)
        ));
    }

    /// 指定实例停止：pid 文件指向无关进程（PID 复用）时不得误杀；确认没有
    /// 我们的内核后才清理 pid 记录、把 runtime 写成 Stopped。
    #[test]
    fn stop_instance_clears_records_only_for_a_confirmed_dead_kernel() {
        let home = workbench_test_dir("instance-stop-reused-pid");
        let _xlink_home = scoped_xlink_home(&home);
        let family = shell::instance::KERNEL_FAMILY_DSH;
        let id = "stop-reused-pid";
        let mut decoy = spawn_unrelated_sleeper();
        let record = shell::instance::InstanceRecord::new(
            id,
            family,
            47861,
            crate::shell::process::epoch_millis(),
        );
        shell::instance::ensure_instance_dirs(&record).expect("instance dirs");
        shell::instance::save_record_to_disk(&record).expect("save record");
        shell::instance::write_pid(family, id, decoy.id(), 47861).expect("write pid");
        let mut runtime =
            shell::instance::InstanceRuntime::stopped(crate::shell::process::epoch_millis());
        runtime.status = crate::shell::instance::InstanceStatus::Running;
        runtime.pid = Some(decoy.id());
        runtime.port = Some(47861);
        shell::instance::save_runtime(family, id, &runtime).expect("save runtime");

        stop_instance(family, id).expect("无关进程占着记录时停止也必须收敛");

        assert!(
            decoy.try_wait().expect("try_wait").is_none(),
            "pid 被复用给无关进程时不得误杀"
        );
        assert!(
            shell::instance::read_pid(family, id).is_none(),
            "确认没有我们的内核后才清理 pid 记录"
        );
        assert_eq!(
            shell::instance::load_runtime(family, id).status,
            crate::shell::instance::InstanceStatus::Stopped
        );

        let _ = decoy.kill();
        let _ = decoy.wait();
    }
}

#[cfg(all(test, unix))]
mod orphan_recovery_tests {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::path::Path;
    use std::process::{Child, Command};

    struct KillGuard(i32);

    impl Drop for KillGuard {
        fn drop(&mut self) {
            unsafe {
                libc::kill(-self.0, libc::SIGKILL);
            }
        }
    }

    fn spawn_fake_kernel(cwd: &Path, port: u16) -> Child {
        let mut command = Command::new("/bin/sh");
        command.current_dir(cwd);
        command.arg("-c").arg("sleep 60 & wait");
        command.arg("@deepseek-ai/dsh/lib/bin.js");
        command.arg("web");
        command.arg("--port");
        command.arg(port.to_string());
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        command.spawn().expect("fake kernel")
    }

    fn setup_instance(root: &Path, id: &str, port: u16) -> crate::shell::instance::InstanceRecord {
        let _ = std::fs::create_dir_all(root);
        let record = crate::shell::instance::InstanceRecord::new(
            id,
            crate::shell::instance::KERNEL_FAMILY_DSH,
            port,
            crate::shell::process::epoch_millis(),
        );
        let workspace = PathBuf::from(&record.workspace);
        std::fs::create_dir_all(&workspace).expect("workspace");
        crate::shell::instance::save_record_to_disk(&record).expect("save record");
        record
    }

    fn reap(family: &str) -> OrphanRecovery {
        // 让假内核完成 exec 并稳定 cwd，再让它成为可被 lsof 读到的孤儿候选。
        std::thread::sleep(std::time::Duration::from_millis(200));
        reap_orphans(family)
    }

    #[test]
    fn recovers_orphan_of_current_shell_by_instance_identity() {
        let root = std::env::temp_dir().join(format!("dsh-reap-{}-current", std::process::id()));
        let _home = crate::tests::scoped_xlink_home(&root);
        let family = crate::shell::instance::KERNEL_FAMILY_DSH;
        let id = "reap-current";
        let record = setup_instance(&root, id, 47831);
        let mut child = spawn_fake_kernel(Path::new(&record.workspace), 47831);
        let _guard = KillGuard(child.id() as i32);
        crate::shell::instance::write_pid(family, id, child.id(), 47831).expect("pid");

        let report = reap(family);

        assert!(
            report
                .recovered
                .iter()
                .any(|(recovered, pid)| recovered == id && *pid == child.id()),
            "应回收本壳实例的遗留内核：{report:?}"
        );
        assert!(report.failed.is_empty(), "不应误报失败：{report:?}");
        assert!(process_is_gone_or_zombie(child.id()));
        let _ = child.wait();
    }

    #[test]
    fn skips_pid_record_owned_by_another_shell() {
        let root =
            std::env::temp_dir().join(format!("dsh-reap-{}-other-shell", std::process::id()));
        let _home = crate::tests::scoped_xlink_home(&root);
        let family = crate::shell::instance::KERNEL_FAMILY_DSH;
        let id = "reap-other-shell";
        let record = setup_instance(&root, id, 47832);
        let mut child = spawn_fake_kernel(Path::new(&record.workspace), 47832);
        let _guard = KillGuard(child.id() as i32);
        let pid_file = crate::shell::paths::instance_pid_file(family, id);
        std::fs::create_dir_all(pid_file.parent().unwrap()).expect("runtime dir");
        std::fs::write(&pid_file, format!("{} 47832 release\n", child.id())).expect("pid file");

        let report = reap(family);

        assert!(
            report
                .skipped_other_shell
                .iter()
                .any(|(skipped, pid)| skipped == id && *pid == child.id()),
            "另一个壳的 pid 记录必须跳过：{report:?}"
        );
        assert!(pid_is_kernel_identity(child.id(), Some(47832)));
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
        let _ = child.wait();
    }

    #[test]
    fn does_not_kill_a_kernel_whose_cwd_belongs_to_another_instance() {
        let root =
            std::env::temp_dir().join(format!("dsh-reap-{}-cwd-mismatch", std::process::id()));
        let _home = crate::tests::scoped_xlink_home(&root);
        let family = crate::shell::instance::KERNEL_FAMILY_DSH;
        let id = "reap-cwd-mismatch";
        let _record = setup_instance(&root, id, 47833);
        // 假内核的 cwd 故意放在实例 workspace 之外（模拟 pid 被复用 / 用户手动起的 dsh）。
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).expect("elsewhere");
        let mut child = spawn_fake_kernel(&elsewhere, 47833);
        let _guard = KillGuard(child.id() as i32);
        crate::shell::instance::write_pid(family, id, child.id(), 47833).expect("pid");

        let report = reap(family);

        assert!(
            !report.recovered.iter().any(|(_, pid)| *pid == child.id()),
            "cwd 不属于该实例时不能回收：{report:?}"
        );
        assert!(pid_is_kernel_identity(child.id(), Some(47833)));
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
        let _ = child.wait();
    }
}

#[cfg(test)]
mod restart_probe_tests {
    use super::*;

    #[test]
    fn probe_reports_responsive_only_when_the_http_endpoint_answers() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind probe");
        let port = listener.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 512];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n");
            }
        });
        let result = probe_http(port, std::time::Duration::from_millis(800));
        server.join().expect("probe server");
        assert_eq!(
            result,
            KernelProbe::Responsive,
            "401 也说明内核事件循环还在应答"
        );
        assert!(result.is_responsive());

        // 监听但不回应：读超时 → 无应答。
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind silent");
        let port = listener.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            if let Ok((_stream, _)) = listener.accept() {
                std::thread::sleep(std::time::Duration::from_millis(1200));
            }
        });
        let result = probe_http(port, std::time::Duration::from_millis(250));
        server.join().expect("silent server");
        assert_eq!(result, KernelProbe::ReadTimeout);
        assert!(!result.is_responsive());

        // 没有监听者：连接被拒绝（或平台返回等价的不可达）。
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind closed");
        let port = listener.local_addr().expect("addr").port();
        drop(listener);
        let result = probe_http(port, std::time::Duration::from_millis(250));
        assert!(!result.is_responsive(), "{result:?}");
    }

    #[test]
    fn restart_plan_keeps_slow_start_but_replaces_confirmed_unresponsive_same_instance() {
        let candidate = |identity, responsive, recently_active| RestartCandidate {
            pid: 4242,
            port: 3091,
            launch_nonce: "a".repeat(32),
            identity,
            responsive,
            recently_active,
            started_at_ms: 0,
        };
        let same = RestartIdentity::SameInstance;
        assert_eq!(plan_restart_probe(None), RestartPlan::StartFresh);
        assert_eq!(
            plan_restart_probe(Some(&candidate(RestartIdentity::Gone, false, false))),
            RestartPlan::StartFresh,
            "进程已不在 / pid 已被复用：交给启动前对账清理或上报，不拒绝重启"
        );
        assert_eq!(
            plan_restart_probe(Some(&candidate(RestartIdentity::Unknown, false, false))),
            RestartPlan::RefuseUnknown { pid: 4242 },
            "进程仍在但身份无法确认：拒绝强制替换"
        );
        assert_eq!(
            plan_restart_probe(Some(&candidate(same, true, false))),
            RestartPlan::RestartNow { pid: 4242 },
            "有应答实例按正常重启处理，不记挂死"
        );
        assert_eq!(
            plan_restart_probe(Some(&candidate(same, false, true))),
            RestartPlan::KeepSlowStart { pid: 4242 },
            "无应答但仍在启动窗口 / 仍有进度：保留慢启动"
        );
        assert_eq!(
            plan_restart_probe(Some(&candidate(same, false, false))),
            RestartPlan::RestartNow { pid: 4242 },
            "同一实例再次复探仍无应答且没有进度才判定 hung 并替换"
        );
    }

    #[test]
    fn restart_identity_maps_gone_not_ours_and_unknown_distinctly() {
        let matched = Some(true);
        assert_eq!(
            restart_identity_of(&PidIdentity::Gone, true, true, matched),
            RestartIdentity::Gone
        );
        assert_eq!(
            restart_identity_of(&PidIdentity::NotOurs, true, true, matched),
            RestartIdentity::Gone,
            "pid 被复用给非内核进程说明旧内核已不在，按 Gone 处理"
        );
        assert_eq!(
            restart_identity_of(
                &PidIdentity::Unknown("权限不足".into()),
                true,
                true,
                matched
            ),
            RestartIdentity::Unknown
        );
        assert_eq!(
            restart_identity_of(&PidIdentity::Ours, true, true, matched),
            RestartIdentity::SameInstance
        );
        assert_eq!(
            restart_identity_of(&PidIdentity::Ours, true, true, None),
            RestartIdentity::SameInstance,
            "旧账本没有 process_start_id 时按旧证据降级放行，不能恒判 Unknown"
        );
        assert_eq!(
            restart_identity_of(&PidIdentity::Ours, false, true, matched),
            RestartIdentity::Unknown,
            "pid 文件不一致时不能确认同一实例"
        );
        assert_eq!(
            restart_identity_of(&PidIdentity::Ours, true, false, matched),
            RestartIdentity::Unknown,
            "账本缺少 launch nonce 时不能确认同一实例"
        );
        assert_eq!(
            restart_identity_of(&PidIdentity::Ours, true, true, Some(false)),
            RestartIdentity::Unknown,
            "有 process_start_id 记录但当前不匹配/查不到时拒绝强制替换"
        );
        assert_eq!(process_start_evidence(None, None), None);
        assert_eq!(process_start_evidence(None, Some(7)), None);
        assert_eq!(process_start_evidence(Some(7), Some(7)), Some(true));
        assert_eq!(process_start_evidence(Some(7), Some(8)), Some(false));
        assert_eq!(
            process_start_evidence(Some(7), None),
            Some(false),
            "有记录但当前查询失败必须保守判 Unknown，不能当旧账本放行"
        );
    }

    #[test]
    fn inspect_restart_candidate_allows_legacy_ledger_and_rejects_process_start_failures() {
        let home = std::env::temp_dir().join(format!(
            "dsh-restart-legacy-{}-{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::create_dir_all(&home).expect("temp home");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let log = home.join("kernel.log");
        let pid = std::process::id();
        lifecycle_state::record_launch("dsh", "legacy-start", pid, 3091, Some("0.8.10"));
        let path = lifecycle_state::ledger_path("dsh", "legacy-start");
        let ours = |_: u32, _: Option<u16>| PidIdentity::Ours;
        let ready = |_: u16| true;
        let listener = |_: u16| Some(pid);

        // 旧账本：没有 process_start_id → 按 pid+端口+pid 文件+nonce 旧证据降级放行，
        // 并写日志说明降级原因。
        let mut legacy = lifecycle_state::read_record("dsh", "legacy-start").expect("record");
        legacy.process_start_id = None;
        std::fs::write(&path, serde_json::to_vec(&legacy).expect("json"))
            .expect("write legacy ledger");
        let candidate = inspect_restart_candidate_with(
            "dsh",
            "legacy-start",
            &log,
            &ours,
            &|_| None,
            &ready,
            &listener,
        )
        .expect("候选");
        assert_eq!(
            candidate.identity,
            RestartIdentity::SameInstance,
            "旧账本无 process_start_id 时不能恒 RefuseUnknown"
        );
        assert!(candidate.responsive);
        let lifecycle_logs: Vec<String> =
            std::fs::read_dir(crate::shell::process::shell_logs_dir())
                .expect("logs dir")
                .flatten()
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .contains("kernel-lifecycle")
                })
                .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
                .collect();
        assert!(
            lifecycle_logs
                .iter()
                .any(|text| text.contains("缺少 process_start_id")),
            "旧账本降级放行必须留下日志：{lifecycle_logs:?}"
        );

        // 有记录但当前查询失败（None）→ Unknown，不得降级放行。
        let mut recorded = legacy.clone();
        recorded.process_start_id = Some(123_456);
        std::fs::write(&path, serde_json::to_vec(&recorded).expect("json"))
            .expect("write recorded ledger");
        let unreadable = inspect_restart_candidate_with(
            "dsh",
            "legacy-start",
            &log,
            &ours,
            &|_| None,
            &ready,
            &listener,
        )
        .expect("候选");
        assert_eq!(unreadable.identity, RestartIdentity::Unknown);

        // 当前查询到但不等（pid 被另一同端口内核复用）→ Unknown。
        let mismatched = inspect_restart_candidate_with(
            "dsh",
            "legacy-start",
            &log,
            &ours,
            &|_| Some(999_999),
            &ready,
            &listener,
        )
        .expect("候选");
        assert_eq!(mismatched.identity, RestartIdentity::Unknown);

        // 记录可读且相等 → SameInstance。
        let matched = inspect_restart_candidate_with(
            "dsh",
            "legacy-start",
            &log,
            &ours,
            &|_| Some(123_456),
            &ready,
            &listener,
        )
        .expect("候选");
        assert_eq!(matched.identity, RestartIdentity::SameInstance);
        drop(_guard);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn restart_activity_uses_full_ready_window_and_rotated_logs() {
        let record = |started_at_ms| lifecycle_state::LaunchRecord {
            schema: 1,
            family: "dsh".into(),
            instance_id: "default-dev".into(),
            pid: 4242,
            port: 3091,
            launch_nonce: "a".repeat(32),
            kernel_version: "0.8.10".into(),
            started_at_ms,
            boot_time_secs: None,
            boot_id: None,
            boot_uptime_ms: None,
            last_seen_uptime_ms: None,
            process_start_id: None,
            expected_exit: None,
            shell_pid: None,
        };
        assert!(within_restart_activity_window(0, 119_999));
        assert!(
            !within_restart_activity_window(0, 120_000),
            "活动窗口与 120 秒就绪窗口一致，不是旧的 30 秒"
        );
        let dir = std::env::temp_dir().join(format!(
            "dsh-restart-activity-{}-{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::create_dir_all(&dir).expect("temp log dir");
        let today = dir.join("dev-dsh-default-dev-kernel-2026-12-30.log");
        let yesterday = dir.join("dev-dsh-default-dev-kernel-2026-12-29.log");
        let rotated = crate::shell::process::rotated_log_path(&today, 1);
        std::fs::write(&yesterday, "old day log\n").expect("write yesterday log");
        let _ = std::fs::remove_file(&today);
        let _ = std::fs::remove_file(&rotated);
        let now_ms = crate::shell::process::epoch_millis();
        let active_record = record(now_ms.saturating_sub(5 * 60_000));
        assert!(
            restart_recently_active(&active_record, &today),
            "跨日同实例日志近期有写入时仍算有进度（未超过总上限）"
        );
        let _ = std::fs::remove_file(&yesterday);
        std::fs::write(&rotated, "rotated progress\n").expect("write rotated log");
        assert!(
            restart_recently_active(&active_record, &today),
            "大小轮转的 .1 备份近期有写入时也算进度"
        );
        let _ = std::fs::remove_file(&rotated);
        assert!(
            !restart_recently_active(&record(0), &today),
            "启动很久且所有日志都很旧：不再算启动活动"
        );
        assert!(
            restart_recently_active(&record(now_ms), &today),
            "刚启动的实例处于 120 秒启动窗口内"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn restart_hung_instance_with_continuous_log_writes_is_replaced_after_total_limit() {
        let started = 1_000_000;
        // 挂死但每秒/每次报错都在写日志：14 分钟时仍可视为慢启动并保留。
        let within = started + 14 * 60_000;
        assert!(restart_progress_active_at(started, within, Some(within)));
        let candidate_within = RestartCandidate {
            pid: 4242,
            port: 3091,
            launch_nonce: "a".repeat(32),
            identity: RestartIdentity::SameInstance,
            responsive: false,
            recently_active: true,
            started_at_ms: started,
        };
        assert_eq!(
            plan_restart_probe(Some(&candidate_within)),
            RestartPlan::KeepSlowStart { pid: 4242 }
        );
        // 到 15 分钟总上限后，即使日志刚刚还在写，也必须允许显式重启替换。
        let expired = started + 15 * 60_000;
        assert!(
            !restart_progress_active_at(started, expired, Some(expired)),
            "restart 活性不能因持续写日志无限 KeepSlowStart"
        );
        let candidate_expired = RestartCandidate {
            recently_active: false,
            ..candidate_within
        };
        assert_eq!(
            plan_restart_probe(Some(&candidate_expired)),
            RestartPlan::RestartNow { pid: 4242 }
        );
    }

    #[test]
    fn inspect_restart_candidate_handles_missing_and_reused_pid() {
        let home = std::env::temp_dir().join(format!(
            "dsh-restart-inspect-{}-{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::create_dir_all(&home).expect("temp home");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let log = home.join("kernel.log");
        assert!(
            inspect_restart_candidate("dsh", "missing-instance", &log).is_none(),
            "没有账本记录时应按新鲜启动处理"
        );
        lifecycle_state::record_launch(
            "dsh",
            "reused-pid",
            std::process::id(),
            3091,
            Some("0.8.10"),
        );
        let candidate = inspect_restart_candidate("dsh", "reused-pid", &log)
            .expect("有账本记录就产出一份探测摘要");
        assert_eq!(
            candidate.identity,
            RestartIdentity::Gone,
            "当前进程不是 dsh 内核（NotOurs）应映射为 Gone 而不是 Unknown"
        );
        assert_eq!(
            plan_restart_probe(Some(&candidate)),
            RestartPlan::StartFresh
        );
        drop(_guard);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn log_activity_ignores_another_instance_whose_id_extends_the_prefix() {
        let dir = std::env::temp_dir().join(format!(
            "dsh-log-activity-prefix-{}-{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::create_dir_all(&dir).expect("temp log dir");
        let own = dir.join("dev-dsh-foo-kernel-2026-12-30.log");
        let other = dir.join("dev-dsh-foo-kernel-kernel-2026-12-31.log");
        std::fs::write(&own, "own day\n").expect("write own log");
        let before = latest_log_write_epoch_ms(&own).expect("own log activity");
        std::thread::sleep(std::time::Duration::from_millis(25));
        std::fs::write(&other, "other instance progress\n").expect("write other log");
        assert_eq!(
            latest_log_write_epoch_ms(&own),
            Some(before),
            "另一个实例（id 以本实例名开头）的日志写入不能算作本实例的进度"
        );
        let same = dir.join("dev-dsh-foo-kernel-2026-12-31.log");
        std::thread::sleep(std::time::Duration::from_millis(25));
        std::fs::write(&same, "own next day\n").expect("write own next-day log");
        assert!(
            latest_log_write_epoch_ms(&own).is_some_and(|after| after > before),
            "同一实例跨日的日志写入仍必须算作进度"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn expected_marker_helpers_refuse_non_kernel_pid_and_mismatched_rollback() {
        let home = std::env::temp_dir().join(format!(
            "dsh-expected-marker-{}-{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::create_dir_all(&home).expect("temp home");
        let _guard = crate::tests::scoped_xlink_home(&home);
        lifecycle_state::record_launch(
            "dsh",
            "marker-test",
            std::process::id(),
            3091,
            Some("0.8.10"),
        );
        // 当前测试进程不是 dsh 内核：mark_expected_exit_if_kernel 必须拒绝写标记。
        assert!(!mark_expected_exit_if_kernel(
            "dsh",
            "marker-test",
            std::process::id(),
            Some(3091),
            ExpectedExitReason::UserStop,
        ));
        assert!(lifecycle_state::read_record("dsh", "marker-test")
            .expect("record")
            .expected_exit
            .is_none());
        // 只有匹配 pid 才能写/回滚，防止旧进程的停止动作误伤新启动凭据。
        assert!(lifecycle_state::mark_expected_exit(
            "dsh",
            "marker-test",
            Some(std::process::id()),
            ExpectedExitReason::Restart,
        ));
        assert!(
            !lifecycle_state::clear_expected_exit("dsh", "marker-test", Some(4242)),
            "pid 不匹配不得清掉当前进程的标记"
        );
        assert!(lifecycle_state::read_record("dsh", "marker-test")
            .expect("record")
            .expected_exit
            .is_some());
        assert!(lifecycle_state::clear_expected_exit(
            "dsh",
            "marker-test",
            Some(std::process::id())
        ));
        assert!(lifecycle_state::read_record("dsh", "marker-test")
            .expect("record")
            .expected_exit
            .is_none());
        drop(_guard);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn stop_with_expected_exit_rolls_back_marker_only_when_stop_fails() {
        let home = std::env::temp_dir().join(format!(
            "dsh-stop-rollback-helper-{}-{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::create_dir_all(&home).expect("temp home");
        let _guard = crate::tests::scoped_xlink_home(&home);
        lifecycle_state::record_launch("dsh", "rollback-helper", 4242, 3091, Some("0.8.10"));
        assert!(lifecycle_state::mark_expected_exit(
            "dsh",
            "rollback-helper",
            Some(4242),
            ExpectedExitReason::UserStop,
        ));
        let failed: Result<(), &str> =
            stop_with_expected_exit("dsh", "rollback-helper", 4242, true, || Err("still alive"));
        assert_eq!(failed, Err("still alive"));
        assert!(
            lifecycle_state::read_record("dsh", "rollback-helper")
                .expect("record")
                .expected_exit
                .is_none(),
            "停止失败必须回滚预期退出标记，保留后续真实崩溃归因"
        );
        assert!(lifecycle_state::mark_expected_exit(
            "dsh",
            "rollback-helper",
            Some(4242),
            ExpectedExitReason::UserStop,
        ));
        let succeeded: Result<(), &str> =
            stop_with_expected_exit("dsh", "rollback-helper", 4242, true, || Ok(()));
        assert!(succeeded.is_ok());
        assert!(
            lifecycle_state::read_record("dsh", "rollback-helper")
                .expect("record")
                .expected_exit
                .is_some(),
            "停止成功保留预期退出标记，下次对账不报崩溃"
        );
        drop(_guard);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn production_stop_paths_wire_expected_exit_rollback_helper() {
        fn section(source: &str, start: &str, end: &str) -> String {
            let start_idx = source
                .find(start)
                .unwrap_or_else(|| panic!("缺少函数起点 {start}"));
            let rest = &source[start_idx..];
            let end_idx = rest.find(end).unwrap_or(rest.len());
            rest[..end_idx].to_string()
        }
        let commands = include_str!("../commands.rs");
        assert!(
            section(
                commands,
                "pub async fn stop_kernel(",
                "pub async fn notification_status("
            )
            .contains("stop_with_expected_exit"),
            "stop_kernel 的停止失败分支必须走统一回滚 helper"
        );
        assert!(
            section(
                include_str!("lifecycle.rs"),
                "pub(crate) fn stop_instance_with_reason(",
                "pub fn instance_workbench_pid("
            )
            .contains("stop_with_expected_exit"),
            "stop_instance_with_reason 的停止失败分支必须走统一回滚 helper"
        );
        assert!(
            section(
                include_str!("mcode_service.rs"),
                "fn stop_inner(",
                "#[cfg(test)]"
            )
            .contains("stop_with_expected_exit"),
            "MiniMax stop_inner 的停止失败分支必须走统一回滚 helper"
        );
        assert!(
            section(
                include_str!("../lib.rs"),
                "if let Some(state) = handle.try_state::<AppState>()",
                "notify::task::stop_watcher();"
            )
            .contains("stop_with_expected_exit"),
            "退出清理的停止失败分支必须走统一回滚 helper"
        );
        let guard = include_str!("../diagnostics/guard.rs");
        let watchdog = section(guard, "fn settle_watchdog_stop_with(", "enum BootVerdict");
        assert!(
            watchdog.contains("stop_with_expected_exit"),
            "DSH 看门狗 Hung/Aborted 的停止失败分支必须走统一回滚 helper"
        );
        assert!(
            watchdog.contains("StopOutcome::Stopped") && !watchdog.contains("child.wait()"),
            "看门狗只有确认 Stopped 才写预期标记，且不得无界 child.wait()"
        );
        let boot = section(guard, "let verdict = watch_child(", "Err(failure) => {");
        assert!(
            boot.matches("settle_watchdog_stop_note(").count() >= 2,
            "boot_once 的 Hung 与 Aborted 分支都必须经 settle_watchdog_stop_note 收尾"
        );
        assert!(
            guard.contains("consume_attached_prior_crash(deps.data_dir, &incident);")
                && guard.matches("publish_recovered_incident(").count() >= 3,
            "两个 recovered 成功分支都必须经 publish_recovered_incident 静默消费 pending 崩溃摘要"
        );
    }

    #[test]
    fn orphan_recovery_marks_expected_and_rolls_back_on_failure() {
        let home = std::env::temp_dir().join(format!(
            "dsh-orphan-ledger-{}-{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::create_dir_all(&home).expect("temp home");
        let _guard = crate::tests::scoped_xlink_home(&home);
        lifecycle_state::record_launch("dsh", "default-dev", 4242, 3091, Some("0.8.10"));
        assert!(begin_orphan_recovery("dsh", "default-dev", 4242));
        assert_eq!(
            lifecycle_state::read_record("dsh", "default-dev")
                .and_then(|record| record.expected_exit)
                .map(|exit| exit.reason),
            Some(ExpectedExitReason::OrphanRecovery)
        );
        // 回收失败（进程仍存活 / Unknown）：回滚预期标记，后续崩溃仍要上报。
        rollback_orphan_recovery("dsh", "default-dev", 4242);
        assert!(lifecycle_state::read_record("dsh", "default-dev")
            .expect("record")
            .expected_exit
            .is_none());
        // 成功路径保留 OrphanRecovery → 对账按 Expected 清理，不报崩溃。
        assert!(begin_orphan_recovery("dsh", "default-dev", 4242));
        let outcome = lifecycle_state::reconcile_previous("dsh", "default-dev", |_, _| {
            lifecycle_state::Liveness::Gone
        });
        assert!(matches!(
            outcome,
            lifecycle_state::ReconcileOutcome::Expected {
                reason: ExpectedExitReason::OrphanRecovery,
                ..
            }
        ));
        drop(_guard);
        let _ = std::fs::remove_dir_all(&home);
    }
}
