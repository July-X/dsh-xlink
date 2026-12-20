//! 内置 pstack 快照的种子、回退与状态机。
//!
//! 交付形态（设计稿 `docs/features/extensions/pstack-skill-mirror-design.md`
//! §2.6 / §4.5）：发布构建把镜像仓一个 tag 的整棵树放进应用资源
//!（`resources/pstack/`），壳在启动时把它**当作一次普通商店安装**种进中央库；
//! 用户之后可以在面板更新到镜像仓 HEAD，或回退到应用内置版本。
//!
//! 三条不可让步的约束：
//! 1. 种子与回退都不联网，走 `manage` 的同一套 `.tmp-*` → `.new-*` →
//!    `.backup-*` 三段式；失败保留旧版本与逐技能启用状态；
//! 2. 首次 seed 显式把 MiniMax 接入关掉（`mcode_enabled = false`），之后的
//!    自动重种与回退**保留**用户已有的 `enabled` / `mcode_enabled`；
//! 3. 读不出或损坏的 `store.json` 绝不按空清单覆盖；任何跳过都写
//!    `store.warning`，不阻断启动。
//!
//! 有意不碰内置插件通道（`builtins.rs` / `upstream.rs` / `materialize.rs`）：
//! pstack 的单位是技能，种子包就是一个普通商店包，逐技能开关、更新、回退
//! 全部复用商店既有能力。

use std::path::{Path, PathBuf};
use std::sync::RwLock;

use serde::{Deserialize, Serialize};

use crate::shell::error::AppError;
use crate::shell::paths;
use crate::skills::manage::{self, PublishOptions};

/// 镜像仓的权威地址。中央库 id 固定走 `parse_spec` 的 URL 分支
///（`github.com__July-X__pstack-mirror`），与用户手动用完整 URL 安装、
/// 以及带 `.git` 后缀的写法归一到同一个包。
pub(crate) const MIRROR_URL: &str = "https://github.com/July-X/pstack-mirror";
/// 种子状态文件，与 `store.json` 同级住在中央库里。`reconcile` 的暂存/
/// 孤儿扫描必须显式放过它（见 `manage::recover_staging`）。
pub(crate) const SEED_STATE_FILE: &str = "pstack-bundle.json";

/// 包级总开关的判据：只有 pstack 镜像包走「一个开关管全包」的呈现。
///
/// 判据是**包 id**而不是「是不是内置 seed 的」——手动用完整 URL 安装的同一个
/// 镜像包也应该是总开关；换成别的社区包则完全保持逐技能开关。id 由
/// `manage::parse_spec(MIRROR_URL)` 现算，前端不硬编码字符串。
pub(crate) fn is_package_toggle_id(id: &str) -> bool {
    manage::parse_spec(MIRROR_URL).is_ok_and(|spec| spec.id == id)
}

/// 资源目录里的快照根（`resource_dir/pstack`，dev 下可由 `PSTACK_BUNDLE_DIR` 顶替）。
const RESOURCE_DIR: &str = "pstack";
const BUNDLE_MANIFEST: &str = "bundle-manifest.json";
const MAX_BUNDLE_BYTES: u64 = 1_572_864; // 1.5 MB
const MAX_BUNDLE_FILES: usize = 400;

// --- 数据模型 --------------------------------------------------------------

/// `bundle-manifest.json`：发布脚本生成的应用侧元数据（不是镜像包内容，
/// 复制进中央库时会被排除）。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BundleManifest {
    mirror_url: String,
    mirror_tag: String,
    mirror_commit: String,
    pstack_version: String,
    pstack_commit: String,
    content_sha256: String,
    #[serde(default)]
    file_count: u64,
    #[serde(default)]
    files: Vec<BundleFile>,
}

#[derive(Debug, Clone, Deserialize)]
struct BundleFile {
    path: String,
    sha256: String,
}

/// 镜像仓写在 bundle 里的版本记录（只用来交叉核对清单）。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PstackVersion {
    upstream_version: String,
    upstream_commit: String,
    content_sha256: String,
    #[serde(default)]
    file_count: u64,
    #[serde(default)]
    bytes: u64,
}

/// 校验通过的内置快照身份。面板与启动逻辑都读这份，不各自解析 manifest。
#[derive(Debug, Clone)]
pub(crate) struct BundleInfo {
    pub(crate) package_id: String,
    pub(crate) root: PathBuf,
    pub(crate) mirror_tag: String,
    /// 40 位镜像仓提交 sha。
    pub(crate) commit: String,
    pub(crate) version: String,
}

impl BundleInfo {
    /// 商店版本基线：镜像仓提交前 7 位（**不是**上游 `pstackCommit`——商店
    /// 更新比的是镜像仓 HEAD）。
    pub(crate) fn commit7(&self) -> String {
        self.commit.chars().take(7).collect()
    }

    /// 给人看的版本：`0.15.51 (6b545a7)`。
    pub(crate) fn display_version(&self) -> String {
        format!("{} ({})", self.version, self.commit7())
    }
}

/// 种子状态：`{ packageId, appVersion, seedVersion, seededAt }`。
///
/// `seedVersion` 是 `Option`：`None` 表示「不是本壳种进去的」（例如用户早先手动
/// 用完整 URL 装过镜像包）。这种包的自动跟随**不成立**——我们没有可信的
/// 「上次内置基线」，贸然把当前版本记成基线会在下次应用升级时覆盖用户的选择。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SeedState {
    package_id: String,
    app_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seed_version: Option<String>,
    #[serde(default)]
    seeded_at: String,
}

impl SeedState {
    fn new(package_id: &str, app_version: &str, seed_version: Option<String>) -> Self {
        Self {
            package_id: package_id.to_string(),
            app_version: app_version.to_string(),
            seed_version,
            seeded_at: crate::shell::process::epoch_secs_string(),
        }
    }
}

/// 一次 seed 的结果（给日志与测试看，不直接进 UI）。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SeedAction {
    /// 本次种入（首次，或应用升级后跟随新快照）。
    Seeded,
    /// 同一应用版本反复启动：什么都不做。
    Unchanged,
    /// 用户在这个应用版本里卸载过，不重种。
    UninstalledThisVersion,
    /// 活动视图存在同名技能，跳过并写 warning。
    Conflict,
    /// 快照缺失/损坏，跳过并写 warning。
    BundleInvalid,
    /// `store.json` 读不出来，跳过并写 warning（绝不按空清单覆盖）。
    StoreCorrupt,
}

// --- 运行时快照身份 --------------------------------------------------------

static BUNDLE_INFO: RwLock<Option<BundleInfo>> = RwLock::new(None);

/// 当前进程认到的内置快照身份（面板据此显示 chip 与回退按钮）。
pub(crate) fn bundle_info() -> Option<BundleInfo> {
    BUNDLE_INFO
        .read()
        .ok()
        .and_then(|guard| guard.as_ref().cloned())
}

fn remember(info: &BundleInfo) {
    if let Ok(mut guard) = BUNDLE_INFO.write() {
        *guard = Some(info.clone());
    }
}

/// 壳侧解析到的内置快照根。三态而不是 `Option`：**「没配」与「配错了」
/// 必须分开**——前者是 dev 常态（静默跳过），后者要写 warning，否则按设计稿
/// 配了变量却什么都没发生，用户看到的只是「内置包一直不出现」。
pub(crate) enum BundleRoot {
    /// 没有配置任何快照来源：dev 未打包时的正常状态。
    Absent,
    /// 快照目录就绪（含 `bundle-manifest.json`）。
    Ready(PathBuf),
    /// 显式配置了但不可用，或误用了脚本侧变量；理由要原样告诉用户。
    Invalid(String),
}

impl BundleRoot {
    pub(crate) fn ready(&self) -> Option<&Path> {
        match self {
            BundleRoot::Ready(path) => Some(path),
            _ => None,
        }
    }

    pub(crate) fn problem(&self) -> Option<&str> {
        match self {
            BundleRoot::Invalid(reason) => Some(reason),
            _ => None,
        }
    }
}

/// 一个目录本身是内置快照根、或它下面有 `pstack/` 子目录时返回快照根。
fn bundle_at(path: PathBuf) -> Option<PathBuf> {
    if path.join(BUNDLE_MANIFEST).is_file() {
        return Some(path);
    }
    let nested = path.join(RESOURCE_DIR);
    nested.join(BUNDLE_MANIFEST).is_file().then_some(nested)
}

const ROOT_ENV: &str = "PSTACK_BUNDLE_ROOT";
const SCRIPT_DIR_ENV: &str = "PSTACK_BUNDLE_DIR";

/// 纯函数形式的解析：把三个来源摊开，好在单测里逐个构造。
///
/// `PSTACK_BUNDLE_ROOT` 只给壳运行时用（指向含 `bundle-manifest.json` 的快照
/// 目录）；`PSTACK_BUNDLE_DIR` 是**打包脚本**的输入（镜像仓 checkout，本身没有
/// manifest）。两者同名复用过一版，结果是按设计稿配好变量后 dev 壳静默不种——
/// 变量语义必须在这里分开，误用时给出可操作的说明而不是装作没配。
fn classify_bundle_root(
    root_env: Option<PathBuf>,
    script_dir_env: Option<PathBuf>,
    resource_dir: Option<PathBuf>,
) -> BundleRoot {
    if let Some(path) = root_env {
        return match bundle_at(path.clone()) {
            Some(ready) => BundleRoot::Ready(ready),
            None => BundleRoot::Invalid(format!(
                "{ROOT_ENV}={} 不存在或缺少 {BUNDLE_MANIFEST}；先运行 npm run prep:pstack，再把 {ROOT_ENV} 指向 src-tauri/resources/pstack",
                path.display()
            )),
        };
    }
    if let Some(path) = script_dir_env {
        return BundleRoot::Invalid(format!(
            "{SCRIPT_DIR_ENV}={} 是打包脚本的输入（镜像仓 checkout，不含 {BUNDLE_MANIFEST}），壳运行时请改用 {ROOT_ENV} 指向 src-tauri/resources/pstack；先运行 npm run prep:pstack",
            path.display()
        ));
    }
    resource_dir
        .and_then(bundle_at)
        .map(BundleRoot::Ready)
        .unwrap_or(BundleRoot::Absent)
}

/// 解析内置快照根：优先 dev 的 `PSTACK_BUNDLE_ROOT`，其次 Tauri 资源目录。
///
/// 两者都没有时返回 [`BundleRoot::Absent`]——dev 环境没带 bundle 是正常状态，
/// 跳过 seed，不阻断启动。只有带 `bundle-manifest.json` 的目录才算内置快照：
/// 没有逐文件 sha256 就无法证明装进去的是哪一版，壳不猜。
pub(crate) fn resolve_bundle_root(app: &tauri::AppHandle) -> BundleRoot {
    let root_env = std::env::var_os(ROOT_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let script_dir_env = std::env::var_os(SCRIPT_DIR_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let resource_dir = tauri::Manager::path(app).resource_dir().ok();
    classify_bundle_root(root_env, script_dir_env, resource_dir)
}

// --- 快照校验 --------------------------------------------------------------

fn hex_sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    crate::shell::digest::hex(&hasher.finalize()[..])
}

fn is_commit(sha: &str) -> bool {
    sha.len() == 40
        && sha
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// 收集快照内的普通文件（POSIX 相对路径）。仓库自身文件（`.git` / `.staging`
/// / `.github`）不算内容；符号链接与 junction 直接拒绝——商店会跳过链接，
/// 放行它们只会让「装进去的内容」与「校验过的内容」不是同一份。
fn collect_bundle_files(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("读不了 {}：{e}", dir.display()))?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if matches!(name.as_str(), ".git" | ".staging" | ".github") {
            continue;
        }
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|e| format!("读不了 {}：{e}", path.display()))?;
        if meta.file_type().is_symlink() {
            return Err(format!(
                "内置快照里不允许符号链接/junction：{}",
                path.display()
            ));
        }
        if meta.is_dir() {
            collect_bundle_files(root, &path, out)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push(rel);
        }
    }
    Ok(())
}

fn safe_rel_path(rel: &str) -> bool {
    !rel.is_empty()
        && !rel.starts_with('/')
        && !rel.contains('\\')
        && rel
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != ".." && !part.contains(':'))
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("读不了 {}：{e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{} 不是合法 JSON：{e}", path.display()))
}

/// 校验一份内置快照，返回可用于 seed/回退/展示的身份。
///
/// 判据与发布脚本 `--check` 同源：逐文件 sha256（含无多余/缺失文件）、
/// `contentSha256` 与镜像仓版本记录一致、适配层 `pstack-dsh` 在、
/// `LICENSE` 在、体积与文件数在预算内。
pub(crate) fn load_and_validate(root: &Path) -> Result<BundleInfo, String> {
    let manifest: BundleManifest = read_json(&root.join(BUNDLE_MANIFEST))?;
    if manifest.mirror_url != MIRROR_URL {
        return Err(format!(
            "内置快照的 mirrorUrl 是 {:?}，应为 {MIRROR_URL}",
            manifest.mirror_url
        ));
    }
    if !is_commit(&manifest.mirror_commit) {
        return Err(format!(
            "内置快照的 mirrorCommit 不是 40 位 hex：{:?}",
            manifest.mirror_commit
        ));
    }
    if !is_sha256(&manifest.content_sha256) {
        return Err("内置快照的 contentSha256 不是 64 位 hex".into());
    }
    if !manifest.mirror_tag.starts_with("mirror/v") || manifest.mirror_tag.len() < 16 {
        return Err(format!(
            "内置快照的 mirrorTag 形状不对：{:?}（应为 mirror/v<版本>-<sha7>）",
            manifest.mirror_tag
        ));
    }
    if !is_commit(&manifest.pstack_commit) {
        return Err(format!(
            "内置快照的 pstackCommit 不是 40 位 hex：{:?}",
            manifest.pstack_commit
        ));
    }
    // tag 后缀是上游 pstack 的提交短 hash，不是镜像仓提交；`--check` 在离线侧
    // 能核对的只有这一条，别让它与 `pstackCommit` 各说各话。
    let tag_suffix = manifest.mirror_tag.rsplit('-').next().unwrap_or("");
    if tag_suffix.len() != 7
        || !tag_suffix.chars().all(|c| c.is_ascii_hexdigit())
        || !manifest.pstack_commit.starts_with(tag_suffix)
    {
        return Err(format!(
            "内置快照的 mirrorTag 后缀与 pstackCommit 不一致：{:?} / {:?}",
            manifest.mirror_tag, manifest.pstack_commit
        ));
    }
    if manifest.files.is_empty() {
        return Err("内置快照缺少逐文件 sha256 清单".into());
    }
    let version: PstackVersion = read_json(&root.join("pstack-version.json"))?;
    if version.content_sha256 != manifest.content_sha256 {
        return Err("内置快照的 contentSha256 与 pstack-version.json 不一致".into());
    }
    if version.upstream_version != manifest.pstack_version
        || version.upstream_commit != manifest.pstack_commit
    {
        return Err("内置快照的 pstackVersion/pstackCommit 与 pstack-version.json 不一致".into());
    }
    if version.file_count != 0
        && manifest.file_count != 0
        && version.file_count != manifest.file_count
    {
        return Err("内置快照的内容层文件数与 pstack-version.json 不一致".into());
    }

    // 逐文件摘要必须对得上，并且磁盘上没有清单外的文件：sha256 清单覆盖
    // 「内容没被改」，集合相等覆盖「没有被塞进额外文件」。
    let mut listed = std::collections::BTreeSet::new();
    let mut total_bytes: u64 = 0;
    for file in &manifest.files {
        if !safe_rel_path(&file.path) {
            return Err(format!("内置快照清单里有非法路径 {:?}", file.path));
        }
        if !is_sha256(&file.sha256) {
            return Err(format!("内置快照清单里 {} 的 sha256 形状不对", file.path));
        }
        let path = root.join(&file.path);
        let bytes = std::fs::read(&path)
            .map_err(|e| format!("内置快照缺文件 {}（{e}）；请重新生成资源", file.path))?;
        let digest = hex_sha256(&bytes);
        if digest != file.sha256 {
            return Err(format!(
                "内置快照文件 {} 与清单摘要不一致（内容被改动或未重新生成）",
                file.path
            ));
        }
        total_bytes += bytes.len() as u64;
        listed.insert(file.path.clone());
    }
    let mut actual = Vec::new();
    collect_bundle_files(root, root, &mut actual)?;
    let actual_set: std::collections::BTreeSet<String> = actual
        .iter()
        .filter(|rel| rel.as_str() != BUNDLE_MANIFEST)
        .cloned()
        .collect();
    if actual_set != listed {
        return Err("内置快照的文件集合与清单不一致".into());
    }
    if actual.len() > MAX_BUNDLE_FILES {
        return Err(format!(
            "内置快照有 {} 个文件，超过 {MAX_BUNDLE_FILES} 个的预算",
            actual.len()
        ));
    }
    if total_bytes > MAX_BUNDLE_BYTES {
        return Err(format!("内置快照 {total_bytes} 字节，超过 1.5 MB 预算"));
    }
    if version.bytes > total_bytes {
        return Err(format!(
            "内置快照的内容层记录 {} 字节，比快照自身 {total_bytes} 字节还大；版本记录与内容不匹配",
            version.bytes
        ));
    }
    if !root.join("LICENSE").is_file() {
        return Err("内置快照缺少 LICENSE".into());
    }
    // 适配层丢了等于映射失效：名字必须与目录逐字相同。
    let adapter = root.join("skills").join("pstack-dsh").join("SKILL.md");
    let text = std::fs::read_to_string(&adapter)
        .map_err(|e| format!("内置快照缺少适配层 skills/pstack-dsh/SKILL.md（{e}）"))?;
    let named = crate::skills::skill_frontmatter::parse(&text)
        .and_then(|fm| fm.name)
        .is_some_and(|name| name == "pstack-dsh");
    if !named {
        return Err("内置快照的适配层 frontmatter name 不是 pstack-dsh".into());
    }

    let package_id = manage::parse_spec(MIRROR_URL)
        .map_err(|e| format!("无法计算内置包 id：{e}"))?
        .id;
    Ok(BundleInfo {
        package_id,
        root: root.to_path_buf(),
        mirror_tag: manifest.mirror_tag,
        commit: manifest.mirror_commit,
        version: manifest.pstack_version,
    })
}

// --- 种子状态文件 ----------------------------------------------------------

fn seed_state_path() -> PathBuf {
    paths::skills_store_root().join(SEED_STATE_FILE)
}

fn read_seed_state() -> Option<SeedState> {
    let text = std::fs::read_to_string(seed_state_path()).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_seed_state(state: &SeedState) -> Result<(), AppError> {
    crate::shell::state::save(&seed_state_path(), state, SEED_STATE_STATE)
}

const SEED_STATE_STATE: crate::shell::state::StateCtx = crate::shell::state::StateCtx {
    corrupt: |reason| format!("内置快照种子状态损坏（{reason}）；本次按「没有种子记录」处理"),
    kind: AppError::Skill,
};

// --- 启动 seed -------------------------------------------------------------

/// 内置 pstack 自己写的 `store.warning` 统一前缀。
///
/// 成功种入 / 成功回退后要清掉的只有「内置快照自己说过的话」；商店更新保留了
/// 用户改名文件之类的警告必须原样留着。判据是前缀，不解析整句文案。
pub(crate) const WARNING_PREFIX: &str = "内置 pstack：";

/// 写一条中央库级告警；调用方**未持锁**时用它（内部取锁）。
fn warn(home: &Path, text: &str) {
    let text = format!("{WARNING_PREFIX}{text}");
    eprintln!("dsh-xlink: {text}");
    if let Ok(_guard) = manage::lock_store_write(home) {
        manage::append_store_warning_unlocked(home, &text);
    }
}

/// 同 [`warn`]，但调用方必须已持有商店锁。
///
/// 这个区分不是洁癖：商店锁是进程内 + 跨进程两把，不可重入。持锁时再走
/// `warn` 会在这里自锁——启动 seed 的几条分支（冲突、清单损坏、种入失败）
/// 恰好都在持锁上下文里。
fn warn_unlocked(home: &Path, text: &str) {
    let text = format!("{WARNING_PREFIX}{text}");
    eprintln!("dsh-xlink: {text}");
    manage::append_store_warning_unlocked(home, &text);
}

/// 启动时确保内置快照已种入（`lib.rs` 在 `skills::reconcile` 之后、建窗前调用）。
///
/// 先按 [`BundleRoot`] 区分「没配」与「配错」：配错要写 warning 并返回
/// [`SeedAction::BundleInvalid`]，不能静默跳过。其余路径看 [`ensure_seeded`]。
pub(crate) fn ensure_seeded_with(home: &Path, app_version: &str, root: BundleRoot) -> SeedAction {
    match root {
        BundleRoot::Absent => SeedAction::Unchanged,
        BundleRoot::Invalid(reason) => {
            warn(
                home,
                &format!("内置 pstack 技能快照配置不可用，本次跳过种入：{reason}"),
            );
            SeedAction::BundleInvalid
        }
        BundleRoot::Ready(path) => ensure_seeded(home, app_version, Some(&path)),
    }
}

/// 启动时确保内置快照已种入（给定快照根）。
///
/// 任何「快照不可用 / 内容损坏 / 冲突 / 清单损坏」都只写 warning 并返回：
/// seed 是增强，不是启动前提。返回 `Ok` 不代表种成功了——结果在
/// [`SeedAction`] 里，日志与测试用它区分路径。
pub(crate) fn ensure_seeded(
    home: &Path,
    app_version: &str,
    bundle_root: Option<&Path>,
) -> SeedAction {
    let Some(root) = bundle_root else {
        // dev 环境没带 bundle：这是正常状态，不写 warning 也不阻断启动。
        return SeedAction::Unchanged;
    };
    let info = match load_and_validate(root) {
        Ok(info) => info,
        Err(reason) => {
            warn(
                home,
                &format!("应用内置的 pstack 技能快照校验失败，本次跳过种入：{reason}"),
            );
            return SeedAction::BundleInvalid;
        }
    };
    remember(&info);
    match seed_locked(home, app_version, &info) {
        Ok(action) => action,
        Err(error) => {
            // 这里的失败发生在种入途中（发布/物化/写清单）。锁在
            // `seed_locked` 里已经释放，可以走取锁的 `warn`。
            warn(
                home,
                &format!("应用内置的 pstack 技能快照种入失败：{error}"),
            );
            SeedAction::BundleInvalid
        }
    }
}

fn seed_locked(home: &Path, app_version: &str, info: &BundleInfo) -> Result<SeedAction, AppError> {
    let _guard = manage::lock_store_write(home)?;
    // 读不出来就退出：把损坏当成空清单会让后续 upsert 用空清单覆盖用户记录。
    let store = match manage::load_store_checked(home) {
        Ok(store) => store,
        Err(error) => {
            // 写 warning 的路径同样读不出清单，于是这一步是尽力而为（不覆盖）。
            warn_unlocked(
                home,
                &format!(
                    "技能清单读不出来，本次跳过内置 pstack 种子（{error}）；技能清单没有被改写"
                ),
            );
            return Ok(SeedAction::StoreCorrupt);
        }
    };
    let existing = store.items.iter().find(|item| item.id == info.package_id);
    let state = read_seed_state();

    let Some(item) = existing else {
        // 用户在当前应用版本里卸载过：不重种（跨版本升级才恢复内置属性）。
        if state
            .as_ref()
            .is_some_and(|s| s.package_id == info.package_id && s.app_version == app_version)
        {
            return Ok(SeedAction::UninstalledThisVersion);
        }
        let conflicts = active_conflicts(&info.root)?;
        if !conflicts.is_empty() {
            warn_unlocked(
                home,
                &format!(
                    "活动视图里已存在与内置 pstack 技能同名、且不归技能库管理的条目（{}），\
                     本次跳过种入以免覆盖你的技能。请先在面板停用/卸载占用这些名字的旧包\
                     （简写安装的 pstack-mirror 会落成另一个包 id），然后重启应用",
                    conflicts.join("、")
                ),
            );
            return Ok(SeedAction::Conflict);
        }
        let spec = manage::parse_spec(MIRROR_URL)?;
        // 扫描阶段被跳过的技能走 on_progress 的「跳过 …」消息；种子在启动期
        // 跑，没有面板承接这些行，收集起来落成 store.warning，别让用户看到
        // 少了几项却没有任何解释。
        let mut skipped: Vec<String> = Vec::new();
        manage::install_resolved(
            home,
            &spec,
            "link",
            &PublishOptions::builtin_seed(&info.root, &info.commit7()),
            &mut |message| {
                if message.starts_with("跳过 ") {
                    skipped.push(message.to_string());
                }
            },
        )?;
        // 先装包、后写基线：中间若进程崩溃，包已在中央库而种子基线为 None，
        // 后续启动不会自动覆盖它（没有可信基线时自动跟随不成立）。
        // 宁可少一次自动跟随，也不拿「刚才装的是哪一版」去猜。
        write_seed_state(&SeedState::new(
            &info.package_id,
            app_version,
            Some(info.commit7()),
        ))?;
        // 种入真的成功了：此前因冲突/坏配置留下的内置快照告警已经过时，
        // 留在面板顶部只会让用户以为问题还在。只清自己前缀的告警。
        manage::clear_store_warning_unlocked(home, WARNING_PREFIX);
        if !skipped.is_empty() {
            warn_unlocked(
                home,
                &format!(
                    "种入时跳过 {} 项技能（{}）；检查内置快照的 frontmatter",
                    skipped.len(),
                    skipped.join("；")
                ),
            );
        }
        return Ok(SeedAction::Seeded);
    };

    // 已有 item：只认内置 id 且 git 来源，其余一律不碰。
    if item.origin != "git" {
        return Ok(SeedAction::Unchanged);
    }
    let seeded_baseline = state
        .as_ref()
        .and_then(|s| s.seed_version.as_deref())
        .is_some_and(|seed| seed == item.installed_version);
    let followed = seeded_baseline && !item.pinned && info.commit7() != item.installed_version;
    if followed {
        let mut skipped: Vec<String> = Vec::new();
        manage::update_resolved(
            home,
            &info.package_id,
            &PublishOptions::builtin_reseed(&info.root, &info.commit7()),
            &mut |message| {
                if message.starts_with("跳过 ") {
                    skipped.push(message.to_string());
                }
            },
        )?;
        write_seed_state(&SeedState::new(
            &info.package_id,
            app_version,
            Some(info.commit7()),
        ))?;
        manage::clear_store_warning_unlocked(home, WARNING_PREFIX);
        if !skipped.is_empty() {
            warn_unlocked(
                home,
                &format!(
                    "重种时跳过 {} 项技能（{}）；检查内置快照的 frontmatter",
                    skipped.len(),
                    skipped.join("；")
                ),
            );
        }
        return Ok(SeedAction::Seeded);
    }
    // 用户已更新到镜像仓新版、钉了版本、或本来就是当前内置版本：不动内容，
    // 只在应用版本变化时刷新 `appVersion`（`seedVersion` 保持不变）。
    //
    // `seedVersion == None`（早先手动用完整 URL 装过）也要算 unchanged：
    // 此时没有可信基线，每次启动重写只会白白刷新 `seededAt` 并让文件字节
    // 每次都变，幂等性无从验证。
    let unchanged = state
        .as_ref()
        .is_some_and(|s| s.package_id == info.package_id && s.app_version == app_version);
    if !unchanged {
        let seed_version = state.as_ref().and_then(|s| s.seed_version.clone());
        write_seed_state(&SeedState::new(&info.package_id, app_version, seed_version))?;
    }
    Ok(SeedAction::Unchanged)
}

/// 活动视图里会与快照技能撞名的条目。判据与物化同一套扫描器：只有会被
/// 落地的那一组名字才算冲突，`README.md` 这类非技能文件不参与。
fn active_conflicts(root: &Path) -> Result<Vec<String>, AppError> {
    let active = paths::skills_active_root();
    let names = manage::scan_skill_names(root)?;
    let mut conflicts = Vec::new();
    for name in names {
        if active.join(&name).exists() || active.join(format!("{name}.md")).exists() {
            conflicts.push(name);
        }
    }
    Ok(conflicts)
}

// --- 回退 ------------------------------------------------------------------

/// 回退到应用内置版本：离线覆盖中央库，保留逐技能启用状态，解钉并清空
/// `latest_version`，重置种子基线让后续应用升级的自动跟随重新成立。
///
/// 只接受内置包 id（`parse_spec(MIRROR_URL)`）；其他包要求回退是调用方的
/// 逻辑错误，直接报错而不是静默什么都不做。
pub(crate) fn rollback_builtin(
    home: &Path,
    app_version: &str,
    bundle_root: Option<&Path>,
    id: &str,
    on_progress: &mut dyn FnMut(&str),
) -> Result<String, AppError> {
    let root = bundle_root
        .ok_or_else(|| AppError::Skill("当前安装包没有内置 pstack 快照，无法回退".into()))?;
    let info = load_and_validate(root).map_err(AppError::Skill)?;
    remember(&info);
    let spec = manage::parse_spec(MIRROR_URL)?;
    if id != spec.id {
        return Err(AppError::Skill(format!(
            "\"{id}\" 不是应用内置的 pstack 技能包，没有可回退的内置版本"
        )));
    }
    let _guard = manage::lock_store_write(home)?;
    let store = manage::load_store_checked(home)?;
    let item = store
        .items
        .iter()
        .find(|item| item.id == spec.id)
        .ok_or_else(|| AppError::Skill("技能包不在中央库中".into()))?;
    if item.origin != "git" {
        return Err(AppError::Skill(
            "内置 pstack 包已变成非 git 来源，无法回退".into(),
        ));
    }
    on_progress(&format!(
        "正在用应用内置快照 {}（{}）覆盖中央库（离线，保留逐技能启用状态）",
        info.display_version(),
        info.mirror_tag
    ));
    manage::update_resolved(
        home,
        &spec.id,
        &PublishOptions::builtin_rollback(&info.root, &info.commit7()),
        on_progress,
    )?;
    write_seed_state(&SeedState::new(
        &info.package_id,
        app_version,
        Some(info.commit7()),
    ))?;
    // 回退成功即代表内置快照回到可用状态：清掉此前内置快照的旧告警。
    manage::clear_store_warning_unlocked(home, WARNING_PREFIX);
    let count = manage::load_store_checked(home)
        .map(|store| {
            store
                .items
                .iter()
                .find(|item| item.id == spec.id)
                .map(|item| item.skills.len())
                .unwrap_or(0)
        })
        .unwrap_or(0);
    let message = format!(
        "已回退到内置 {}：{} 个技能的启用状态（含 MiniMax 开关）保持不变；之后仍可点「更新」拉取镜像仓最新版",
        info.display_version(),
        count
    );
    on_progress(&message);
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicUsize = AtomicUsize::new(0);

    const SHA: &str = "e97ad5a7a6a93caf58cdbdca049362ab2a2ba81b3a79c3e8011a571a98ea4181";
    const COMMIT_A: &str = "6b545a75adfe7afe9bb1367ac13b3c820b26a79a";
    const COMMIT_B: &str = "abcdef0123456789abcdef0123456789abcdef01";

    /// 常规用例的快照规模：够覆盖「每条技能都要物化」这条路径，又不用把
    /// 61 条技能反复种 26 遍（Windows 上每条技能一次 junction 就要起一个
    /// `cmd /C mklink`，整组用例曾因此要 100s）。生产规模（61 条）由
    /// `first_seed_materializes_all_skills_with_mcode_off` 那条用例守住。
    const DEMO_SKILLS: usize = 12;
    /// 生产规模：真实镜像包就是 60 条普通技能 + 适配层 pstack-dsh。
    const FULL_DEMO_SKILLS: usize = 60;

    /// 一次性的临时 home + 合成内置快照。drop 时整棵删掉。
    struct Fixture {
        base: PathBuf,
        home: PathBuf,
        bundle: PathBuf,
        _guard: crate::tests::EnvGuard,
    }

    impl Fixture {
        fn new(commit: &str) -> Self {
            Self::new_with(commit, DEMO_SKILLS)
        }

        fn new_with(commit: &str, plain_skills: usize) -> Self {
            let nano = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let base = std::env::temp_dir().join(format!(
                "dsh-pstack-builtin-{}-{nano}-{seq}",
                std::process::id()
            ));
            let home = base.join("home");
            let bundle = base.join("bundle");
            fs::create_dir_all(&home).expect("home");
            fs::create_dir_all(&bundle).expect("bundle");
            write_bundle(&bundle, commit, plain_skills);
            let guard = crate::tests::scoped_xlink_home(&home);
            Fixture {
                base,
                home,
                bundle,
                _guard: guard,
            }
        }

        fn seed(&self, app_version: &str) -> SeedAction {
            ensure_seeded(&self.home, app_version, Some(&self.bundle))
        }

        fn item(&self) -> Option<manage::SkillStoreItem> {
            let store = manage::load_store_checked(&self.home).expect("store 可读");
            store
                .items
                .into_iter()
                .find(|item| item.id == self.package_id())
        }

        fn package_id(&self) -> String {
            manage::parse_spec(MIRROR_URL).expect("spec").id
        }

        fn state(&self) -> Option<SeedState> {
            read_seed_state()
        }

        fn warning(&self) -> Option<String> {
            manage::load_store_checked(&self.home)
                .ok()
                .and_then(|s| s.warning)
        }

        fn edit_store(&self, edit: impl FnOnce(&mut manage::SkillStore)) {
            let mut store = manage::load_store_checked(&self.home).expect("store 可读");
            edit(&mut store);
            let text = serde_json::to_string_pretty(&store).expect("序列化");
            fs::write(paths::skills_store_root().join("store.json"), text).expect("写 store");
        }

        fn rebuild_bundle(&self, commit: &str) {
            write_bundle(&self.bundle, commit, DEMO_SKILLS);
        }

        fn rebuild_bundle_with(&self, commit: &str, plain_skills: usize) {
            write_bundle(&self.bundle, commit, plain_skills);
        }

        fn active_entries(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(paths::skills_active_root())
                .expect("活动根")
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|name| !name.starts_with('.'))
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.base);
        }
    }

    fn skill_md(name: &str) -> String {
        format!("---\nname: {name}\ndescription: {name} 的测试描述\n---\n\n# {name}\n")
    }

    /// 合成一份结构合法的内置快照：60 条普通技能 + 适配层 pstack-dsh。
    fn write_bundle(root: &Path, commit: &str, plain_skills: usize) {
        let _ = fs::remove_dir_all(root);
        fs::create_dir_all(root).expect("bundle root");
        let mut files: Vec<(String, Vec<u8>)> = Vec::new();
        let mut push = |rel: String, bytes: Vec<u8>| {
            let path = root.join(&rel);
            fs::create_dir_all(path.parent().expect("parent")).expect("dir");
            fs::write(&path, &bytes).expect("write");
            files.push((rel, bytes));
        };
        for index in 0..plain_skills {
            let name = format!("demo-{index:02}");
            push(
                format!("skills/{name}/SKILL.md"),
                skill_md(&name).into_bytes(),
            );
        }
        push(
            "skills/pstack-dsh/SKILL.md".into(),
            skill_md("pstack-dsh").into_bytes(),
        );
        push("LICENSE".into(), b"MIT License\n".to_vec());
        push(
            "README.md".into(),
            b"# pstack\n\n---\n\nupstream readme\n".to_vec(),
        );
        push(
            "plugin.json".into(),
            b"{\"version\":\"0.15.51\"}\n".to_vec(),
        );
        push(
            ".cursor-plugin/plugin.json".into(),
            b"{\"version\":\"0.15.51\"}\n".to_vec(),
        );
        let version = serde_json::json!({
            "upstreamRepo": "https://github.com/cursor/plugins",
            "upstreamPath": "pstack",
            "upstreamVersion": "0.15.51",
            "upstreamCommit": "aa9d1dfec8a1e0a24e6cd71fb4f85d8ce66e75cb",
            "contentSha256": SHA,
            "fileCount": plain_skills + 1,
            "bytes": 0,
        });
        let version_text = format!(
            "{}\n",
            serde_json::to_string_pretty(&version).expect("json")
        );
        push("pstack-version.json".into(), version_text.into_bytes());

        files.sort_by(|a, b| a.0.cmp(&b.0));
        let manifest = serde_json::json!({
            "mirrorUrl": MIRROR_URL,
            // tag 后缀是上游 pstack 的 commit（与真实数据一致），不是镜像仓提交；
            // 镜像仓提交由 `mirrorCommit` 单独承载。
            "mirrorTag": "mirror/v0.15.51-aa9d1df",
            "mirrorCommit": commit,
            "pstackVersion": "0.15.51",
            "pstackCommit": "aa9d1dfec8a1e0a24e6cd71fb4f85d8ce66e75cb",
            "contentSha256": SHA,
            "fileCount": plain_skills + 1,
            "files": files
                .iter()
                .map(|(rel, bytes)| serde_json::json!({
                    "path": rel,
                    "sha256": hex_sha256(bytes),
                    "bytes": bytes.len(),
                }))
                .collect::<Vec<_>>(),
        });
        fs::write(
            root.join(BUNDLE_MANIFEST),
            format!(
                "{}\n",
                serde_json::to_string_pretty(&manifest).expect("json")
            ),
        )
        .expect("manifest");
    }

    #[test]
    fn first_seed_materializes_all_skills_with_mcode_off() {
        // 这条用例守住生产规模（60 条普通技能 + 适配层 = 61 条），其余用例用
        // 常规规模：Windows 上每条技能一次 junction 就要起一个 cmd /C mklink，
        // 61 条 × 26 条用例曾把整组用例拖到 100s。
        let fx = Fixture::new_with(COMMIT_A, FULL_DEMO_SKILLS);
        assert_eq!(fx.seed("1.0.0"), SeedAction::Seeded);

        let item = fx.item().expect("种入后应有 item");
        assert_eq!(item.id, fx.package_id());
        assert_eq!(item.origin, "git");
        assert_eq!(item.source, MIRROR_URL);
        assert_eq!(item.repo_url.as_deref(), Some(MIRROR_URL));
        assert_eq!(item.installed_version, &COMMIT_A[..7]);
        assert!(!item.pinned, "内置包不钉版本，否则永远收不到更新");
        assert_eq!(item.skills.len(), 61);
        assert!(
            item.skills
                .iter()
                .all(|e| e.enabled && e.mcode_enabled == Some(false)),
            "首次 seed 必须 61 条全启用且 MiniMax 显式关闭"
        );
        assert_eq!(fx.active_entries().len(), 61, "61 条技能都要物化");

        // 副本里不能有应用侧元数据，且要有正常的来源标记让更新接管。
        let pkg = paths::skills_store_root().join(fx.package_id());
        assert!(
            !pkg.join(BUNDLE_MANIFEST).exists(),
            "bundle-manifest.json 不进中央库"
        );
        assert!(
            pkg.join(".dsh-source.json").exists(),
            "要写 .dsh-source.json"
        );

        let state = fx.state().expect("种子状态");
        assert_eq!(state.package_id, fx.package_id());
        assert_eq!(state.app_version, "1.0.0");
        assert_eq!(state.seed_version.as_deref(), Some(&COMMIT_A[..7]));
    }

    #[test]
    fn seed_is_idempotent_within_the_same_app_version() {
        let fx = Fixture::new(COMMIT_A);
        assert_eq!(fx.seed("1.0.0"), SeedAction::Seeded);
        let store_path = paths::skills_store_root().join("store.json");
        let state_path = paths::skills_store_root().join(SEED_STATE_FILE);
        let store_before = fs::read(&store_path).expect("store");
        let state_before = fs::read(&state_path).expect("state");

        assert_eq!(fx.seed("1.0.0"), SeedAction::Unchanged);
        assert_eq!(
            fs::read(&store_path).expect("store"),
            store_before,
            "同版本重启不应改写清单"
        );
        assert_eq!(
            fs::read(&state_path).expect("state"),
            state_before,
            "同版本重启不应改写种子状态"
        );
        assert_eq!(fx.active_entries().len(), 13);
    }

    #[test]
    fn app_upgrade_reseeds_and_preserves_user_switches() {
        let fx = Fixture::new(COMMIT_A);
        assert_eq!(fx.seed("1.0.0"), SeedAction::Seeded);
        fx.edit_store(|store| {
            let item = store
                .items
                .iter_mut()
                .find(|i| i.id == fx.package_id())
                .expect("item");
            item.skills[0].enabled = false;
            item.skills[1].mcode_enabled = Some(true);
        });
        fx.rebuild_bundle(COMMIT_B);

        assert_eq!(
            fx.seed("2.0.0"),
            SeedAction::Seeded,
            "未更新的用户要跟随新内置快照"
        );
        let item = fx.item().expect("item");
        assert_eq!(item.installed_version, &COMMIT_B[..7]);
        assert!(!item.skills[0].enabled, "用户停用的技能必须保持停用");
        assert_eq!(item.skills[0].mcode_enabled, Some(false));
        assert_eq!(
            item.skills[1].mcode_enabled,
            Some(true),
            "用户打开的 MiniMax 开关必须保留"
        );
        assert!(item.skills[2].enabled);
        assert_eq!(
            fx.state().expect("state").seed_version.as_deref(),
            Some(&COMMIT_B[..7])
        );
    }

    #[test]
    fn user_update_is_not_overwritten_by_app_upgrade() {
        let fx = Fixture::new(COMMIT_A);
        assert_eq!(fx.seed("1.0.0"), SeedAction::Seeded);
        fx.edit_store(|store| {
            let item = store
                .items
                .iter_mut()
                .find(|i| i.id == fx.package_id())
                .expect("item");
            item.installed_version = "feedbee".into();
        });
        fx.rebuild_bundle(COMMIT_B);

        assert_eq!(fx.seed("2.0.0"), SeedAction::Unchanged);
        assert_eq!(fx.item().expect("item").installed_version, "feedbee");
        let state = fx.state().expect("state");
        assert_eq!(state.app_version, "2.0.0", "应用版本要刷新");
        assert_eq!(
            state.seed_version.as_deref(),
            Some(&COMMIT_A[..7]),
            "基线不动"
        );
    }

    #[test]
    fn pinned_package_is_not_overwritten_by_app_upgrade() {
        let fx = Fixture::new(COMMIT_A);
        assert_eq!(fx.seed("1.0.0"), SeedAction::Seeded);
        fx.edit_store(|store| {
            let item = store
                .items
                .iter_mut()
                .find(|i| i.id == fx.package_id())
                .expect("item");
            item.pinned = true;
        });
        fx.rebuild_bundle(COMMIT_B);

        assert_eq!(fx.seed("2.0.0"), SeedAction::Unchanged);
        assert_eq!(fx.item().expect("item").installed_version, &COMMIT_A[..7]);
    }

    #[test]
    fn uninstall_blocks_reseed_within_the_same_app_version_only() {
        let fx = Fixture::new(COMMIT_A);
        assert_eq!(fx.seed("1.0.0"), SeedAction::Seeded);
        manage::uninstall(&fx.package_id(), &mut |_| {}).expect("卸载");

        assert_eq!(fx.seed("1.0.0"), SeedAction::UninstalledThisVersion);
        assert!(fx.item().is_none(), "同一应用版本里卸载过就不重种");

        assert_eq!(
            fx.seed("2.0.0"),
            SeedAction::Seeded,
            "跨应用版本且 item 不存在时恢复内置属性"
        );
        assert_eq!(fx.item().expect("item").installed_version, &COMMIT_A[..7]);
    }

    #[test]
    fn active_view_conflict_skips_seed_and_warns() {
        let fx = Fixture::new(COMMIT_A);
        let active = paths::skills_active_root();
        fs::create_dir_all(active.join("demo-03")).expect("冲突目录");
        fs::write(active.join("demo-03").join("SKILL.md"), "mine\n").expect("用户技能");

        assert_eq!(fx.seed("1.0.0"), SeedAction::Conflict);
        assert!(fx.item().is_none(), "有冲突时整包不种");
        let warning = fx.warning().expect("必须写 warning");
        assert!(
            warning.contains("demo-03"),
            "warning 要点名冲突条目：{warning}"
        );
        assert_eq!(
            fs::read_to_string(active.join("demo-03").join("SKILL.md")).expect("用户技能"),
            "mine\n",
            "绝不覆盖用户技能"
        );
    }

    #[test]
    fn corrupt_bundle_skips_seed_and_keeps_existing_item() {
        let fx = Fixture::new(COMMIT_A);
        assert_eq!(fx.seed("1.0.0"), SeedAction::Seeded);
        // 篡改一个文件（不改清单）：逐文件 sha256 必须挡住。
        fs::write(fx.bundle.join("skills/demo-00/SKILL.md"), "tampered\n").expect("篡改");
        fx.rebuild_bundle(COMMIT_B);
        fs::write(fx.bundle.join("skills/demo-00/SKILL.md"), "tampered\n").expect("再篡改");

        assert_eq!(fx.seed("2.0.0"), SeedAction::BundleInvalid);
        assert_eq!(
            fx.item().expect("item").installed_version,
            &COMMIT_A[..7],
            "不覆盖现有 item"
        );
        assert!(
            fx.warning().is_some_and(|w| w.contains("校验失败")),
            "必须写 warning"
        );
    }

    #[test]
    fn corrupt_store_is_never_overwritten() {
        let fx = Fixture::new(COMMIT_A);
        let store_path = paths::skills_store_root().join("store.json");
        fs::create_dir_all(paths::skills_store_root()).expect("store dir");
        fs::write(&store_path, "{ this is not json").expect("坏清单");

        assert_eq!(fx.seed("1.0.0"), SeedAction::StoreCorrupt);
        assert_eq!(
            fs::read_to_string(&store_path).expect("坏清单还在"),
            "{ this is not json",
            "损坏的清单绝不能被空清单覆盖"
        );
        assert!(
            !paths::skills_store_root().join(fx.package_id()).exists(),
            "清单读不出来时不得发布任何内容"
        );
    }

    #[test]
    fn rollback_restores_builtin_and_preserves_switches() {
        let fx = Fixture::new(COMMIT_A);
        assert_eq!(fx.seed("1.0.0"), SeedAction::Seeded);
        fx.edit_store(|store| {
            let item = store
                .items
                .iter_mut()
                .find(|i| i.id == fx.package_id())
                .expect("item");
            item.installed_version = "feedbee".into();
            item.latest_version = Some("feedbee".into());
            item.pinned = true;
            item.skills[0].enabled = false;
            item.skills[1].mcode_enabled = Some(true);
        });

        let mut progress = Vec::new();
        let message = rollback_builtin(
            &fx.home,
            "1.0.0",
            Some(&fx.bundle),
            &fx.package_id(),
            &mut |m| progress.push(m.to_string()),
        )
        .expect("回退成功");

        assert!(message.contains("已回退到内置"), "{message}");
        assert!(progress.iter().any(|m| m.contains("保留逐技能启用状态")));
        let item = fx.item().expect("item");
        assert_eq!(item.installed_version, &COMMIT_A[..7]);
        assert!(!item.pinned, "回退必须解钉，否则之后收不到更新");
        assert!(
            item.latest_version.is_none(),
            "回退后不能留着「有更新」角标"
        );
        assert!(!item.skills[0].enabled, "逐技能启用状态要保留");
        assert_eq!(
            item.skills[1].mcode_enabled,
            Some(true),
            "MiniMax 开关要保留"
        );
        let state = fx.state().expect("state");
        assert_eq!(state.seed_version.as_deref(), Some(&COMMIT_A[..7]));
        assert_eq!(state.app_version, "1.0.0");
    }

    #[test]
    fn rollback_failure_keeps_the_current_version() {
        let fx = Fixture::new(COMMIT_A);
        assert_eq!(fx.seed("1.0.0"), SeedAction::Seeded);
        fx.edit_store(|store| {
            let item = store
                .items
                .iter_mut()
                .find(|i| i.id == fx.package_id())
                .expect("item");
            item.installed_version = "feedbee".into();
            item.latest_version = Some("feedbee".into());
        });
        fs::write(fx.bundle.join("skills/demo-00/SKILL.md"), "tampered\n").expect("篡改");

        let error = rollback_builtin(
            &fx.home,
            "1.0.0",
            Some(&fx.bundle),
            &fx.package_id(),
            &mut |_| {},
        )
        .expect_err("快照损坏时回退必须失败");
        assert!(error.to_string().contains("内置快照"), "{error}");
        let item = fx.item().expect("item");
        assert_eq!(item.installed_version, "feedbee", "失败回滚必须保留旧版本");
        assert_eq!(item.latest_version.as_deref(), Some("feedbee"));
        assert_eq!(fx.active_entries().len(), 13, "活动视图不变");
    }

    #[test]
    fn rollback_rejects_non_builtin_package() {
        let fx = Fixture::new(COMMIT_A);
        let error = rollback_builtin(
            &fx.home,
            "1.0.0",
            Some(&fx.bundle),
            "someone__else",
            &mut |_| {},
        )
        .expect_err("非内置包必须拒绝");
        assert!(error.to_string().contains("不是应用内置"), "{error}");
    }

    #[test]
    fn missing_bundle_skips_seed_silently() {
        let fx = Fixture::new(COMMIT_A);
        assert_eq!(
            ensure_seeded(&fx.home, "1.0.0", None),
            SeedAction::Unchanged
        );
        assert!(fx.item().is_none());
        assert!(fx.warning().is_none(), "dev 没带快照是正常状态，不该刷告警");
    }

    #[test]
    fn app_upgrade_reseed_preserves_a_pending_update_badge() {
        // 用户在应用升级前已经看到「可更新到 feedbee」，升级应用不能把这条
        // 提示吞掉——那是用户自己的上下文，跟内置快照换没换版无关。
        let fx = Fixture::new(COMMIT_A);
        assert_eq!(fx.seed("1.0.0"), SeedAction::Seeded);
        fx.edit_store(|store| {
            let item = store
                .items
                .iter_mut()
                .find(|i| i.id == fx.package_id())
                .expect("item");
            item.latest_version = Some("feedbee".into());
        });
        fx.rebuild_bundle(COMMIT_B);

        assert_eq!(fx.seed("2.0.0"), SeedAction::Seeded);
        assert_eq!(
            fx.item().expect("item").latest_version.as_deref(),
            Some("feedbee"),
            "自动重种必须保留用户已经看到的更新提示"
        );
    }

    #[test]
    fn app_upgrade_reseed_clears_a_badge_equal_to_the_new_version() {
        // 例外：那条提示指向的正好是这次装进去的版本，它已经不再「更新」。
        let fx = Fixture::new(COMMIT_A);
        assert_eq!(fx.seed("1.0.0"), SeedAction::Seeded);
        fx.edit_store(|store| {
            let item = store
                .items
                .iter_mut()
                .find(|i| i.id == fx.package_id())
                .expect("item");
            item.latest_version = Some(COMMIT_B[..7].to_string());
        });
        fx.rebuild_bundle(COMMIT_B);

        assert_eq!(fx.seed("2.0.0"), SeedAction::Seeded);
        assert!(
            fx.item().expect("item").latest_version.is_none(),
            "指向当前版本的 latest 是假角标，重种后必须清掉"
        );
    }

    #[test]
    fn explicit_but_unusable_bundle_roots_warn_instead_of_skipping() {
        let fx = Fixture::new(COMMIT_A);
        let empty = fx.base.join("empty-bundle");
        fs::create_dir_all(&empty).expect("empty bundle");
        let mirrorish = fx.base.join("mirror-checkout");
        fs::create_dir_all(&mirrorish).expect("mirror dir");
        fs::write(mirrorish.join("pstack-version.json"), "{}\n").expect("version only");

        // ① 显式 PSTACK_BUNDLE_ROOT 指到没有 bundle-manifest.json 的目录。
        let root = classify_bundle_root(Some(empty.clone()), None, None);
        assert_eq!(
            ensure_seeded_with(&fx.home, "1.0.0", root),
            SeedAction::BundleInvalid,
            "显式配置无效目录不能静默跳过"
        );
        let warning = fx.warning().expect("必须写 warning");
        assert!(
            warning.contains("PSTACK_BUNDLE_ROOT") && warning.contains("prep:pstack"),
            "warning 要给出可操作的下一步：{warning}"
        );

        // ② 误把打包脚本的 PSTACK_BUNDLE_DIR（镜像 checkout，无 manifest）当运行期配置。
        let root = classify_bundle_root(None, Some(mirrorish), None);
        let reason = root.problem().expect("误用脚本变量必须报错").to_string();
        assert!(
            reason.contains("PSTACK_BUNDLE_DIR") && reason.contains("PSTACK_BUNDLE_ROOT"),
            "{reason}"
        );
        assert_eq!(
            ensure_seeded_with(&fx.home, "1.0.0", root),
            SeedAction::BundleInvalid
        );
        assert!(fx
            .warning()
            .is_some_and(|w| w.contains("PSTACK_BUNDLE_ROOT")));
        assert!(fx.item().is_none(), "配置无效时不得发布内容");
    }

    #[test]
    fn manual_install_without_seed_version_stays_idempotent() {
        // 早先手动用完整 URL 装过镜像包的用户没有 seedVersion：同版本反复启动
        // 不能再重写种子状态（否则每次启动 seededAt 都变，幂等无从谈起）。
        let fx = Fixture::new(COMMIT_A);
        assert_eq!(fx.seed("1.0.0"), SeedAction::Seeded);
        fx.edit_store(|store| {
            let item = store
                .items
                .iter_mut()
                .find(|i| i.id == fx.package_id())
                .expect("item");
            item.installed_version = "feedbee".into();
        });
        let state_path = paths::skills_store_root().join(SEED_STATE_FILE);
        fs::write(
            &state_path,
            format!(
                "{{\"packageId\":\"{}\",\"appVersion\":\"1.0.0\"}}\n",
                fx.package_id()
            ),
        )
        .expect("state without seedVersion");
        let before = fs::read(&state_path).expect("state");

        assert_eq!(fx.seed("1.0.0"), SeedAction::Unchanged);
        assert_eq!(fs::read(&state_path).expect("state"), before);
        assert_eq!(fx.seed("1.0.0"), SeedAction::Unchanged);
        assert_eq!(
            fs::read(&state_path).expect("state"),
            before,
            "连续两次同版本启动不得刷新种子状态文件"
        );
    }

    // --- 包级总开关（pstack：一行管全包，不枚举每一条） ---------------------

    #[test]
    fn package_toggle_flag_is_only_for_the_mirror_package() {
        let fx = Fixture::new(COMMIT_A);
        assert_eq!(fx.seed("1.0.0"), SeedAction::Seeded);
        let status = manage::status();
        let row = status
            .rows
            .iter()
            .find(|r| r.id == fx.package_id())
            .expect("pstack 行");
        assert!(row.package_toggle, "pstack 镜像包必须是包级总开关");
        assert!(
            !is_package_toggle_id("some-owner__other-package"),
            "其它社区包不能走总开关"
        );
    }

    #[test]
    fn package_toggle_disables_and_reenables_every_skill() {
        let fx = Fixture::new(COMMIT_A);
        assert_eq!(fx.seed("1.0.0"), SeedAction::Seeded);
        let item = fx.item().expect("item");
        let id = fx.package_id();
        assert_eq!(item.skills.len(), 13);
        assert!(fx.active_entries().len() == 13, "首次 seed 全启用");

        // 先手动把一条的 MiniMax 打开，停用整包时它必须保持开启。
        manage::set_package_mcode_enabled_into(&fx.home, &id, true).expect("mcode 全开");
        manage::set_package_enabled_into(&fx.home, &id, false, &mut |_| {}).expect("整包停用");
        let disabled = fx.item().expect("item");
        assert!(disabled.skills.iter().all(|e| !e.enabled), "全部停用");
        assert!(
            disabled
                .skills
                .iter()
                .all(|e| e.mcode_enabled == Some(true)),
            "停用 DSH 不得连带改写 MiniMax 开关"
        );
        assert!(fx.active_entries().is_empty(), "活动视图链接全部摘除");

        manage::set_package_enabled_into(&fx.home, &id, true, &mut |_| {}).expect("整包启用");
        let enabled = fx.item().expect("item");
        assert!(enabled.skills.iter().all(|e| e.enabled), "全部启用");
        assert_eq!(fx.active_entries().len(), 13, "活动视图链接恢复");
        assert!(enabled.skills.iter().all(|e| e.mcode_enabled == Some(true)));
    }

    #[test]
    fn package_enable_rolls_back_when_a_conflict_appears_midway() {
        let fx = Fixture::new(COMMIT_A);
        assert_eq!(fx.seed("1.0.0"), SeedAction::Seeded);
        let id = fx.package_id();
        manage::set_package_enabled_into(&fx.home, &id, false, &mut |_| {}).expect("整包停用");
        assert!(fx.active_entries().is_empty());

        // 活动视图里放一个不归技能库管理的同名条目：启用必然冲突。
        // 放在第二条而不是第一条：第一条先物化成功，冲突后才会真的走到逆序撤回。
        let blocked = "demo-01";
        let target = paths::skills_active_root().join(blocked);
        fs::create_dir_all(&target).expect("conflict dir");
        fs::write(
            target.join("SKILL.md"),
            "---\nname: demo-01\ndescription: 用户自己的同名技能\n---\n\n# 用户技能\n",
        )
        .expect("conflict skill");

        let error = manage::set_package_enabled_into(&fx.home, &id, true, &mut |_| {});
        assert!(error.is_err(), "中途冲突必须整包失败");
        let after = fx.item().expect("item");
        assert!(
            after.skills.iter().all(|e| !e.enabled),
            "清单必须保持原全禁状态，不能半包启用"
        );
        let entries = fx.active_entries();
        assert!(
            !entries.contains(&"demo-00".to_string()),
            "第一条 demo-00 已物化成功，冲突后必须被逆序撤回"
        );
        assert_eq!(
            entries,
            vec![blocked.to_string()],
            "只留下冲突条目，本次新物化的必须撤回"
        );
    }

    /// 让技能清单**写不下去**，用来验证「清单写失败必须回滚」。
    ///
    /// 只挡写、不挡读：Windows 把 store.json 设为只读（`atomic_write` 的替换
    /// 步骤要先删旧文件，只读文件删不掉）；Unix 把清单目录改成 r-x（临时文件
    /// 建不出来）。两种做法下函数开头那次读取都照常成功。
    struct StoreWriteBlock {
        #[cfg(windows)]
        store: PathBuf,
        /// 改之前的权限，原样还回去——只读位是这次故意加的，
        /// 还原时不能顺手把它抹成别的样子。
        #[cfg(windows)]
        original: fs::Permissions,
        #[cfg(unix)]
        dir: PathBuf,
    }

    impl StoreWriteBlock {
        fn new() -> Self {
            let dir = paths::skills_store_root();
            #[cfg(windows)]
            let store = dir.join("store.json");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).expect("清单目录只读");
            }
            #[cfg(windows)]
            let original = fs::metadata(&store).expect("清单存在").permissions();
            #[cfg(windows)]
            {
                let mut permissions = original.clone();
                permissions.set_readonly(true);
                fs::set_permissions(&store, permissions).expect("清单只读");
            }
            Self {
                #[cfg(windows)]
                store,
                #[cfg(windows)]
                original,
                #[cfg(unix)]
                dir,
            }
        }
    }

    impl Drop for StoreWriteBlock {
        fn drop(&mut self) {
            // 还原权限：清单目录/文件恢复原样，否则 Fixture 收尾删不掉整棵目录。
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o755));
            }
            #[cfg(windows)]
            {
                let _ = fs::set_permissions(&self.store, self.original.clone());
            }
        }
    }

    /// 清单写失败时，整包停用必须把本次摘掉的条目放回去。
    ///
    /// 停用与启用一样是「一次事务」：清单没写成，工作台里就不能留下
    /// 「技能已经没了、清单却还说启用」的半截状态。
    #[test]
    fn package_disable_restores_entries_when_the_store_cannot_be_written() {
        let fx = Fixture::new(COMMIT_A);
        assert_eq!(fx.seed("1.0.0"), SeedAction::Seeded);
        let id = fx.package_id();
        let before = fx.active_entries();
        assert_eq!(before.len(), 13, "首次 seed 全启用");

        // 让清单写不下去（读照常成功，只有写失败）。
        let block = StoreWriteBlock::new();
        let error = manage::set_package_enabled_into(&fx.home, &id, false, &mut |_| {});
        drop(block);

        assert!(error.is_err(), "清单写失败必须报错");
        let after = fx.item().expect("item");
        assert!(
            after.skills.iter().all(|e| e.enabled),
            "清单必须保持原全启状态，不能半包停用"
        );
        assert_eq!(fx.active_entries(), before, "本次摘掉的条目必须全部放回去");
    }

    #[test]
    fn package_mcode_toggle_does_not_touch_activity_view() {
        let fx = Fixture::new(COMMIT_A);
        assert_eq!(fx.seed("1.0.0"), SeedAction::Seeded);
        let id = fx.package_id();
        let before = fx.active_entries();

        manage::set_package_mcode_enabled_into(&fx.home, &id, true).expect("mcode 全开");
        assert!(fx
            .item()
            .expect("item")
            .skills
            .iter()
            .all(|e| e.mcode_enabled == Some(true)));
        assert_eq!(fx.active_entries(), before, "MiniMax 开关不动物化");

        manage::set_package_mcode_enabled_into(&fx.home, &id, false).expect("mcode 全关");
        assert!(fx
            .item()
            .expect("item")
            .skills
            .iter()
            .all(|e| e.mcode_enabled == Some(false)));
        assert!(fx.item().expect("item").skills.iter().all(|e| e.enabled));
        assert_eq!(fx.active_entries(), before);
    }

    #[test]
    fn stale_package_warning_is_cleared_after_successful_seed() {
        let fx = Fixture::new(COMMIT_A);
        // 先造一次冲突：活动视图里放用户自己的同名技能，seed 会跳过并写告警。
        let blocked = "demo-00";
        let target = paths::skills_active_root().join(blocked);
        fs::create_dir_all(&target).expect("conflict dir");
        fs::write(
            target.join("SKILL.md"),
            "---\nname: demo-00\ndescription: 用户自己的技能\n---\n",
        )
        .expect("conflict skill");
        assert_eq!(fx.seed("1.0.0"), SeedAction::Conflict);
        let warning = fx.warning().expect("冲突应写 warning");
        assert!(
            warning.starts_with(WARNING_PREFIX),
            "内置快照的告警必须带可识别前缀：{warning}"
        );

        // 用户解决冲突后重启：种入成功时旧告警必须自动消失。
        fs::remove_dir_all(&target).expect("移走冲突");
        assert_eq!(fx.seed("1.0.0"), SeedAction::Seeded);
        assert_eq!(fx.warning(), None, "成功种入后旧的内置告警不能残留");
    }

    #[test]
    fn unrelated_store_warning_survives_seed() {
        let fx = Fixture::new(COMMIT_A);
        assert_eq!(fx.seed("1.0.0"), SeedAction::Seeded);
        fx.edit_store(|store| {
            store.warning = Some("商店更新时改名保留了用户文件".into());
        });
        // 触发一次成功的升级重种：只清内置快照自己的告警。
        fx.rebuild_bundle(COMMIT_B);
        assert_eq!(fx.seed("2.0.0"), SeedAction::Seeded);
        assert_eq!(
            fx.warning().as_deref(),
            Some("商店更新时改名保留了用户文件"),
            "非内置快照来源的 warning 不得被种入清掉"
        );
    }

    #[test]
    fn rollback_clears_package_warning() {
        let fx = Fixture::new(COMMIT_A);
        assert_eq!(fx.seed("1.0.0"), SeedAction::Seeded);
        fx.edit_store(|store| {
            store.warning = Some(format!("{WARNING_PREFIX}旧的冲突告警"));
        });
        rollback_builtin(
            &fx.home,
            "1.0.0",
            Some(&fx.bundle),
            &fx.package_id(),
            &mut |_| {},
        )
        .expect("回退");
        assert_eq!(fx.warning(), None, "回退成功后旧的内置告警必须清掉");
    }

    #[test]
    fn new_skills_inherit_whole_package_disabled_state() {
        let fx = Fixture::new(COMMIT_A);
        assert_eq!(fx.seed("1.0.0"), SeedAction::Seeded);
        let id = fx.package_id();
        manage::set_package_mcode_enabled_into(&fx.home, &id, true).expect("mcode 全开");
        manage::set_package_enabled_into(&fx.home, &id, false, &mut |_| {}).expect("整包停用");

        // 新快照多出一条技能（12 → 13 个 demo），升级重种必须继承整包状态。
        fx.rebuild_bundle_with(COMMIT_B, 13);
        assert_eq!(fx.seed("2.0.0"), SeedAction::Seeded);
        let item = fx.item().expect("item");
        assert_eq!(item.skills.len(), 14);
        assert!(
            item.skills.iter().all(|e| !e.enabled),
            "全关状态下新增技能也必须保持停用"
        );
        assert!(
            item.skills.iter().all(|e| e.mcode_enabled == Some(true)),
            "整包 MiniMax 全开时新增技能继承 Some(true)"
        );
        assert!(fx.active_entries().is_empty());
    }
}
