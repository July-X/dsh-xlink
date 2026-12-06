//! Orca 自己维护的两份 agent 用量：OpenCode 账与 Orca 启动的 Codex 账。
//!
//! ## 读哪两份、为什么现在两份都收
//!
//! Orca 在它的 userData 目录里维护四份 **agent 用量缓存**（`orca-claude-usage.json`
//! / `orca-codex-usage.json` / `orca-opencode-usage.json` / `orca-muse-usage.json`）。
//! 本模块读其中两份：
//!
//! - `orca-opencode-usage.json`（`schemaVersion` 7 / 8）：Orca 汇总的 OpenCode 用量。
//! - `orca-codex-usage.json`（`schemaVersion` 7）：Orca 启动的 Codex 会话用量。
//!
//! 旧版规则是「只读 OpenCode」：Orca 的 Codex 账来自 `~/.codex/sessions`，与
//! [`super::codex`] 直扫的是同一批会话，而 Orca 的日聚合没有 `response_id`，
//! 无法做请求级去重。现在的口径改为**按启动入口归因**：Orca 账 `sessions[].sessionId`
//! 里出现的会话整条归 Orca 页签，ChatGPT 页签按同一个 sessionId 整条排除。
//! join 键是 rollout 文件名末尾的 uuid（与 Orca 的 `sessionId` 同构），不需要
//! `response_id` 对齐，也不会把同一段用量数两遍。
//!
//! Claude / Muse 的缓存本机不存在，且不属于本任务要补的来源，也不读。
//!
//! ## 文件形态与更新时机
//!
//! 两份 JSON 都是 Orca **自己聚合完成后的结果**：
//!
//! - OpenCode：`dailyAggregates` 按「日 × 模型 × 项目」存好 `eventCount` / 各 token
//!   分量 / `totalTokens` / `estimatedCostUsd`；`sessions` 是逐会话汇总。
//! - Codex：同样的 `dailyAggregates` 形状，但模型键没有 provider 前缀；`sessions`
//!   的 `sessionId` 就是 rollout 文件名里的 uuid。
//!
//! `scanState` 记 `enabled`、上次扫描起止与错误。Orca 在用户打开它自己的用量视图
//! 时按需刷新，正常路径有 **5 分钟节流**（`refresh(false)`），显式刷新才越过；
//! 所以这两份文件不是实时流，Xlink 侧只能「打开/刷新时读到当时已经聚合好的快照」。
//!
//! **schema 是 Orca 的内部缓存契约，不是稳定 API**：版本不匹配时本壳不猜字段，
//! 保留上一份账并如实提示，等本壳跟进后再读。
//!
//! ## 口径
//!
//! - Orca 的 `inputTokens` **包含**缓存读与缓存写（它的 `cachedInputTokens`
//!   是输入的一部分）；总量取 Orca 自己报的 `totalTokens`，不拿分量重算。
//! - `eventCount` 是一次模型调用；Orca 已跨它扫描的多个数据库按 session 认领去重，
//!   本模块不再二次去重。
//! - 项目名用 Orca 的 `projectLabel`，模型键用 Orca 的 `model`。Codex 账的模型
//!   没有 provider 前缀（`gpt-6.2-sol`），统一补成 `openai/<model>`，这样和 OpenCode
//!   的 `opencode-go/...` 一样能拆出 provider / model 两列；已经带 `/` 的不再补。
//! - `estimatedCostUsd` 原样保留：来源没报就是 `None`，**不自己估算**。
//!
//! ## 增量策略
//!
//! 两份 JSON 都是**整体重写**的，压缩/行级增量都不适用。和 Codex 的文件级增量
//! 同一形状：每份账各记 **大小 + mtime**，两者都没变就复用上一份账；变了就整份
//! 重读并**整份替换**（不做加法）。读失败（文件被占用 / 正在重写 / JSON 损坏）
//! 时保留上一次的账并标 `stale`，下一轮强制重读——不能把空账缓存成「已读过」。
//! 一份读失败不影响另一份已读到的账。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{derive_view, ExternalModelDay, ExternalProjectUsage, ExternalToolUsage};

/// 日期 → 模型键 → 该日该模型的账。
type ModelDays = BTreeMap<String, BTreeMap<String, ExternalModelDay>>;
/// 日期 → 项目键 → 该日该项目的账。
type ProjectDays = BTreeMap<String, BTreeMap<String, ProjectDay>>;

/// 来源 id（缓存文档里的键）。
pub const SOURCE_ID: &str = "orca";

/// 界面名。这个来源统计 Orca 的 OpenCode 账与 Orca 启动的 Codex 账。
const LABEL: &str = "Orca";

/// Orca userData 目录下的 OpenCode 用量文件。
pub const OPENCODE_USAGE_FILE: &str = "orca-opencode-usage.json";

/// Orca userData 目录下的 Codex 用量文件。
pub const CODEX_USAGE_FILE: &str = "orca-codex-usage.json";

/// 本壳能读的 OpenCode `schemaVersion` 区间（含端点）。
///
/// Orca 旧版写 v7（本机 2026-12-06 的真实账就是 v7），当前版本写 v8；
/// 两版的 `dailyAggregates` 与 `sessions` 字段对得上（v8 的差异只在
/// Orca 自己的扫描记账，如 `processedDatabases`），所以同一套解析器读两版。
/// 更高版本不猜字段。
pub const OPENCODE_SCHEMA_VERSION_MIN: u32 = 7;
pub const OPENCODE_SCHEMA_VERSION_MAX: u32 = 8;

/// 本壳能读的 Codex `schemaVersion`。
pub const CODEX_SCHEMA_VERSION: u32 = 7;

/// 一份账接受的 `schemaVersion` 区间。端点都包含；`min == max` 表示只认这一版。
#[derive(Clone, Copy)]
struct SchemaRange {
    min: u32,
    max: u32,
}

impl SchemaRange {
    const fn accepts(self, version: u32) -> bool {
        version >= self.min && version <= self.max
    }

    /// 报错文案里的「本壳读取 …」。
    fn describe(self) -> String {
        if self.min == self.max {
            self.min.to_string()
        } else {
            format!("{}–{}", self.min, self.max)
        }
    }
}

/// OpenCode 账接受 v7 / v8。
const OPENCODE_SCHEMA: SchemaRange = SchemaRange {
    min: OPENCODE_SCHEMA_VERSION_MIN,
    max: OPENCODE_SCHEMA_VERSION_MAX,
};

/// Codex 账目前只写过 v7，仍然只认这一版。
const CODEX_SCHEMA: SchemaRange = SchemaRange {
    min: CODEX_SCHEMA_VERSION,
    max: CODEX_SCHEMA_VERSION,
};

/// 一份 Orca 账的增量状态。两份账各存一份，互不覆盖对方的失败与提示。
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct Ledger {
    /// 上次读到的文件大小。
    #[serde(default)]
    pub size: u64,
    /// 上次读到的文件 mtime（毫秒）。
    #[serde(default)]
    pub mtime_ms: u64,
    /// 日期 → 模型键 → 该日该模型的账。
    #[serde(default)]
    pub days: ModelDays,
    /// 日期 → 项目键 → 该日该项目的账（项目名取 Orca 的 `projectLabel`）。
    #[serde(default)]
    pub projects: ProjectDays,
    /// 文件可读、但 Orca 自己关了统计 / 上次扫描失败时留给用户的话。
    ///
    /// **必须随缓存一起保存**：90 秒新鲜度命中（`view_from_state`）或
    /// `size + mtime` 命中时不会再解析文件，提示若只放在本次扫描的视图里就会
    /// 静默消失。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// 上一次读取没成功：下一轮必须重读，不能按「大小 + mtime 没变」复用。
    #[serde(default)]
    pub stale: bool,
    /// 账里出现过的 `sessionId`（Codex 账用它做 ChatGPT 归因排除）。
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub session_ids: BTreeSet<String>,
    /// 会话列表合计（用于和日聚合对账，发现无法按 sessionId 排除的旧账）。
    #[serde(default)]
    pub sessions_total_tokens: u64,
    /// 日聚合合计（含窗口外的行）。
    #[serde(default)]
    pub daily_total_tokens: u64,
}

impl Ledger {
    /// 有没有可以展示的账（提示本身不算）。
    fn has_usage(&self) -> bool {
        !self.days.is_empty() || !self.projects.is_empty()
    }

    /// 会话列表与日聚合对不上：说明有日账来自不在 `sessions` 里的旧会话，
    /// 那些会话无法按 sessionId 从 ChatGPT 页签排除。
    ///
    /// **任一非零且不相等**就判定：`sessions` 为空、日聚合非空同样是漏报
    /// 场景，不能要求 `sessions_total_tokens > 0`。
    pub fn has_unattributed_tokens(&self) -> bool {
        (self.sessions_total_tokens > 0 || self.daily_total_tokens > 0)
            && self.sessions_total_tokens != self.daily_total_tokens
    }
}

/// Orca 来源的增量账（存在 [`super::ExternalSourceState::orca`]）。
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct State {
    /// OpenCode 账。
    #[serde(default)]
    pub opencode: Ledger,
    /// Orca 启动的 Codex 账。
    #[serde(default)]
    pub codex: Ledger,
}

impl State {
    /// 空状态不落盘（Codex / MiniMax 的来源状态里不该多出一个空对象）。
    /// **只有 note 的状态也不算空**：提示本身就是缓存命中时要保留的内容。
    pub fn is_empty(&self) -> bool {
        self.opencode == Ledger::default() && self.codex == Ledger::default()
    }
}

/// 一个项目在一天里的账。`label` 取 Orca 的 `projectLabel`，`key` 用
/// `projectKey`（同名的不同 worktree 不合并）。
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct ProjectDay {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub usage: ExternalModelDay,
}

/// Orca userData 目录：Windows `%APPDATA%\orca`，macOS
/// `~/Library/Application Support/orca`，Linux `$XDG_CONFIG_HOME/orca`
/// （未设置时 `~/.config/orca`）。取不到绝对路径就放弃，不猜相对目录。
pub(crate) fn user_data_root() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let app_data = std::env::var_os("APPDATA")?;
        let root = PathBuf::from(app_data);
        if !root.is_absolute() {
            return None;
        }
        Some(root.join("orca"))
    }
    #[cfg(target_os = "macos")]
    {
        Some(
            crate::shell::paths::dirs_home()
                .join("Library")
                .join("Application Support")
                .join("orca"),
        )
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| crate::shell::paths::dirs_home().join(".config"));
        Some(base.join("orca"))
    }
}

/// 扫 Orca 的两份聚合文件，产出用量视图 + 新的缓存状态。
pub(crate) fn scan(
    cutoff: &str,
    today: &str,
    cached: Option<&super::ExternalSourceState>,
) -> super::SourceScan {
    let Some(root) = user_data_root() else {
        return unavailable(
            None,
            "未找到 Orca 的本机数据目录（Windows 的 %APPDATA%\\orca 或对应平台的 userData）",
        );
    };
    let root_text = root.to_string_lossy().into_owned();
    let cached = cached
        .filter(|state| state.root == root_text)
        .map(|state| &state.orca);
    scan_root(&root, cutoff, today, cached)
}

/// 由缓存里的账直接建视图（新鲜窗口内用：**不碰磁盘**）。
pub(crate) fn view_from_state(
    state: &super::ExternalSourceState,
    cutoff: &str,
    today: &str,
) -> ExternalToolUsage {
    build_view(Path::new(&state.root), &state.orca, cutoff, today)
}

/// 读 Orca 的 Codex 会话索引，供 ChatGPT 页签做归因排除。
///
/// 只解析 `sessions[].sessionId` 与两边合计，不建日账；由调用方按
/// `size + mtime` 缓存。schema 不匹配时拒绝，不猜字段。
pub(crate) struct CodexIndex {
    pub session_ids: BTreeSet<String>,
    pub sessions_total_tokens: u64,
    pub daily_total_tokens: u64,
}

pub(crate) fn read_codex_session_index(path: &Path) -> Result<CodexIndex, String> {
    let doc = read_doc(path, CODEX_SCHEMA)?;
    let Some(rows) = doc.daily_aggregates else {
        return Err("缺少 dailyAggregates 数组".to_string());
    };
    let session_ids = session_ids(&doc.sessions);
    let sessions_total_tokens = sessions_total_tokens(&doc.sessions);
    let daily_total_tokens = rows.iter().map(|row| row.total_tokens).sum();
    Ok(CodexIndex {
        session_ids,
        sessions_total_tokens,
        daily_total_tokens,
    })
}

/// 会话列表里可用的 `sessionId`（去重、小写归一，空串不算）。
///
/// Orca 的 Codex 账用 rollout 文件名里的 uuid；OpenCode 账是 `ses_…`。
/// 两边都收着，ChatGPT 归因只消费 Codex 那份。
fn session_ids(sessions: &[SessionRow]) -> BTreeSet<String> {
    sessions
        .iter()
        .filter_map(|session| session.session_id.as_deref())
        .filter(|id| !id.trim().is_empty())
        .map(|id| id.to_ascii_lowercase())
        .collect()
}

fn sessions_total_tokens(sessions: &[SessionRow]) -> u64 {
    sessions.iter().map(|session| session.total_tokens).sum()
}

/// 一份 Orca 账的类型：决定文件名、schema 与模型前缀。
#[derive(Clone, Copy)]
enum LedgerKind {
    OpenCode,
    Codex,
}

impl LedgerKind {
    fn file(self) -> &'static str {
        match self {
            Self::OpenCode => OPENCODE_USAGE_FILE,
            Self::Codex => CODEX_USAGE_FILE,
        }
    }

    fn schema(self) -> SchemaRange {
        match self {
            Self::OpenCode => OPENCODE_SCHEMA,
            Self::Codex => CODEX_SCHEMA,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::OpenCode => "OpenCode",
            Self::Codex => "Codex",
        }
    }

    /// Codex 账的模型没有 provider 前缀；统一补 `openai/`。
    fn provider_prefix(self) -> Option<&'static str> {
        match self {
            Self::OpenCode => None,
            Self::Codex => Some("openai"),
        }
    }

    /// 会话列表与日聚合对不上时的后果说明。OpenCode 不参与 ChatGPT 归因
    /// 排除，不能套用 Codex 的「部分旧会话无法按 sessionId 排除」。
    fn mismatch_consequence(self) -> &'static str {
        match self {
            Self::OpenCode => "；OpenCode 不参与 ChatGPT 归因排除。",
            Self::Codex => "；部分旧会话无法按 sessionId 排除。",
        }
    }
}

/// 扫一个 Orca userData 目录（测试可传临时目录，不碰真实数据）。
fn scan_root(root: &Path, cutoff: &str, today: &str, cached: Option<&State>) -> super::SourceScan {
    let opencode = scan_ledger(
        root,
        LedgerKind::OpenCode,
        cutoff,
        cached.map(|state| &state.opencode),
    );
    let codex = scan_ledger(
        root,
        LedgerKind::Codex,
        cutoff,
        cached.map(|state| &state.codex),
    );
    let state = State {
        opencode: opencode.state,
        codex: codex.state,
    };
    let view = build_view(root, &state, cutoff, today);
    super::SourceScan {
        view,
        state: wrap(root, state),
        // 任一份没读全就不许当新鲜缓存：空账被当成「已读过」会让那个来源
        // 的用量从此一直是 0。
        complete: opencode.complete && codex.complete,
    }
}

struct LedgerScan {
    state: Ledger,
    complete: bool,
}

/// 扫一份 Orca 账。命中 `size + mtime` 时**不解析文件**，提示从缓存里取。
fn scan_ledger(root: &Path, kind: LedgerKind, cutoff: &str, cached: Option<&Ledger>) -> LedgerScan {
    let path = root.join(kind.file());
    let meta = match fs::metadata(&path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return LedgerScan {
                state: Ledger {
                    note: Some(format!(
                        "未找到 Orca 的 {} 用量文件：{}（在 Orca 里打开一次用量页后才会生成）",
                        kind.label(),
                        path.display()
                    )),
                    ..Default::default()
                },
                complete: false,
            };
        }
        Err(error) => {
            return failed_ledger(
                kind,
                cached,
                0,
                0,
                &format!("读取 Orca 用量文件信息失败：{error}"),
            );
        }
    };
    let size = meta.len();
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|mtime| mtime.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);

    if let Some(cached) =
        cached.filter(|state| !state.stale && state.size == size && state.mtime_ms == mtime_ms)
    {
        return LedgerScan {
            state: cached.clone(),
            complete: true,
        };
    }

    match read_usage_file(&path, kind, cutoff) {
        Ok(parsed) => LedgerScan {
            state: Ledger {
                size,
                mtime_ms,
                days: parsed.days,
                projects: parsed.projects,
                note: parsed.note,
                stale: false,
                session_ids: parsed.session_ids,
                sessions_total_tokens: parsed.sessions_total_tokens,
                daily_total_tokens: parsed.daily_total_tokens,
            },
            complete: true,
        },
        Err(reason) => failed_ledger(kind, cached, size, mtime_ms, &reason),
    }
}

/// 读失败：保留上一份账（别让数字凭空少一块），标 `stale` 让下一轮重读。
fn failed_ledger(
    kind: LedgerKind,
    cached: Option<&Ledger>,
    size: u64,
    mtime_ms: u64,
    reason: &str,
) -> LedgerScan {
    let mut state = cached.cloned().unwrap_or_default();
    state.size = size;
    state.mtime_ms = mtime_ms;
    state.stale = true;
    let label = kind.label();
    state.note = Some(if state.has_usage() {
        format!("读取 Orca 的 {label} 用量失败（{reason}）；这里显示上一轮读到的账，下一轮会重试。")
    } else {
        format!("读取 Orca 的 {label} 用量失败（{reason}）；下一轮会重试。")
    });
    LedgerScan {
        state,
        complete: false,
    }
}

/// 目录 / 文件不存在时的占位视图（不把「没找到」缓存成「已读过」）。
fn unavailable(root: Option<&Path>, reason: &str) -> super::SourceScan {
    let source_path = root
        .map(|root| {
            format!(
                "{} + {}",
                root.join(OPENCODE_USAGE_FILE).display(),
                root.join(CODEX_USAGE_FILE).display()
            )
        })
        .unwrap_or_else(|| format!("{OPENCODE_USAGE_FILE} + {CODEX_USAGE_FILE}"));
    super::SourceScan {
        view: ExternalToolUsage {
            source: SOURCE_ID.to_string(),
            label: LABEL.to_string(),
            source_path,
            note: Some(reason.to_string()),
            ..Default::default()
        },
        state: root
            .map(|root| wrap(root, State::default()))
            .unwrap_or_default(),
        complete: false,
    }
}

fn wrap(root: &Path, orca: State) -> super::ExternalSourceState {
    super::ExternalSourceState {
        root: root.to_string_lossy().into_owned(),
        orca,
        ..Default::default()
    }
}

/// 解析后的账。
struct Parsed {
    days: ModelDays,
    projects: ProjectDays,
    /// 文件可读但 Orca 自己关了统计 / 上次扫描失败时，给用户的一句话。
    note: Option<String>,
    session_ids: BTreeSet<String>,
    sessions_total_tokens: u64,
    daily_total_tokens: u64,
}

fn read_usage_file(path: &Path, kind: LedgerKind, cutoff: &str) -> Result<Parsed, String> {
    let doc = read_doc(path, kind.schema())?;
    let Some(rows) = doc.daily_aggregates.clone() else {
        return Err("缺少 dailyAggregates 数组".to_string());
    };
    let (days, projects, daily_total_tokens) = aggregate_rows(rows, cutoff, kind.provider_prefix());
    let note = match doc.scan_state {
        Some(scan) if scan.enabled == Some(false) => Some(format!(
            "Orca 的 {} 用量统计当前已关闭；这里显示的是它上次留下的记录。",
            kind.label()
        )),
        Some(scan)
            if scan
                .last_scan_error
                .as_deref()
                .is_some_and(|e| !e.is_empty()) =>
        {
            Some(format!(
                "Orca 的 {} 用量上次扫描失败：{}；这里显示的是它上次成功留下的记录。",
                kind.label(),
                scan.last_scan_error.unwrap_or_default()
            ))
        }
        _ => None,
    };
    let session_ids = session_ids(&doc.sessions);
    let sessions_total_tokens = sessions_total_tokens(&doc.sessions);
    Ok(Parsed {
        days,
        projects,
        note,
        session_ids,
        sessions_total_tokens,
        daily_total_tokens,
    })
}

fn read_doc(path: &Path, schema: SchemaRange) -> Result<UsageDoc, String> {
    let bytes = fs::read(path).map_err(|error| format!("文件不可读：{error}"))?;
    let doc: UsageDoc =
        serde_json::from_slice(&bytes).map_err(|error| format!("JSON 解析失败：{error}"))?;
    if !schema.accepts(doc.schema_version) {
        return Err(format!(
            "schemaVersion {} 不受支持（本壳读取 {}）",
            doc.schema_version,
            schema.describe()
        ));
    }
    Ok(doc)
}

/// 把 Orca 的「日 × 模型 × 项目」聚合成模型维度和项目维度两本账。
///
/// `daily_total_tokens` 统计**所有**行（含窗口外），用于和 `sessions` 合计对账。
fn aggregate_rows(
    rows: Vec<DailyAggregate>,
    cutoff: &str,
    default_provider: Option<&str>,
) -> (ModelDays, ProjectDays, u64) {
    let mut days: ModelDays = BTreeMap::new();
    let mut projects: ProjectDays = BTreeMap::new();
    let mut daily_total_tokens = 0u64;
    for row in rows {
        // 总量取 Orca 自报的 `totalTokens`；缺失 / 0 时才退回
        // 「输入 + 输出 + 推理」。真实 v8 行满足这个恒等式；漏掉推理会让
        // 缺 `totalTokens` 的旧行少算一块。
        let tokens = if row.total_tokens > 0 {
            row.total_tokens
        } else {
            row.input_tokens
                .saturating_add(row.output_tokens)
                .saturating_add(row.reasoning_output_tokens)
        };
        daily_total_tokens = daily_total_tokens.saturating_add(tokens);
        let Some(day) = row.day.filter(|day| is_day(day) && day.as_str() >= cutoff) else {
            continue;
        };
        let raw_model = row
            .model
            .filter(|model| !model.trim().is_empty())
            .unwrap_or_else(|| "unknown".to_string());
        let model = match default_provider {
            Some(provider) if !raw_model.contains('/') => format!("{provider}/{raw_model}"),
            _ => raw_model,
        };
        let project_key = row
            .project_key
            .filter(|key| !key.trim().is_empty())
            .unwrap_or_else(|| "unscoped".to_string());
        let project_label = row
            .project_label
            .filter(|label| !label.trim().is_empty())
            .unwrap_or_else(|| project_key.clone());

        let usage = ExternalModelDay {
            requests: row.event_count,
            tokens,
            input: row.input_tokens,
            output: row.output_tokens,
            cache_read: row.cached_input_tokens,
            cache_write: row.cache_write_input_tokens,
            estimated_cost_usd: row.estimated_cost_usd,
        };
        if usage.requests == 0 && usage.tokens == 0 && usage.input == 0 && usage.output == 0 {
            continue;
        }

        days.entry(day.clone())
            .or_default()
            .entry(model)
            .or_default()
            .add(&usage);
        let project = projects
            .entry(day)
            .or_default()
            .entry(project_key)
            .or_insert_with(|| ProjectDay {
                label: project_label,
                usage: ExternalModelDay::default(),
            });
        project.usage.add(&usage);
    }
    (days, projects, daily_total_tokens)
}

/// 把「天 × 模型」和「天 × 项目」的账求和成一张外部来源卡。
fn build_view(root: &Path, state: &State, cutoff: &str, today: &str) -> ExternalToolUsage {
    let mut days = state.opencode.days.clone();
    for (day, models) in &state.codex.days {
        for (model, usage) in models {
            days.entry(day.clone())
                .or_default()
                .entry(model.clone())
                .or_default()
                .add(usage);
        }
    }
    let mut projects = state.opencode.projects.clone();
    for (day, per_project) in &state.codex.projects {
        for (key, project) in per_project {
            let entry = projects
                .entry(day.clone())
                .or_default()
                .entry(key.clone())
                .or_insert_with(|| ProjectDay {
                    label: project.label.clone(),
                    usage: ExternalModelDay::default(),
                });
            entry.usage.add(&project.usage);
        }
    }

    let source_path = format!(
        "{} + {}",
        root.join(OPENCODE_USAGE_FILE).display(),
        root.join(CODEX_USAGE_FILE).display()
    );
    let mut view = derive_view(LABEL, SOURCE_ID, &source_path, 0, &days, cutoff, today);
    view.projects = derive_projects(&projects, cutoff);

    let mut notes: Vec<String> = Vec::new();
    for (kind, ledger) in [
        (LedgerKind::OpenCode, &state.opencode),
        (LedgerKind::Codex, &state.codex),
    ] {
        if let Some(note) = ledger.note.clone() {
            if !note.is_empty() {
                notes.push(note);
            }
        }
        if ledger.has_unattributed_tokens() {
            notes.push(format!(
                "Orca 的 {} 会话列表与日聚合合计不一致（会话 {} / 日聚合 {} tokens）{}",
                kind.label(),
                ledger.sessions_total_tokens,
                ledger.daily_total_tokens,
                kind.mismatch_consequence()
            ));
        }
    }
    if !notes.is_empty() {
        view.note = Some(notes.join(" "));
    } else if view.tokens == 0 && view.requests == 0 {
        view.note = Some(
            "近 90 天内没有读到 Orca 的 OpenCode 或 Codex 用量记录（可能还没在 Orca 里用过这两个工具，或统计窗口内没有对话）"
                .to_string(),
        );
    }
    view
}

fn derive_projects(projects: &ProjectDays, cutoff: &str) -> Vec<ExternalProjectUsage> {
    let mut merged: BTreeMap<String, (String, ExternalModelDay)> = BTreeMap::new();
    for (day, per_project) in projects {
        if day.as_str() < cutoff {
            continue;
        }
        for (key, project) in per_project {
            let entry = merged
                .entry(key.clone())
                .or_insert_with(|| (project.label.clone(), ExternalModelDay::default()));
            entry.1.add(&project.usage);
        }
    }
    let mut out: Vec<ExternalProjectUsage> = merged
        .into_iter()
        .map(|(key, (label, usage))| ExternalProjectUsage {
            key,
            label,
            requests: usage.requests,
            tokens: usage.tokens,
            input: usage.input,
            output: usage.output,
            cache_read: usage.cache_read,
            cache_write: usage.cache_write,
            estimated_cost_usd: usage.estimated_cost_usd,
        })
        .collect();
    out.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.label.cmp(&b.label)));
    out
}

/// 真实日历日校验：不合法日期不参与聚合，免得污染窗口。
fn is_day(day: &str) -> bool {
    const DAY_FORMAT: &[time::format_description::FormatItem<'static>] =
        time::macros::format_description!("[year]-[month]-[day]");
    time::Date::parse(day, DAY_FORMAT).is_ok()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageDoc {
    schema_version: u32,
    #[serde(default)]
    daily_aggregates: Option<Vec<DailyAggregate>>,
    #[serde(default)]
    sessions: Vec<SessionRow>,
    #[serde(default)]
    scan_state: Option<ScanState>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ScanState {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    last_scan_error: Option<String>,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct SessionRow {
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    total_tokens: u64,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct DailyAggregate {
    #[serde(default)]
    day: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    project_key: Option<String>,
    #[serde(default)]
    project_label: Option<String>,
    #[serde(default)]
    event_count: u64,
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    cached_input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    reasoning_output_tokens: u64,
    #[serde(default)]
    total_tokens: u64,
    #[serde(default)]
    estimated_cost_usd: Option<f64>,
    #[serde(default)]
    cache_write_input_tokens: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 造一个临时目录（用完删掉）。**不碰用户真实数据目录**。
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "dsh-xlink-usage-orca-{tag}-{}-{:?}",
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

    fn write_json(path: &Path, value: &serde_json::Value) {
        fs::write(path, serde_json::to_vec(value).expect("测试夹具应可序列化"))
            .expect("用法文件应可写");
    }

    fn opencode_file(root: &Path) -> PathBuf {
        root.join(OPENCODE_USAGE_FILE)
    }

    fn codex_file(root: &Path) -> PathBuf {
        root.join(CODEX_USAGE_FILE)
    }

    fn opencode_fixture() -> serde_json::Value {
        serde_json::json!({
            "schemaVersion": 8,
            "worktreeFingerprint": "[]",
            "sessions": [{
                "sessionId": "ses_orca",
                "eventCount": 4,
                "totalInputTokens": 1520,
                "totalCachedInputTokens": 910,
                "totalOutputTokens": 82,
                "totalReasoningOutputTokens": 21,
                "totalTokens": 1623,
                "estimatedCostUsd": 0.12
            }],
            "dailyAggregates": [
                {
                    "day": "2026-12-05",
                    "model": "opencode-go/deepseek-v4.1-flash",
                    "projectKey": "worktree:alpha",
                    "projectLabel": "xlink-opencode",
                    "eventCount": 2,
                    "inputTokens": 1000,
                    "cachedInputTokens": 800,
                    "outputTokens": 50,
                    "reasoningOutputTokens": 20,
                    "totalTokens": 1070,
                    "estimatedCostUsd": 0.12,
                    "cacheWriteInputTokens": 10
                },
                {
                    "day": "2026-12-05",
                    "model": "opencode-go/deepseek-v4.1-flash",
                    "projectKey": "worktree:beta",
                    "projectLabel": "~",
                    "eventCount": 1,
                    "inputTokens": 500,
                    "cachedInputTokens": 100,
                    "outputTokens": 30,
                    "reasoningOutputTokens": 0,
                    "totalTokens": 530,
                    "estimatedCostUsd": null,
                    "cacheWriteInputTokens": 0
                },
                {
                    "day": "2026-10-20",
                    "model": "opencode/seaglass-alpha-free",
                    "projectKey": "worktree:alpha",
                    "projectLabel": "xlink-opencode",
                    "eventCount": 1,
                    "inputTokens": 20,
                    "cachedInputTokens": 10,
                    "outputTokens": 2,
                    "reasoningOutputTokens": 1,
                    "totalTokens": 23,
                    "estimatedCostUsd": null,
                    "cacheWriteInputTokens": 0
                }
            ],
            "scanState": {
                "enabled": true,
                "lastScanStartedAt": 1796459906968u64,
                "lastScanCompletedAt": 1796459907870u64,
                "lastScanError": null
            }
        })
    }

    const CODEX_SESSION_ID: &str = "01a24429-109e-7900-8d57-b5b34c6ce2d9";

    /// 本机 2026-12-06 实测到的 Orca v7 形状：会话行带 `primary*` /
    /// `locationBreakdown`，日聚合行带 `repoId` / `worktreeId`，顶层没有
    /// `processedDatabases`。字段值已脱敏。
    fn opencode_v7_fixture() -> serde_json::Value {
        serde_json::json!({
            "schemaVersion": 7,
            "worktreeFingerprint": "[]",
            "sessions": [{
                "sessionId": "ses_v7_sample",
                "firstTimestamp": "2026-12-04T09:00:00.000Z",
                "lastTimestamp": "2026-12-05T12:00:00.000Z",
                "primaryModel": "opencode-go/deepseek-v4.1-flash",
                "hasMixedModels": false,
                "primaryProjectLabel": "xlink-opencode-v7",
                "hasMixedLocations": false,
                "primaryWorktreeId": "worktree-v7",
                "primaryRepoId": "repo-v7",
                "eventCount": 2,
                "totalInputTokens": 1000,
                "totalCachedInputTokens": 800,
                "totalOutputTokens": 50,
                "totalReasoningOutputTokens": 20,
                "totalTokens": 1070,
                "estimatedCostUsd": 0.12,
                "cacheWriteInputTokens": 10,
                "locationBreakdown": [],
                "modelBreakdown": [],
                "locationModelBreakdown": []
            }],
            "dailyAggregates": [{
                "day": "2026-12-05",
                "model": "opencode-go/deepseek-v4.1-flash",
                "projectKey": "worktree:v7-alpha",
                "projectLabel": "xlink-opencode-v7",
                "repoId": "repo-v7",
                "worktreeId": "worktree-v7",
                "eventCount": 2,
                "inputTokens": 1000,
                "cachedInputTokens": 800,
                "outputTokens": 50,
                "reasoningOutputTokens": 20,
                "totalTokens": 1070,
                "estimatedCostUsd": 0.12,
                "cacheWriteInputTokens": 10
            }],
            "scanState": {
                "enabled": true,
                "lastScanStartedAt": 1796459906968u64,
                "lastScanCompletedAt": 1796459907870u64,
                "lastScanError": null
            }
        })
    }

    fn codex_fixture() -> serde_json::Value {
        serde_json::json!({
            "schemaVersion": 7,
            "worktreeFingerprint": "[]",
            "sessions": [{
                "sessionId": CODEX_SESSION_ID,
                "eventCount": 2,
                "totalInputTokens": 66847,
                "totalCachedInputTokens": 42112,
                "totalOutputTokens": 660,
                "totalReasoningOutputTokens": 575,
                "totalTokens": 67507
            }],
            "dailyAggregates": [{
                "day": "2026-12-05",
                "model": "gpt-6.2-sol",
                "projectKey": "worktree:codex",
                "projectLabel": "xlink-codex",
                "eventCount": 2,
                "inputTokens": 66847,
                "cachedInputTokens": 42112,
                "outputTokens": 660,
                "reasoningOutputTokens": 575,
                "totalTokens": 67507
            }],
            "scanState": {
                "enabled": true,
                "lastScanStartedAt": 1796459906937u64,
                "lastScanCompletedAt": 1796459909625u64,
                "lastScanError": null
            }
        })
    }

    fn write_opencode_only(root: &Path) {
        write_json(&opencode_file(root), &opencode_fixture());
    }

    fn write_both(root: &Path) {
        write_opencode_only(root);
        write_json(&codex_file(root), &codex_fixture());
    }

    const CUTOFF: &str = "2026-11-01";
    const TODAY: &str = "2026-12-05";

    #[test]
    fn opencode_fixture_maps_model_project_and_reported_cost() {
        let dir = TempDir::new("fixture");
        write_opencode_only(dir.path());

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None);
        let view = &scanned.view;

        assert_eq!(view.source, "orca");
        assert_eq!(view.label, "Orca");
        assert_eq!(
            view.tracked_files, 0,
            "Orca 是聚合 JSON，没有逐会话文件概念"
        );
        assert!(view.source_path.contains(OPENCODE_USAGE_FILE));
        assert_eq!(view.tokens, 1600, "总量取 Orca 自报的 totalTokens");
        assert_eq!(view.requests, 3);
        assert_eq!(view.input, 1500);
        assert_eq!(view.output, 80);
        assert_eq!(view.cache_read, 900);
        assert_eq!(view.cache_write, 10);
        assert_eq!(view.active_days, 1);
        assert_eq!(view.days.len(), 35, "窗口内每天都补零");
        assert_eq!(view.days.last().map(|day| day.date.as_str()), Some(TODAY));

        let model = view
            .models
            .iter()
            .find(|m| m.key.contains("deepseek"))
            .unwrap();
        assert_eq!(model.provider, "opencode-go");
        assert_eq!(model.model, "deepseek-v4.1-flash");
        assert_eq!(model.tokens, 1600);
        assert_eq!(model.requests, 3);
        assert_eq!(
            model.estimated_cost_usd,
            Some(0.12),
            "只累加来源报过的费用，不估算"
        );

        assert_eq!(view.projects.len(), 2);
        let alpha = view
            .projects
            .iter()
            .find(|p| p.label == "xlink-opencode")
            .unwrap();
        assert_eq!(alpha.key, "worktree:alpha");
        assert_eq!(alpha.tokens, 1070);
        assert_eq!(alpha.estimated_cost_usd, Some(0.12));
        let beta = view.projects.iter().find(|p| p.label == "~").unwrap();
        assert_eq!(beta.tokens, 530);
        assert_eq!(
            beta.estimated_cost_usd, None,
            "来源报 null 就保持 null，不补 0 也不估算"
        );
        assert!(
            !scanned.complete,
            "Codex 账缺失时整源未读全，但 OpenCode 账仍然要展示"
        );
    }

    #[test]
    fn opencode_schema_v7_is_supported_and_maps_like_v8() {
        let dir = TempDir::new("schema-v7");
        write_json(&opencode_file(dir.path()), &opencode_v7_fixture());

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None);
        assert!(
            !scanned.state.orca.opencode.days.is_empty(),
            "v7 的 OpenCode 账必须被接受"
        );
        assert_eq!(scanned.state.orca.opencode.daily_total_tokens, 1070);
        let view = &scanned.view;
        assert_eq!(view.tokens, 1070);
        assert_eq!(view.requests, 2);
        assert_eq!(view.input, 1000);
        assert_eq!(view.output, 50);
        assert_eq!(view.cache_read, 800);
        assert_eq!(view.cache_write, 10);

        let model = view
            .models
            .iter()
            .find(|m| m.key == "opencode-go/deepseek-v4.1-flash")
            .expect("v7 的模型键要按 v8 同一套规则拆分");
        assert_eq!(model.provider, "opencode-go");
        assert_eq!(model.tokens, 1070);
        assert_eq!(model.estimated_cost_usd, Some(0.12));

        let project = view
            .projects
            .iter()
            .find(|p| p.key == "worktree:v7-alpha")
            .expect("v7 的项目账要展示");
        assert_eq!(project.label, "xlink-opencode-v7");
        assert_eq!(project.tokens, 1070);

        let note = view.note.as_deref().unwrap_or_default();
        assert!(!note.contains("不受支持"), "{note}");
        assert!(
            !scanned.state.orca.opencode.has_unattributed_tokens(),
            "v7 样本的会话合计与日聚合一致"
        );
    }

    #[test]
    fn opencode_schema_v7_missing_fields_fall_back_explicitly() {
        let dir = TempDir::new("schema-v7-sparse");
        write_json(
            &opencode_file(dir.path()),
            &serde_json::json!({
                "schemaVersion": 7,
                "sessions": [{ "sessionId": "ses_v7_sparse", "totalTokens": 125 }],
                "dailyAggregates": [{
                    "day": "2026-12-05",
                    "eventCount": 1,
                    "inputTokens": 100,
                    "outputTokens": 20,
                    "reasoningOutputTokens": 5
                }]
            }),
        );

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None);
        let view = &scanned.view;
        assert_eq!(
            view.tokens, 125,
            "缺 totalTokens 时按输入 + 输出 + 推理兜底，不是 0"
        );
        assert_eq!(view.requests, 1);
        assert_eq!(view.cache_write, 0, "来源没报缓存写就按 0，不估算");

        let model = view
            .models
            .iter()
            .find(|m| m.key == "unknown")
            .expect("缺 model 时归到 unknown，不能丢掉这条账");
        assert_eq!(model.estimated_cost_usd, None, "没报费用就保持空");
        let project = view
            .projects
            .iter()
            .find(|p| p.key == "unscoped")
            .expect("缺 projectKey 时归到 unscoped");
        assert_eq!(project.label, "unscoped", "缺 projectLabel 时退回 key");
        assert_eq!(project.estimated_cost_usd, None);
        assert!(!view
            .note
            .as_deref()
            .unwrap_or_default()
            .contains("不受支持"));
    }

    #[test]
    fn merges_opencode_and_orca_launched_codex_ledgers() {
        let dir = TempDir::new("both");
        write_both(dir.path());

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None);
        let view = &scanned.view;
        assert!(scanned.complete);
        assert_eq!(view.tokens, 1600 + 67507, "两个入口的账合并到 Orca 页签");
        assert_eq!(view.requests, 3 + 2);
        assert_eq!(view.models.len(), 2);
        let codex_model = view
            .models
            .iter()
            .find(|m| m.model == "gpt-6.2-sol")
            .expect("Orca 启动的 Codex 模型必须出现");
        assert_eq!(codex_model.provider, "openai", "Codex 账补 openai/ 前缀");
        assert_eq!(codex_model.tokens, 67507);
        assert!(view.models.iter().any(|m| m.provider == "opencode-go"));
        let codex_project = view
            .projects
            .iter()
            .find(|p| p.label == "xlink-codex")
            .expect("Codex 项目也要合并");
        assert_eq!(codex_project.tokens, 67507);
        assert_eq!(scanned.state.orca.codex.session_ids.len(), 1);
        assert!(
            scanned
                .state
                .orca
                .codex
                .session_ids
                .contains(CODEX_SESSION_ID),
            "Codex 会话 id 要留给 ChatGPT 归因排除"
        );
    }

    #[test]
    fn daily_aggregates_are_summed_per_model_and_kept_separate_per_project() {
        let dir = TempDir::new("daily");
        write_opencode_only(dir.path());

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None);
        let day = scanned
            .view
            .days
            .iter()
            .find(|day| day.date == "2026-12-05")
            .unwrap();
        assert_eq!(day.tokens, 1600);
        assert_eq!(day.requests, 3);
        assert_eq!(
            day.models.get("opencode-go/deepseek-v4.1-flash"),
            Some(&1600),
            "同一天同模型的两个项目要合并到模型账"
        );
        assert!(
            scanned.view.days.iter().all(|day| day.date != "2026-10-20"),
            "窗口外的日不进入序列"
        );
    }

    #[test]
    fn missing_files_are_reported_and_not_cached_as_fresh() {
        let dir = TempDir::new("missing");
        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None);
        assert!(!scanned.complete, "没读到文件时不许当新鲜缓存");
        assert_eq!(scanned.view.tokens, 0);
        let note = scanned.view.note.as_deref().unwrap_or_default();
        assert!(note.contains("未找到 Orca 的 OpenCode 用量文件"), "{note}");
        assert!(note.contains("未找到 Orca 的 Codex 用量文件"), "{note}");
    }

    #[test]
    fn one_missing_ledger_does_not_hide_the_other() {
        let dir = TempDir::new("one-missing");
        write_opencode_only(dir.path());
        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None);
        assert_eq!(
            scanned.view.tokens, 1600,
            "Codex 文件缺失不影响 OpenCode 账"
        );
        assert!(!scanned.complete, "缺一份账时整源还没读全");
        assert!(scanned
            .view
            .note
            .as_deref()
            .unwrap_or_default()
            .contains("未找到 Orca 的 Codex 用量文件"));
    }

    #[test]
    fn corrupt_opencode_file_keeps_the_previous_ledger_and_retries_next_round() {
        let dir = TempDir::new("corrupt");
        let path = opencode_file(dir.path());
        write_both(dir.path());
        let first = scan_root(dir.path(), CUTOFF, TODAY, None);
        assert_eq!(first.view.tokens, 1600 + 67507);
        assert!(first.complete);

        fs::write(&path, b"{ not json").expect("写坏文件应成功");
        let second = scan_root(dir.path(), CUTOFF, TODAY, Some(&first.state.orca));
        assert!(!second.complete, "读失败后下一轮必须重试");
        assert!(second.state.orca.opencode.stale, "读失败的账要标 stale");
        assert_eq!(
            second.state.orca.opencode.days, first.state.orca.opencode.days,
            "读失败不能把上一份账抹成 0"
        );
        assert_eq!(
            second.view.tokens, first.view.tokens,
            "另一份 Codex 账也要保留"
        );
        assert!(second
            .view
            .note
            .as_deref()
            .unwrap_or_default()
            .contains("上一轮"));

        write_both(dir.path());
        let third = scan_root(dir.path(), CUTOFF, TODAY, Some(&second.state.orca));
        assert!(third.complete);
        assert!(!third.state.orca.opencode.stale);
        assert_eq!(third.view.tokens, 1600 + 67507);
    }

    #[test]
    fn unchanged_file_reuses_cached_ledger_without_rereading() {
        let dir = TempDir::new("cache");
        let path = opencode_file(dir.path());
        write_both(dir.path());
        let first = scan_root(dir.path(), CUTOFF, TODAY, None);
        let meta = fs::metadata(&path).unwrap();
        let mtime = meta.modified().unwrap();

        // 改成同样长度的垃圾内容，再把 mtime 拨回去：大小 + mtime 都没变，
        // 复用路径就**不该**再去解析这份内容（解析必失败）。
        let original_len = fs::read(&path).unwrap().len();
        fs::write(&path, vec![b'x'; original_len]).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(mtime)
            .unwrap();

        let second = scan_root(dir.path(), CUTOFF, TODAY, Some(&first.state.orca));
        assert!(second.complete);
        assert_eq!(second.view.tokens, first.view.tokens);
        assert_eq!(second.view.models.len(), first.view.models.len());
    }

    #[test]
    fn unsupported_schema_is_not_misread_as_zero() {
        for version in [6, 9] {
            let dir = TempDir::new(&format!("schema-{version}"));
            let mut value = opencode_fixture();
            value["schemaVersion"] = serde_json::json!(version);
            write_json(&opencode_file(dir.path()), &value);

            let scanned = scan_root(dir.path(), CUTOFF, TODAY, None);
            assert!(!scanned.complete, "v{version} 不在 7–8 内，不能当读全");
            assert_eq!(scanned.view.tokens, 0, "未知版本不能当 0 账解析");
            let note = scanned.view.note.as_deref().unwrap_or_default();
            assert!(note.contains(&format!("schemaVersion {version}")), "{note}");
            assert!(note.contains("不受支持"), "{note}");
            assert!(
                note.contains("本壳读取 7–8"),
                "报错要说清本壳接受的区间：{note}"
            );
        }
    }

    #[test]
    fn orca_source_reads_both_ledgers() {
        let dir = TempDir::new("both-ledgers");
        write_both(dir.path());

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None);
        assert_eq!(scanned.view.tokens, 1600 + 67507);
        assert!(scanned.view.models.iter().any(|m| m.key.contains("gpt")));
        assert!(scanned
            .view
            .source_path
            .contains("orca-opencode-usage.json"));
        assert!(scanned.view.source_path.contains("orca-codex-usage.json"));
    }

    #[test]
    fn disabled_source_note_survives_cache_hits() {
        let dir = TempDir::new("scan-disabled");
        let mut value = opencode_fixture();
        value["scanState"]["enabled"] = serde_json::json!(false);
        write_json(&opencode_file(dir.path()), &value);
        write_json(&codex_file(dir.path()), &codex_fixture());

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None);
        assert!(scanned.complete);
        assert_eq!(scanned.view.tokens, 1600 + 67507);
        let note = scanned.view.note.clone().unwrap_or_default();
        assert!(note.contains("已关闭"), "{note}");
        assert_eq!(
            scanned.state.orca.opencode.note.as_deref(),
            Some(note.as_str()),
            "提示必须随缓存保存，否则新鲜度 / size+mtime 命中时会丢"
        );

        // size + mtime 命中：不重读文件，提示仍要在。
        let cached = scan_root(dir.path(), CUTOFF, TODAY, Some(&scanned.state.orca));
        assert!(cached.complete);
        assert!(cached
            .view
            .note
            .as_deref()
            .unwrap_or_default()
            .contains("已关闭"));

        // 90 秒新鲜度命中：同样只从缓存建视图。
        let state = wrap(dir.path(), scanned.state.orca.clone());
        let fresh = view_from_state(&state, CUTOFF, TODAY);
        assert!(fresh.note.as_deref().unwrap_or_default().contains("已关闭"));
    }

    #[test]
    fn scan_error_note_survives_cache_hits() {
        let dir = TempDir::new("scan-error");
        let mut value = opencode_fixture();
        value["scanState"]["lastScanError"] = serde_json::json!("permission denied");
        write_json(&opencode_file(dir.path()), &value);
        write_json(&codex_file(dir.path()), &codex_fixture());

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None);
        assert!(scanned.complete);
        let note = scanned.view.note.clone().unwrap_or_default();
        assert!(note.contains("上次扫描失败"), "{note}");
        assert!(note.contains("permission denied"), "{note}");

        let cached = scan_root(dir.path(), CUTOFF, TODAY, Some(&scanned.state.orca));
        assert!(cached
            .view
            .note
            .as_deref()
            .unwrap_or_default()
            .contains("permission denied"));
    }

    #[test]
    fn missing_total_tokens_falls_back_to_input_output_and_reasoning() {
        let dir = TempDir::new("total-fallback");
        write_json(
            &opencode_file(dir.path()),
            &serde_json::json!({
                "schemaVersion": 8,
                "dailyAggregates": [{
                    "day": "2026-12-05",
                    "model": "opencode-go/deepseek-v4.1-flash",
                    "projectKey": "worktree:alpha",
                    "projectLabel": "xlink-opencode",
                    "eventCount": 1,
                    "inputTokens": 100,
                    "cachedInputTokens": 60,
                    "outputTokens": 20,
                    "reasoningOutputTokens": 5,
                    "totalTokens": 0,
                    "cacheWriteInputTokens": 0
                }]
            }),
        );

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None);
        assert_eq!(
            scanned.view.tokens, 125,
            "缺 totalTokens 时兜底必须包含推理 token"
        );
    }

    #[test]
    fn codex_session_index_returns_ids_and_totals() {
        let dir = TempDir::new("index");
        write_json(&codex_file(dir.path()), &codex_fixture());

        let index = read_codex_session_index(&codex_file(dir.path())).expect("索引应可读");
        assert_eq!(index.session_ids.len(), 1);
        assert!(index.session_ids.contains(CODEX_SESSION_ID));
        assert_eq!(index.sessions_total_tokens, 67507);
        assert_eq!(index.daily_total_tokens, 67507);
    }

    #[test]
    fn codex_ledger_mismatch_is_explained_not_hidden() {
        let dir = TempDir::new("mismatch");
        let mut value = codex_fixture();
        value["dailyAggregates"][0]["totalTokens"] = serde_json::json!(70000);
        write_opencode_only(dir.path());
        write_json(&codex_file(dir.path()), &value);

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None);
        let note = scanned.view.note.as_deref().unwrap_or_default();
        assert!(
            note.contains("Orca 的 Codex 会话列表与日聚合合计不一致"),
            "{note}"
        );
        assert!(
            note.contains("部分旧会话无法按 sessionId 排除"),
            "Codex 差额要说明排除缺口：{note}"
        );
        assert!(scanned.state.orca.codex.has_unattributed_tokens());
    }

    #[test]
    fn empty_session_list_with_daily_aggregates_is_still_unattributed() {
        let dir = TempDir::new("sessions-empty");
        let mut value = codex_fixture();
        value["sessions"] = serde_json::json!([]);
        write_opencode_only(dir.path());
        write_json(&codex_file(dir.path()), &value);

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None);
        assert!(
            scanned.state.orca.codex.has_unattributed_tokens(),
            "sessions 为空而日聚合非空也必须判定为不一致"
        );
        assert!(scanned
            .view
            .note
            .as_deref()
            .unwrap_or_default()
            .contains("Orca 的 Codex 会话列表与日聚合合计不一致"));
    }

    #[test]
    fn opencode_mismatch_names_opencode_not_codex() {
        let dir = TempDir::new("opencode-mismatch");
        let mut value = opencode_fixture();
        value["dailyAggregates"][0]["totalTokens"] = serde_json::json!(1200);
        write_json(&opencode_file(dir.path()), &value);
        write_json(&codex_file(dir.path()), &codex_fixture());

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None);
        let note = scanned.view.note.as_deref().unwrap_or_default();
        assert!(
            note.contains("Orca 的 OpenCode 会话列表与日聚合合计不一致"),
            "{note}"
        );
        assert!(
            note.contains("OpenCode 不参与 ChatGPT 归因排除"),
            "OpenCode 差额要写清它不参与归因排除：{note}"
        );
        assert!(
            !note.contains("sessionId"),
            "OpenCode 不参与 sessionId 排除，不能出现这句：{note}"
        );
        assert!(
            !note.contains("Orca 的 Codex 会话列表与日聚合合计不一致"),
            "Codex 账本身一致，不能把 OpenCode 的差额写成 Codex：{note}"
        );
    }

    #[test]
    fn day_strings_must_be_real_calendar_days() {
        assert!(is_day("2026-12-05"));
        assert!(!is_day("2026-13-05"));
        assert!(!is_day("2026-1-05"));
        assert!(!is_day("garbage"));
        assert!(!is_day("2026/12/05"));
    }
}
