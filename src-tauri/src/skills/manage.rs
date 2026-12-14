//! 社区技能管理：在 dsh home 下维护中央库，将单个技能落地到 kernel 的用户级
//! skill 根目录，并提供更新检查。
//!
//! 技能是纯指令数据（一个 `SKILL.md` 目录包或一个带 YAML frontmatter 的扁平
//! Markdown 文件），不是代码：无需构建，也不涉及 profile 配置。
//! kernel 的 `dsh-skill-filesystem` provider 直接扫描 `<DSH_HOME>/skills`
//!（user-dsh 根目录）并用 chokidar 监听，外壳链接到该根目录的技能会被每一个
//! 已安装的 kernel 版本实时发现——无需按 kernel 版本逐一落地，也无需重启。
//! 安装单位是包（npm tarball、git 仓库、本地文件夹）；落地与启用/停用的
//! 粒度是单个技能。
//!
//! 设计说明：桌面交付物的 docs/features/extensions/skill-management.md。

use crate::pkg;
use crate::pkg::fetch::git_latest_tag;
use crate::pkg::fetch::git_remote_head;
use crate::pkg::fetch::is_newer_than;
use crate::pkg::fetch::looks_like_semver;
use crate::pkg::fetch::new_staging_dir;
use crate::pkg::fetch::remove_link;
use crate::pkg::fetch::split_npm_spec;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::pkg::fetch::{stamp_id_marker, write_source_marker, ID_MARKER};
use crate::pkg::releases::http_get_npm_latest;
use crate::shell::error::{io_error_guidance, AppError};
use crate::shell::link::retry_transient;
use crate::shell::paths;
use crate::shell::process::run_capture;
use crate::skills::store_lock::StealPolicy;

/// 外壳的清单文件，位于中央库目录内（`paths::skills_store_root()`）。
/// 保留为常量便于所有 store I/O 引用同一个名字——P5 起中央库目录由
/// `paths::skills_store_root()` 解析为 `skills/packages/`，原 `skills-store/`
/// 子目录名废弃（旧 `~/.dsh/skills-store/` 仅作只读兼容，不再自动搬入）。
const STORE_FILE: &str = "store.json";
/// 每个中央库条目内的单包获取标记。
/// 技能目录包被识别的最大目录深度（相对包根目录，0 层子目录即深度 0）。
/// 覆盖根目录的目录包以及常见的 monorepo 布局（`skills/<name>/SKILL.md`），
/// 而不必遍历整棵树。
const SCAN_MAX_DEPTH: usize = 3;
/// 用户可写的 spec 前缀，用于强制按本地文件夹解析。
const LOCAL_PREFIX: &str = "local:";

// --- 数据模型 ------------------------------------------------------------

/// 在已安装的包中发现的一个技能。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillEntry {
    /// frontmatter 中的名字，kebab-case；同时也是活动根中的条目名。
    pub name: String,
    pub description: String,
    /// 相对包根的路径（使用 `/` 分隔），指向目录包目录或扁平 `.md` 文件。
    /// 对 UI 不透明；相对包目录解析。
    pub path: String,
    /// 技能此刻是否已链接到活动根。
    pub enabled: bool,
    /// 上次物化后活动根条目的内容指纹（sha256 十六进制）。
    ///
    /// 这是 copy 模式唯一可用的所有权证据：Windows 上未开启「开发者模式」的
    /// 普通用户拿不到符号链接权限，link 必然回退成 copy，而活动根里留下的是
    /// 一份真实副本——没有指纹就再也无法安全地判断「这个条目归我所有，可以
    /// 卸载」，卸载会静默变成空操作。链接模式同样记录它，这样即使链接之后被
    /// 换成了副本，所有权判定依然成立。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub materialized_sha256: Option<String>,
    /// 是否接入 MiniMax 内核；`None` = 加这个标记之前的老清单，跟随 `enabled`。
    ///
    /// 安装与中央库是全局的，两个内核各按自己的开关取用：这里只决定下一次
    /// 启动 MiniMax 时同不同步这份技能，不影响 DSH 的活动视图（反之亦然）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcode_enabled: Option<bool>,
}

impl SkillEntry {
    /// MiniMax 此刻是否该读到这份技能。老清单没有标记时跟随 DSH 的启用状态
    /// ——那正是加标记之前的行为。
    pub(crate) fn syncs_to_mcode(&self) -> bool {
        self.mcode_enabled.unwrap_or(self.enabled)
    }
}

/// 中央库中的一个已安装技能包。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillStoreItem {
    /// 文件系统安全的包标识（包/仓库/文件夹名）。
    pub id: String,
    /// 显示名（npm 包名、仓库简写或文件夹名）。
    pub name: String,
    /// 获取来源：npm、git 或 local。
    pub origin: String,
    /// npm spec / git URL / 本地文件夹的绝对路径。
    pub source: String,
    pub installed_version: String,
    /// 已知的最新版本，由 check_updates 刷新；local 来源永不设置。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
    /// 期望的落地模式：link 或 copy。
    pub mode: String,
    /// 实际在磁盘上使用的模式（可能因回退而不同）。
    pub actual_mode: String,
    /// 来源是否锁定版本（npm @version / git #tag）；本地文件夹始终为 true。
    pub pinned: bool,
    /// 自 epoch 起的秒数，用于展示。
    pub installed_at: String,
    /// 最近一次获取时自 epoch 起的秒数，用于展示。
    pub updated_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// 在安装/更新时此包内发现的技能。
    pub skills: Vec<SkillEntry>,
}

/// 持久化的中央库文档。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillStore {
    #[serde(rename = "schemaVersion")]
    pub schema_version: u32,
    pub items: Vec<SkillStoreItem>,
    #[serde(rename = "lastCheckedAt", skip_serializing_if = "Option::is_none")]
    pub last_checked_at: Option<String>,
    /// 最近一次 reconcile/materialize 失败，向 UI 暴露的信息（如有）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

impl Default for SkillStore {
    fn default() -> Self {
        Self {
            schema_version: 1,
            items: Vec::new(),
            last_checked_at: None,
            warning: None,
        }
    }
}

/// 在一个包行内渲染的一条技能记录。
#[derive(Debug, Clone, Serialize)]
pub struct SkillEntryView {
    pub name: String,
    pub description: String,
    pub enabled: bool,
    /// MiniMax 是否接入这份技能（老清单按 DSH 的启用状态解释）。
    pub mcode_enabled: bool,
    /// 期望的条目是否实际存在于活动根中。
    pub present: bool,
}

/// 管理 UI 渲染的一行（对应一个已安装的包）。
#[derive(Debug, Clone, Serialize)]
pub struct SkillRow {
    pub id: String,
    pub name: String,
    pub origin: String,
    pub source: String,
    pub installed_version: String,
    pub latest_version: Option<String>,
    pub pinned: bool,
    pub desired_mode: String,
    pub actual_mode: String,
    pub skills: Vec<SkillEntryView>,
    pub repo_url: Option<String>,
    pub description: Option<String>,
    pub installed_at: String,
    pub updated_at: String,
    /// 应用内置快照的可读版本（`0.15.51 (6b545a7)`）；只有内置包才给。
    pub builtin_version: Option<String>,
    /// 应用内置快照的 commit 短 hash。前端据此与 `installed_version` 比较来
    /// 决定显不显示「回退到内置版本」，**不得**自己去解析 `builtin_version`
    /// 那个给人看的字符串。
    pub builtin_commit: Option<String>,
    /// 该包是否用**包级总开关**呈现启用范围（当前只有 pstack 镜像包）。
    /// 判据在后端（`builtin::is_package_toggle_id`）：前端据此决定渲染一行
    /// 总开关还是逐技能开关，不自己比对 URL/id。
    pub package_toggle: bool,
}

/// 管理 UI 的技能聚合状态。
#[derive(Debug, Clone, Serialize)]
pub struct SkillStatus {
    pub rows: Vec<SkillRow>,
    /// kernel 读取的用户技能根的展示路径。
    pub skills_root: String,
    /// 技能中央库（已校验源包）的展示路径。UI 的存储位置提示必须**读这份
    /// 数据**：面板此前把 `~/.dsh/skills-store/` 写死在前端，而 P5 之后中央库
    /// 早已搬到 `skills/packages/`，提示指着一个壳根本不再读的目录。
    pub store_root: String,
    /// 已知存在更新版本的包数量。
    pub updates: usize,
    pub last_checked_at: Option<String>,
    pub warning: Option<String>,
    /// 被更高优先级根盖住的活动条目。告警文案是给人读的，这里是给按钮读的：
    /// UI 据此决定要不要给出「移走被盖住的条目」，**不得**去解析 warning 字符串。
    pub shadowed: Vec<crate::skills::skill_shadow::ShadowedEntry>,
    /// 活动视图里被同名条目占住、启用必然失败的条目。判据在后端（`skill_conflict`），
    /// 面板据它决定要不要给「移走冲突条目」，**不得**去解析 warning 字符串。
    pub conflicts: Vec<crate::skills::skill_conflict::ConflictEntry>,
}

#[derive(Debug, Clone)]
pub struct SkillSpec {
    pub origin: String,
    /// npm 包名、git URL 或本地文件夹的绝对路径。
    pub source: String,
    /// 可选的版本锁定（npm semver）或 git tag。
    pub pin: Option<String>,
    /// 文件系统安全的中央库 id。
    pub id: String,
    /// 显示名。
    pub name: String,
    /// git 来源下用户可见的仓库 URL。
    pub repo_url: Option<String>,
}

/// 解析出的单个包更新检查结果。
#[derive(Debug, Clone, Serialize)]
pub struct SkillUpdateInfo {
    pub id: String,
    pub latest: Option<String>,
    pub error: Option<String>,
}

// --- 路径 ------------------------------------------------------------------

/// 用户的操作系统主目录（Unix 上的 `$HOME`，Windows 上的 `%USERPROFILE%`），
/// 与 kernel.rs 自身的回退链保持一致。
fn os_home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 将开头的 `~` 组件展开为操作系统主目录。`DSH_HOME="~/…"` 仍受支持，
/// 与 kernel 的 `resolveDshHome` 中波浪号展开行为一致。
fn expand_tilde(path: &Path) -> PathBuf {
    let Some(Component::Normal(first)) = path.components().next() else {
        return path.to_path_buf();
    };
    if first != "~" {
        return path.to_path_buf();
    }
    let rest = path.strip_prefix("~").unwrap_or(path);
    os_home().join(rest)
}

/// 被启动的 kernel 自行解析出的 dsh home（`DSH_HOME` 环境变量或 `~/.dsh`）。
/// 外壳必须写入 kernel 实际读取的那个目录，因此这里镜像 kernel 的解析顺序，
/// 而不从外壳的数据目录派生（`DSH_DESKTOP_DATA_DIR` 可能将其重定向到别处）。
pub(crate) fn resolve_home() -> PathBuf {
    expand_tilde(
        &std::env::var_os("DSH_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| os_home().join(".dsh")),
    )
}

/// 中央库根目录：`paths::skills_store_root()` 即
/// `<xlink_home>/skills/packages/`。`home` 形参保留仅为兼容既有调用站点——
/// 当前活动视图里**实际存在**的条目名（排序后）。
///
/// 快照模块要的是「内核此刻会读到哪些技能」，而活动目录本身就是那个
/// 事实——它可能被用户手工删过、与中央库记录不一致（面板会显示「未同步」）。
/// 所以这里读目录而不是读中央库：中央库记的是"装了什么"，活动目录记的是
/// "现在生效什么"，环境指纹要的是后者。
pub fn active_entry_names() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(paths::skills_active_root())
        .map(|dir| {
            dir.flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| !n.starts_with('.'))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// 「包 id / 条目名」形式的**已启用**技能引用（排序后）。
///
/// 与 [`active_entry_names`] 分工明确，别混用：
/// - 活动条目名回答「此刻内核读到哪些」——环境指纹用它，因为它认的是
///   **效果**，哪怕活动目录被人手工改过也照样如实反映；
/// - 本函数回答「哪些开关是开的、分别属于哪个包」——**恢复**必须用它，因为
///   只知道条目名无法反推包；[`set_enabled`] 的入参就是 (包 id, 条目名)。
///
/// 指纹只认效果、恢复只认来源，两者都要，所以两个都记。
pub fn enabled_skill_refs() -> Vec<String> {
    let mut refs: Vec<String> = load_store(&crate::shell::paths::dirs_home())
        .items
        .iter()
        .flat_map(|item| {
            item.skills
                .iter()
                .filter(|entry| entry.enabled)
                .map(move |entry| format!("{}/{}", item.id, entry.name))
        })
        .collect();
    refs.sort();
    refs
}

/// 中央库里是否还存在这个包的这条技能。
///
/// 环境恢复（[`crate::diagnostics::snapshot`]）在**用户确认之前**就要如实回答"这条能不能
/// 恢复"——包里没这条技能时，恢复是无源之水，事后才告诉用户等于让他在
/// 不知情的情况下拿到一次不完整的还原。
pub fn skill_exists(pkg_id: &str, entry_name: &str) -> bool {
    load_store(&crate::shell::paths::dirs_home())
        .items
        .iter()
        .find(|item| item.id == pkg_id)
        .is_some_and(|item| item.skills.iter().any(|entry| entry.name == entry_name))
}

/// P5 起中央库严格走 Xlink home，活动视图独立走 `paths::skills_active_root()`。
pub fn store_dir(_home: &Path) -> PathBuf {
    paths::skills_store_root()
}

fn store_file(_home: &Path) -> PathBuf {
    paths::skills_store_root().join(STORE_FILE)
}

fn store_pkg_dir(_home: &Path, id: &str) -> PathBuf {
    paths::skills_store_root().join(id)
}

/// kernel 读取的共享活动视图（`paths::skills_active_root()` 即
/// `<xlink_home>/skills/active/`）：所有已接入该目录的 DSH 实例共享同一份
/// 视图（v1 全局共享）。`home` 形参保留仅为兼容既有调用站点。
pub fn skills_root(_home: &Path) -> PathBuf {
    paths::skills_active_root()
}

/// 单个技能在**给定根**下的落点：目录包以其 frontmatter 名建目录，扁平文件
/// 变为 `<name>.md`，使条目读起来就像技能本身。落点算术与「活动根在哪」分成
/// 两处，是为了让判据能在临时目录上跑（测试不许碰用户真实数据）。
pub(crate) fn target_path_in(active: &Path, entry: &SkillEntry) -> PathBuf {
    if entry.path.ends_with(".md") {
        active.join(format!("{}.md", entry.name))
    } else {
        active.join(&entry.name)
    }
}

/// 活动根里的那一份。
pub(crate) fn skill_target_path(_home: &Path, entry: &SkillEntry) -> PathBuf {
    target_path_in(&paths::skills_active_root(), entry)
}

/// 将包/仓库/文件夹名映射为文件系统安全的中央库 id。规则与插件中央库一致：
/// 斜杠变为双下划线；空段或 `.`/`..` 段直接拒绝。
fn id_for_name(raw: &str) -> Result<String, AppError> {
    let name = raw.trim();
    if name.is_empty() || name.len() > 200 {
        return Err(AppError::Skill("技能包名称为空或过长".into()));
    }
    for part in name.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(AppError::Skill(format!(
                "非法的技能包名称 {name:?}（包含空段或 ..）"
            )));
        }
    }
    Ok(name.replace('/', "__"))
}

// --- 中央库持久化 -----------------------------------------------------------

/// **写路径**取中央库的完整互斥（进程内 + 跨进程），拿不到就报错。
///
/// 这里**刻意没有**一把"只有进程内"的锁可拿。中央库与活动视图是两个壳共享的
/// （有意选的，见 AGENTS.md），只有进程内锁时两个壳各读各改各写同一份
/// `store.json`，后写的把先写的整条覆盖；而只有跨进程锁时同进程两个线程又各拿
/// 一把互相看不见的文件锁。两者必须成对，所以由
/// [`crate::skills::store_lock::lock_both`] 一手包办，拿不出"半把"。
///
/// 写路径一律 [`StealPolicy::Fail`]：抢锁等于两个进程并发改 `store.json`，而那正是
/// 这把锁存在的理由。要用 `Steal` 的只有启动对账那种可推迟的只读路径，它自己调
/// [`crate::skills::store_lock::lock_both`]。薄封装让「写路径必须 Fail」成为
/// 默认：五个调用点写同一个 helper，比五处各写一遍策略更难写错。
pub(crate) fn lock_store_write(
    home: &Path,
) -> Result<crate::skills::store_lock::StoreGuard, AppError> {
    crate::skills::store_lock::lock_both(&store_dir(home), StealPolicy::Fail)
        .map_err(AppError::Skill)
}

/// 技能清单的读写上下文。损坏必须中止：把损坏当成空清单会让启动对账
/// （`reconcile_home`）认为活动根里所有指向中央库的条目都是孤儿链接并逐个
/// 删除，运行中的内核随即丢掉全部技能。
const STORE_STATE: crate::shell::state::StateCtx = crate::shell::state::StateCtx {
    corrupt: |reason| {
        format!(
            "技能清单损坏，为避免删除已安装技能的链接，本次操作已中止（{reason}）。请修复或删除该文件后重试；已装技能的链接不会被清理"
        )
    },
    kind: AppError::Skill,
};

/// 展示路径用的容错读取：文件不存在或损坏都返回空清单。
///
/// **只读**：任何"读-改-写"路径都必须用 [`load_store_checked`]。
pub fn load_store(home: &Path) -> SkillStore {
    crate::shell::state::load_lossy(&store_file(home))
}

/// 读-改-写路径用的读取：清单损坏时返回可操作的错误，而不是拿空清单覆盖
/// 用户的真实记录。
pub fn load_store_checked(home: &Path) -> Result<SkillStore, AppError> {
    crate::shell::state::load_checked(&store_file(home), STORE_STATE)
}

fn save_store_unlocked(home: &Path, store: &SkillStore) -> Result<(), AppError> {
    crate::shell::state::save(&store_file(home), store, STORE_STATE)
}

fn store_item(home: &Path, id: &str) -> Option<SkillStoreItem> {
    load_store(home)
        .items
        .into_iter()
        .find(|item| item.id == id)
}

fn upsert_item_unlocked(home: &Path, item: SkillStoreItem) -> Result<(), AppError> {
    let mut store = load_store_checked(home)?;
    if let Some(existing) = store.items.iter_mut().find(|i| i.id == item.id) {
        *existing = item;
    } else {
        store.items.push(item);
    }
    save_store_unlocked(home, &store)
}

fn remove_item_unlocked(home: &Path, id: &str) -> Result<(), AppError> {
    let mut store = load_store_checked(home)?;
    store.items.retain(|item| item.id != id);
    save_store_unlocked(home, &store)
}

// --- spec 解析 ------------------------------------------------------------

/// 判断输入是否为本地文件夹：显式前缀、波浪号形式、绝对 POSIX 路径、
/// `.` 相对路径或 Windows 盘符路径。`\\?\` verbatim 前缀同样被识别：
/// `parse_local_spec` 会把规范化路径作为包来源存储，而 Windows 上的
/// `canonicalize` 返回 verbatim 路径——少了这条分支，本地包的「更新」重新
/// 解析会落到 npm 名称校验逻辑并失败。
fn looks_like_local(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    lower.starts_with(LOCAL_PREFIX)
        || s.starts_with("~/")
        || s.starts_with('/')
        || s.starts_with("./")
        || s.starts_with("../")
        || s.starts_with(r"\\?\")
        || (s.len() >= 3
            && s.as_bytes()[1] == b':'
            && (s.as_bytes()[2] == b'\\' || s.as_bytes()[2] == b'/'))
}

/// 将安装请求解析为 SkillSpec。接受 npm 包名（可带 @version）、git URL
/// （https、git@ 或 owner/repo 简写，可选 #tag）以及本地文件夹路径
/// （`local:` 前缀、`~/…`、绝对路径或 Windows 盘符路径）。
pub fn parse_spec(raw: &str) -> Result<SkillSpec, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 500 {
        return Err(AppError::Skill("安装地址为空或过长".into()));
    }
    if looks_like_local(trimmed) {
        return parse_local_spec(trimmed);
    }
    let s = trimmed.trim_end_matches('/');
    if s.starts_with("git@") || s.contains("://") || s.contains("github.com/") {
        let (url, pin) = match s.split_once('#') {
            Some((u, tag)) if !u.is_empty() && !tag.is_empty() => (u, Some(tag.to_string())),
            _ => (s, None),
        };
        let repo_url = s.contains("github.com/").then(|| url.to_string());
        let id = id_for_name(&pkg::fetch::repo_id_base(url))?;
        let name = url
            .trim_end_matches(".git")
            .rsplit('/')
            .next()
            .unwrap_or(url)
            .to_string();
        return Ok(SkillSpec {
            origin: "git".into(),
            source: url.to_string(),
            pin,
            id,
            name,
            repo_url,
        });
    }
    // owner/repo 简写：非 npm 样式（不含 @ 且含斜杠）按 GitHub 仓库处理。
    if s.contains('/') && !s.starts_with('@') {
        let id = id_for_name(s)?;
        return Ok(SkillSpec {
            origin: "git".into(),
            source: format!("https://github.com/{s}.git"),
            pin: None,
            id,
            name: s.rsplit('/').next().unwrap_or(s).to_string(),
            repo_url: Some(format!("https://github.com/{s}")),
        });
    }
    let (name, pin) = split_npm_spec(s).map_err(AppError::Skill)?;
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-._@/".contains(c))
    {
        return Err(AppError::Skill(format!("非法的 npm 包名 {raw:?}")));
    }
    let id = id_for_name(&name)?;
    Ok(SkillSpec {
        origin: "npm".into(),
        source: name.clone(),
        pin,
        id,
        name,
        repo_url: None,
    })
}

fn parse_local_spec(raw: &str) -> Result<SkillSpec, AppError> {
    let expanded = expand_tilde(Path::new(
        raw.strip_prefix(LOCAL_PREFIX)
            .unwrap_or(raw)
            .trim()
            .trim_matches('"'),
    ));
    let path = expanded.canonicalize().map_err(|e| {
        AppError::Skill(format!(
            "本地文件夹不存在或不可读：{}（{e}）",
            expanded.display()
        ))
    })?;
    if !path.is_dir() {
        return Err(AppError::Skill(format!(
            "本地来源必须是文件夹：{}",
            path.display()
        )));
    }
    let home = resolve_home();
    for guarded in [store_dir(&home), skills_root(&home)] {
        // 未创建的库也可能在来源内；先解析最近的已有祖先（包括符号链接）。
        let existing = guarded
            .ancestors()
            .find(|dir| dir.exists())
            .unwrap_or(&guarded);
        let base = existing.canonicalize().map_err(|e| {
            AppError::Skill(format!("无法确认技能库位置 {}：{e}", guarded.display()))
        })?;
        let guarded = base.join(guarded.strip_prefix(existing).expect("ancestor"));
        if path.starts_with(&guarded) || guarded.starts_with(&path) {
            return Err(AppError::Skill(format!(
                "本地来源与外壳管理目录不能相互包含：{}",
                guarded.display()
            )));
        }
    }
    let folder = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| AppError::Skill("无法从路径解析文件夹名".into()))?;
    Ok(SkillSpec {
        origin: "local".into(),
        source: path.to_string_lossy().into_owned(),
        pin: None,
        id: id_for_name(folder)?,
        name: folder.to_string(),
        repo_url: None,
    })
}

// --- frontmatter -----------------------------------------------------------

/// 判断 `name` 是否匹配 kernel 的 kebab-case 技能命名规则
/// （`^[a-z0-9]+(?:-[a-z0-9]+)*$`）。
pub(crate) fn is_kebab_case(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
}

/// 从技能文件开头的 YAML frontmatter 中抽取 `(name, description)`。
/// 这里是有意只解析顶层子集——安装一个外壳自身无法校验的技能会让用户在
/// 不知情的情况下看到一个不可见的技能，因此无法解析的 frontmatter
/// 会直接拒绝该候选，而不是信任它。
pub(crate) fn parse_skill_markdown(text: &str) -> Option<(String, String)> {
    let fm = crate::skills::skill_frontmatter::parse(text)?;
    let (name, description) = (fm.name?, fm.description?);
    (!name.is_empty() && !description.is_empty()).then_some((name, description))
}

// --- 包扫描 ---------------------------------------------------------------

/// 在包内发现的一个已校验技能。
#[derive(Debug, Clone)]
struct ScannedSkill {
    name: String,
    description: String,
    /// 相对包根的路径，使用 `/` 分隔，指向目录包目录（包含 SKILL.md）
    /// 或扁平 `.md` 文件。
    rel: String,
}

/// 扫描已获取的包以发现技能。包含 SKILL.md 的目录在 [`SCAN_MAX_DEPTH`]
/// 层数内被视为目录包候选；根目录下的扁平 `*.md` 文件也算候选。
/// kernel 会忽略的候选（缺少/无效 frontmatter、非 kebab 命名）通过
/// `warn` 暴露并跳过；扫描若没有产生任何可用技能，则视为错误。
fn scan_package_skills(
    pkg: &Path,
    warn: &mut dyn FnMut(&str),
) -> Result<Vec<ScannedSkill>, AppError> {
    let mut found = Vec::new();
    walk_package(pkg, pkg, 0, &mut found, warn)
        .map_err(|e| AppError::Io(format!("扫描技能包失败：{e}")))?;
    if found.is_empty() {
        return Err(AppError::Skill(
            "包内没有发现可用技能：需要 <名称>/SKILL.md 目录（≤3 层深）或顶层带 \
             name/description frontmatter 的 <名称>.md 文件"
                .into(),
        ));
    }
    // 同一个包内 frontmatter 名字重复，会在落地时产生歧义
    // （活动根中每个名字只能有一个条目），因此直接报错。
    let mut seen = std::collections::BTreeSet::new();
    for skill in &found {
        if !seen.insert(skill.name.clone()) {
            return Err(AppError::Skill(format!(
                "包内存在重名技能 {:?}（frontmatter name 冲突），请修正上游内容后重试",
                skill.name
            )));
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(found)
}

/// 包内会被物化的技能名（与安装/更新共用同一个扫描器）。
///
/// 内置 seed 在发布之前要回答「这些名字会不会在活动视图里撞上别人的技能」。
/// 判据必须与随后真正落地的那一组一致——读 bundle 的 `pstack-manifest.json`
/// 只能证明镜像仓当时列了什么，证明不了当前扫描器接受哪些。
pub(crate) fn scan_skill_names(dir: &Path) -> Result<Vec<String>, AppError> {
    let mut warnings = Vec::new();
    let scanned = scan_package_skills(dir, &mut |m| warnings.push(m.to_string()))?;
    Ok(scanned.into_iter().map(|s| s.name).collect())
}

fn walk_package(
    root: &Path,
    dir: &Path,
    depth: usize,
    found: &mut Vec<ScannedSkill>,
    warn: &mut dyn FnMut(&str),
) -> io::Result<()> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .map(|e| e.path())
        .collect();
    entries.sort();
    for path in entries {
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if file_name.starts_with('.') || file_name == "node_modules" {
            continue;
        }
        // 完全跳过符号链接：技能目录包应当是真实落盘的目录树，外壳随后落地
        // 时的 link/copy 目标就是条目本身。包内的符号链接（例如 blader/humanizer
        // v2.11.1 为 Claude Desktop 的 ZIP 上传增加的
        // `skills/humanizer/SKILL.md` → `../../SKILL.md`）会重复计入同一
        // 技能。跟随符号链接还可能越过扫描深度限制，落到包根之外。
        if fs::symlink_metadata(&path)
            .map(|md| md.file_type().is_symlink())
            .unwrap_or(false)
        {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/");
        if path.is_dir() {
            let skill_md = path.join("SKILL.md");
            // 感知符号链接：包含符号链接 SKILL.md 的目录不算目录包，
            // 尽管 `is_file()` 会跟随该链接。
            let bundle = fs::symlink_metadata(&skill_md)
                .map(|md| md.is_file() && !md.file_type().is_symlink())
                .unwrap_or(false);
            if bundle {
                match fs::read_to_string(&skill_md) {
                    Ok(text) => match parse_skill_markdown(&text) {
                        Some((name, description)) if is_kebab_case(&name) => {
                            found.push(ScannedSkill {
                                name,
                                description,
                                rel,
                            });
                        }
                        Some((name, _)) => warn(&format!(
                            "跳过 {rel}：frontmatter name {name:?} 不符合 kebab-case 规范，内核也会忽略它"
                        )),
                        None => warn(&format!(
                            "跳过 {rel}：SKILL.md 缺少 name/description frontmatter，内核也会忽略它"
                        )),
                    },
                    Err(e) => warn(&format!("跳过 {rel}：SKILL.md 不可读（{e}）")),
                }
                // 目录包独占其子树，不再下钻。
                continue;
            }
            if depth + 1 < SCAN_MAX_DEPTH {
                walk_package(root, &path, depth + 1, found, warn)?;
            }
        } else if depth == 0 && file_name.to_ascii_lowercase().ends_with(".md") {
            // 扁平候选。根目录下的 README.md 等文件没有技能 frontmatter，
            // kernel 同样会忽略——此处静默跳过。
            if let Ok(text) = fs::read_to_string(&path) {
                if let Some((name, description)) = parse_skill_markdown(&text) {
                    if is_kebab_case(&name) {
                        found.push(ScannedSkill {
                            name,
                            description,
                            rel,
                        });
                    } else {
                        warn(&format!(
                            "跳过 {rel}：frontmatter name {name:?} 不符合 kebab-case 规范"
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

// --- 获取 -----------------------------------------------------------------
/// 递归地将 source 复制到 target，若已存在则替换。
///
/// 递归复制目录——委托到 [`pkg::copy_tree`]（共享层）。Skills 场景下
/// 符号链接必须跳过（pnpm 的 node_modules 全是 symlink，跟随会把整棵
/// 包外目录拷进中央库）。
fn copy_tree(source: &Path, target: &Path) -> io::Result<()> {
    pkg::fetch::copy_tree(source, target)
}

/// 暂存获取目录的前缀，镜像插件中央库的防崩溃交换术语：
/// `.tmp-*` 表示获取中，`.new-*` 表示已校验，`.backup-*` 表示交换期间
/// 先前活跃的目录树。前导的点让暂存目录不出现在任何扫描器与文件列表中。
const TMP_PREFIX: &str = ".tmp-";
const NEW_PREFIX: &str = ".new-";
const BACKUP_PREFIX: &str = ".backup-";

/// 一次发布之后 `latest_version`（「有更新」角标的来源）怎么处理。
///
/// 这里必须是三态而不是布尔：`bool` 只有「跟到新版本」与「清空」两种，而
/// **应用升级自动重种**恰恰是第三种——它既不该清掉用户原本看到的更新提示
/// （那会在升级应用后凭空消失一个「→ 新版本」角标），也不该把 latest 跟成
/// 刚装上的版本（那等于宣称「可更新到当前版本」）。改名成三态后，三条路径
/// 各自写死自己的语义，不用再靠调用方脑补一个 bool 的含义。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LatestPolicy {
    /// 正常安装 / 更新：把 latest 跟到刚发布的版本，清掉旧的「有更新」角标。
    SetToInstalled,
    /// 升级自动重种：保留原有 latest；若它恰好等于新装版本则清空。
    Preserve,
    /// 回退到内置版本：清空（旧更新版的角标必须立刻消失）。
    Clear,
}

/// 一次「发布到中央库」的内容来源与写回策略。
///
/// 联网安装/更新与内置快照（离线 bundle）共用同一条三段式链路
///（`.tmp-*` → 校验 → `.new-*` → 备份 → 正式目录），差别只在这几项：
/// 内容从哪儿来、版本串写什么、新技能的 MiniMax 默认值、以及回退特有的
/// 「解钉 + 清空 latest」。把这些差异收进一个值，好过让 builtin 模块再抄一套
/// 平行的发布/备份/回滚逻辑——那套逻辑一旦分叉，回滚语义就会悄悄不一致。
pub(crate) struct PublishOptions<'a> {
    /// 本地内容目录（内置快照 bundle 根）。`None` = 按 spec 的 origin 联网获取。
    local_dir: Option<&'a Path>,
    /// 本地内容的版本串（内置快照取 `mirrorCommit` 前 7 位）。
    local_version: Option<&'a str>,
    /// 本次**新出现**技能的 MiniMax 接入默认值（`None` = 老语义，跟随 enabled）。
    new_mcode_enabled: Option<bool>,
    /// `latest_version` 的写回策略，见 [`LatestPolicy`]。
    latest: LatestPolicy,
    /// 是否清掉 `pinned`（回退必须解钉，让后续更新与自动跟随重新成立）。
    unpin: bool,
}

impl PublishOptions<'static> {
    /// 普通联网安装/更新。
    pub(crate) fn remote() -> Self {
        Self {
            local_dir: None,
            local_version: None,
            new_mcode_enabled: None,
            latest: LatestPolicy::SetToInstalled,
            unpin: false,
        }
    }
}

impl<'a> PublishOptions<'a> {
    /// 首次内置 seed：全新技能全部启用，MiniMax 由所有者拍板显式关闭。
    pub(crate) fn builtin_seed(dir: &'a Path, version: &'a str) -> Self {
        Self {
            local_dir: Some(dir),
            local_version: Some(version),
            new_mcode_enabled: Some(false),
            latest: LatestPolicy::SetToInstalled,
            unpin: false,
        }
    }

    /// 应用升级后的自动重种：保留用户已有的更新提示，不顺带解钉。
    pub(crate) fn builtin_reseed(dir: &'a Path, version: &'a str) -> Self {
        Self {
            local_dir: Some(dir),
            local_version: Some(version),
            new_mcode_enabled: Some(false),
            latest: LatestPolicy::Preserve,
            unpin: false,
        }
    }

    /// 回退到内置版本：保留逐技能开关，解钉并清空 latest。
    pub(crate) fn builtin_rollback(dir: &'a Path, version: &'a str) -> Self {
        Self {
            local_dir: Some(dir),
            local_version: Some(version),
            new_mcode_enabled: Some(false),
            latest: LatestPolicy::Clear,
            unpin: true,
        }
    }
}

/// 单次成功的「获取并发布」周期的结果。
struct FetchedPackage {
    /// 该包发布后的中央库目录。
    dir: PathBuf,
    /// 记录在来源标记中的版本字符串（npm semver、git tag 或 HEAD 哈希，
    /// 文件夹导入则为 `local`）。
    version: String,
    /// 在包内发现并通过校验的技能。
    skills: Vec<ScannedSkill>,
    /// 本次发布顶替掉的旧版本目录（仅更新已有包时存在）。**不在这里删**：
    /// 调用方要等 `store.json` 写成功后才删；发布之后的步骤失败时用它换回
    /// 旧版本，否则会出现「清单是旧版本、实际跑新内容、且无版本可回退」。
    backup: Option<PathBuf>,
}

/// 将一个包获取到中央库下某个 `.tmp-*` 暂存目录中，扫描其中的技能，
/// 再用插件中央库确立的三阶段原子改名覆盖到正式目录。任何一步崩溃，
/// 都可通过 [`reconcile`] 恢复已存在的包。
fn fetch_into_store(
    home: &Path,
    spec: &SkillSpec,
    opts: &PublishOptions<'_>,
    on_progress: &mut dyn FnMut(&str),
) -> Result<FetchedPackage, AppError> {
    let store = store_dir(home);
    fs::create_dir_all(&store).map_err(|e| AppError::Io(e.to_string()))?;
    let tmp = new_staging_dir(&store, TMP_PREFIX).map_err(|e| AppError::Io(e.to_string()))?;
    // `.dsh-id` 标记必须在 fetch_* 调用返回之后再写入：`git clone` 要求目标
    // 目录为空，若获取时该标记已存在，就会报 "destination path '...' already
    // exists and is not an empty directory" 失败；`npm` 的 tarball 解包与
    // `local` 复制即便标记存在也会直接覆盖，所以预先写标记过去只是 npm
    // 场景下的巧合。我们把 `tmp → new` 改名时标记会跟着内容一起过去，
    // 因此先 fetch 再写标记，让改名把它顺带带到新的暂存路径。

    let version = match (opts.local_dir, opts.local_version) {
        (Some(dir), Some(version)) => {
            copy_bundle_into(dir, &tmp, on_progress).map(|_| version.to_string())
        }
        _ => match spec.origin.as_str() {
            "npm" => fetch_npm(spec, &tmp, on_progress),
            "git" => fetch_git(spec, &tmp, on_progress),
            "local" => fetch_local(spec, &tmp, on_progress),
            other => Err(AppError::Skill(format!("未知来源 {other:?}"))),
        },
    };

    let version = match version {
        Ok(v) => v,
        Err(e) => {
            let _ = fs::remove_dir_all(&tmp);
            return Err(e);
        }
    };
    stamp_id_marker(&tmp, &spec.id).map_err(|e| AppError::Io(e.to_string()))?;

    on_progress("正在扫描包内技能并校验 frontmatter");
    let mut warnings: Vec<String> = Vec::new();
    let scanned = match scan_package_skills(&tmp, &mut |m| warnings.push(m.to_string())) {
        Ok(scanned) => scanned,
        Err(e) => {
            let _ = fs::remove_dir_all(&tmp);
            return Err(e);
        }
    };
    for w in &warnings {
        on_progress(w);
    }

    // 让 .new-* 只包含可完整发布的版本；写标记失败时还没动旧目录。
    if let Err(error) = write_source_marker(&tmp, &spec.id, &spec.origin, &spec.source, &version) {
        let _ = fs::remove_dir_all(&tmp);
        return Err(error);
    }
    let new = new_staging_dir(&store, NEW_PREFIX).map_err(|e| AppError::Io(e.to_string()))?;
    if let Err(e) = retry_transient(&mut || fs::rename(&tmp, &new)) {
        // tmp 中仍保留已扫描的内容，留给 reconcile 兜底。
        return Err(AppError::Io(format!("将暂存目录提升到 .new-* 失败：{e}")));
    }

    let final_dir = store_pkg_dir(home, &spec.id);
    let backup = if final_dir.exists() {
        let backup =
            new_staging_dir(&store, BACKUP_PREFIX).map_err(|e| AppError::Io(e.to_string()))?;
        let mut attempted = false;
        if let Err(e) = retry_transient(&mut || {
            if attempted {
                on_progress("正在重试备份旧版本");
            }
            attempted = true;
            fs::rename(&final_dir, &backup)
        }) {
            let _ = fs::remove_dir(&backup);
            let _ = fs::remove_dir_all(&new);
            return Err(AppError::Io(format!(
                "无法备份旧版本（{}）：{e}。旧版本未替换，请关闭可能占用目录的程序后重试。{}",
                final_dir.display(),
                io_error_guidance(&e),
            )));
        }
        if let Err(e) = stamp_id_marker(&backup, &spec.id) {
            eprintln!(
                "dsh-xlink: warning, could not stamp id marker on backup of {}: {e}",
                spec.id
            );
        }
        Some(backup)
    } else {
        None
    };

    if let Err(e) = retry_transient(&mut || fs::rename(&new, &final_dir)) {
        if let Some(backup) = &backup {
            if let Err(restore) = retry_transient(&mut || fs::rename(backup, &final_dir)) {
                return Err(AppError::Io(format!(
                    "发布新版本失败：{e}；回滚失败：{restore}。旧版本仍在 {}，可重启应用恢复",
                    backup.display(),
                )));
            }
            return Err(AppError::Io(format!("发布新版本失败，已回滚到旧版本：{e}")));
        }
        let _ = fs::remove_dir_all(&new);
        return Err(AppError::Io(format!("发布新版本失败：{e}")));
    }

    on_progress(&format!(
        "发现 {} 个技能：{}",
        scanned.len(),
        scanned
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join("、")
    ));
    Ok(FetchedPackage {
        dir: final_dir,
        version,
        skills: scanned,
        backup,
    })
}

fn fetch_npm(
    spec: &SkillSpec,
    dest: &Path,
    on_progress: &mut dyn FnMut(&str),
) -> Result<String, AppError> {
    crate::pkg::fetch::fetch_npm_package(&spec.source, spec.pin.as_deref(), dest, on_progress)
        .map_err(AppError::Skill)
}

fn fetch_git(
    spec: &SkillSpec,
    dest: &Path,
    on_progress: &mut dyn FnMut(&str),
) -> Result<String, AppError> {
    if !matches!(run_capture("git", &["--version"]), Ok((true, _))) {
        return Err(AppError::Skill(
            "未找到 git（git 来源的技能包需要 git；请先安装 git）".into(),
        ));
    }
    // 锁定版本的 spec 直接使用其 tag；未锁定的仓库安装最高的 semver tag，
    // 以便 `installed_version` 可被 check_updates 正确比较。
    // 没有任何 semver tag 的仓库回退到默认分支（HEAD 哈希）。
    let branch = match spec.pin.as_ref() {
        Some(tag) => Some(tag.clone()),
        None => match git_latest_tag(&spec.source) {
            Ok(Some(tag)) => Some(tag),
            Ok(None) => None,
            Err(e) => return Err(AppError::Skill(format!("查询最新 tag 失败：{e}"))),
        },
    };

    on_progress(&format!("正在克隆 {}", spec.source));
    // clone 的编排（命令构造 / 流式捕获 / 超时文案 / 无 tag 时记 HEAD 短 hash）
    // 与插件侧共用 `pkg::fetch::shallow_clone`——两边此前逐字重复，连超时文案都是
    // 同一个字符串。副作用是技能侧也拿到了插件侧那套 git 探测与「摘 git 自己说的
    // 那行失败原因」的策略（原来只取最后一行非空输出，git 的 `repository not
    // found` 常被后续进度行挤掉）。
    crate::pkg::fetch::shallow_clone(&spec.source, dest, branch.as_deref(), on_progress)
        .map_err(AppError::Skill)
}

fn fetch_local(
    spec: &SkillSpec,
    dest: &Path,
    on_progress: &mut dyn FnMut(&str),
) -> Result<String, AppError> {
    on_progress(&format!("正在复制本地文件夹 {}", spec.source));
    let source = Path::new(&spec.source);
    if let Err(e) = copy_tree(source, dest) {
        let _ = fs::remove_dir_all(dest);
        return Err(AppError::Skill(format!("复制本地文件夹失败：{e}")));
    }
    // 复制进来的 .git 目录在这里毫无用处，还会撑大中央库。
    let _ = fs::remove_dir_all(dest.join(".git"));
    Ok(String::from("local"))
}

/// 把内置快照 bundle 的内容复制进暂存目录。
///
/// 与 `fetch_local` 的差别有三点，都是内置交付特有的：
/// 1. 复制时排除 `bundle-manifest.json`——那是应用侧元数据（tag/commit/逐文件
///    sha256），不是镜像包内容，进了中央库就会被当成用户可见的文件；
/// 2. 排除 `.git` / `.staging` / `.github`（镜像仓自身文件，发布脚本已剔除，
///    这里兜住 `PSTACK_BUNDLE_DIR` 直指镜像 checkout 的开发场景）；
/// 3. 版本串不走这里——内置快照的版本是 `mirrorCommit` 前 7 位，由调用方给。
fn copy_bundle_into(
    source: &Path,
    dest: &Path,
    on_progress: &mut dyn FnMut(&str),
) -> Result<(), AppError> {
    on_progress(&format!("正在读取内置快照 {}", source.display()));
    if let Err(e) = copy_tree(source, dest) {
        let _ = fs::remove_dir_all(dest);
        return Err(AppError::Skill(format!("复制内置快照失败：{e}")));
    }
    for junk in [".git", ".staging", ".github", "bundle-manifest.json"] {
        let path = dest.join(junk);
        if path.is_dir() {
            let _ = fs::remove_dir_all(path);
        } else {
            let _ = fs::remove_file(path);
        }
    }
    Ok(())
}

// --- 落地 -----------------------------------------------------------------

#[cfg(unix)]
fn make_entry_link(source: &Path, target: &Path, _is_file: bool) -> io::Result<()> {
    std::os::unix::fs::symlink(source, target)
}

#[cfg(windows)]
fn make_entry_link(source: &Path, target: &Path, is_file: bool) -> io::Result<()> {
    if is_file {
        // 文件没有 junction 等价物，仍需符号链接；拿不到权限时由调用方
        // 回退到 copy，而 copy 的所有权现在由内容指纹判定，可以正常卸载。
        return std::os::windows::fs::symlink_file(source, target);
    }
    crate::shell::link::make_junction(source, target)
}

/// 解析中央库一侧的链接来源：把符号链接的中央库条目展开到真实位置，
/// 让活动根的链接保持直接（避免出现双重符号链接链）。
pub(crate) fn resolved_source(path: &Path) -> PathBuf {
    fs::symlink_metadata(path)
        .ok()
        .filter(|m| m.file_type().is_symlink())
        .and_then(|_| fs::read_link(path).ok())
        .unwrap_or_else(|| path.to_path_buf())
}

/// 删除某个活动根条目，无论是链接、目录还是文件。
fn remove_target(target: &Path) {
    match fs::symlink_metadata(target) {
        Ok(md) if md.file_type().is_symlink() => remove_link(target),
        Ok(md) if md.is_dir() => {
            let _ = fs::remove_dir_all(target);
        }
        Ok(_) => {
            let _ = fs::remove_file(target);
        }
        Err(_) => {}
    }
}

/// 一次物化的结果。
#[derive(Debug, Clone)]
struct Materialized {
    /// 实际使用的模式。link 在缺少符号链接权限时回退为 copy，因此这与
    /// 期望模式可能不同，必须回写给 UI（否则面板会显示"已链接"而磁盘上是副本）。
    mode: String,
    /// 落地后活动根条目的内容指纹，写入 [`SkillEntry::materialized_sha256`]。
    fingerprint: Option<String>,
    /// 覆盖同名条目时为保留用户内容而改名得到的路径（见 [`keep_aside`]）。
    /// 调用方必须把它写进 warning，否则用户不知道自己的改动去了哪里。
    kept_aside: Option<String>,
}

/// 一个条目（文件或目录）的内容指纹：文件取内容的 sha256；目录取
/// "相对路径 + 内容 sha256" 排序后再哈希。符号链接不跟随（避免把链接目标
/// 卷进指纹），链接自身的所有权由链接判定负责。
pub(crate) fn fingerprint_path(path: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};

    let md = fs::symlink_metadata(path).ok()?;
    if md.file_type().is_symlink() {
        return None;
    }
    if md.is_file() {
        let bytes = fs::read(path).ok()?;
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        return Some(crate::shell::digest::hex(&hasher.finalize()[..]));
    }
    if !md.is_dir() {
        return None;
    }
    let mut parts: Vec<(String, String)> = Vec::new();
    collect_fingerprint_parts(path, path, &mut parts).ok()?;
    parts.sort();
    let mut hasher = Sha256::new();
    for (relative, digest) in parts {
        hasher.update(relative.as_bytes());
        hasher.update([0]);
        hasher.update(digest.as_bytes());
        hasher.update([0]);
    }
    Some(crate::shell::digest::hex(&hasher.finalize()[..]))
}

fn collect_fingerprint_parts(
    root: &Path,
    dir: &Path,
    out: &mut Vec<(String, String)>,
) -> io::Result<()> {
    use sha2::{Digest, Sha256};

    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let md = fs::symlink_metadata(&path)?;
        if md.file_type().is_symlink() {
            continue;
        }
        if md.is_dir() {
            collect_fingerprint_parts(root, &path, out)?;
        } else if md.is_file() {
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let bytes = fs::read(&path)?;
            let mut hasher = Sha256::new();
            hasher.update(&bytes);
            out.push((relative, crate::shell::digest::hex(&hasher.finalize()[..])));
        }
    }
    Ok(())
}

/// `target` 是否是指向 `source` 的链接（符号链接，或 Windows 上的 junction）。
///
/// 用 `canonicalize` 比较而不是 `read_link` 的字面量比较：Windows 的 junction
/// 回读时带 `\\?\` 前缀，macOS 上中央库又可能位于 `/var → /private/var` 这类
/// 符号链接路径段之下，字面量比较会漏判——而漏判的后果是"卸载了但技能还在"。
/// 目标断链或 canonicalize 失败时退回字面量比较，覆盖源已被删除的场景。
fn link_resolves_to(target: &Path, source: &Path) -> bool {
    let Ok(md) = fs::symlink_metadata(target) else {
        return false;
    };
    if !md.file_type().is_symlink() {
        return false;
    }
    match (fs::canonicalize(target), fs::canonicalize(source)) {
        (Ok(resolved_target), Ok(resolved_source)) => resolved_target == resolved_source,
        _ => fs::read_link(target)
            .map(|link| link == source)
            .unwrap_or(false),
    }
}

/// 活动根里的条目是否由本商店物化（因此可以安全替换或删除）。两种证据，
/// 任一成立即认领：
///
/// 1. **链接**：条目是指向中央库源的符号链接 / junction；
/// 2. **内容指纹**：`store.json` 记录了落地时的指纹，且当前内容仍然匹配
///    ——这是 copy 模式（Windows 未开启开发者模式时的必然回退）唯一可用的
///    所有权证据。
///
/// 两者都不成立时返回 `false`：用户手放的、或落地后被改写过的条目一律不动。
pub(crate) fn entry_is_owned(target: &Path, source: &Path, entry: &SkillEntry) -> bool {
    if link_resolves_to(target, source) {
        return true;
    }
    entry
        .materialized_sha256
        .as_deref()
        .is_some_and(|expected| fingerprint_path(target).as_deref() == Some(expected))
}

/// 活动根条目是**非链接**的普通内容拷贝，且内容与中央库源逐字节一致。
///
/// 这是已移除的迁移向导留下的产物：旧的 copy_one 落地旧活动根时不保留跨根
/// 符号链接，链接被解引用成内容相同的普通文件 / 目录，而新清单里没有它
/// 的 `materialized_sha256`——`entry_is_owned` 因此认不出来。内容与源完全
/// 一致时不存在"用户工作成果"问题，调用方可以安全收编（symlink 一律
/// 返回 false：链接指向哪由 `link_resolves_to` 判，不在这里越权）。
pub(crate) fn identical_unowned_copy(target: &Path, md: &fs::Metadata, source: &Path) -> bool {
    (md.is_file() || md.is_dir())
        && fingerprint_path(target)
            .is_some_and(|digest| fingerprint_path(source).as_ref() == Some(&digest))
}

/// 将单个技能以链接（或复制）形式落到活动根中，名称使用 frontmatter 名。
///
/// 若已有条目确属本商店（见 [`entry_is_owned`]），则短路返回并顺带刷新指纹。
/// 否则，若目标位置已被占用，未传 `replace_owned` 时报错；拥有该名字清单
/// 权限的调用方（更新刷新、reconcile 修复）会传入该参数，以替换先前
/// 版本留下的陈旧内容。返回实际使用的模式与落地后的内容指纹。
fn ensure_entry(
    home: &Path,
    pkg_dir: &Path,
    mode: &str,
    entry: &SkillEntry,
    replace_owned: bool,
) -> Result<Materialized, AppError> {
    let target = skill_target_path(home, entry);
    let source = resolved_source(&pkg_dir.join(&entry.path));
    let mut kept_aside: Option<String> = None;
    if !source.exists() {
        return Err(AppError::Skill(format!(
            "技能 {} 的源路径在中央库中不存在：{}",
            entry.name,
            source.display()
        )));
    }
    if let Ok(md) = fs::symlink_metadata(&target) {
        if entry_is_owned(&target, &source, entry) {
            // 已经是我们的条目——按它在磁盘上的真实形态回报模式，而不是
            // 回报期望模式：link 曾经回退成 copy 之后，这里若照抄 "link"
            // 会让 UI 一直显示错误的模式，也让 copy 的刷新逻辑失效。
            return Ok(Materialized {
                mode: if md.file_type().is_symlink() {
                    String::from("link")
                } else {
                    String::from("copy")
                },
                fingerprint: fingerprint_path(&target),
                kept_aside: None,
            });
        }
        let identical_copy = identical_unowned_copy(&target, &md, &source);
        if identical_copy {
            // 迁移向导落地旧活动根时会把符号链接**解引用成内容拷贝**
            // （旧迁移的 copy_one 不保留跨根链接）。这份拷贝与中央库源
            // 逐字节相同，但清单里没有它的指纹——按证据判所有权会被当成
            // 「用户手放」，启用直接冲突（真实复测：迁移 humanizer 后再
            // 启用报技能名冲突）。非链接、内容与源完全一致的条目就是同一
            // 份字节，不可能是用户的工作成果，直接收编：删掉后走正常落地
            // 流程重新记账，后续停用 / 卸载也就有了指纹凭据。
            let removed = if md.is_dir() {
                fs::remove_dir_all(&target)
            } else {
                fs::remove_file(&target)
            };
            removed.map_err(|e| {
                AppError::Io(format!("无法收编同名同内容条目 {}：{e}", target.display()))
            })?;
        } else if !replace_owned {
            return Err(crate::skills::skill_conflict::conflict_error(
                &target, &source,
            ));
        } else {
            // 本商店没有认领它（用户改写过 / 手工放置），但调用方要求覆盖：**不能
            // 直接删除**——`entry_is_owned` 为假既可能是"本商店上一版留下的陈旧副本"，
            // 也可能是"用户改了内容"，两者在指纹上无法区分，而删掉后者就是无备份地
            // 销毁用户的工作（P0-6）。一律改名保留现场，由调用方把路径报给用户。
            kept_aside = Some(keep_aside(
                &target,
                "它与技能库条目同名，且不是技能库放置的（可能被本地修改过）",
            )?);
        }
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| AppError::Io(e.to_string()))?;
    }
    let is_file = entry.path.ends_with(".md");
    let mut actual = mode.to_string();
    if mode == "link" && make_entry_link(&source, &target, is_file).is_err() {
        actual = String::from("copy");
        eprintln!(
            "dsh-xlink: link failed for skill {}; falling back to copy",
            entry.name
        );
    }
    if actual == "copy" {
        if is_file {
            fs::copy(&source, &target)
                .map_err(|e| AppError::Io(format!("复制技能文件失败：{e}")))?;
        } else {
            copy_tree(&source, &target)
                .map_err(|e| AppError::Io(format!("复制技能目录失败：{e}")))?;
        }
    }
    // 指纹必须在落地完成之后计算：它就是"这一份内容归本商店所有"的凭据，
    // 卸载与 reconcile 都靠它把副本与用户手放的条目区分开。
    let fingerprint = fingerprint_path(&target);
    Ok(Materialized {
        mode: actual,
        fingerprint,
        kept_aside,
    })
}

/// 把不归本商店所有的同名条目改名保留，返回新路径。
///
/// 覆盖用户内容之前必须留一份现场：`replace_owned` 的调用方（reconcile 修复、
/// 更新刷新）本意是替换**本商店自己留下的陈旧副本**，但"用户改写过"与"陈旧"
/// 在指纹上无法区分，所以一律保留而不是删除（P0-6）。改名带时间戳，避免连续
/// 两次冲突互相覆盖；落点不再以 `.md` 结尾，所以移走之后内核也不会再扫它。
///
/// `reason` 是这条现场为什么被保留的一句话，出现在失败文案里——同一个动作
/// 有两个来由（中央库同名 / 被高优先级根盖住），共用实现但不能共用说法。
pub(crate) fn keep_aside(target: &Path, reason: &str) -> Result<String, AppError> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| String::from("skill"));
    let mut candidate = target.with_file_name(format!("{name}.user-{stamp}"));
    let mut counter = 1;
    while candidate.exists() {
        candidate = target.with_file_name(format!("{name}.user-{stamp}-{counter}"));
        counter += 1;
    }
    fs::rename(target, &candidate).map_err(|e| {
        AppError::Skill(format!(
            "{reason}；无法把 {} 改名保留为 {}（{e}）。请手动处理该条目后重试",
            target.display(),
            candidate.display()
        ))
    })?;
    Ok(candidate.to_string_lossy().into_owned())
}

/// 追加一条中央库级告警（面板以告警条展示）。
///
/// 调用方必须已经持有商店锁，因此这里用 `_unlocked` 的读写，不再取锁。
/// 读不出来（清单损坏）时静默跳过：告警本身不该让已经完成的操作失败。
pub(crate) fn append_store_warning_unlocked(home: &Path, text: &str) {
    let Ok(mut store) = load_store_checked(home) else {
        return;
    };
    store.warning = Some(text.to_string());
    let _ = save_store_unlocked(home, &store);
}

/// 清掉**以 `prefix` 开头**的中央库告警；其它来源的 warning 原样保留。
///
/// 内置快照在成功种入 / 成功回退后用它收掉自己留下的旧告警（冲突、坏配置、
/// 清单读不出来）。判据是前缀而不是解析文案：文案会改，归属不会。
/// 调用方必须已持有商店锁。
pub(crate) fn clear_store_warning_unlocked(home: &Path, prefix: &str) {
    let Ok(mut store) = load_store_checked(home) else {
        return;
    };
    if !store
        .warning
        .as_deref()
        .is_some_and(|warning| warning.starts_with(prefix))
    {
        return;
    }
    store.warning = None;
    let _ = save_store_unlocked(home, &store);
}

/// 移除某个技能的活动根条目，但仅当它仍由本商店拥有时执行（链接指向中央库，
/// 或内容与记录的指纹一致）；被改写过的、用户重新创建的条目保持不动。
///
/// 返回**是否真的摘掉了这一条**。`remove_target` 不报删除错误，所以这里按
/// 「目标本身还在不在」判断：删失败的条目仍然留在活动根里，回滚时不能把它
/// 当成已摘掉再重做一遍（那会多出一份内容）。
fn unmaterialize_entry(home: &Path, pkg_dir: &Path, entry: &SkillEntry) -> bool {
    let target = skill_target_path(home, entry);
    let source = resolved_source(&pkg_dir.join(&entry.path));
    if entry_is_owned(&target, &source, entry) {
        remove_target(&target);
        // 用 symlink_metadata：断链的符号链接仍然算「还在」，
        // 跟 `exists()` 那种跟随链接的判断不是一回事。
        return fs::symlink_metadata(&target).is_err();
    }
    false
}

/// 放弃本次发布：删掉新内容，把备份换回正式目录。
///
/// 给「发布之后的步骤失败」用（安装/更新把活动根落地或 `store.json` 写失败）。
/// 没有备份（首次安装）就只删新目录。返回错误时中央库可能停在新内容、旧版本
/// 在 `.backup-*` 里——调用方会把这句话拼进给用户的错误里，不会假装干净。
fn rollback_published(fetched: &FetchedPackage) -> Result<(), String> {
    if fetched.dir.exists() {
        retry_transient(&mut || fs::remove_dir_all(&fetched.dir)).map_err(|e| {
            format!(
                "清理新版本目录失败（{}）：{e}；可重启应用让对账回收",
                fetched.dir.display()
            )
        })?;
    }
    if let Some(backup) = &fetched.backup {
        if backup.exists() {
            retry_transient(&mut || fs::rename(backup, &fetched.dir)).map_err(|e| {
                format!(
                    "换回旧版本失败（{}）：{e}；旧版本仍在备份目录里，可重启应用让对账接手",
                    backup.display()
                )
            })?;
        }
    }
    Ok(())
}

/// 清单写成功后清掉本次发布留下的旧版本备份（失败只提示，对账会接手）。
fn discard_backup(fetched: &FetchedPackage, on_progress: &mut dyn FnMut(&str)) {
    let Some(backup) = &fetched.backup else {
        return;
    };
    if !backup.exists() {
        return;
    }
    if let Err(e) = fs::remove_dir_all(backup) {
        on_progress(&format!(
            "注意：清理备份目录失败（{e}），下次启动时 reconcile 会接手"
        ));
    }
}

/// 旧库换回后只补被摘除的启用条目；已还原的副本原样保留，停用条目保持缺席。
fn restore_previous_materialization(
    home: &Path,
    pkg_dir: &Path,
    mode: &str,
    previous: &[SkillEntry],
) {
    for entry in previous {
        if entry.enabled {
            // 已按路径恢复的副本（包括用户修改）原样保留，只补被摘除的条目。
            if matches!(fs::symlink_metadata(skill_target_path(home, entry)), Err(e) if e.kind() == io::ErrorKind::NotFound)
            {
                let _ = ensure_entry(home, pkg_dir, mode, entry, false);
            }
        } else {
            unmaterialize_entry(home, pkg_dir, entry);
        }
    }
}

// --- 编排 -----------------------------------------------------------------

/// 安装一个技能包：获取到中央库，扫描并校验其技能，发布，然后将所有
/// 技能落地到活动根。kernel 的 watcher 会实时发现新条目——无需重启。
pub fn install(
    spec_str: &str,
    mode: &str,
    on_progress: &mut dyn FnMut(&str),
) -> Result<SkillStoreItem, AppError> {
    let home = resolve_home();
    // 写路径：抢不到锁就报错，绝不抢——两个壳同时改 store.json 正是这把锁要防的。
    let _store_guard = lock_store_write(&home)?;
    let spec = parse_spec(spec_str)?;
    install_resolved(&home, &spec, mode, &PublishOptions::remote(), on_progress)
}

/// 安装一个已解析的 spec。内置快照 seed 走同一条路（内容来自 bundle，
/// 版本取 mirrorCommit 短 hash），因此这里不区分来源。
pub(crate) fn install_resolved(
    home: &Path,
    spec: &SkillSpec,
    mode: &str,
    opts: &PublishOptions<'_>,
    on_progress: &mut dyn FnMut(&str),
) -> Result<SkillStoreItem, AppError> {
    if store_item(home, &spec.id).is_some() {
        return Err(AppError::Skill(format!(
            "{} 已安装，请使用「更新」",
            spec.name
        )));
    }
    let desired_mode = if mode == "copy" { "copy" } else { "link" }.to_string();
    let now = crate::shell::process::epoch_secs_string();
    let mut item = SkillStoreItem {
        id: spec.id.clone(),
        name: spec.name.clone(),
        origin: spec.origin.clone(),
        source: spec.source.clone(),
        installed_version: String::new(),
        latest_version: None,
        mode: desired_mode.clone(),
        actual_mode: desired_mode.clone(),
        pinned: spec.pin.is_some() || spec.origin == "local",
        installed_at: now.clone(),
        updated_at: now,
        repo_url: spec.repo_url.clone(),
        description: None,
        skills: Vec::new(),
    };

    let fetched = fetch_into_store(home, spec, opts, on_progress)?;
    item.installed_version = fetched.version.clone();
    // 落地与写清单放在一个可回滚的段里：内核 watcher 会立刻把已落地的条目当
    // 新技能加载，任何一步失败都必须把已落地的条目摘掉，否则会留下「工作台里
    // 生效、清单里没有」的半安装状态（面板显示未安装、卸载也找不到它）。
    let mut materialized: Vec<SkillEntry> = Vec::new();
    let outcome: Result<(), AppError> = (|| {
        for skill in &fetched.skills {
            let mut entry = SkillEntry {
                name: skill.name.clone(),
                description: skill.description.clone(),
                path: skill.rel.clone(),
                enabled: true,
                materialized_sha256: None,
                // 普通安装默认两个内核都接入；内置快照按所有者拍板显式关掉
                // MiniMax（`opts.new_mcode_enabled = Some(false)`），用户之后
                // 可在面板逐技能打开。
                mcode_enabled: opts.new_mcode_enabled,
            };
            let outcome = ensure_entry(home, &fetched.dir, &item.mode, &entry, false)?;
            item.actual_mode = outcome.mode;
            entry.materialized_sha256 = outcome.fingerprint;
            item.skills.push(entry.clone());
            materialized.push(entry);
        }
        upsert_item_unlocked(home, item.clone())?;
        Ok(())
    })();
    if let Err(error) = outcome {
        for entry in &materialized {
            unmaterialize_entry(home, &fetched.dir, entry);
        }
        return Err(match rollback_published(&fetched) {
            Ok(()) => error,
            Err(rollback) => AppError::Skill(format!("{error}；回滚本次安装也失败：{rollback}")),
        });
    }
    Ok(item)
}

/// 更新一个包：重新拉取同一来源，重新扫描技能，协调活动根——新增的技能
/// 以启用状态链接进去，上游移除的技能解除链接，保留的技能在布局变动或
/// 包以 copy 模式运行时刷新。通过进度回调报告差异。
pub fn update(id: &str, on_progress: &mut dyn FnMut(&str)) -> Result<SkillStoreItem, AppError> {
    let home = resolve_home();
    let _store_guard = lock_store_write(&home)?;
    update_resolved(&home, id, &PublishOptions::remote(), on_progress)
}

/// 测试用的兼容入口：旧用例按「spec 字符串」安装。生产路径走
/// [`install_resolved`]（内置快照需要已解析的 spec 与发布选项）。
#[cfg(test)]
fn install_into(
    home: &Path,
    spec_str: &str,
    mode: &str,
    on_progress: &mut dyn FnMut(&str),
) -> Result<SkillStoreItem, AppError> {
    let spec = parse_spec(spec_str)?;
    install_resolved(home, &spec, mode, &PublishOptions::remote(), on_progress)
}

#[cfg(test)]
fn update_into(
    home: &Path,
    id: &str,
    on_progress: &mut dyn FnMut(&str),
) -> Result<SkillStoreItem, AppError> {
    update_resolved(home, id, &PublishOptions::remote(), on_progress)
}

pub(crate) fn update_resolved(
    home: &Path,
    id: &str,
    opts: &PublishOptions<'_>,
    on_progress: &mut dyn FnMut(&str),
) -> Result<SkillStoreItem, AppError> {
    update_with_save(home, id, opts, on_progress, upsert_item_unlocked)
}

fn update_with_save(
    home: &Path,
    id: &str,
    opts: &PublishOptions<'_>,
    on_progress: &mut dyn FnMut(&str),
    save: impl FnOnce(&Path, SkillStoreItem) -> Result<(), AppError>,
) -> Result<SkillStoreItem, AppError> {
    let previous =
        store_item(home, id).ok_or_else(|| AppError::Skill("技能包不在中央库中".into()))?;
    // 本地包按设计不参与版本检查，但手动「更新」是编辑源文件夹后的
    // 重新同步途径。回退到内置版本是唯一允许解钉的入口（`opts.unpin`）。
    if previous.pinned && previous.origin != "local" && !opts.unpin {
        return Err(AppError::Skill(format!(
            "{} 已锁定版本 {}，如需升级请卸载后重新安装（不带版本号）",
            previous.name, previous.installed_version
        )));
    }
    let spec = parse_spec(&previous.source)?;
    on_progress(&format!("正在更新 {}", previous.name));
    let fetched = fetch_into_store(home, &spec, opts, on_progress)?;
    // 覆盖了不归技能库所有的同名条目时记下改名后的路径（见 `keep_aside`），
    // 循环结束后写进中央库告警，供面板展示（P0-6）。
    let mut kept_aside: Vec<String> = Vec::new();

    let mut updated = previous.clone();
    // 包级总开关的整包态继承：这些包默认「全开 / 全关」是一个整体，上游新增
    // 技能时不能让新条目破坏用户选的整包状态（全关后升级不该突然冒出新技能）。
    let package_toggle = crate::skills::builtin::is_package_toggle_id(&previous.id);
    let all_disabled =
        package_toggle && !previous.skills.is_empty() && previous.skills.iter().all(|e| !e.enabled);
    let unified_mcode = if package_toggle
        && !previous.skills.is_empty()
        && previous
            .skills
            .iter()
            .all(|e| e.mcode_enabled == Some(true))
    {
        Some(true)
    } else if package_toggle
        && !previous.skills.is_empty()
        && previous
            .skills
            .iter()
            .all(|e| e.mcode_enabled == Some(false))
    {
        Some(false)
    } else {
        None
    };
    updated.skills = fetched
        .skills
        .iter()
        .map(|s| {
            let old = previous.skills.iter().find(|e| e.name == s.name);
            SkillEntry {
                name: s.name.clone(),
                description: s.description.clone(),
                path: s.rel.clone(),
                // 保留的技能在更新后保持之前的启用状态；全新添加的技能默认启用
                //（整包总开关处于「全停用」时，新技能也保持停用）。
                enabled: old.map(|e| e.enabled).unwrap_or(!all_disabled),
                // MiniMax 的接入标记同样跨更新保留；**全新**技能取本次策略
                //（内置快照显式关闭，普通更新跟随 DSH）。整包 MiniMax 开关
                // 统一为开/关时，新技能继承那个统一值。老清单里没有标记
                // （`None`）的条目原样保留，不会被 seed 顺手改写语义。
                mcode_enabled: match old {
                    Some(e) => e.mcode_enabled,
                    None => unified_mcode.or(opts.new_mcode_enabled),
                },
                // 保留上一次的指纹：它是"这个条目曾由本商店落地"的证据，
                // 在重新物化之前必须继续有效，否则 copy 模式的旧副本会在
                // 刷新路径上被误判成外来条目。
                materialized_sha256: old.and_then(|e| e.materialized_sha256.clone()),
            }
        })
        .collect();
    updated.updated_at = crate::shell::process::epoch_secs_string();
    // 把 installed_version 同步到刚刚拉取的版本，并让 latest_version 跟齐，
    // 这样 UI 元数据（"v0.1 → v0.2" 升级箭头与"有更新 v0.2"角标）在更新成功
    // 之后立刻清掉。否则 check_updates 的旧结果会留在 store.json 里，刷新
    // 状态后卡片继续显示用户刚刚安装完成的「幻影新版本」。之后
    // check_updates 仍能在远端这次拉取之后又前进时重新抬高 latest_version。
    updated.installed_version = fetched.version.clone();
    updated.latest_version = match opts.latest {
        LatestPolicy::SetToInstalled => Some(updated.installed_version.clone()),
        // 升级重种：用户手上原本的「→ 新版本」角标是**他们的**上下文，不能
        // 因为应用升级就消失；但如果那条提示指向的正好是这次装进去的版本，
        // 它已经不再「更新」，留着就是假角标。
        LatestPolicy::Preserve => previous
            .latest_version
            .clone()
            .filter(|latest| latest != &updated.installed_version),
        // 回退到内置版本：旧更新版的「有更新」角标必须一起消失，否则面板会
        // 在用户刚回退完时立刻提示再更新回去。
        LatestPolicy::Clear => None,
    };
    if opts.unpin {
        updated.pinned = false;
    }

    // 目录移动、活动根落地与写清单放在一个可回滚的段里：任何一步失败都要把
    // 中央库换回旧版本（备份在 `fetched.backup` 里），否则会出现「清单是旧
    // 版本号、实际跑的是新内容、且没有旧版本可回退」。
    let mut changed_targets = Vec::new();
    let outcome: Result<(), AppError> = (|| {
        for old in &previous.skills {
            if updated.skills.iter().any(|e| e.name == old.name) {
                continue;
            }
            unmaterialize_entry(home, &fetched.dir, old);
            on_progress(&format!("上游已移除技能 {}，已从工作台摘除", old.name));
        }
        // 用索引遍历：重新物化之后要把新指纹写回同一个 entry，而"读 entry"
        // 与"改 updated.skills"不能同时借用。
        for index in 0..updated.skills.len() {
            let entry = updated.skills[index].clone();
            let old = previous.skills.iter().find(|e| e.name == entry.name);
            let moved = old.map(|o| o.path != entry.path).unwrap_or(false);
            if !entry.enabled {
                // 保持缺席；同时清理上一版布局留下的链接。
                if let Some(o) = old {
                    unmaterialize_entry(home, &fetched.dir, o);
                }
                continue;
            }
            let needs_refresh = old.is_none()
                || moved
                || updated.mode == "copy"
                || !link_resolves_to(
                    &skill_target_path(home, &entry),
                    &resolved_source(&fetched.dir.join(&entry.path)),
                );
            if needs_refresh {
                let target = skill_target_path(home, &entry);
                let source = fetched.dir.join(&entry.path);
                let owned = entry_is_owned(&target, &source, &entry);
                let stale_copy = owned
                    && fs::symlink_metadata(&target).is_ok_and(|md| !md.file_type().is_symlink())
                    && fingerprint_path(&source) != entry.materialized_sha256;
                if stale_copy || !owned {
                    let (aside, discard_aside) = match fs::symlink_metadata(&target) {
                        Ok(md) => {
                            let discard =
                                stale_copy || identical_unowned_copy(&target, &md, &source);
                            (Some(keep_aside(&target, "更新会替换同名技能")?), discard)
                        }
                        Err(e) if e.kind() == io::ErrorKind::NotFound => (None, false),
                        Err(e) => {
                            return Err(AppError::Io(format!("无法检查 {}：{e}", target.display())))
                        }
                    };
                    if let Some(path) = &aside {
                        if !discard_aside {
                            kept_aside.push(format!("{} → {path}", entry.name));
                        }
                    }
                    // 清单写入失败时，连同用户改过的旧副本一起按路径还原。
                    changed_targets.push((target, aside, discard_aside));
                }
                let outcome = ensure_entry(home, &fetched.dir, &updated.mode, &entry, true)?;
                updated.actual_mode = outcome.mode;
                updated.skills[index].materialized_sha256 = outcome.fingerprint;
                if let Some(kept) = outcome.kept_aside {
                    kept_aside.push(format!("{} → {kept}", entry.name));
                }
            }
        }
        save(home, updated.clone())?;
        Ok(())
    })();
    if let Err(error) = outcome {
        let mut rollback_errors = Vec::new();
        for (target, aside, _) in changed_targets.into_iter().rev() {
            remove_target(&target);
            if let Some(aside) = aside {
                if let Err(e) = fs::rename(&aside, &target) {
                    rollback_errors.push(format!("无法从 {aside} 恢复 {}：{e}", target.display()));
                }
            } else if fs::symlink_metadata(&target).is_ok() {
                rollback_errors.push(format!("无法清理新增技能 {}", target.display()));
            }
        }
        if let Err(e) = rollback_published(&fetched) {
            rollback_errors.push(e);
        } else {
            // 链接自动跟随旧库；其余只补缺席项，不能再覆盖已还原的用户副本。
            restore_previous_materialization(home, &fetched.dir, &previous.mode, &previous.skills);
        }
        return Err(if rollback_errors.is_empty() {
            error
        } else {
            AppError::Skill(format!(
                "{error}；回滚本次更新也失败：{}",
                rollback_errors.join("；")
            ))
        });
    }
    discard_backup(&fetched, on_progress);
    for (_, backup, discard_aside) in changed_targets {
        if let Some(backup) = backup.filter(|_| discard_aside) {
            remove_target(Path::new(&backup));
        }
    }
    if !kept_aside.is_empty() {
        append_store_warning_unlocked(
            home,
            &format!(
                "更新时覆盖了不归技能库所有的同名条目（{}）：内容已改名保留，未被删除；请自行确认是否合并或删除",
                kept_aside.join("、")
            ),
        );
    }
    Ok(updated)
}

/// 在所有位置卸载一个包：解除其技能的链接，删除中央库目录树，
/// 删除清单行。
pub fn uninstall(id: &str, on_progress: &mut dyn FnMut(&str)) -> Result<(), AppError> {
    let home = resolve_home();
    let _store_guard = lock_store_write(&home)?;
    uninstall_into(&home, id, on_progress)
}

fn uninstall_into(
    home: &Path,
    id: &str,
    on_progress: &mut dyn FnMut(&str),
) -> Result<(), AppError> {
    let item = store_item(home, id).ok_or_else(|| AppError::Skill("技能包不在中央库中".into()))?;
    let pkg_dir = store_pkg_dir(home, id);
    for entry in &item.skills {
        unmaterialize_entry(home, &pkg_dir, entry);
    }
    let _ = fs::remove_dir_all(&pkg_dir);
    remove_item_unlocked(home, id)?;
    on_progress(&format!(
        "已卸载 {}（{} 个技能已从工作台摘除）",
        item.name,
        item.skills.len()
    ));
    Ok(())
}

/// 启用或停用一个包中的某个技能：在活动根中建立或移除其条目。
/// kernel watcher 会实时应用此变更。
pub fn set_enabled(
    id: &str,
    skill_name: &str,
    enabled: bool,
    on_progress: &mut dyn FnMut(&str),
) -> Result<(), AppError> {
    let home = resolve_home();
    let _store_guard = lock_store_write(&home)?;
    set_enabled_into(&home, id, skill_name, enabled, on_progress)
}

fn set_enabled_into(
    home: &Path,
    id: &str,
    skill_name: &str,
    enabled: bool,
    on_progress: &mut dyn FnMut(&str),
) -> Result<(), AppError> {
    let mut item =
        store_item(home, id).ok_or_else(|| AppError::Skill("技能包不在中央库中".into()))?;
    let pkg_dir = store_pkg_dir(home, id);
    let mode = item.mode.clone();
    let entry = item
        .skills
        .iter_mut()
        .find(|e| e.name == skill_name)
        .ok_or_else(|| AppError::Skill(format!("{id} 中不存在技能 {skill_name:?}")))?;
    if entry.enabled == enabled {
        return Ok(());
    }
    // MiniMax 的接入标记与 DSH 的启停互相独立：老清单没有标记时它跟随 DSH
    // 状态，所以切换 DSH 前先把当时的有效值钉住，否则「停用 DSH」会连带把
    // MiniMax 那份也停掉——用户只关了一个内核。
    if entry.mcode_enabled.is_none() {
        entry.mcode_enabled = Some(entry.enabled);
    }
    if enabled {
        // 在链接之前刷新 path/description 的缓存副本；重新落地后指纹要
        // 跟着更新，否则停用时会因为指纹对不上而删不掉新副本。
        let outcome = ensure_entry(home, &pkg_dir, &mode, entry, false)?;
        entry.materialized_sha256 = outcome.fingerprint;
        item.actual_mode = outcome.mode;
    } else {
        unmaterialize_entry(home, &pkg_dir, entry);
    }
    entry.enabled = enabled;
    upsert_item_unlocked(home, item)?;
    on_progress(&format!(
        "技能 {skill_name} 已{}（对运行中的工作台即时生效）",
        if enabled { "启用" } else { "停用" }
    ));
    Ok(())
}

/// 设置某个技能是否接入 MiniMax。
///
/// 与 [`set_enabled`] 分工：安装与中央库是全局的，启停只决定 DSH 的活动视图
/// 读不读得到；这里改的是 MiniMax 那一侧的目标标记，不碰活动视图、不影响
/// DSH。只写清单，下次启动 MiniMax 时生效（同步在实例离线时跑）。
pub fn set_mcode_enabled(id: &str, skill_name: &str, enabled: bool) -> Result<(), AppError> {
    let home = resolve_home();
    let _store_guard = lock_store_write(&home)?;
    set_mcode_enabled_into(&home, id, skill_name, enabled)
}

fn set_mcode_enabled_into(
    home: &Path,
    id: &str,
    skill_name: &str,
    enabled: bool,
) -> Result<(), AppError> {
    let mut item =
        store_item(home, id).ok_or_else(|| AppError::Skill("技能包不在中央库中".into()))?;
    let entry = item
        .skills
        .iter_mut()
        .find(|e| e.name == skill_name)
        .ok_or_else(|| AppError::Skill(format!("{id} 中不存在技能 {skill_name:?}")))?;
    entry.mcode_enabled = Some(enabled);
    upsert_item_unlocked(home, item)?;
    Ok(())
}

/// 包级总开关：一次性启用 / 停用整包的全部技能（当前只有 pstack 走这条路）。
///
/// 与逐技能 [`set_enabled`] 的区别只在入口与原子性：用户看到的是一行开关，
/// 所以「全开 / 全关」必须是一次事务——启用中途遇到同名冲突时，本次**新物化**
/// 的条目要全部撤回、清单不写盘，绝不留下半包启用。
pub fn set_package_enabled(
    id: &str,
    enabled: bool,
    on_progress: &mut dyn FnMut(&str),
) -> Result<(), AppError> {
    let home = resolve_home();
    let _store_guard = lock_store_write(&home)?;
    set_package_enabled_into(&home, id, enabled, on_progress)
}

pub(crate) fn set_package_enabled_into(
    home: &Path,
    id: &str,
    enabled: bool,
    on_progress: &mut dyn FnMut(&str),
) -> Result<(), AppError> {
    // 整包启停只对镜像包成立：它是产品判据 `SkillRow.package_toggle` 的同一
    // 来源，命令层也按它挡一次，别让内部调用方绕过面板直接停掉别的包。
    if !crate::skills::builtin::is_package_toggle_id(id) {
        return Err(AppError::Skill("只有镜像包支持整包启停".into()));
    }
    let mut item =
        store_item(home, id).ok_or_else(|| AppError::Skill("技能包不在中央库中".into()))?;
    let count = item.skills.len();
    // 全量已经处于目标状态：幂等返回，不重写清单、不重落地。
    if count == 0 || item.skills.iter().all(|entry| entry.enabled == enabled) {
        return Ok(());
    }
    let pkg_dir = store_pkg_dir(home, id);
    let mode = item.mode.clone();
    // 老清单没有 MiniMax 标记时它跟随 DSH 的状态；整包切换前先按条目钉住
    // 切换前的有效值，否则「停用 DSH」会连带把 MiniMax 那份一起停掉。
    for entry in item.skills.iter_mut() {
        if entry.mcode_enabled.is_none() {
            entry.mcode_enabled = Some(entry.enabled);
        }
    }
    let mut newly_materialized: Vec<usize> = Vec::new();
    // 停用方向：记下**本次真的摘掉**的条目。清单写失败时按这份名单放回去——
    // 只放回确实摘掉的；没摘掉的（删失败、或本来就不归商店管）原样不动。
    let mut removed: Vec<SkillEntry> = Vec::new();
    for index in 0..count {
        if item.skills[index].enabled == enabled {
            continue;
        }
        if enabled {
            let entry = item.skills[index].clone();
            match ensure_entry(home, &pkg_dir, &mode, &entry, false) {
                Ok(outcome) => {
                    item.skills[index].materialized_sha256 = outcome.fingerprint;
                    item.actual_mode = outcome.mode;
                    newly_materialized.push(index);
                }
                Err(error) => {
                    // 中途失败：把本次新落地的条目按逆序撤回，清单保持原样。
                    for done in newly_materialized.iter().rev() {
                        let entry = item.skills[*done].clone();
                        unmaterialize_entry(home, &pkg_dir, &entry);
                    }
                    return Err(error);
                }
            }
        } else {
            let entry = item.skills[index].clone();
            if unmaterialize_entry(home, &pkg_dir, &entry) {
                removed.push(entry);
            }
        }
    }
    for entry in item.skills.iter_mut() {
        entry.enabled = enabled;
    }
    // 清单写失败 → 把本次摘掉的条目放回去。停用与启用一样是「一次事务」：
    // 不能留下「技能已经没了、清单却还说启用」的半截状态。
    if let Err(error) = upsert_item_unlocked(home, item.clone()) {
        for entry in removed.iter().rev() {
            if let Err(restore) = ensure_entry(home, &pkg_dir, &mode, entry, false) {
                eprintln!(
                    "dsh-xlink: 整包停用失败后恢复 {} 失败：{restore}",
                    entry.name
                );
            }
        }
        return Err(error);
    }
    on_progress(&format!(
        "已{} {} 全部 {count} 项技能（对运行中的工作台即时生效）",
        if enabled { "启用" } else { "停用" },
        item.name
    ));
    Ok(())
}

/// 包级 MiniMax 总开关：把整包所有技能的接入标记统一置为 `Some(enabled)`。
/// 不碰活动视图、不影响 DSH；下次启动 MiniMax 时同步。
pub fn set_package_mcode_enabled(id: &str, enabled: bool) -> Result<(), AppError> {
    let home = resolve_home();
    let _store_guard = lock_store_write(&home)?;
    set_package_mcode_enabled_into(&home, id, enabled)
}

pub(crate) fn set_package_mcode_enabled_into(
    home: &Path,
    id: &str,
    enabled: bool,
) -> Result<(), AppError> {
    if !crate::skills::builtin::is_package_toggle_id(id) {
        return Err(AppError::Skill("只有镜像包支持整包启停".into()));
    }
    let mut item =
        store_item(home, id).ok_or_else(|| AppError::Skill("技能包不在中央库中".into()))?;
    if item
        .skills
        .iter()
        .all(|entry| entry.mcode_enabled == Some(enabled))
    {
        return Ok(());
    }
    for entry in item.skills.iter_mut() {
        entry.mcode_enabled = Some(enabled);
    }
    upsert_item_unlocked(home, item)?;
    Ok(())
}

/// 组装 UI 状态快照（不发起网络请求）。
pub fn status() -> SkillStatus {
    status_for_home(&resolve_home())
}

fn status_for_home(home: &Path) -> SkillStatus {
    let mut integrity_warning: Option<String> = None;
    let store = match crate::shell::process::read_state_file(&store_file(home)) {
        crate::shell::process::StateRead::Loaded(store) => store,
        crate::shell::process::StateRead::Missing => {
            // 清单文件不存在但活动根里还有指向中央库的链接：这些条目会被保留
            // （见 `reconcile_home` 的 store_present 判据），但面板读不到记录。
            // 必须说清"东西还在、怎么找回"，否则看起来就是技能全没了（P0-4）。
            let kept = store_link_count(home);
            if kept > 0 {
                integrity_warning = Some(format!(
                    "技能清单（store.json）不存在，但技能目录里还保留着 {kept} 个来自技能库的条目。\
                     它们不会被清理，但面板在恢复清单之前无法显示；\
                     请恢复备份的 store.json，或重新安装这些技能。"
                ));
            }
            SkillStore::default()
        }
        crate::shell::process::StateRead::Corrupt { reason } => {
            integrity_warning = Some(format!(
                "技能清单损坏，已安装技能的记录暂时读不出来（{reason}）。\
                 请优先修复该文件（它记录着每个技能的来源与启用状态）；\
                 若只能删除，技能目录里来自技能库的条目会被保留，但需要重新安装才能恢复面板显示。\
                 在修复之前不会清理或改写技能链接"
            ));
            SkillStore::default()
        }
    };
    let root = skills_root(home);
    // 内置快照身份：只有包 id 与内置包一致（且来源是 git）时才给这行加回退
    // 元数据。判据在后端，前端不硬编码 URL/id/commit。
    let builtin = crate::skills::builtin::bundle_info();
    let mut rows = Vec::new();
    let mut updates = 0;
    for item in &store.items {
        let skills = item
            .skills
            .iter()
            .map(|entry| SkillEntryView {
                name: entry.name.clone(),
                description: entry.description.clone(),
                enabled: entry.enabled,
                mcode_enabled: entry.syncs_to_mcode(),
                present: skill_target_path(home, entry).exists(),
            })
            .collect();
        if item
            .latest_version
            .as_deref()
            .map(|l| is_newer_than(l, &item.installed_version, &item.origin, item.pinned))
            .unwrap_or(false)
        {
            updates += 1;
        }
        // 当陈旧的 "latest" 已不再比用户实际安装的版本更新时隐藏它，
        // 与插件行的徽标行为保持一致。
        let row_latest = item
            .latest_version
            .as_deref()
            .filter(|l| is_newer_than(l, &item.installed_version, &item.origin, item.pinned))
            .map(str::to_string);
        rows.push(SkillRow {
            id: item.id.clone(),
            name: item.name.clone(),
            origin: item.origin.clone(),
            source: item.source.clone(),
            installed_version: item.installed_version.clone(),
            latest_version: row_latest,
            pinned: item.pinned,
            desired_mode: item.mode.clone(),
            actual_mode: item.actual_mode.clone(),
            skills,
            repo_url: item.repo_url.clone(),
            description: item.description.clone(),
            installed_at: item.installed_at.clone(),
            updated_at: item.updated_at.clone(),
            builtin_version: builtin
                .as_ref()
                .filter(|b| b.package_id == item.id && item.origin == "git")
                .map(|b| b.display_version()),
            builtin_commit: builtin
                .as_ref()
                .filter(|b| b.package_id == item.id && item.origin == "git")
                .map(|b| b.commit7()),
            package_toggle: crate::skills::builtin::is_package_toggle_id(&item.id),
        });
    }
    // 判据在 paths：只有家目录本身就是内核眼里的「项目根」（`~/.git` 存在）
    // 时它才会返回非空，理由与 rank 算术见 `paths::shadowing_skill_roots`。
    let shadowed = crate::skills::skill_shadow::list();
    let shadow_warning = (!shadowed.is_empty()).then(|| {
        let listed = shadowed
            .iter()
            .map(|entry| format!("{}（{}）", entry.skill, entry.path))
            .collect::<Vec<_>>()
            .join("、");
        format!(
            "检测到用户目录下的同名技能文件优先级更高，当前会覆盖技能库中的版本：{listed}。\
             原因：你的用户目录中存在 .git，导致 .dsh/skills 与 .agents/skills 会被优先加载。\
             点击下方「移走同名旧文件」将其改名备份（不删除），\
             或手动移除/重命名。"
        )
    });
    let conflicts = crate::skills::skill_conflict::list();
    SkillStatus {
        rows,
        skills_root: root.display().to_string(),
        store_root: store_dir(home).display().to_string(),
        updates,
        last_checked_at: store.last_checked_at,
        // 清单完整性优先于流程性警告：前者解释了为什么列表是空的。
        warning: integrity_warning
            .or(store.warning)
            .or(shadow_warning)
            .or(crate::skills::skill_conflict::warning(&conflicts)),
        shadowed,
        conflicts,
    }
}

// --- 更新检查 --------------------------------------------------------------

/// git 来源的最新版本，选择规则与 [`fetch_git`] 的取源一致：装的是 semver tag
/// 就比 tag；装的是 HEAD 短 hash（仓库无任何 semver tag 时的回退）就比远端
/// HEAD。少了后一条，无 tag 的仓库（多数技能仓库）永远查不到更新，面板上的
/// 「更新」按钮也就从不出现。
fn git_remote_version(item: &SkillStoreItem) -> Result<Option<String>, String> {
    if !item.pinned && !looks_like_semver(&item.installed_version) {
        return git_remote_head(&item.source);
    }
    git_latest_tag(&item.source)
}

/// 对每个非 local 的中央库条目与对应来源的最新版本做比对，
/// 并将结果持久化，供 UI 徽标展示。
pub fn check_updates() -> Result<Vec<SkillUpdateInfo>, AppError> {
    check_updates_for_home(&resolve_home())
}

fn check_updates_for_home(home: &Path) -> Result<Vec<SkillUpdateInfo>, AppError> {
    // 网络请求不能持有商店锁，否则一次远端超时会阻塞安装、卸载和启停。
    // 提交时重新读取当前清单，并按 installed_version 做乐观冲突校验，
    // 避免旧的检查结果覆盖刚完成的更新。
    let snapshot = {
        // 只读快照：拿不到跨进程锁就退回进程内锁读——这一段不改数据，被另一个
        // 壳占着不该让「检查更新」整个失败。而**下面**的提交段是写路径，那里
        // 抢不到锁必须报错，否则两个壳会并发改 store.json。
        let _guard =
            crate::skills::store_lock::lock_both(&store_dir(home), StealPolicy::Steal).ok();
        load_store(home)
            .items
            .into_iter()
            .filter(|item| item.origin != "local")
            .collect::<Vec<_>>()
    };
    let mut out = Vec::new();
    let mut probes = Vec::with_capacity(snapshot.len());
    for item in snapshot {
        let (latest, error) = match item.origin.as_str() {
            "npm" => match http_get_npm_latest(&item.source) {
                Ok(latest) => (latest, None),
                Err(e) => (None, Some(e)),
            },
            "git" => match git_remote_version(&item) {
                Ok(v) => (v, None),
                Err(e) => (None, Some(e)),
            },
            _ => (None, None),
        };
        let newer =
            latest.filter(|v| is_newer_than(v, &item.installed_version, &item.origin, item.pinned));
        probes.push((
            item.id.clone(),
            item.installed_version.clone(),
            newer.clone(),
        ));
        out.push(SkillUpdateInfo {
            id: item.id.clone(),
            latest: newer,
            error,
        });
    }

    // 提交段：写路径，`Fail`——抢锁等于与另一个壳并发改 store.json。
    // 与上面快照之间隔着网络请求，所以下面仍要重读并做 installed_version 的
    // 乐观校验：另一个壳若在这期间装/更新过同一包，那份结果不该被这里覆盖。
    let _store_guard = lock_store_write(home)?;
    let mut store = load_store_checked(home)?;
    for (id, installed_version, latest) in probes {
        if let Some(current) = store.items.iter_mut().find(|item| item.id == id) {
            if current.installed_version == installed_version {
                current.latest_version = latest;
            }
        }
    }
    if should_advance_update_check(&out) {
        store.last_checked_at = Some(crate::shell::process::epoch_secs_string());
    }
    save_store_unlocked(home, &store)?;
    Ok(out)
}

/// 一次检查结束后是否应当推进 `last_checked_at`。
///
/// 全部来源都失败时**不能**推进：`last_checked_at` 是 15 分钟自动检查 TTL 的
/// 依据，推进它等于把一次失败伪装成"刚查过"，用户点「检查更新」也要等冷却，
/// 而界面上不会有任何解释。
fn should_advance_update_check(results: &[SkillUpdateInfo]) -> bool {
    // 没有已安装技能时确实"检查过了"（没有可查的东西）。
    results.is_empty() || results.iter().any(|info| info.error.is_none())
}

// --- 修复 -----------------------------------------------------------------

/// 启动期修复流程，可无条件运行：
///
/// 1. 按插件中央库的规则恢复暂存目录交换（final 存在则丢弃暂存；
///    否则回退到 backup、提升 new、丢弃 tmp）。
/// 2. 确保活动根存在；为启用技能重新落地缺失/损坏的条目；
///    清理被停用技能遗留的条目。
/// 3. 清理活动根中指向中央库、但当前清单行已不存在的符号链接
///    （手动删除中央库后留下的孤儿）。中央库不拥有的条目——普通文件、
///    目录、指向别处的链接——属于用户内容，永远不会被触碰。
///
/// 失败时写入 `store.warning` 供 UI 展示，而非阻塞启动。
pub fn reconcile() {
    let home = resolve_home();
    // 选「跳过 / 抢」而不是「加锁等它」：暂存目录的存活期覆盖整个下载解包，
    // 从几百毫秒到几分钟都可能。对账没有时效要求，推迟一轮下次启动补上即可；
    // 而打断别人的安装代价比多等一轮大得多。`store_busy` 是抢锁前的快速否决
    // ——不等满预算就直接退出——真正决定「能不能碰」的还是下面这把跨进程锁。
    let _store_guard =
        match crate::skills::store_lock::lock_both(&store_dir(&home), StealPolicy::Steal) {
            Ok(guard) => guard,
            Err(reason) => {
                eprintln!("dsh-xlink: 技能中央库正被另一个进程写入，本轮跳过启动对账（{reason}）");
                return;
            }
        };
    if crate::skills::store_busy::another_writer_active(&store_dir(&home)) {
        eprintln!(
            "dsh-xlink: 技能中央库正被另一个进程写入（可能是另一个壳在装技能），本轮跳过启动对账"
        );
        return;
    }
    reconcile_home(&home);
}

/// `path` 是否是指向中央库的链接（符号链接 / Windows junction）。
///
/// 判据与清扫路径共用一份：canonicalize 后落在 `store_canon` 之内才算。链接
/// 目标不存在时按"不是"处理（无法证明它属于中央库）。
fn link_into_store(root: &Path, path: &Path, store_canon: &Path) -> bool {
    let is_link = fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    if !is_link {
        return false;
    }
    fs::read_link(path)
        .ok()
        .map(|link| {
            let target = if link.is_absolute() {
                link
            } else {
                root.join(link)
            };
            target
                .canonicalize()
                .map(|c| c.starts_with(store_canon))
                .unwrap_or(false)
        })
        .unwrap_or(false)
}

/// 活动根里指向中央库的链接条目数。用于"清单文件缺失"时的现场告警：只有这种
/// 条目会在清扫中被删掉，因此也只有它值得提醒（用户自己放进去的技能不算）。
fn store_link_count(home: &Path) -> usize {
    let root = skills_root(home);
    let Ok(entries) = fs::read_dir(&root) else {
        return 0;
    };
    let store_canon = store_dir(home)
        .canonicalize()
        .unwrap_or_else(|_| store_dir(home));
    entries
        .flatten()
        .filter(|entry| link_into_store(&root, &entry.path(), &store_canon))
        .count()
}

fn reconcile_home(home: &Path) {
    recover_staging(home);

    // 清扫路径：清单读不出来时必须整体退出，绝不能当成"没有任何已装技能"——
    // 那会把活动根里所有指向中央库的条目当成孤儿链接删掉，运行中的内核立刻
    // 丢掉全部技能，而 store.json 随后还会被空清单覆盖。
    let Ok(mut store) = load_store_checked(home) else {
        return;
    };
    // 清单文件不存在时**不做**链接清扫。
    //
    // `load_store_checked` 把 `Missing` 归为"空清单"，这对写路径是安全的下界，
    // 但清扫把"没有任何记录"解读成"活动根里所有指向中央库的条目都是孤儿"，于是
    // 用户的技能链接被全部删除、运行中的内核通过 watcher 立刻丢掉全部技能
    // （P0-4）。而应用自己的错误提示恰好建议用户"修复或删除该文件后重试"，也就是
    // 亲手制造这个形态。全新安装（清单不存在、活动根为空）不受影响：没有链接可扫。
    let store_present = store_file(home).is_file();
    let root = skills_root(home);
    if fs::create_dir_all(&root).is_err() {
        return;
    }

    let mut warning = store.warning.clone();
    let mut changed = false;
    let mut owned_targets: std::collections::HashSet<PathBuf> = Default::default();
    // 用索引遍历：修复路径要把刷新后的指纹写回同一个 entry。
    for item_index in 0..store.items.len() {
        let item_id = store.items[item_index].id.clone();
        let mode = store.items[item_index].mode.clone();
        let pkg_dir = store_pkg_dir(home, &item_id);
        for entry_index in 0..store.items[item_index].skills.len() {
            let entry = store.items[item_index].skills[entry_index].clone();
            let target = skill_target_path(home, &entry);
            owned_targets.insert(target.clone());
            let source = resolved_source(&pkg_dir.join(&entry.path));
            let healthy = entry_is_owned(&target, &source, &entry);
            if entry.enabled {
                if healthy {
                    // 迁移：修复之前落地的 copy 条目没有指纹。补记一次之后，
                    // 它们才能被正常停用/卸载——这是"升级前用 copy 模式装过
                    // 技能"的用户唯一不需要手动清理的出路。
                    if entry.materialized_sha256.is_none() {
                        if let Some(fingerprint) = fingerprint_path(&target) {
                            store.items[item_index].skills[entry_index].materialized_sha256 =
                                Some(fingerprint);
                            changed = true;
                        }
                    }
                    continue;
                }
                if !pkg_dir.exists() {
                    continue;
                }
                match ensure_entry(home, &pkg_dir, &mode, &entry, true) {
                    Ok(outcome) => {
                        store.items[item_index].actual_mode = outcome.mode;
                        store.items[item_index].skills[entry_index].materialized_sha256 =
                            outcome.fingerprint;
                        changed = true;
                        // 覆盖的是不归本商店所有的同名条目：内容已改名保留，必须
                        // 把路径告诉用户，否则"我的改动去哪了"无处可查（P0-6）。
                        warning = outcome.kept_aside.map(|kept| {
                            format!(
                                "技能 {} 在技能目录里的同名条目不是技能库放置的（可能被你修改过），\
                                 已改名保留为 {kept}，并落地了技能库版本；请自行确认是否合并或删除它",
                                entry.name
                            )
                        });
                    }
                    Err(e) => warning = Some(e.to_string()),
                }
            } else if !healthy {
                // 停用的技能必须保持缺席；旧布局遗留的条目会被清掉。
                // 外来内容保持不动。
                unmaterialize_entry(home, &pkg_dir, &entry);
            }
        }
    }

    if store_present {
        if let Ok(entries) = fs::read_dir(&root) {
            // 两侧都用 canonicalize 后再比较：中央库可能位于符号链接路径段
            // 之下（macOS /var → /private/var），而 read_link 返回的是
            // 创建链接时所用的形态。
            let store_canon = store_dir(home)
                .canonicalize()
                .unwrap_or_else(|_| store_dir(home));
            // 中央库仍记录着的指纹：命中说明该条目是本商店的 copy 落地，
            // 只是对应的技能已被上游移除或停用，可以安全回收。
            let known_fingerprints: std::collections::HashSet<String> = store
                .items
                .iter()
                .flat_map(|item| item.skills.iter())
                .filter_map(|entry| entry.materialized_sha256.clone())
                .collect();
            for entry in entries.flatten() {
                let path = entry.path();
                if owned_targets.contains(&path) {
                    continue;
                }
                let is_link = fs::symlink_metadata(&path)
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(false);
                let is_link_into_store = link_into_store(&root, &path, &store_canon);
                // 真实目录/文件形态的孤儿（copy 落地遗留）只能靠内容指纹认领；
                // 指纹不在中央库记录里的条目一律不动——那可能是用户自己放进去的。
                let is_copy_orphan = !is_link
                    && fingerprint_path(&path)
                        .is_some_and(|fingerprint| known_fingerprints.contains(&fingerprint));
                if is_link_into_store || is_copy_orphan {
                    remove_target(&path);
                }
            }
        }
    } else if store_link_count(home) > 0 {
        // 清单文件缺失但活动根里还有指向中央库的条目：保留现场（不删任何东西），
        // 由面板的告警条向用户解释怎么找回（P0-4）。
        eprintln!(
            "dsh-xlink: 技能清单（store.json）不存在，但活动根里还有指向中央库的条目；已保留现场，不做清理"
        );
    }

    if warning != store.warning || changed {
        store.warning = warning;
        let _ = save_store_unlocked(home, &store);
    }
}

/// 为中断的获取或更新所留下的暂存目录做崩溃恢复。分组依据是写入的
/// `.dsh-id` 标记；在相互竞争的暂存目录中，字典序最大的获胜，其余
/// 旧目录会被丢弃。当 `.backup-*` 和 `.new-*` 都幸存时，恢复优先
/// 回退到 `.backup-*`（已知的上一次可用目录树）。
fn recover_staging(home: &Path) {
    let store = store_dir(home);
    let Ok(entries) = fs::read_dir(&store) else {
        return;
    };

    let mut by_id: std::collections::HashMap<String, Vec<(pkg::fetch::StagingKind, PathBuf)>> =
        std::collections::HashMap::new();
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let kind = if name.starts_with(TMP_PREFIX) {
            pkg::fetch::StagingKind::Tmp
        } else if name.starts_with(NEW_PREFIX) {
            pkg::fetch::StagingKind::New
        } else if name.starts_with(BACKUP_PREFIX) {
            pkg::fetch::StagingKind::Backup
        } else {
            // 不带暂存前缀的条目不是「这一次发布留下的中间态」：`store.json`、
            // 内置快照的 `pstack-bundle.json` 与正式包目录都落在这里，暂存
            // 回收既不读也不删它们。保留它们是这个分支的**事实**，不是额外
            // 特判——将来加新的同级元数据文件同样自动安全。
            continue;
        };
        let marker = fs::read_to_string(entry.path().join(ID_MARKER))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let Some(id) = marker else {
            // 没有 id 标记的暂存目录：`.tmp-*` 在 fetch 阶段**刻意不打标记**
            // （`stamp_id_marker` 走 `atomic_write`，rename 成功才有正式标记；
            // 而提前盖章是当初修 Windows `ERROR_DIR_NOT_EMPTY` 的方案，见
            // `pkg::new_staging_dir` 的注释）。因此「创建暂存目录 → 写下
            // 标记」之间崩溃的残留永远读不到 id，`.tmp-*` 永远不会进
            // `recover_staging_dir` 的分组——那里 `StagingKind::Tmp => true`
            // 的无条件回收分支对 fetch 残留是**够不到的死代码**。
            // 现象是崩溃残留无限堆积：实测 30 秒内 23 个 `.tmp-*` 躺在中央库。
            // 它们从来不是用户数据（还没 rename 成交付目录），直接回收。
            // 与 `plugins.rs` 的同名分支保持一致。
            let _ = fs::remove_dir_all(entry.path());
            continue;
        };
        if id == name {
            // 名字以暂存前缀开头的技能：它的 final 目录自带标记，不能把
            // 自己当成残留暂存删掉。
            continue;
        }
        by_id.entry(id).or_default().push((kind, entry.path()));
    }

    for (id, items) in by_id {
        // 恢复表在 pkg.rs：两个中央库共用同一张，避免只改一半。
        pkg::fetch::recover_staging_dir(&store.join(&id), items);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static TEST_HOME_COUNTER: AtomicUsize = AtomicUsize::new(0);

    /// 每个测试一个唯一、一次性的假 home，drop 时清理。
    /// P5：构造时同时把 `DSH_XLINK_HOME` 指向 home，让
    /// `paths::skills_store_root()` / `paths::skills_active_root()` 解析
    /// 到 home 内的 `skills/packages/` / `skills/active/`。
    /// EnvGuard 在 TestHome drop 时自动还原 env——避免并行测试互相踩
    /// `DSH_XLINK_HOME`。
    struct TestHome {
        root: PathBuf,
        _guard: crate::tests::EnvGuard,
    }

    impl TestHome {
        fn new() -> Self {
            let nano = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let seq = TEST_HOME_COUNTER.fetch_add(1, Ordering::Relaxed);
            let base = std::env::temp_dir().join(format!(
                "dsh-skills-test-{}-{nano}-{seq}",
                std::process::id()
            ));
            fs::create_dir_all(&base).expect("create test home");
            let guard = crate::tests::scoped_xlink_home(&base);
            TestHome {
                root: base,
                _guard: guard,
            }
        }

        fn root(&self) -> PathBuf {
            self.root.clone()
        }
    }

    impl Drop for TestHome {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn write_bundle(pkg: &Path, rel: &str, name: &str, description: &str) {
        let dir = pkg.join(rel);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {description}\n---\n\nBody.\n"),
        )
        .unwrap();
    }

    #[test]
    fn recover_staging_reclaims_unmarked_staging_dirs() {
        // 回归：`.tmp-*` 在 fetch 阶段刻意不打 id 标记（`stamp_id_marker` 走
        // `atomic_write`，rename 成功才有正式标记），所以"创建暂存目录 →
        // 写标记"之间崩溃的残留读不到 id。此前这里只 `continue`，于是崩溃
        // 残留永久堆积——实测中央库里 30 秒内堆了 23 个。
        let home = TestHome::new();
        let store = store_dir(&home.root());

        // 无标记的 fetch 残留：只有 atomic_write 的中间态，没有 `.dsh-id`。
        let orphan = store.join(".tmp-12345-1789818492411873000");
        fs::create_dir_all(orphan.join("keep")).unwrap();
        fs::write(orphan.join("..dsh-id.tmp-12345-1-0"), "x\n").unwrap();

        // 同名的正式技能目录：带标记，必须活下来。
        let real = store.join("github.com__owner__repo");
        write_bundle(&real, "skills/deep", "deep-one", "nested bundle");
        fs::write(real.join(ID_MARKER), "github.com__owner__repo\n").unwrap();

        // 名字以暂存前缀开头的线上目录（npm 允许 `tmp-foo` 这类名字）：
        // 它的 final 目录自带标记，不能被当成残留删掉。
        let prefixed = store.join(".tmp-foo");
        write_bundle(&prefixed, "skills/one", "one", "prefixed id");
        fs::write(prefixed.join(ID_MARKER), ".tmp-foo\n").unwrap();

        recover_staging(&home.root());

        assert!(!orphan.exists(), "无标记的 .tmp-* 残留必须被回收");
        assert!(real.exists(), "带标记的正式目录不能被删");
        assert!(prefixed.exists(), "名字以暂存前缀开头的正式目录不能被删");
    }

    #[test]
    fn reconcile_cleans_staging_but_keeps_builtin_seed_state_file() {
        // `pstack-bundle.json` 与 store.json 同级住在中央库里，不带暂存前缀；
        // 暂存回收只处理 `.tmp-*` / `.new-*` / `.backup-*`，同级元数据自然
        // 保留。这条用例从**真实入口** `reconcile()` 走一遍：放一个游离的
        // `.tmp-deadbeef` 残留，确认它被清理、而种子状态一个字节都没动。
        let home = TestHome::new();
        let store = store_dir(&home.root());
        fs::create_dir_all(&store).unwrap();
        let orphan = store.join(".tmp-deadbeef");
        fs::create_dir_all(&orphan).unwrap();
        fs::write(orphan.join("partial.txt"), "half fetched\n").unwrap();
        let state = store.join(crate::skills::builtin::SEED_STATE_FILE);
        let payload =
            "{\"packageId\":\"github.com__July-X__pstack-mirror\",\"appVersion\":\"1.0.0\"}\n";
        fs::write(&state, payload).unwrap();

        reconcile();

        assert!(!orphan.exists(), "游离的 .tmp-* 残留必须被清理");
        assert!(state.exists(), "内置快照的种子状态不能被暂存回收删掉");
        assert_eq!(
            fs::read_to_string(&state).unwrap(),
            payload,
            "内容也不能被改写"
        );
    }

    #[test]
    fn kebab_case_accepts_only_kernel_valid_names() {
        assert!(is_kebab_case("docx"));
        assert!(is_kebab_case("pdf-a11y"));
        assert!(!is_kebab_case(""));
        assert!(!is_kebab_case("-lead"));
        assert!(!is_kebab_case("trail-"));
        assert!(!is_kebab_case("double--dash"));
        assert!(!is_kebab_case("Upper"));
        assert!(!is_kebab_case("with space"));
    }

    #[test]
    fn frontmatter_parses_name_and_description() {
        let text =
            "---\nname: my-skill\ndescription: \"Does things: well\"\nlicense: MIT\n---\nBody";
        assert_eq!(
            parse_skill_markdown(text),
            Some(("my-skill".into(), "Does things: well".into()))
        );
        assert_eq!(parse_skill_markdown("no frontmatter"), None);
        assert_eq!(parse_skill_markdown("---\nname: x\n---\n"), None);
    }

    #[test]
    fn spec_parses_npm_git_and_rejects_bad_local() {
        let npm = parse_spec("@scope/pkg@1.2.3").unwrap();
        assert_eq!(npm.origin, "npm");
        assert_eq!(npm.id, "@scope__pkg");
        assert_eq!(npm.pin.as_deref(), Some("1.2.3"));

        let git = parse_spec("owner/repo").unwrap();
        assert_eq!(git.origin, "git");
        assert_eq!(git.source, "https://github.com/owner/repo.git");

        assert!(parse_spec("/nonexistent/path/xyz").is_err());
    }

    #[test]
    fn scan_finds_bundles_and_flat_files_but_skips_readme() {
        let home = TestHome::new();
        let pkg = home.root().join("pkg");
        write_bundle(&pkg, "skills/deep", "deep-one", "nested bundle");
        fs::write(pkg.join("README.md"), "# readme without frontmatter\n").unwrap();

        let found = scan_package_skills(&pkg, &mut |_| {}).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "deep-one");
        assert_eq!(found[0].rel.replace('\\', "/"), "skills/deep");

        // 带 frontmatter 的根目录扁平文件会被计入；两者都保留并按顺序排列。
        fs::write(
            pkg.join("flat.md"),
            "---\nname: flat-one\ndescription: flat\n---\n",
        )
        .unwrap();
        let found = scan_package_skills(&pkg, &mut |_| {}).unwrap();
        let names: Vec<&str> = found.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["deep-one", "flat-one"]);
    }

    #[test]
    fn scan_warns_on_invalid_frontmatter_and_rejects_duplicates_and_empty() {
        let home = TestHome::new();
        let pkg = home.root().join("pkg");
        write_bundle(&pkg, "good", "good-one", "fine");
        // kernel 同样会忽略的无效候选。
        fs::create_dir_all(pkg.join("bad")).unwrap();
        fs::write(pkg.join("bad/SKILL.md"), "---\ntitle: no name here\n---\n").unwrap();
        let mut warnings = Vec::new();
        let found = scan_package_skills(&pkg, &mut |m| warnings.push(m.to_string())).unwrap();
        assert_eq!(found.len(), 1);
        assert!(warnings.iter().any(|w| w.contains("跳过 bad")));

        let dup = home.root().join("dup");
        write_bundle(&dup, "a", "same-name", "dup");
        write_bundle(&dup, "b", "same-name", "dup");
        let err = scan_package_skills(&dup, &mut |_| {}).unwrap_err();
        assert!(err.to_string().contains("重名"));

        let empty = home.root().join("empty-pkg");
        fs::create_dir_all(&empty).unwrap();
        fs::write(empty.join("README.md"), "# nothing\n").unwrap();
        let err = scan_package_skills(&empty, &mut |_| {}).unwrap_err();
        assert!(err.to_string().contains("没有发现可用技能"));
    }

    #[test]
    fn install_materializes_enables_disables_and_uninstalls() {
        let home = TestHome::new();
        let src = home.root().join("my-source-pack");
        write_bundle(&src, "alpha", "alpha-skill", "first");
        write_bundle(&src, "beta", "beta-skill", "second");

        let spec_str = src.to_string_lossy().to_string();
        let item =
            install_into(&home.root(), &spec_str, "link", &mut |_| {}).expect("install succeeds");
        assert_eq!(item.skills.len(), 2);
        assert!(item.pinned);
        assert_eq!(item.installed_version, "local");

        let alpha = skills_root(&home.root()).join("alpha-skill");
        let beta = skills_root(&home.root()).join("beta-skill");
        assert!(alpha.is_dir());
        assert!(beta.is_dir());

        set_enabled_into(&home.root(), &item.id, "beta-skill", false, &mut |_| {}).unwrap();
        assert!(!beta.exists());
        assert!(alpha.exists());

        set_enabled_into(&home.root(), &item.id, "beta-skill", true, &mut |_| {}).unwrap();
        assert!(beta.exists());

        // 状态反映磁盘上真实的存在性。
        let view = status_for_home(&home.root());
        assert_eq!(view.rows.len(), 1);
        let entry = view.rows[0]
            .skills
            .iter()
            .find(|s| s.name == "beta-skill")
            .unwrap();
        assert!(entry.enabled && entry.present);

        uninstall_into(&home.root(), &item.id, &mut |_| {}).unwrap();
        assert!(!alpha.exists());
        assert!(!beta.exists());
        assert!(status_for_home(&home.root()).rows.is_empty());
    }

    /// 两个内核的开关互相独立：安装与中央库是全局的，MiniMax 的接入标记
    /// 不被 DSH 的启停带着走；老清单没有标记时跟随 DSH，第一次切换时钉住。
    ///
    /// 反向验：把 `syncs_to_mcode` 改成恒读 `enabled`，下面的显式标记断言全红；
    /// 去掉 `set_enabled_into` 里那三行钉值，最后的「切 DSH 时 MiniMax 不跟着变」
    /// 也会红。
    #[test]
    fn mcode_target_is_independent_from_dsh_toggle() {
        let home = TestHome::new();
        let src = home.root().join("two-pack");
        write_bundle(&src, "one", "skill-one", "first");
        write_bundle(&src, "two", "skill-two", "second");
        let spec_str = src.to_string_lossy().to_string();
        let item =
            install_into(&home.root(), &spec_str, "link", &mut |_| {}).expect("install succeeds");
        let id = item.id.clone();
        let entry_view = |name: &str| {
            status_for_home(&home.root())
                .rows
                .into_iter()
                .flat_map(|row| row.skills)
                .find(|skill| skill.name == name)
                .expect("技能行存在")
        };

        // 新装：没有显式标记，MiniMax 跟随 DSH（保持加标记之前的行为）。
        assert!(entry_view("skill-one").mcode_enabled);

        // 显式停用 MiniMax：DSH 的活动视图不受影响。
        set_mcode_enabled_into(&home.root(), &id, "skill-one", false).unwrap();
        assert!(
            skills_root(&home.root()).join("skill-one").exists(),
            "MiniMax 开关不许动 DSH 的活动视图"
        );
        let one = entry_view("skill-one");
        assert!(one.enabled && !one.mcode_enabled);

        // 关掉 DSH 再打开：MiniMax 的显式标记不跟着变。
        set_enabled_into(&home.root(), &id, "skill-one", false, &mut |_| {}).unwrap();
        set_enabled_into(&home.root(), &id, "skill-one", true, &mut |_| {}).unwrap();
        assert!(
            !entry_view("skill-one").mcode_enabled,
            "DSH 开关不许顺带打开 MiniMax"
        );

        // 没有显式标记的技能：切 DSH 时把当时的有效值钉住，MiniMax 不跟着变。
        set_enabled_into(&home.root(), &id, "skill-two", false, &mut |_| {}).unwrap();
        let two = entry_view("skill-two");
        assert!(
            !two.enabled && two.mcode_enabled,
            "MiniMax 保持切换前的有效值"
        );
    }

    /// 启用必须能收编「旧迁移向导解引用落地」的内容拷贝；用户改写过内容的
    /// 同名条目仍然按冲突拒绝。
    ///
    /// 旧迁移向导把旧活动根的符号链接解引用成内容拷贝（不保留跨根链接），
    /// 新清单里没有这份拷贝的物化指纹——修复前 `entry_is_owned` 认不出
    /// 它，启用直接报「技能名冲突」（真实复测：迁移 humanizer 后再启用
    /// 失败）。内容与中央库源逐字节一致的条目是同一份字节，启用应当直接
    /// 收编并补记账，让后续停用 / 卸载拿到凭据。
    #[test]
    fn enable_adopts_migration_content_copy_but_still_rejects_user_edits() {
        let home = TestHome::new();
        let src = home.root().join("migrated-pack");
        write_bundle(&src, "humanizer", "humanizer", "rewrite");

        let spec_str = src.to_string_lossy().to_string();
        let item =
            install_into(&home.root(), &spec_str, "link", &mut |_| {}).expect("install succeeds");
        let target = skills_root(&home.root()).join("humanizer");
        let pkg_skill = store_pkg_dir(&home.root(), &item.id).join("humanizer/SKILL.md");

        // 构造迁移后的现场：停用 + 抹掉物化指纹（迁移清单没有凭据），
        // 再把旧链接解引用成内容拷贝放回活动根。
        set_enabled_into(&home.root(), &item.id, "humanizer", false, &mut |_| {}).unwrap();
        assert!(!target.exists());
        let mut unowned = store_item(&home.root(), &item.id).expect("store item");
        unowned.skills[0].materialized_sha256 = None;
        upsert_item_unlocked(&home.root(), unowned).unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::copy(&pkg_skill, target.join("SKILL.md")).expect("simulate migrated copy");

        // 内容一致 → 收编成功，且停用（凭据已补记）能真正删掉条目。
        set_enabled_into(&home.root(), &item.id, "humanizer", true, &mut |_| {})
            .expect("启用应收编内容一致的同名拷贝");
        assert!(target.join("SKILL.md").exists());
        set_enabled_into(&home.root(), &item.id, "humanizer", false, &mut |_| {}).unwrap();
        assert!(!target.exists(), "收编后的条目必须可以被停用删除");

        // 内容被改写的同名条目不是迁移产物：仍按冲突拒绝，不吞用户修改。
        fs::create_dir_all(&target).unwrap();
        fs::write(
            target.join("SKILL.md"),
            "---\nname: humanizer\ndescription: user edited\n---\n\nMine.\n",
        )
        .unwrap();
        let err =
            set_enabled_into(&home.root(), &item.id, "humanizer", true, &mut |_| {}).unwrap_err();
        assert!(err.to_string().contains("技能名冲突"), "实际：{err}");
    }

    /// copy 模式落地的技能必须能够被正常停用与卸载。
    ///
    /// copy 不是罕见路径：Windows 上未开启「开发者模式」的普通用户拿不到
    /// 符号链接权限，link 必然回退成 copy。修复前所有权判定只认"目标是指向
    /// 中央库的符号链接"，于是真实副本永远不被认领——卸载静默变成空操作，
    /// 技能继续留在内核的发现根里被加载，而 store.json 记录与中央库目录已经
    /// 删掉，壳再也管不到它。
    #[test]
    fn copy_mode_entries_can_be_disabled_and_uninstalled() {
        let home = TestHome::new();
        let src = home.root().join("copy-pack");
        write_bundle(&src, "alpha", "copy-alpha", "first");
        write_bundle(&src, "beta", "copy-beta", "second");

        let item = install_into(&home.root(), &src.to_string_lossy(), "copy", &mut |_| {})
            .expect("copy install succeeds");
        assert_eq!(item.skills.len(), 2);
        assert_eq!(item.actual_mode, "copy");

        let alpha = skills_root(&home.root()).join("copy-alpha");
        let beta = skills_root(&home.root()).join("copy-beta");
        assert!(alpha.is_dir());
        assert!(
            !fs::symlink_metadata(&alpha)
                .expect("copy target metadata")
                .file_type()
                .is_symlink(),
            "copy 模式应当落地真实副本"
        );
        // 每个条目都要记录指纹——这是它之后能被认领的唯一凭据。
        assert!(
            item.skills.iter().all(|e| e.materialized_sha256.is_some()),
            "copy 落地必须记录内容指纹"
        );

        set_enabled_into(&home.root(), &item.id, "copy-beta", false, &mut |_| {}).unwrap();
        assert!(!beta.exists(), "停用必须真的摘掉副本");

        set_enabled_into(&home.root(), &item.id, "copy-beta", true, &mut |_| {}).unwrap();
        assert!(beta.exists());

        uninstall_into(&home.root(), &item.id, &mut |_| {}).unwrap();
        assert!(!alpha.exists(), "copy 模式的条目必须在卸载时被删除");
        assert!(!beta.exists(), "copy 模式的条目必须在卸载时被删除");
    }

    /// 内容被改写过的副本不再属于本商店，卸载时必须留在原处。
    ///
    /// 指纹判定不能退化成"同名即认领"：用户手工改过的技能是自己的东西。
    #[test]
    fn modified_copy_entry_survives_uninstall() {
        let home = TestHome::new();
        let src = home.root().join("modify-pack");
        write_bundle(&src, "alpha", "keep-alpha", "first");
        let item = install_into(&home.root(), &src.to_string_lossy(), "copy", &mut |_| {})
            .expect("copy install succeeds");
        let target = skills_root(&home.root()).join("keep-alpha");
        fs::write(
            target.join("SKILL.md"),
            "---\nname: keep-alpha\ndescription: hand edited\n---\n",
        )
        .unwrap();

        uninstall_into(&home.root(), &item.id, &mut |_| {}).unwrap();
        assert!(target.exists(), "被改写过的条目不应被当作本商店的副本删除");
    }

    /// 升级迁移：修复之前落地的 copy 条目没有指纹，`reconcile` 必须为它们
    /// 补记一次，否则这批用户永远无法卸载这些技能。
    #[test]
    fn reconcile_backfills_fingerprints_for_legacy_copy_entries() {
        let home = TestHome::new();
        let src = home.root().join("legacy-pack");
        write_bundle(&src, "alpha", "legacy-alpha", "first");
        let item = install_into(&home.root(), &src.to_string_lossy(), "copy", &mut |_| {})
            .expect("copy install succeeds");

        // 模拟修复前写下的 store.json：条目存在，但没有指纹字段。
        let mut store = load_store(&home.root());
        for stored in &mut store.items {
            for entry in &mut stored.skills {
                entry.materialized_sha256 = None;
            }
        }
        save_store_unlocked(&home.root(), &store).expect("write legacy store");

        reconcile_home(&home.root());

        let reconciled = load_store(&home.root());
        assert!(
            reconciled.items[0]
                .skills
                .iter()
                .all(|e| e.materialized_sha256.is_some()),
            "reconcile 必须为历史 copy 条目补记指纹"
        );

        uninstall_into(&home.root(), &item.id, &mut |_| {}).unwrap();
        assert!(
            !skills_root(&home.root()).join("legacy-alpha").exists(),
            "补记指纹之后，历史 copy 条目必须可以被卸载"
        );
    }

    #[test]
    fn install_rejects_conflicting_existing_entry() {
        let home = TestHome::new();
        let src = home.root().join("pack");
        write_bundle(&src, "one", "clash-skill", "x");
        // 预先占用活动根，放置外部内容。
        fs::create_dir_all(skills_root(&home.root()).join("clash-skill")).unwrap();
        let err =
            install_into(&home.root(), &src.to_string_lossy(), "link", &mut |_| {}).unwrap_err();
        assert!(err.to_string().contains("冲突"));
    }

    #[test]
    fn reconcile_without_store_file_keeps_store_links() {
        // P0-4：清单文件不存在时不得把活动根里指向中央库的条目当孤儿清掉。
        // 应用自己的错误提示恰好建议用户删除损坏的清单文件，也就是亲手制造
        // 这个形态。
        let home = TestHome::new();
        let src = home.root().join("pack");
        write_bundle(&src, "one", "keep-me", "k");
        install_into(&home.root(), &src.to_string_lossy(), "link", &mut |_| {}).unwrap();
        let target = skills_root(&home.root()).join("keep-me");
        assert!(target.exists());

        fs::remove_file(store_file(&home.root())).unwrap();
        reconcile_home(&home.root());

        assert!(target.exists(), "清单缺失时不得清理活动根条目");
        #[cfg(unix)]
        assert!(store_link_count(&home.root()) > 0, "链接应当仍在");
    }

    #[test]
    fn reconcile_keeps_user_modified_copy_aside() {
        // P0-6：copy 模式下用户改写过的那一份不归技能库所有。reconcile / update
        // 覆盖同名条目时必须改名保留现场，而不是直接把用户内容删掉。
        let home = TestHome::new();
        let src = home.root().join("pack");
        write_bundle(&src, "one", "edited", "e");
        install_into(&home.root(), &src.to_string_lossy(), "copy", &mut |_| {}).unwrap();
        let target = skills_root(&home.root()).join("edited");
        fs::write(
            target.join("SKILL.md"),
            "---\nname: edited\ndescription: mine\n---\n\nMINE\n",
        )
        .unwrap();

        reconcile_home(&home.root());

        let kept: Vec<String> = fs::read_dir(skills_root(&home.root()))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("edited.user-"))
            .collect();
        assert_eq!(kept.len(), 1, "用户改动应被改名保留，实际目录：{kept:?}");
        let kept_text =
            fs::read_to_string(skills_root(&home.root()).join(&kept[0]).join("SKILL.md")).unwrap();
        assert!(kept_text.contains("MINE"), "保留的必须是用户内容");
        let landed = fs::read_to_string(target.join("SKILL.md")).unwrap();
        assert!(landed.contains("Body."), "活动根应重新落地技能库版本");
        let warning = load_store(&home.root()).warning.unwrap_or_default();
        assert!(
            warning.contains("edited.user-"),
            "告警必须给出保留路径：{warning}"
        );
    }

    #[test]
    fn reconcile_repairs_missing_entries_and_sweeps_orphan_links() {
        let home = TestHome::new();
        let src = home.root().join("pack");
        write_bundle(&src, "one", "fix-me", "r");
        // `_item` 仅被下方 unix 专有的孤儿链接代码块读取。
        let _item =
            install_into(&home.root(), &src.to_string_lossy(), "link", &mut |_| {}).unwrap();

        // 模拟外部破坏：链接消失了。
        let target = skills_root(&home.root()).join("fix-me");
        remove_target(&target);
        assert!(!target.exists());
        reconcile_home(&home.root());
        assert!(target.exists());

        // 指向中央库、但中央库清单中已不存在的孤儿链接会被清理；
        // 用户文件保持不动。
        #[cfg(unix)]
        {
            let ghost_src = store_pkg_dir(&home.root(), &_item.id).join("one");
            std::os::unix::fs::symlink(ghost_src, skills_root(&home.root()).join("ghost")).unwrap();
        }
        let user_file = skills_root(&home.root()).join("mine.md");
        fs::write(&user_file, "---\nname: mine\ndescription: keep\n---\n").unwrap();
        reconcile_home(&home.root());
        #[cfg(unix)]
        assert!(!skills_root(&home.root()).join("ghost").exists());
        assert!(user_file.exists());
        assert!(target.exists());
    }

    #[test]
    fn audit_copy_update_refreshes_unchanged_layout() {
        for desired_mode in ["copy", "link"] {
            let home = TestHome::new();
            let src = home.root().join("pack");
            write_bundle(&src, "one", "one", "old");
            let mut item =
                install_into(&home.root(), &src.to_string_lossy(), "copy", &mut |_| {}).unwrap();
            // 第二种对应「期望 link、实际已降级 copy」的存量状态。
            item.mode = desired_mode.into();
            upsert_item_unlocked(&home.root(), item.clone()).unwrap();
            write_bundle(&src, "one", "one", "new");
            update_into(&home.root(), &item.id, &mut |_| {}).unwrap();
            assert_eq!(
                fs::read(skills_root(&home.root()).join("one/SKILL.md")).unwrap(),
                fs::read(src.join("one/SKILL.md")).unwrap()
            );
        }
    }

    #[test]
    fn audit_store_parent_is_not_a_local_skill_source() {
        let home = TestHome::new();
        assert!(parse_spec(&home.root().to_string_lossy()).is_err());
    }

    #[test]
    fn audit_missing_digests_are_not_proof_of_identity() {
        let home = TestHome::new();
        let path = home.root().join("gone");
        fs::write(&path, "before").unwrap();
        let md = fs::metadata(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(!identical_unowned_copy(
            &path,
            &md,
            &home.root().join("missing")
        ));
    }

    #[test]
    fn update_refreshes_layout_changes_while_keeping_disabled_state() {
        let home = TestHome::new();
        let src = home.root().join("pack");
        write_bundle(&src, "keep", "keep-skill", "k");
        write_bundle(&src, "drop", "drop-skill", "d");
        write_bundle(&src, "move", "move-skill", "m");
        let item = install_into(&home.root(), &src.to_string_lossy(), "link", &mut |_| {}).unwrap();

        // 在上游变动之前停用一个保留技能。
        set_enabled_into(&home.root(), &item.id, "keep-skill", false, &mut |_| {}).unwrap();

        // 上游变更：移动 `move`、删除 `drop`、保留 `keep`、新增 `added`。
        fs::remove_dir_all(src.join("move")).unwrap();
        write_bundle(&src, "nested/move", "move-skill", "m");
        fs::remove_dir_all(src.join("drop")).unwrap();
        write_bundle(&src, "added", "added-skill", "a");

        let updated = update_into(&home.root(), &item.id, &mut |_| {}).unwrap();
        let names: Vec<&str> = updated.skills.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["added-skill", "keep-skill", "move-skill"]);
        assert!(!skills_root(&home.root()).join("drop-skill").exists());
        // 停用状态在更新后保留；对应条目仍缺席。
        let kept = updated
            .skills
            .iter()
            .find(|s| s.name == "keep-skill")
            .unwrap();
        assert!(!kept.enabled);
        assert!(!skills_root(&home.root()).join("keep-skill").exists());
        // 被移动的技能在同一个公共名上重新建立链接。
        assert!(skills_root(&home.root()).join("move-skill").exists());
        // 新技能以启用状态加入。
        assert!(skills_root(&home.root()).join("added-skill").exists());
    }

    #[test]
    fn failed_copy_update_removes_new_entries_and_restores_same_name_user_files() {
        let home = TestHome::new();
        let src = home.root().join("pack");
        write_bundle(&src, "old", "old-skill", "old");
        let item = install_into(&home.root(), &src.to_string_lossy(), "copy", &mut |_| {}).unwrap();
        write_bundle(&src, "added", "added-skill", "new");
        write_bundle(&src, "conflict", "user-skill", "new");
        write_bundle(&src, "old", "old-skill", "changed upstream");
        let active = skills_root(&home.root());
        let original = fs::read(active.join("old-skill/SKILL.md")).unwrap();
        let user = active.join("user-skill");
        fs::create_dir_all(&user).unwrap();
        fs::write(user.join("SKILL.md"), b"user contents").unwrap();

        for contents in [original, b"locally edited old skill".to_vec()] {
            fs::write(active.join("old-skill/SKILL.md"), &contents).unwrap();
            let result = update_with_save(
                &home.root(),
                &item.id,
                &PublishOptions::remote(),
                &mut |_| {},
                |_, _| {
                    assert!(active.join("added-skill/SKILL.md").is_file());
                    assert_ne!(fs::read(user.join("SKILL.md")).unwrap(), b"user contents");
                    assert_ne!(
                        fs::read(active.join("old-skill/SKILL.md")).unwrap(),
                        contents
                    );
                    Err(AppError::Io("fixture: 清单写入失败".into()))
                },
            );
            assert!(result.unwrap_err().to_string().contains("清单写入失败"));
            assert!(!active.join("added-skill").exists());
            assert_eq!(fs::read(user.join("SKILL.md")).unwrap(), b"user contents");
            assert_eq!(store_item(&home.root(), &item.id).unwrap().skills.len(), 1);
            assert_eq!(
                fs::read(active.join("old-skill/SKILL.md")).unwrap(),
                contents
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn update_retries_a_locked_old_package_without_replacing_it_if_still_locked() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

        let home = TestHome::new();
        let src = home.root().join("pack");
        write_bundle(&src, "one", "one", "old");
        let item = install_into(&home.root(), &src.to_string_lossy(), "copy", &mut |_| {}).unwrap();
        let old_path = store_pkg_dir(&home.root(), &item.id).join("one/SKILL.md");
        let active_path = skills_root(&home.root()).join("one/SKILL.md");
        let old_body = fs::read(&old_path).unwrap();
        let locked = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&old_path)
            .unwrap();
        write_bundle(&src, "one", "one", "new");

        let error = update_into(&home.root(), &item.id, &mut |_| {}).unwrap_err();
        assert!(error.to_string().contains("os error 5"), "{error}");
        assert_eq!(fs::read(&old_path).unwrap(), old_body);
        assert_eq!(fs::read(&active_path).unwrap(), old_body);
        assert_eq!(
            store_item(&home.root(), &item.id).unwrap().skills[0].description,
            "old"
        );

        let mut locked = Some(locked);
        let updated = update_into(&home.root(), &item.id, &mut |message| {
            if message == "正在重试备份旧版本" {
                drop(locked.take());
            }
        })
        .expect("占用解除后应自动完成本次更新");
        assert!(locked.is_none(), "必须实际触发备份重试");
        assert_eq!(updated.skills[0].description, "new");
        assert_eq!(
            fs::read(&active_path).unwrap(),
            fs::read(src.join("one/SKILL.md")).unwrap()
        );
    }

    /// 复现"更新后还显示旧版本号 + 提示用户继续更新"问题：
    /// `check_updates` 在 store.json 里留下的 `latest_version` 必须随
    /// `update_into` 同步到新拉取的版本，否则 UI 元数据与"有更新"角标
    /// 会一直显示用户刚刚安装完成的「幻影新版本」。
    #[test]
    fn update_syncs_installed_and_latest_to_fetched_version() {
        let home = TestHome::new();
        let src = home.root().join("pack");
        write_bundle(&src, "alpha", "alpha-skill", "first");
        let item = install_into(&home.root(), &src.to_string_lossy(), "link", &mut |_| {}).unwrap();

        // 模拟此前 check_updates 写入的旧 latest_version，并把 installed_version
        // 故意改成更老的字符串（覆盖 install 阶段写入的 "local"），让 update 的
        // 版本同步动作有真实差异可断言。
        {
            let mut store = load_store(&home.root());
            store.items[0].latest_version = Some("v9.9.9".into());
            store.items[0].installed_version = "0.0.0-old".into();
            save_store_unlocked(&home.root(), &store).unwrap();
        }

        let updated = update_into(&home.root(), &item.id, &mut |_| {}).unwrap();

        // 没有这行修正时，update 会把 previous.installed_version 原样保留，
        // 卡片继续显示 "0.0.0-old"。
        assert_eq!(
            updated.installed_version, "local",
            "installed_version must sync to fetched version after update"
        );
        // 没有这行修正时，latest_version 会保留之前的 "v9.9.9"，UI 仍会
        // 把它当作可更新版本显示。
        assert_eq!(
            updated.latest_version.as_deref(),
            Some("local"),
            "latest_version must sync to installed_version after update"
        );

        // 同一份数据落盘后，status 行必须把 latest_version 过滤掉。
        let view = status_for_home(&home.root());
        assert_eq!(view.rows.len(), 1);
        assert!(
            view.rows[0].latest_version.is_none(),
            "row.latest_version must be hidden when it equals installed_version, got {:?}",
            view.rows[0].latest_version
        );
        assert_eq!(view.updates, 0);
    }

    #[cfg(unix)]
    #[test]
    fn scan_skips_symlinked_skill_md_to_avoid_double_counting_redirects() {
        // 复现 blader/humanizer v2.11.1 的打包怪癖：根目录下有一份真实
        // SKILL.md，`skills/<name>/` 下还放了一份符号链接副本。
        // 若扫描不感知符号链接，重定向会导致同一技能被重复计入，
        // 名字重复检查会让安装失败。
        let home = TestHome::new();
        let pkg = home.root().join("pkg");
        fs::create_dir_all(pkg.join("skills/humanizer")).unwrap();
        fs::write(
            pkg.join("SKILL.md"),
            "---\nname: humanizer\ndescription: |\n  Rewrite text that sounds AI.\n---\n",
        )
        .unwrap();
        std::os::unix::fs::symlink("../../SKILL.md", pkg.join("skills/humanizer/SKILL.md"))
            .unwrap();

        let found = scan_package_skills(&pkg, &mut |_| {}).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "humanizer");
        assert_eq!(found[0].rel, "SKILL.md");
    }

    /// 清单损坏时不得清扫活动根：那会让运行中的内核立刻丢掉全部技能。
    #[test]
    fn corrupt_store_does_not_sweep_skill_links() {
        let home = TestHome::new();
        let src = home.root().join("pack");
        write_bundle(&src, "one", "keep-me", "r");
        install_into(&home.root(), &src.to_string_lossy(), "link", &mut |_| {}).unwrap();
        let target = skills_root(&home.root()).join("keep-me");
        assert!(target.exists());

        let damaged = "{ broken json";
        fs::write(store_file(&home.root()), damaged).unwrap();
        reconcile_home(&home.root());

        assert!(target.exists(), "清单损坏时不得清扫活动根里的技能链接");
        assert_eq!(
            fs::read_to_string(store_file(&home.root())).unwrap(),
            damaged,
            "损坏的原文件不得被覆盖"
        );
    }

    #[test]
    fn update_check_only_advances_when_something_succeeded() {
        let info = |error: Option<&str>| SkillUpdateInfo {
            id: String::from("x"),
            latest: None,
            error: error.map(str::to_string),
        };
        // 没有已装技能：确实检查过了。
        assert!(should_advance_update_check(&[]));
        // 至少一个来源成功。
        assert!(should_advance_update_check(&[
            info(Some("超时")),
            info(None)
        ]));
        // 全部失败：不能推进，否则 15 分钟内自动检查静默停摆。
        assert!(!should_advance_update_check(&[
            info(Some("超时")),
            info(Some("DNS 失败"))
        ]));
    }

    /// 技能名冲突导致安装失败时不能留半成品：已落地的条目要摘掉、中央库
    /// 目录要清掉、store.json 不得出现这个包（否则面板显示未安装、工作台里
    /// 却已经生效，卸载还会报「不在中央库中」）。
    #[test]
    fn failed_install_rolls_back_materialized_skills_and_store_dir() {
        let home = TestHome::new();
        let first = home.root().join("first");
        write_bundle(&first, "humanizer", "humanizer", "已有技能");
        install_into(&home.root(), &first.to_string_lossy(), "link", &mut |_| {})
            .expect("先装一个占用 humanizer 的包");

        let second = home.root().join("second");
        // 扫描按名字排序：aaa-new 先落地，humanizer 随后撞名失败。
        write_bundle(&second, "aaa-new", "aaa-new", "新技能");
        write_bundle(&second, "humanizer", "humanizer", "冲突");
        install_into(&home.root(), &second.to_string_lossy(), "link", &mut |_| {})
            .expect_err("同名技能必须让安装失败");

        let second_id = parse_spec(&second.to_string_lossy()).unwrap().id;
        assert!(
            store_item(&home.root(), &second_id).is_none(),
            "失败安装不能写进 store.json"
        );
        assert!(
            !store_pkg_dir(&home.root(), &second_id).exists(),
            "失败安装不能留下中央库目录"
        );
        assert!(
            !skills_root(&home.root()).join("aaa-new").exists(),
            "已落地的条目必须回滚"
        );
        assert!(
            skills_root(&home.root()).join("humanizer").exists(),
            "原有技能必须还在"
        );
    }

    /// 发布后的步骤失败时把新内容删掉、旧版本换回来（更新失败不能出现
    /// 「清单旧版本、实际新内容、且无版本可回退」）。
    #[test]
    fn rollback_published_restores_the_backup() {
        let home = TestHome::new();
        let dir = home.root().join("pkg");
        let backup = home.root().join("backup");
        fs::create_dir_all(dir.join("new")).unwrap();
        fs::create_dir_all(backup.join("old")).unwrap();
        let fetched = FetchedPackage {
            dir: dir.clone(),
            version: "v2".into(),
            skills: Vec::new(),
            backup: Some(backup.clone()),
        };
        rollback_published(&fetched).expect("回滚成功");
        assert!(dir.join("old").exists(), "旧版本必须回到正式目录");
        assert!(!dir.join("new").exists(), "新内容必须删掉");
        assert!(!backup.exists(), "备份已换回，不能再留着");
    }

    /// 首次安装失败：没有备份可换，只把新目录删干净。
    #[test]
    fn rollback_published_removes_a_first_install() {
        let home = TestHome::new();
        let dir = home.root().join("pkg");
        fs::create_dir_all(dir.join("new")).unwrap();
        let fetched = FetchedPackage {
            dir: dir.clone(),
            version: "v1".into(),
            skills: Vec::new(),
            backup: None,
        };
        rollback_published(&fetched).expect("回滚成功");
        assert!(!dir.exists(), "首次安装失败后中央库目录必须清掉");
    }
}
