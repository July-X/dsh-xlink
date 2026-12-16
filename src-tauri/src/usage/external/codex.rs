//! Codex（CLI / Codex Desktop）的会话 token 用量。
//!
//! ## 启动入口归因
//!
//! `session_meta.payload.originator` 标记会话由谁启动：`orca_desktop` 整条归
//! Orca 页签，其余（`Codex Desktop` / `codex-tui` / `codex_exec` 等）整条归
//! ChatGPT 页签。Orca 自己的 `orca-codex-usage.json` 实际收录本机所有 Codex
//! 会话，不是「Orca 启动」清单，不能拿它的 `sessions[].sessionId` 做排除
//! （2026-12-16 实测会把 9 个 Codex Desktop 会话错归 Orca，造成约 4 倍偏差）。
//!
//! ## 数据形态
//!
//! 会话文件在 `$CODEX_HOME/sessions/<YYYY>/<MM>/<DD>/rollout-*.jsonl`
//! （归档的在 `$CODEX_HOME/archived_sessions/*.jsonl`，**平铺**、与
//! `sessions/` 零重叠）。每行一个 JSON，顶层 `type` 有五种与用量有关的形状：
//!
//! ### 两种形态：`.jsonl` 与 `.jsonl.zst`
//!
//! Codex 会把**7 天没动过**的会话压成同名的 `.jsonl.zst`（单帧 zstd、保留
//! mtime）并删掉原文件；所以**最近的会话是普通 `.jsonl`**。
//!
//! **只收 `.zst` 会把最近一周的账整段丢掉**（2026-10-24 实测本机：208 个
//! 会话里 201 个是 `.zst`、7 个是普通 `.jsonl`；那 7 个装着 42,401,192
//! tokens，且**全部落在最近 11 天**——「今日」「近 7 天」这两个最常看的范围
//! 会恒为 0）。**两种形态都收。**
//!
//! 同一逻辑会话的两种形态**可能同时存在**（Codex 继续一段压缩过的会话时，
//! 先解压回 `.jsonl` 再追加）：那一刻只读**普通形态**——它是 Codex 正在写的
//! 那份，内容不少于压缩那份；两份都读等于把同一段用量数两遍。与 cc-switch
//! 的 `dedupe_siblings` 是同一条规则。
//!
//! - `event_msg` + `payload.type == "token_count"`：老 CLI 的写法。
//!   `payload.info.total_token_usage` 是**累计**，`payload.info.last_token_usage`
//!   是**本次增量**。`payload.info` 可能是 `null`（2026-04 的老版本），要容错。
//! - `token_usage_record`（顶层类型，2026-09 起的新 CLI）：
//!   `payload.usage` 是本次增量，`payload.turn_token_usage` /
//!   `payload.thread_token_usage` 是累计。同一次请求通常会同时产生
//!   `token_count` 与 `token_usage_record` 两份记录，不能直接相加。
//!   **但 compaction 处的 `token_count` 可能是残行**：2026-12-16 本机实测，
//!   它在 `total_token_usage` 不变的重复行里把 `last_token_usage` 的输入、输出、
//!   缓存、推理都写成 0，只剩一个 `total_tokens`；按累计去重会整笔丢掉该请求。
//!   当天 4 个会话因此少 9 次请求 / 2.24M tokens（408.09M / 2976 vs cc-switch
//!   410.33M / 2985）。`token_usage_record` 的 `payload.usage` 仍有完整分量。
//!   所以**每个文件扫完后比较两份账的请求数**：`token_usage_record` 的请求数
//!   更多（覆盖更全）就用 record 账（并保留 `response_id` 跨文件去重）；否则用
//!   `token_count` 账。2026-12-16 全量 640 个文件核对：两边总是一侧的请求
//!   多重集是另一侧的子集，没有双向缺口；107 个文件 record 更多、6 个文件
//!   `token_count` 更多（早于 record 补丁的老请求）、527 个相等。
//! - `turn_context`：`payload.model` 是这一轮用的模型。
//! - `session_meta`：`payload.model_provider` 是厂商名（`custom` / `crs` /
//!   `OpenAI`）。
//!
//! ## 三条口径（踩过的坑）
//!
//! 1. **「重发」必须去重**：38.4% 的 `token_count` 行是把**同一个状态**再 emit
//!    一遍（compaction / 恢复 / 事件重放），累计值与上一行完全相同。直接累加
//!    全部行会虚高 53.8%。判据是「本行的 `total_token_usage` 与上一行相同」。
//! 2. **总量取来源自己报的 `total_tokens`，不拿分量重算**：`crs` provider 的
//!    `total_tokens` 既不等于 `input + output`，也不等于任何分量组合。
//! 3. **`cached_input_tokens` 是 `input_tokens` 的子集**（69,151 条记录
//!    100% 成立），`reasoning_output_tokens` 是 `output_tokens` 的子集。
//!    照 OpenAI 某些 API 的 `cached_tokens` 惯例再加一遍就双计了。
//!
//! ## 增量策略
//!
//! Codex 的会话文件是**每次保存整体重写**的（单帧 zstd，压缩字节每次全变），
//! 压缩层做不了增量——能用的只有「文件变了就整个重扫」。于是缓存里存
//! **大小 + mtime**：两者都与记录的一致就复用，不一致就重扫该文件并**整条
//! 替换**它的账（不做加法，所以重扫不会把同一段用量数两遍）。
//!
//! **读失败的文件不写空账**：读不出来（文件被删 / 权限不对 / 不是合法的
//! zstd）时把它标成 `stale`——**保留上一次读到的账**（别让数字凭空少一块），
//! 但**下一轮一定会重扫**它。「大小与 mtime 没变就跳过」正是「读失败一次就
//! 永久归零」的成因（2026-10-24 评审发现）。
//!
//! **mtime 早于窗口起点的文件整个跳过**：Codex 的行内 `timestamp` 是**写入
//! 时刻**，而 mtime 是最后写入时刻，实测 201/201 个文件满足
//! `max(行内 timestamp) <= mtime`，所以窗口前的文件不可能含窗口内的记录。
//!
//! ## 已知缺口（如实记）
//!
//! - **fork 文件会重复计入一次请求**：fork 出来的 rollout 文件会把父线程的
//!   累计快照带过来，那一次的增量在父文件里已经数过。实测 6 个 fork 文件，
//!   合计约 37 万 token，占总量 0.007%——低于噪声，没有为它引入「按文件名
//!   猜 fork」的脆弱判据。
//! - **累计值会倒退**（会话被新进程接管时计数器重置），所以**不能**取文件
//!   末行的累计当会话总量；本模块只认增量。

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use memchr::memmem::Finder;
use ruzstd::decoding::StreamingDecoder;
use serde_json::Value;

use super::{derive_view, ExternalFileEntry, ExternalModelDay, ExternalToolUsage};
use crate::usage::local::LineSplitter;

/// 来源 id（缓存文档里的键）。
pub const SOURCE_ID: &str = "codex";

/// 界面名。
const LABEL: &str = "Codex";

const TOKEN_COUNT_NEEDLE: &str = "\"token_count\"";
const TOKEN_RECORD_NEEDLE: &str = "\"token_usage_record\"";
const TURN_CONTEXT_NEEDLE: &str = "\"turn_context\"";
const SESSION_META_NEEDLE: &str = "\"session_meta\"";

/// 四个子串查找器**只建一次**。
///
/// `memmem::Finder::new` 要按 needle 建预过滤表——每行新建一个的话，光建表
/// 的开销就超过扫描本身了。
static TOKEN_COUNT_FINDER: LazyLock<Finder<'static>> =
    LazyLock::new(|| Finder::new(TOKEN_COUNT_NEEDLE));
static TOKEN_RECORD_FINDER: LazyLock<Finder<'static>> =
    LazyLock::new(|| Finder::new(TOKEN_RECORD_NEEDLE));
static TURN_CONTEXT_FINDER: LazyLock<Finder<'static>> =
    LazyLock::new(|| Finder::new(TURN_CONTEXT_NEEDLE));
static SESSION_META_FINDER: LazyLock<Finder<'static>> =
    LazyLock::new(|| Finder::new(SESSION_META_NEEDLE));

/// 单个文件的累计快照（判「重发」用）。六个分量全等才算同一个状态。
type UsageSnapshot = (u64, u64, u64, u64, u64, u64);

/// 一个待扫描的文件。
#[derive(Clone)]
struct ScanItem {
    /// 相对 Codex 根目录的路径（缓存的键）。
    relative: String,
    path: PathBuf,
    size: u64,
    mtime_ms: u64,
}

/// 扫描一个文件的结果。
struct ScanOutcome {
    relative: String,
    size: u64,
    mtime_ms: u64,
    /// 读到的账；`None` = **没读全**（读失败 / 解压中途坏帧）。
    ///
    /// 读失败的文件**不写空账**：写进去就等于把这个文件的用量永久抹掉
    /// （下一轮「大小与 mtime 没变就跳过」会直接复用那份空账）。
    entry: Option<ExternalFileEntry>,
}

/// 扫 Codex 的会话文件，产出用量视图 + 新的缓存状态。
///
/// `cached` 是上一轮的账（**整个来源的状态**，由上层传进来）：根目录没变就
/// 拿它的逐文件账去复用，大小与 mtime 都对得上的文件不重扫。
pub(crate) fn scan(
    cutoff: &str,
    today: &str,
    now_ms: u64,
    cached: Option<&super::ExternalSourceState>,
    offset_of: super::OffsetOf,
) -> super::SourceScan {
    let Some(root) = super::codex_root() else {
        return super::SourceScan {
            view: note("未找到 Codex 的本机数据目录（CODEX_HOME 或 ~/.codex）"),
            state: super::ExternalSourceState::default(),
            // 没找到目录 = 这一轮什么都没读到 → 不许当新鲜缓存（用户装好 Codex
            // 之后得能立刻被看见，而不是等 90s）。
            complete: false,
        };
    };
    if !root.is_dir() {
        return super::SourceScan {
            view: note(&format!("未找到 Codex 的本机数据目录：{}", root.display())),
            state: super::ExternalSourceState::default(),
            complete: false,
        };
    }
    // 根目录变了（换机器 / 换 CODEX_HOME）→ 旧账全部作废。
    let cached_files = cached
        .filter(|state| state.root == root.to_string_lossy())
        .map(|state| state.files.clone())
        .unwrap_or_default();
    let files_state = scan_root(&root, cutoff, today, now_ms, &cached_files, offset_of);
    let view = build_view(&root, &files_state, cutoff, today);
    super::SourceScan {
        view,
        state: super::ExternalSourceState {
            root: root.to_string_lossy().into_owned(),
            files: files_state,
            ..Default::default()
        },
        // 逐文件没读全的由 `stale` 标记兜住（下一轮必重扫那个文件），整源
        // 这一层是读全了的。
        complete: true,
    }
}

/// 由缓存里的账直接建视图（新鲜窗口内用：**不碰磁盘**）。
pub(crate) fn view_from_state(
    state: &super::ExternalSourceState,
    cutoff: &str,
    today: &str,
) -> ExternalToolUsage {
    build_view(Path::new(&state.root), &state.files, cutoff, today)
}

/// 扫一个 Codex 根目录，返回该根下每个文件的账。
///
/// 与 [`scan`] 分开是为了**可测**：根目录由调用方给出，测试就能在临时目录里
/// 造出会话文件，不碰用户真实数据（`CODEX_HOME` 是环境变量，测试里改它要
/// 抢全局 env 锁，并行用例会互相踩）。
///
/// `cached` 是上一轮的账：大小与 mtime 都对得上的文件直接复用，不重扫。
fn scan_root(
    root: &Path,
    cutoff: &str,
    today: &str,
    now_ms: u64,
    cached: &BTreeMap<String, ExternalFileEntry>,
    offset_of: super::OffsetOf,
) -> BTreeMap<String, ExternalFileEntry> {
    let cutoff_ms = now_ms.saturating_sub((super::RETENTION_DAYS - 1) * 86_400_000);
    let files = collect_files(root, cutoff_ms);
    // 口径变了：归属确实变过的那几天所在的会话文件要重读。
    //
    // 缓存里可能混着几版口径算出来的账（口径变之前重读过的文件是新口径，
    // 没动过的是旧口径），所以按旧口径版本分别算受影响的日子。
    let affected = affected_days_by_version(cached, cutoff, today, offset_of);
    let mut items: Vec<ScanItem> = Vec::new();
    let mut reused: BTreeMap<String, ExternalFileEntry> = BTreeMap::new();
    for (relative, path, size, mtime_ms) in files {
        match cached.get(&relative) {
            // **stale 的条目不复用**：它是上一次没读全的，必须重扫。
            Some(entry)
                if !entry.stale
                    && entry.size == size
                    && entry.mtime_ms == mtime_ms
                    && !needs_reattribution(entry, &affected) =>
            {
                reused.insert(relative, entry.clone());
            }
            _ => items.push(ScanItem {
                relative,
                path,
                size,
                mtime_ms,
            }),
        }
    }

    let outcomes = scan_parallel(items, offset_of);
    let mut files_state = reused;
    for outcome in outcomes {
        let mut entry = match outcome.entry {
            Some(entry) => entry,
            None => ExternalFileEntry {
                stale: true,
                ..cached.get(&outcome.relative).cloned().unwrap_or_default()
            },
        };
        entry.size = outcome.size;
        entry.mtime_ms = outcome.mtime_ms;
        files_state.insert(outcome.relative, entry);
    }
    files_state.retain(|_, entry| entry.mtime_ms >= cutoff_ms);
    // 窗口外的**日期**也剪掉：一个上周才结束的会话文件里可能留着更早的
    // 记录，它们永远不会再进窗口，留着只是让缓存一天天胖。
    for entry in files_state.values_mut() {
        entry.days.retain(|day, _| day.as_str() >= cutoff);
        entry
            .responses
            .retain(|_, (day, _, _)| day.as_str() >= cutoff);
    }
    // 这些账现在按当前口径算了：重读过的按新口径算；没重读的那些天两版口径
    // 一样（不在受影响的日子里），标成当前版本不算撒谎。
    // **读失败的（stale）不标**：它的账还是旧口径，下一轮必须再试一次。
    for entry in files_state.values_mut() {
        if !entry.stale {
            entry.attribution = super::ATTRIBUTION_VERSION;
        }
    }
    files_state
}

/// 缓存里还留着哪些「旧口径版本」的账；每一版对应哪些归属变过的日子。
fn affected_days_by_version(
    cached: &BTreeMap<String, ExternalFileEntry>,
    cutoff: &str,
    today: &str,
    offset_of: super::OffsetOf,
) -> BTreeMap<u32, BTreeSet<String>> {
    let mut out: BTreeMap<u32, BTreeSet<String>> = BTreeMap::new();
    for entry in cached.values() {
        let stored = super::stored_attribution(entry.attribution);
        if stored == super::ATTRIBUTION_VERSION {
            continue;
        }
        out.entry(stored).or_insert_with(|| {
            super::attribution_shift(stored, super::ATTRIBUTION_VERSION, cutoff, today, offset_of)
                .days
        });
    }
    out
}

/// 这个文件的账是不是旧口径、且落在归属变过的那几天里 ⇒ 要重读。
fn needs_reattribution(
    entry: &ExternalFileEntry,
    affected: &BTreeMap<u32, BTreeSet<String>>,
) -> bool {
    let stored = super::stored_attribution(entry.attribution);
    if stored == super::ATTRIBUTION_VERSION {
        return false;
    }
    let Some(days) = affected.get(&stored) else {
        return false;
    };
    entry.days.keys().any(|day| days.contains(day))
        || entry
            .responses
            .values()
            .any(|(day, _, _)| days.contains(day))
}

/// 把「每个文件的账」求和成 ChatGPT 视图。
///
/// `orca_desktop` 启动的会话整条归 Orca 页签，其余归 ChatGPT。过滤只作用于
/// 建视图，逐文件缓存保留 `orca_launched`，Orca 页签从同一份账直接取。
fn build_view(
    root: &Path,
    files_state: &BTreeMap<String, ExternalFileEntry>,
    cutoff: &str,
    today: &str,
) -> ExternalToolUsage {
    let (days, included_files) = collect_days(files_state, |entry| !entry.orca_launched);
    let mut view = derive_view(
        LABEL,
        SOURCE_ID,
        &root.to_string_lossy(),
        included_files,
        &days,
        cutoff,
        today,
    );
    if view.tokens == 0 && view.requests == 0 {
        view.note = Some(
            "近 90 天内没有读到 Codex 的会话用量记录（会话文件可能还没落盘，或统计窗口内没有对话）"
                .to_string(),
        );
    }
    view
}

/// 汇总满足条件文件的「天 × 模型」账；带响应 ID 的请求跨文件去重。
fn collect_days<F: Fn(&ExternalFileEntry) -> bool>(
    files_state: &BTreeMap<String, ExternalFileEntry>,
    keep: F,
) -> (BTreeMap<String, BTreeMap<String, ExternalModelDay>>, usize) {
    let mut days: BTreeMap<String, BTreeMap<String, ExternalModelDay>> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut included_files = 0usize;
    for entry in files_state.values() {
        if !keep(entry) {
            continue;
        }
        included_files += 1;
        let anonymous = entry
            .days
            .iter()
            .flat_map(|(day, models)| models.iter().map(move |(model, usage)| (day, model, usage)));
        let identified = entry
            .responses
            .iter()
            .filter(|(id, _)| seen.insert(*id))
            .map(|(_, (day, model, usage))| (day, model, usage));
        for (day, model, usage) in anonymous.chain(identified) {
            let slot = days
                .entry(day.clone())
                .or_default()
                .entry(model.clone())
                .or_default();
            slot.add(usage);
        }
    }
    (days, included_files)
}

/// Orca 页签的 Codex 部分：只收 `originator=orca_desktop` 的会话。
pub(super) fn orca_launched_days(
    state: &super::ExternalSourceState,
    cutoff: &str,
) -> BTreeMap<String, BTreeMap<String, ExternalModelDay>> {
    let (mut days, _) = collect_days(&state.files, |entry| entry.orca_launched);
    days.retain(|day, _| day.as_str() >= cutoff);
    days
}

/// 该来源不可用时的占位视图。
fn note(reason: &str) -> ExternalToolUsage {
    ExternalToolUsage {
        source: SOURCE_ID.to_string(),
        label: LABEL.to_string(),
        note: Some(reason.to_string()),
        ..Default::default()
    }
}

/// 枚举 Codex 的会话文件：相对路径 + 完整路径 + 大小 + mtime。
///
/// **两种形态都收**（`.jsonl` 与 `.jsonl.zst`）：最近的会话还没被压缩，只收
/// `.zst` 会把最近一周的账整段丢掉（见模块文档的实测）。
///
/// mtime 早于窗口起点的整个跳过（见模块文档的判据）。
fn collect_files(root: &Path, cutoff_ms: u64) -> Vec<(String, PathBuf, u64, u64)> {
    let mut out = Vec::new();
    // `sessions/` 的会话文件在 `sessions/<YYYY>/<MM>/<DD>/` 下（**三层**子
    // 目录），`archived_sessions/` 是**平铺**的——两棵树的深度不同，枚举时
    // 各给各的层数。
    for (relative_dir, depth) in [("sessions", 4), ("archived_sessions", 1)] {
        let dir = root.join(relative_dir);
        walk(&dir, depth, &mut |path| {
            if !is_rollout_file(path) {
                return;
            }
            let Ok(meta) = fs::metadata(path) else {
                return;
            };
            let Ok(mtime) = meta.modified() else {
                return;
            };
            let mtime_ms = match mtime.duration_since(std::time::UNIX_EPOCH) {
                Ok(d) => d.as_millis() as u64,
                Err(_) => return,
            };
            if mtime_ms < cutoff_ms {
                return;
            }
            let Ok(relative) = path.strip_prefix(root) else {
                return;
            };
            out.push((
                relative.to_string_lossy().replace('\\', "/"),
                path.to_path_buf(),
                meta.len(),
                mtime_ms,
            ));
        });
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    // 同一逻辑会话的两种形态同时存在时**只留普通形态**（Codex 正在写的那份
    // 内容更多）：两份都读等于把同一段用量数两遍。
    dedupe_siblings(&mut out);
    out
}

/// 是不是 Codex 的会话文件（两种形态都算）。
fn is_rollout_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    name.ends_with(".jsonl") || name.ends_with(".jsonl.zst")
}

/// 是不是压缩形态（`.jsonl.zst`）。
fn is_compressed(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| name.ends_with(".jsonl.zst"))
}

/// 逻辑名：去掉 `.zst` 后缀（两种形态指同一个会话）。
fn logical_name(relative: &str) -> &str {
    relative.strip_suffix(".zst").unwrap_or(relative)
}

/// 同一逻辑会话的两种形态同时存在时**只留普通形态**。
///
/// Codex 继续一段压缩过的会话时会先解压回 `.jsonl` 再追加——那一刻两份都在
/// 盘上，普通那份是 Codex 正在写的、内容不少于压缩那份。留压缩那份会漏掉
/// 追加的那几行，留两份则数两遍。留普通那份（与 cc-switch 的
/// `dedupe_siblings` 同一条规则）。
fn dedupe_siblings(files: &mut Vec<(String, PathBuf, u64, u64)>) {
    let plain: BTreeSet<String> = files
        .iter()
        .filter(|(_, path, _, _)| !is_compressed(path))
        .map(|(relative, _, _, _)| logical_name(relative).to_string())
        .collect();
    files.retain(|(relative, path, _, _)| {
        !is_compressed(path) || !plain.contains(logical_name(relative))
    });
}

/// 递归收集目录下的文件（深度上限防跑飞）。
fn walk(dir: &Path, depth: usize, on_file: &mut dyn FnMut(&Path)) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            walk(&path, depth - 1, on_file);
        } else if file_type.is_file() {
            on_file(&path);
        }
    }
}

/// 并行扫描：首次全量要解几百 MB，按文件打散到多个线程。
fn scan_parallel(items: Vec<ScanItem>, offset_of: super::OffsetOf) -> Vec<ScanOutcome> {
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, 8);
    if workers <= 1 || items.len() <= 1 {
        return items
            .into_iter()
            .map(|item| scan_item(item, offset_of))
            .collect();
    }
    let chunk_size = items.len().div_ceil(workers);
    let mut outcomes = Vec::new();
    std::thread::scope(|scope| {
        let handles: Vec<_> = items
            .chunks(chunk_size)
            .map(|chunk| {
                let chunk = chunk.to_vec();
                scope.spawn(move || {
                    chunk
                        .into_iter()
                        .map(|item| scan_item(item, offset_of))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        for handle in handles {
            outcomes.extend(handle.join().unwrap_or_default());
        }
    });
    outcomes
}

/// 扫一个文件，解压后逐行入账。
fn scan_item(item: ScanItem, offset_of: super::OffsetOf) -> ScanOutcome {
    let entry = scan_file(&item.path, offset_of);
    ScanOutcome {
        relative: item.relative,
        size: item.size,
        mtime_ms: item.mtime_ms,
        entry,
    }
}

/// 解压一个文件并把它的用量入账。
///
/// **读不出来就返回 `None`**（文件被删 / 权限不对 / 不是合法的 zstd / 解压
/// 中途坏帧）——**不**把空账写进缓存，那样会把这个文件的用量永久抹掉
/// （下一轮「大小与 mtime 没变就跳过」会直接复用那份空账）。坏帧时已解出来
/// 的那部分**也不算数**：它是半份账，当成完整的记下去等于少记却看不出来。
///
/// 用 [`StreamingDecoder`] 而不是 `FrameDecoder`：前者实现 `io::Read`，
/// 多帧文件与「读到最后一块」这两种边界都自己处理。后者要自己管帧边界，
/// 而 Codex 的 `.zst` 是**单帧**——`decode_blocks` 在读完最后一块后会去读
/// 下一帧的头并撞上 EOF，于是「已解出的内容」与「错误」同时发生，自己管
/// 边界就一定会漏掉其中一半。
///
/// 普通 `.jsonl` 走同样的行切分，只是没有解压层。
fn scan_file(path: &Path, offset_of: super::OffsetOf) -> Option<ExternalFileEntry> {
    let file = File::open(path).ok()?;
    let mut splitter = LineSplitter::default();
    let mut state = FileState::new(offset_of);
    let mut buf = [0u8; 64 * 1024];
    if is_compressed(path) {
        let reader = BufReader::with_capacity(256 * 1024, file);
        let mut decoder = StreamingDecoder::new(reader).ok()?;
        loop {
            match decoder.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => splitter.feed(&buf[..n], &mut |line| state.consume(line)),
                // 坏帧：这份账没读全 → 整个文件按「没读全」处理。
                Err(_) => return None,
            }
        }
    } else {
        let mut reader = BufReader::with_capacity(256 * 1024, file);
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => splitter.feed(&buf[..n], &mut |line| state.consume(line)),
                Err(_) => return None,
            }
        }
    }
    // 文件末尾那一行没有换行，不 flush 就丢了（每个会话少算最后一次请求）。
    splitter.flush(&mut |line| state.consume(line));
    Some(state.finish())
}

/// 把一次调用记进「天 × 模型」。
///
/// **总量取来源自己报的 `total_tokens`**，不拿分量重算（`crs` provider 的两者
/// 对不上）。`cached` 与 `reasoning` 是 `input` / `output` 的**子集**，单独
/// 记着供展示，**不参与总量**。
fn contribution(
    provider: &str,
    model: &str,
    value: &Value,
    usage: UsageSnapshot,
    offset_of: super::OffsetOf,
) -> Option<(String, String, ExternalModelDay)> {
    let (input, output, cache_read, cache_write, _, tokens) = usage;
    if tokens == 0 && input == 0 && output == 0 {
        return None;
    }
    let day = super::local_day_from_iso(value.get("timestamp")?.as_str()?, offset_of)?;
    Some((
        day,
        format!("{provider}/{model}"),
        ExternalModelDay {
            requests: 1,
            input,
            output,
            cache_read,
            cache_write,
            tokens,
            estimated_cost_usd: None,
        },
    ))
}

/// 一个文件扫描过程中的可变状态。
struct FileState {
    /// 日归属口径的取法（判据注入合成规则，生产走平台规则）。
    offset_of: super::OffsetOf,
    /// 厂商名（`session_meta.payload.model_provider`）。
    provider: Option<String>,
    /// 启动入口（`session_meta.payload.originator`）。
    originator: Option<String>,
    /// 当前生效的模型（`turn_context.payload.model`）。
    model: Option<String>,
    /// 上一条 `token_count` 的累计快照（判「重发」用）。
    previous_cum: Option<UsageSnapshot>,
    /// 见过可用的 `token_count` 行吗？没有它就只能用 record 账。
    saw_token_count: bool,
    /// `token_count` 形状入的账。
    count_days: BTreeMap<String, BTreeMap<String, ExternalModelDay>>,
    /// 没有 `response_id` 的 `token_usage_record` 入的账。
    record_days: BTreeMap<String, BTreeMap<String, ExternalModelDay>>,
    /// 带 `response_id` 的 record：合并所有文件时才去重，跨文件共用。
    responses: BTreeMap<String, (String, String, ExternalModelDay)>,
}

/// 一次模型调用在某个来源里报出来的六个分量。
fn usage_snapshot(value: Option<&Value>) -> Option<UsageSnapshot> {
    let value = value?;
    Some((
        num(value, "input_tokens"),
        num(value, "output_tokens"),
        num(value, "cached_input_tokens"),
        num(value, "cache_write_input_tokens"),
        num(value, "reasoning_output_tokens"),
        num(value, "total_tokens"),
    ))
}

/// 取一个 JSON 对象里的整数（缺失或不是数就当 0）。
fn num(value: &Value, field: &str) -> u64 {
    match value.get(field) {
        Some(Value::Number(n)) => n
            .as_u64()
            .or_else(|| n.as_f64().map(|f| f.max(0.0).round() as u64))
            .unwrap_or(0),
        _ => 0,
    }
}

impl FileState {
    /// 一个新的扫描状态（口径取法由调用方给：判据注入合成规则）。
    fn new(offset_of: super::OffsetOf) -> Self {
        Self {
            offset_of,
            provider: None,
            originator: None,
            model: None,
            previous_cum: None,
            saw_token_count: false,
            count_days: BTreeMap::new(),
            record_days: BTreeMap::new(),
            responses: BTreeMap::new(),
        }
    }

    /// 处理一行。
    fn consume(&mut self, line: &[u8]) {
        // 先用便宜的子串预筛：只有 4.27% 的解压字节落在带计量的行上，
        // 剩下的（工具输出、消息正文）整行跳过，连 JSON 解析都不做。
        let is_count = TOKEN_COUNT_FINDER.find(line).is_some();
        let is_record = !is_count && TOKEN_RECORD_FINDER.find(line).is_some();
        if !is_count && !is_record {
            if TURN_CONTEXT_FINDER.find(line).is_some() {
                self.consume_turn_context(line);
            } else if SESSION_META_FINDER.find(line).is_some() {
                self.consume_session_meta(line);
            }
            return;
        }
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        if is_record {
            self.consume_token_record(&value);
        } else {
            self.consume_token_count(&value);
        }
    }

    /// `session_meta`：取厂商名。
    fn consume_session_meta(&mut self, line: &[u8]) {
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        if value.get("type").and_then(Value::as_str) != Some("session_meta") {
            return;
        }
        if let Some(provider) = value
            .get("payload")
            .and_then(|p| p.get("model_provider"))
            .and_then(Value::as_str)
        {
            if self.provider.is_none() && !provider.is_empty() {
                self.provider = Some(provider.to_string());
            }
        }
        if let Some(originator) = value
            .get("payload")
            .and_then(|p| p.get("originator"))
            .and_then(Value::as_str)
        {
            if self.originator.is_none() && !originator.is_empty() {
                self.originator = Some(originator.to_string());
            }
        }
    }

    /// `turn_context`：取这一轮的模型。
    fn consume_turn_context(&mut self, line: &[u8]) {
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        if value.get("type").and_then(Value::as_str) != Some("turn_context") {
            return;
        }
        if let Some(model) = value
            .get("payload")
            .and_then(|p| p.get("model"))
            .and_then(Value::as_str)
        {
            if !model.is_empty() {
                self.model = Some(model.to_string());
            }
        }
    }

    /// `event_msg` + `token_count`：老 CLI 的形状。
    fn consume_token_count(&mut self, value: &Value) {
        if value.get("type").and_then(Value::as_str) != Some("event_msg") {
            return;
        }
        let Some(payload) = value.get("payload") else {
            return;
        };
        if payload.get("type").and_then(Value::as_str) != Some("token_count") {
            return;
        }
        // `info` 可能是 null（2026-04 的老版本）——那一行没有任何计量。
        let Some(info) = payload.get("info").filter(|v| v.is_object()) else {
            return;
        };
        let Some(cum) = usage_snapshot(info.get("total_token_usage")) else {
            return;
        };
        let Some(last) = usage_snapshot(info.get("last_token_usage")) else {
            return;
        };
        self.saw_token_count = true;
        // 「重发」：本行的累计与上一行完全相同 ⇒ 同一个状态被再 emit 了一遍，
        // 不入账（直接累加会虚高 53.8%）。
        if self.previous_cum == Some(cum) {
            return;
        }
        self.previous_cum = Some(cum);
        let (provider, model) = self.model_key();
        if let Some((day, key, usage)) =
            contribution(&provider, &model, value, last, self.offset_of)
        {
            self.count_days
                .entry(day)
                .or_default()
                .entry(key)
                .or_default()
                .add(&usage);
        }
    }

    /// `token_usage_record`：新 CLI 的形状（本次增量在 `payload.usage`）。
    fn consume_token_record(&mut self, value: &Value) {
        if value.get("type").and_then(Value::as_str) != Some("token_usage_record") {
            return;
        }
        let Some(payload) = value.get("payload") else {
            return;
        };
        let Some(usage) = usage_snapshot(payload.get("usage")) else {
            return;
        };
        let (provider, model) = self.model_key();
        let Some((day, key, usage)) = contribution(&provider, &model, value, usage, self.offset_of)
        else {
            return;
        };
        if let Some(id) = payload.get("response_id").and_then(Value::as_str) {
            self.responses
                .entry(id.to_owned())
                .or_insert((day, key, usage));
        } else {
            self.record_days
                .entry(day)
                .or_default()
                .entry(key)
                .or_default()
                .add(&usage);
        }
    }

    /// 当前生效的 `provider/model`。
    fn model_key(&self) -> (String, String) {
        (
            self.provider
                .clone()
                .unwrap_or_else(|| SOURCE_ID.to_string()),
            self.model.clone().unwrap_or_else(|| "unknown".to_string()),
        )
    }

    /// 这个文件的最终账。
    fn finish(self) -> ExternalFileEntry {
        let orca_launched = self.originator.as_deref() == Some("orca_desktop");
        let record_requests = request_count(&self.record_days) + self.responses.len() as u64;
        let count_requests = request_count(&self.count_days);
        // 老文件可能缺一部分 token_usage_record：只有 record 覆盖更多时才换账。
        let use_records = record_requests > count_requests || !self.saw_token_count;
        if use_records {
            ExternalFileEntry {
                days: self.record_days,
                responses: self.responses,
                orca_launched,
                ..Default::default()
            }
        } else {
            ExternalFileEntry {
                days: self.count_days,
                orca_launched,
                ..Default::default()
            }
        }
    }
}

fn request_count(days: &BTreeMap<String, BTreeMap<String, ExternalModelDay>>) -> u64 {
    days.values()
        .flat_map(|models| models.values())
        .map(|usage| usage.requests)
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::external::platform_offset;
    use ruzstd::encoding::{CompressionLevel, FrameCompressor};

    /// 造一个临时目录（用完删掉）。**不碰用户真实数据目录**。
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "dsh-xlink-usage-external-{tag}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("临时目录应可创建");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// 写一个 `.jsonl.zst` 会话文件。
    fn write_rollout(path: &Path, lines: &[&str]) {
        let body = lines.join("\n");
        let mut compressor = FrameCompressor::new(CompressionLevel::Uncompressed);
        compressor.set_source(body.as_bytes());
        compressor.set_drain(File::create(path).expect("会话文件应可写"));
        compressor.compress();
    }

    /// 写一个**普通**（未压缩）`.jsonl` 会话文件。
    ///
    /// 最近的会话就是普通形态（Codex 只把 7 天没动过的压成 `.zst`），
    /// 只收 `.zst` 会把最近一周的账整段丢掉。
    fn write_plain(path: &Path, lines: &[&str]) {
        fs::write(path, lines.join("\n")).expect("会话文件应可写");
    }

    /// 一条 `token_count` 行。
    ///
    /// 用 `serde_json` 造而不是拼字符串——手拼的转义括号少一个就编不过，
    /// 而且改字段时看不出改的是哪一层。
    pub(super) fn token_count(ts: &str, cum_in: u64, last_in: u64, last_out: u64) -> String {
        let usage = |input: u64, output: u64| {
            serde_json::json!({
                "input_tokens": input,
                "output_tokens": output,
                "cached_input_tokens": 0,
                "cache_write_input_tokens": 0,
                "reasoning_output_tokens": 0,
                "total_tokens": input + output,
            })
        };
        serde_json::json!({
            "timestamp": ts,
            "ordinal": 1,
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "info": {
                    "total_token_usage": usage(cum_in, 0),
                    "last_token_usage": usage(last_in, last_out),
                }
            }
        })
        .to_string()
    }

    /// 一条 `token_usage_record` 行（新 CLI 的逐请求完整用量）。
    fn token_usage_record(ts: &str, response_id: &str, input: u64, output: u64) -> String {
        serde_json::json!({
            "timestamp": ts,
            "ordinal": 1,
            "type": "token_usage_record",
            "payload": {
                "response_id": response_id,
                "usage": {
                    "input_tokens": input,
                    "output_tokens": output,
                    "cached_input_tokens": 0,
                    "cache_write_input_tokens": 0,
                    "reasoning_output_tokens": 0,
                    "total_tokens": input + output,
                }
            }
        })
        .to_string()
    }

    /// compaction 处的残缺 `token_count`：累计没变，`last` 只剩 total_tokens。
    fn compaction_token_count(ts: &str, cum_in: u64, last_total_tokens: u64) -> String {
        serde_json::json!({
            "timestamp": ts,
            "ordinal": 1,
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "info": {
                    "total_token_usage": {
                        "input_tokens": cum_in,
                        "output_tokens": 0,
                        "cached_input_tokens": 0,
                        "cache_write_input_tokens": 0,
                        "reasoning_output_tokens": 0,
                        "total_tokens": cum_in,
                    },
                    "last_token_usage": {
                        "input_tokens": 0,
                        "output_tokens": 0,
                        "cached_input_tokens": 0,
                        "cache_write_input_tokens": 0,
                        "reasoning_output_tokens": 0,
                        "total_tokens": last_total_tokens,
                    }
                }
            }
        })
        .to_string()
    }

    const META: &str = r#"{"timestamp":"2026-10-24T02:00:00.000Z","ordinal":0,"type":"session_meta","payload":{"id":"t1","originator":"Codex Desktop","model_provider":"custom"}}"#;
    const ORCA_META: &str = r#"{"timestamp":"2026-10-24T02:00:00.000Z","ordinal":0,"type":"session_meta","payload":{"id":"t2","originator":"orca_desktop","model_provider":"custom"}}"#;
    const TURN: &str = r#"{"timestamp":"2026-10-24T02:00:00.000Z","ordinal":1,"type":"turn_context","payload":{"model":"gpt-test"}}"#;

    /// 今天的 epoch 毫秒（测试里当「现在」）。
    fn now_ms() -> u64 {
        crate::shell::process::epoch_millis()
    }

    /// 启动入口写在 session_meta.payload.originator；只有 orca_desktop 整条归 Orca，
    /// 其余（包括 Codex Desktop）归 ChatGPT。Orca 自己的账不是归因清单。
    #[test]
    fn orca_launched_sessions_are_attributed_by_originator() {
        let dir = TempDir::new("codex-attribution");
        let sessions = dir.path().join("sessions/2026/12/05");
        fs::create_dir_all(&sessions).unwrap();
        write_plain(
            &sessions
                .join("rollout-2026-12-05T10-00-00-aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa.jsonl"),
            &[
                META,
                TURN,
                &token_count("2026-12-05T10:00:01.000Z", 100, 100, 10),
            ],
        );
        write_plain(
            &sessions
                .join("rollout-2026-12-05T11-00-00-bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb.jsonl"),
            &[
                ORCA_META,
                TURN,
                &token_count("2026-12-05T11:00:01.000Z", 200, 200, 20),
            ],
        );
        let files = scan_root(
            dir.path(),
            "2026-01-01",
            "2026-12-31",
            now_ms(),
            &BTreeMap::new(),
            platform_offset,
        );
        assert_eq!(files.len(), 2);
        let normal = files
            .iter()
            .find(|(rel, _)| rel.contains("aaaaaaaa"))
            .unwrap()
            .1;
        let orca = files
            .iter()
            .find(|(rel, _)| rel.contains("bbbbbbbb"))
            .unwrap()
            .1;
        assert!(!normal.orca_launched, "Codex Desktop 不属于 Orca");
        assert!(orca.orca_launched, "orca_desktop 才归 Orca");

        let chatgpt = build_view(dir.path(), &files, "2026-01-01", "2026-12-31");
        assert_eq!(chatgpt.tracked_files, 1, "只计非 Orca 启动的文件");
        assert_eq!(chatgpt.requests, 1);
        assert_eq!(chatgpt.tokens, 110);

        let state = super::super::ExternalSourceState {
            files,
            ..Default::default()
        };
        let days = orca_launched_days(&state, "2026-01-01");
        let total: u64 = days
            .values()
            .flat_map(|m| m.values())
            .map(|u| u.tokens)
            .sum();
        let requests: u64 = days
            .values()
            .flat_map(|m| m.values())
            .map(|u| u.requests)
            .sum();
        assert_eq!((requests, total), (1, 220), "orca_desktop 文件归 Orca");
    }

    /// compaction 处的 `token_count` 残行不是重复请求：同一时刻的
    /// `token_usage_record` 有完整 usage，整份按 record 账记才不丢。
    #[test]
    fn token_usage_record_recovers_requests_lost_by_compaction_token_count_rows() {
        let dir = TempDir::new("codex-compaction");
        let sessions = dir.path().join("sessions/2026/12/05");
        fs::create_dir_all(&sessions).unwrap();
        let lines = [
            META.to_string(),
            TURN.to_string(),
            token_usage_record("2026-12-05T10:00:01.000Z", "resp-1", 100, 10),
            token_count("2026-12-05T10:00:01.100Z", 100, 100, 10),
            token_usage_record("2026-12-05T10:01:01.000Z", "resp-2", 200, 20),
            compaction_token_count("2026-12-05T10:01:01.100Z", 100, 34782),
        ];
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        write_plain(
            &sessions
                .join("rollout-2026-12-05T10-00-00-cccccccc-cccc-cccc-cccc-cccccccccccc.jsonl"),
            &refs,
        );

        let files = scan_root(
            dir.path(),
            "2026-01-01",
            "2026-12-31",
            now_ms(),
            &BTreeMap::new(),
            platform_offset,
        );
        let view = build_view(dir.path(), &files, "2026-01-01", "2026-12-31");
        assert_eq!(view.requests, 2, "compaction 那一笔也必须计入");
        assert_eq!(view.tokens, 330, "总量取 token_usage_record 的完整 usage");
        let entry = files.values().next().unwrap();
        assert_eq!(
            entry.responses.len(),
            2,
            "record 账保留 response_id 供跨文件去重"
        );
    }

    /// 老文件的 token_usage_record 只覆盖部分请求时不能拿它替换完整的
    /// token_count 账——否则会丢掉更早的请求。
    #[test]
    fn incomplete_token_usage_records_keep_the_complete_token_count_ledger() {
        let dir = TempDir::new("codex-partial-records");
        let sessions = dir.path().join("sessions/2026/12/05");
        fs::create_dir_all(&sessions).unwrap();
        let lines = [
            META.to_string(),
            TURN.to_string(),
            token_count("2026-12-05T10:00:01.000Z", 100, 100, 10),
            token_usage_record("2026-12-05T10:00:02.000Z", "resp-2", 200, 20),
            token_count("2026-12-05T10:00:02.100Z", 300, 200, 20),
        ];
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        write_plain(
            &sessions
                .join("rollout-2026-12-05T10-00-00-dddddddd-dddd-dddd-dddd-dddddddddddd.jsonl"),
            &refs,
        );

        let files = scan_root(
            dir.path(),
            "2026-01-01",
            "2026-12-31",
            now_ms(),
            &BTreeMap::new(),
            platform_offset,
        );
        let view = build_view(dir.path(), &files, "2026-01-01", "2026-12-31");
        assert_eq!(
            view.requests, 2,
            "缺一条 record 时保留 token_count 的两笔账"
        );
        assert_eq!(view.tokens, 330);
        assert!(files.values().next().unwrap().responses.is_empty());
    }

    #[test]
    fn reemitted_lines_are_not_counted_twice() {
        let dir = TempDir::new("codex-reemit");
        let sessions = dir.path().join("sessions/2026/10/24");
        fs::create_dir_all(&sessions).unwrap();
        write_rollout(
            &sessions.join("rollout-a.jsonl.zst"),
            &[
                META,
                TURN,
                // 第一次请求：累计 100，增量 100。
                &token_count("2026-10-24T02:00:01.000Z", 100, 100, 10),
                // **重发**：同一个状态再 emit 了一遍 —— 必须跳过。
                &token_count("2026-10-24T02:00:02.000Z", 100, 100, 10),
                // 第二次请求：累计 150，增量 50。
                &token_count("2026-10-24T02:00:03.000Z", 150, 50, 5),
            ],
        );
        let files = scan_root(
            dir.path(),
            "2026-01-01",
            "2026-12-31",
            now_ms(),
            &BTreeMap::new(),
            platform_offset,
        );
        assert_eq!(files.len(), 1);
        let entry = files.values().next().unwrap();
        let day = entry.days.keys().next().expect("应有一天的账");
        let model = entry.days[day].values().next().expect("应有一个模型的账");
        assert_eq!(model.requests, 2, "重发行不算一次请求");
        // 第一次请求 100 输入 + 10 输出，第二次 50 输入 + 5 输出。
        assert_eq!(model.tokens, 165, "总量取来源自己报的 total_tokens");
        assert_eq!(model.input, 150);
        assert_eq!(model.output, 15);
    }

    #[test]
    fn model_and_provider_come_from_the_file_itself() {
        let dir = TempDir::new("codex-model");
        let sessions = dir.path().join("sessions/2026/10/24");
        fs::create_dir_all(&sessions).unwrap();
        write_rollout(
            &sessions.join("rollout-a.jsonl.zst"),
            &[
                META,
                TURN,
                &token_count("2026-10-24T02:00:01.000Z", 100, 100, 10),
            ],
        );
        let files = scan_root(
            dir.path(),
            "2026-01-01",
            "2026-12-31",
            now_ms(),
            &BTreeMap::new(),
            platform_offset,
        );
        let entry = files.values().next().unwrap();
        let day = entry.days.keys().next().unwrap();
        let keys: Vec<&String> = entry.days[day].keys().collect();
        assert_eq!(keys, vec!["custom/gpt-test"], "键形如 provider/model");
    }

    #[test]
    fn usage_outside_the_window_is_dropped() {
        let dir = TempDir::new("codex-window");
        let sessions = dir.path().join("sessions/2026/10/24");
        fs::create_dir_all(&sessions).unwrap();
        write_rollout(
            &sessions.join("rollout-a.jsonl.zst"),
            &[
                META,
                TURN,
                &token_count("2026-01-01T00:00:01.000Z", 100, 100, 10),
            ],
        );
        let files = scan_root(
            dir.path(),
            "2026-10-01",
            "2026-10-31",
            now_ms(),
            &BTreeMap::new(),
            platform_offset,
        );
        let entry = files.values().next().unwrap();
        assert!(
            entry.days.is_empty(),
            "窗口外的日期不进账：{:?}",
            entry.days.keys().collect::<Vec<_>>()
        );
    }

    #[test]
    fn unchanged_files_reuse_the_cached_ledger() {
        let dir = TempDir::new("codex-cache");
        let sessions = dir.path().join("sessions/2026/10/24");
        fs::create_dir_all(&sessions).unwrap();
        write_rollout(
            &sessions.join("rollout-a.jsonl.zst"),
            &[
                META,
                TURN,
                &token_count("2026-10-24T02:00:01.000Z", 100, 100, 10),
            ],
        );
        let first = scan_root(
            dir.path(),
            "2026-01-01",
            "2026-12-31",
            now_ms(),
            &BTreeMap::new(),
            platform_offset,
        );
        // 第二轮用上一轮的账当缓存：结果必须一致（复用而不是重扫）。
        let second = scan_root(
            dir.path(),
            "2026-01-01",
            "2026-12-31",
            now_ms(),
            &first,
            platform_offset,
        );
        assert_eq!(
            first.keys().collect::<Vec<_>>(),
            second.keys().collect::<Vec<_>>()
        );
        assert_eq!(format!("{first:?}"), format!("{second:?}"));
    }

    #[test]
    fn archived_sessions_are_scanned_too() {
        let dir = TempDir::new("codex-archived");
        let archived = dir.path().join("archived_sessions");
        fs::create_dir_all(&archived).unwrap();
        write_rollout(
            &archived.join("rollout-old.jsonl.zst"),
            &[
                META,
                TURN,
                &token_count("2026-10-24T02:00:01.000Z", 100, 100, 10),
            ],
        );
        let files = scan_root(
            dir.path(),
            "2026-01-01",
            "2026-12-31",
            now_ms(),
            &BTreeMap::new(),
            platform_offset,
        );
        assert_eq!(files.len(), 1, "归档目录里的会话也要算");
        assert!(files
            .keys()
            .next()
            .unwrap()
            .starts_with("archived_sessions/"));
    }

    /// **最近的会话是普通 `.jsonl`**（Codex 只把 7 天没动过的压成 `.zst`）。
    ///
    /// 只收 `.zst` ⇒ 「今日」「近 7 天」恒为 0（2026-10-24 实测本机：7 个
    /// 普通形态的会话装着 42,401,192 tokens，全落在最近 11 天）。
    #[test]
    fn plain_jsonl_sessions_are_counted_too() {
        let dir = TempDir::new("codex-plain");
        let sessions = dir.path().join("sessions/2026/10/24");
        fs::create_dir_all(&sessions).unwrap();
        write_plain(
            &sessions.join("rollout-a.jsonl"),
            &[
                META,
                TURN,
                &token_count("2026-10-24T02:00:01.000Z", 100, 100, 10),
            ],
        );
        let files = scan_root(
            dir.path(),
            "2026-01-01",
            "2026-12-31",
            now_ms(),
            &BTreeMap::new(),
            platform_offset,
        );
        assert_eq!(files.len(), 1, "普通形态的会话也要算");
        let entry = files.values().next().unwrap();
        let day = entry.days.keys().next().expect("应有一天的账");
        let model = entry.days[day].values().next().expect("应有一个模型的账");
        assert_eq!(model.tokens, 110, "总量与压缩形态同一口径");
    }

    /// 同一逻辑会话的两种形态同时存在时**只算一份**。
    ///
    /// Codex 继续一段压缩过的会话时先解压回 `.jsonl` 再追加——那一刻两份都在
    /// 盘上。两份都读等于把同一段用量数两遍；留压缩那份会漏掉追加的行。
    #[test]
    fn both_forms_of_one_session_are_counted_once() {
        let dir = TempDir::new("codex-both-forms");
        let sessions = dir.path().join("sessions/2026/10/24");
        fs::create_dir_all(&sessions).unwrap();
        let lines = [
            META,
            TURN,
            &token_count("2026-10-24T02:00:01.000Z", 100, 100, 10),
        ];
        write_rollout(&sessions.join("rollout-a.jsonl.zst"), &lines);
        write_plain(&sessions.join("rollout-a.jsonl"), &lines);
        let files = scan_root(
            dir.path(),
            "2026-01-01",
            "2026-12-31",
            now_ms(),
            &BTreeMap::new(),
            platform_offset,
        );
        assert_eq!(
            files.len(),
            1,
            "两种形态只留一份（普通那份是 Codex 正在写的）"
        );
        assert!(
            files.keys().next().unwrap().ends_with(".jsonl"),
            "留的是普通形态"
        );
        let entry = files.values().next().unwrap();
        let day = entry.days.keys().next().expect("应有一天的账");
        let model = entry.days[day].values().next().expect("应有一个模型的账");
        assert_eq!(model.tokens, 110, "只算一次，不翻倍");
    }

    #[test]
    fn corrupt_compressed_tail_is_not_accepted_as_partial_usage() {
        let dir = TempDir::new("codex-corrupt-tail");
        let sessions = dir.path().join("sessions");
        fs::create_dir_all(&sessions).unwrap();
        let path = sessions.join("rollout.jsonl.zst");
        let body = format!(
            "{}\n{}\n{}\n",
            META,
            TURN,
            token_count("2026-10-24T02:00:01.000Z", 100, 100, 10)
        );
        // 有效首块含账目，后接保留类型坏块，确保不会把半份账标成扫描成功。
        let mut bytes = vec![0x28, 0xb5, 0x2f, 0xfd, 0, 0x38];
        let header = (body.len() as u32) << 3;
        bytes.extend_from_slice(&header.to_le_bytes()[..3]);
        bytes.extend_from_slice(body.as_bytes());
        bytes.extend([7, 0, 0]);
        fs::write(&path, bytes).unwrap();
        let files = scan_root(
            dir.path(),
            "2026-01-01",
            "2026-12-31",
            now_ms(),
            &BTreeMap::new(),
            platform_offset,
        );
        let entry = files.values().next().expect("坏文件应有重试记录");
        assert!(entry.stale);
        assert!(entry.days.is_empty());
    }

    /// **读失败的文件不能被当成「已读过」缓存下来**。
    ///
    /// 此前扫不出来时写的是一份**空账**，而空账带着那个文件的 size + mtime →
    /// 下一轮「大小与 mtime 没变就跳过」直接复用它 ⇒ 这个文件的用量被**永久**
    /// 抹掉（2026-10-24 评审发现）。
    #[test]
    fn a_failed_scan_is_retried_instead_of_being_cached_as_empty() {
        let dir = TempDir::new("codex-failed");
        let sessions = dir.path().join("sessions/2026/10/24");
        fs::create_dir_all(&sessions).unwrap();
        let path = sessions.join("rollout-a.jsonl.zst");
        // 不是合法的 zstd ⇒ 读不出来。
        fs::write(&path, b"this is not a zstd stream").unwrap();

        let first = scan_root(
            dir.path(),
            "2026-01-01",
            "2026-12-31",
            now_ms(),
            &BTreeMap::new(),
            platform_offset,
        );
        let entry = first.values().next().expect("文件应在账里");
        assert!(entry.stale, "读失败的条目必须标成 stale（下一轮重扫）");
        assert!(entry.days.is_empty(), "读失败就没有账");

        // 文件换成好的之后，下一轮必须**重扫**（而不是复用那份空账）。
        write_rollout(
            &path,
            &[
                META,
                TURN,
                &token_count("2026-10-24T02:00:01.000Z", 100, 100, 10),
            ],
        );
        let second = scan_root(
            dir.path(),
            "2026-01-01",
            "2026-12-31",
            now_ms(),
            &first,
            platform_offset,
        );
        let entry = second.values().next().expect("文件应在账里");
        assert!(!entry.stale, "读成功了就不再是 stale");
        let day = entry.days.keys().next().expect("应有一天的账");
        let model = entry.days[day].values().next().expect("应有一个模型的账");
        assert_eq!(model.tokens, 110, "重扫后账回来了");
    }

    /// `response_id` 的去重**跨文件**生效。
    ///
    /// 同一个请求被写进多个文件（fork 出来的会话会把父线程的记录带过来）时
    /// 只算一次。此前去重集合是**每个文件一份**，于是代码里那句「同一请求
    /// 可能被写进多个文件」的注释并没有被兑现（2026-10-24 评审发现）。
    #[test]
    fn the_same_response_id_in_two_files_counts_once() {
        let dir = TempDir::new("codex-dup-response");
        let sessions = dir.path().join("sessions/2026/10/24");
        fs::create_dir_all(&sessions).unwrap();
        let record = serde_json::json!({
            "timestamp": "2026-10-24T02:00:01.000Z",
            "type": "token_usage_record",
            "payload": {
                "response_id": "resp-shared",
                "usage": {
                    "input_tokens": 100,
                    "output_tokens": 10,
                    "cached_input_tokens": 0,
                    "cache_write_input_tokens": 0,
                    "reasoning_output_tokens": 0,
                    "total_tokens": 110
                }
            }
        })
        .to_string();
        write_plain(&sessions.join("rollout-a.jsonl"), &[META, TURN, &record]);
        let first = scan_root(
            dir.path(),
            "2026-01-01",
            "2026-12-31",
            now_ms(),
            &BTreeMap::new(),
            platform_offset,
        );
        let first: BTreeMap<String, ExternalFileEntry> =
            serde_json::from_slice(&serde_json::to_vec(&first).unwrap()).unwrap();
        write_plain(&sessions.join("rollout-b.jsonl"), &[META, TURN, &record]);
        let cold = scan_root(
            dir.path(),
            "2026-01-01",
            "2026-12-31",
            now_ms(),
            &BTreeMap::new(),
            platform_offset,
        );
        let both = scan_root(
            dir.path(),
            "2026-01-01",
            "2026-12-31",
            now_ms(),
            &first,
            platform_offset,
        );
        assert_eq!(both.len(), 2);
        fs::remove_file(sessions.join("rollout-a.jsonl")).unwrap();
        let remaining = scan_root(
            dir.path(),
            "2026-01-01",
            "2026-12-31",
            now_ms(),
            &both,
            platform_offset,
        );
        for files in [&first, &cold, &both, &remaining] {
            let view = build_view(dir.path(), files, "2026-01-01", "2026-12-31");
            assert_eq!((view.requests, view.tokens), (1, 110));
        }
    }

    /// 口径变了：受影响日子所在的会话文件要**重读**，不能拿旧口径的账接着用。
    ///
    /// 场景：缓存里的账按旧口径（v1）算（那一行落在 2024-06-14），这一轮按
    /// 新口径（v2）扫 ⇒ 那一行必须改到 2024-06-15。
    ///
    /// **自带对照**：另一个文件落在 2025 年（两版口径一致），它**不许**被重读
    /// ——重算只发生在归属确实变过的那几天，不是无条件重扫所有会话文件。
    #[test]
    fn a_session_file_is_read_again_after_the_attribution_rule_changes() {
        let dir = TempDir::new("codex-reattribute");
        let moved_sessions = dir.path().join("sessions/2024/06/15");
        let same_sessions = dir.path().join("sessions/2025/06/15");
        fs::create_dir_all(&moved_sessions).unwrap();
        fs::create_dir_all(&same_sessions).unwrap();

        // 旧口径（-5h）把 2024-06-15T04:30Z 算在 06-14；新口径（-4h）算在 06-15。
        let moved = moved_sessions.join("rollout-moved.jsonl.zst");
        write_rollout(
            &moved,
            &[
                META,
                TURN,
                &token_count("2024-06-15T04:30:01.000Z", 100, 100, 10),
            ],
        );
        // 2025 年那行两版口径同一天 ⇒ 不该被重读（对照）。
        let same = same_sessions.join("rollout-same.jsonl.zst");
        write_rollout(
            &same,
            &[
                META,
                TURN,
                &token_count("2025-06-15T04:30:01.000Z", 100, 100, 10),
                &token_count("2025-06-15T05:30:01.000Z", 150, 50, 5),
            ],
        );

        let entry_of = |path: &Path, day: &str, requests: u64| -> ExternalFileEntry {
            let meta = fs::metadata(path).expect("会话文件应可读");
            let mtime_ms = meta
                .modified()
                .expect("会话文件应有 mtime")
                .duration_since(std::time::UNIX_EPOCH)
                .expect("mtime 应在纪元之后")
                .as_millis() as u64;
            let mut days: BTreeMap<String, BTreeMap<String, ExternalModelDay>> = BTreeMap::new();
            days.entry(day.to_string()).or_default().insert(
                "custom/gpt-test".to_string(),
                ExternalModelDay {
                    requests,
                    tokens: 110,
                    input: 100,
                    output: 10,
                    cache_read: 0,
                    cache_write: 0,
                    estimated_cost_usd: None,
                },
            );
            ExternalFileEntry {
                size: meta.len(),
                mtime_ms,
                days,
                // 旧状态文件没记口径版本 ⇒ 按 v1 处理。
                attribution: 0,
                ..Default::default()
            }
        };

        let cached = BTreeMap::from([
            (
                "sessions/2024/06/15/rollout-moved.jsonl.zst".to_string(),
                entry_of(&moved, "2024-06-14", 1),
            ),
            (
                "sessions/2025/06/15/rollout-same.jsonl.zst".to_string(),
                entry_of(&same, "2025-06-14", 1),
            ),
        ]);

        let files = scan_root(
            dir.path(),
            "2024-01-01",
            "2025-12-31",
            now_ms(),
            &cached,
            super::super::shifted_zone_offset,
        );

        let moved_entry = files
            .get("sessions/2024/06/15/rollout-moved.jsonl.zst")
            .expect("受影响的文件应在账里");
        assert!(
            moved_entry.days.contains_key("2024-06-15"),
            "归属变了的那天要按新口径算对：{:?}",
            moved_entry.days.keys().collect::<Vec<_>>()
        );
        assert!(
            !moved_entry.days.contains_key("2024-06-14"),
            "旧口径的那天不该还留着：{:?}",
            moved_entry.days.keys().collect::<Vec<_>>()
        );
        assert_eq!(
            moved_entry.attribution,
            super::super::ATTRIBUTION_VERSION,
            "重算完要把口径标记推到当前版本"
        );

        let same_entry = files
            .get("sessions/2025/06/15/rollout-same.jsonl.zst")
            .expect("没受影响的文件也应在账里");
        assert_eq!(
            same_entry
                .days
                .values()
                .flat_map(|models| models.values())
                .map(|usage| usage.requests)
                .sum::<u64>(),
            1,
            "没受影响的文件不该被重读（重算只发生在归属变过的那几天）"
        );
    }

    #[test]
    fn a_v2_file_with_only_a_tomorrow_bucket_is_repaired() {
        use crate::usage::attribution::{
            later_midnight_offset, ATTRIBUTION_LEGACY, ATTRIBUTION_OWN_YEAR,
        };

        let dir = TempDir::new("codex-trailing-midnight");
        let key = "sessions/2024/06/15/rollout-moved.jsonl.zst";
        let file = dir.path().join(key);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        write_rollout(
            &file,
            &[
                META,
                TURN,
                &token_count("2024-06-15T04:30:00Z", 100, 100, 10),
            ],
        );
        let now = time::macros::datetime!(2024-06-15 04:45 UTC).unix_timestamp() as u64 * 1000;
        let mut cached = scan_root(
            dir.path(),
            "2024-06-01",
            "2024-06-14",
            now,
            &BTreeMap::new(),
            |_, utc| later_midnight_offset(ATTRIBUTION_LEGACY, utc),
        );
        assert_eq!(cached[key].days.keys().collect::<Vec<_>>(), ["2024-06-15"]);
        cached.get_mut(key).unwrap().attribution = ATTRIBUTION_OWN_YEAR;

        let repaired = scan_root(
            dir.path(),
            "2024-06-01",
            "2024-06-14",
            now,
            &cached,
            later_midnight_offset,
        );
        assert_eq!(
            repaired[key].days.keys().collect::<Vec<_>>(),
            ["2024-06-14"]
        );
        assert_eq!(repaired[key].attribution, super::super::ATTRIBUTION_VERSION);
    }
}
