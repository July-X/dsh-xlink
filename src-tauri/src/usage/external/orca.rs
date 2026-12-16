//! Orca 的 OpenCode 用量账 + Orca 启动的 Codex 会话归因。
//!
//! Orca 在 userData 目录维护多份 agent 用量缓存；本模块只读取它自己聚合的
//! `orca-opencode-usage.json`（schemaVersion 7 / 8）。Orca 的 `orca-codex-usage.json`
//! 实际收录本机所有 Codex 会话（Codex Desktop / codex-tui 也在其中），不是「Orca
//! 启动」清单；Orca 页签的 Codex 部分由 `super::codex` 从会话文件按
//! `session_meta.payload.originator == "orca_desktop"` 拆分，不再读这份聚合账。
//!
//! ## 口径
//!
//! - Orca 的 `inputTokens` 包含缓存读与缓存写（它的 `cachedInputTokens` 是
//!   输入的一部分）；总量取 Orca 自己报的 `totalTokens`，不拿分量重算。
//! - `eventCount` 是一次模型调用；Orca 已按 session 认领去重，本模块不再二次去重。
//! - 项目名用 Orca 的 `projectLabel`，模型键用 Orca 的 `model`；OpenCode 模型
//!   已经带 provider/ 前缀。Orca 启动的 Codex 会话模型键沿用 `codex.rs` 的
//!   `provider/model`（来自会话自身的 `session_meta.model_provider`）。
//! - `estimatedCostUsd` 原样保留：来源没报就是 `None`，不自己估算。
//!
//! ## 增量策略
//!
//! 这份 JSON 整体重写，按大小 + mtime 复用上一份账；变了就整份重读并替换。
//! 读失败保留上一次的账并标 `stale`，下一轮强制重读。

use std::collections::BTreeMap;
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

/// 界面名。
const LABEL: &str = "Orca";

/// Orca userData 目录下的 OpenCode 用量文件。
pub const OPENCODE_USAGE_FILE: &str = "orca-opencode-usage.json";

/// Orca 的 Codex 聚合账文件名：只用于覆盖探测 Orca 是否生成过用量数据，
/// 不作为用量或归因来源（它包含本机所有 Codex 会话）。
pub const CODEX_USAGE_FILE: &str = "orca-codex-usage.json";

/// 本壳能读的 OpenCode `schemaVersion` 区间（含端点）。
pub const OPENCODE_SCHEMA_VERSION_MIN: u32 = 7;
pub const OPENCODE_SCHEMA_VERSION_MAX: u32 = 8;

/// 一份 Orca 账的增量状态。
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
    /// 日期 → 项目键 → 该日该项目的账。
    #[serde(default)]
    pub projects: ProjectDays,
    /// 文件可读、但 Orca 自己关了统计 / 上次扫描失败时留给用户的话。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// 上一次读取没成功：下一轮必须重读。
    #[serde(default)]
    pub stale: bool,
}

impl Ledger {
    fn has_usage(&self) -> bool {
        !self.days.is_empty() || !self.projects.is_empty()
    }
}

/// Orca 来源的增量账（存在 [`super::ExternalSourceState::orca`]）。
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct State {
    /// OpenCode 账。
    #[serde(default)]
    pub opencode: Ledger,
}

impl State {
    /// 空状态不落盘（来源状态里不该多出一个空对象）。只有 note 的状态不算空。
    pub fn is_empty(&self) -> bool {
        self.opencode == Ledger::default()
    }
}

/// 一个项目在一天里的账。
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct ProjectDay {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub usage: ExternalModelDay,
}

/// Orca userData 目录：Windows `%APPDATA%\orca`，macOS
/// `~/Library/Application Support/orca`，Linux `$XDG_CONFIG_HOME/orca`。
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

/// 扫 Orca 的 OpenCode 账，并与 Codex 会话账里的 `orca_desktop` 会话合并。
pub(crate) fn scan(
    cutoff: &str,
    today: &str,
    cached: Option<&super::ExternalSourceState>,
    codex_state: Option<&super::ExternalSourceState>,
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
    scan_root(&root, cutoff, today, cached, codex_state)
}

/// 由缓存里的账直接建视图（新鲜窗口内用：不碰磁盘）。
pub(crate) fn view_from_state(
    state: &super::ExternalSourceState,
    cutoff: &str,
    today: &str,
    codex_state: Option<&super::ExternalSourceState>,
) -> ExternalToolUsage {
    build_view(
        Path::new(&state.root),
        &state.orca,
        cutoff,
        today,
        codex_state,
    )
}

/// 扫一个 Orca userData 目录（测试可传临时目录，不碰真实数据）。
fn scan_root(
    root: &Path,
    cutoff: &str,
    today: &str,
    cached: Option<&State>,
    codex_state: Option<&super::ExternalSourceState>,
) -> super::SourceScan {
    let opencode = scan_ledger(root, cutoff, cached.map(|state| &state.opencode));
    let state = State {
        opencode: opencode.state,
    };
    let view = build_view(root, &state, cutoff, today, codex_state);
    super::SourceScan {
        view,
        state: wrap(root, state),
        complete: opencode.complete,
    }
}

struct LedgerScan {
    state: Ledger,
    complete: bool,
}

/// 扫 OpenCode 账。命中 `size + mtime` 时不解析文件，提示从缓存里取。
fn scan_ledger(root: &Path, cutoff: &str, cached: Option<&Ledger>) -> LedgerScan {
    let path = root.join(OPENCODE_USAGE_FILE);
    let meta = match fs::metadata(&path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return LedgerScan {
                state: Ledger {
                    note: Some(format!(
                        "未找到 Orca 的 OpenCode 用量文件：{}（在 Orca 里打开一次用量页后才会生成）",
                        path.display()
                    )),
                    ..Default::default()
                },
                complete: false,
            };
        }
        Err(error) => {
            return failed_ledger(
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

    match read_usage_file(&path, cutoff) {
        Ok(parsed) => LedgerScan {
            state: Ledger {
                size,
                mtime_ms,
                days: parsed.days,
                projects: parsed.projects,
                note: parsed.note,
                stale: false,
            },
            complete: true,
        },
        Err(reason) => failed_ledger(cached, size, mtime_ms, &reason),
    }
}

/// 读失败：保留上一份账，标 `stale` 让下一轮重读。
fn failed_ledger(cached: Option<&Ledger>, size: u64, mtime_ms: u64, reason: &str) -> LedgerScan {
    let mut state = cached.cloned().unwrap_or_default();
    state.size = size;
    state.mtime_ms = mtime_ms;
    state.stale = true;
    state.note = Some(if state.has_usage() {
        format!(
            "读取 Orca 的 OpenCode 用量失败（{reason}）；这里显示上一轮读到的账，下一轮会重试。"
        )
    } else {
        format!("读取 Orca 的 OpenCode 用量失败（{reason}）；下一轮会重试。")
    });
    LedgerScan {
        state,
        complete: false,
    }
}

fn unavailable(root: Option<&Path>, reason: &str) -> super::SourceScan {
    let source_path = root
        .map(|root| root.join(OPENCODE_USAGE_FILE).display().to_string())
        .unwrap_or_else(|| OPENCODE_USAGE_FILE.to_string());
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

struct Parsed {
    days: ModelDays,
    projects: ProjectDays,
    note: Option<String>,
}

fn read_usage_file(path: &Path, cutoff: &str) -> Result<Parsed, String> {
    let doc = read_doc(path)?;
    let Some(rows) = doc.daily_aggregates else {
        return Err("缺少 dailyAggregates 数组".to_string());
    };
    let (days, projects) = aggregate_rows(rows, cutoff);
    let note = match doc.scan_state {
        Some(scan) if scan.enabled == Some(false) => {
            Some("Orca 的 OpenCode 用量统计当前已关闭；这里显示的是它上次留下的记录。".to_string())
        }
        Some(scan)
            if scan
                .last_scan_error
                .as_deref()
                .is_some_and(|e| !e.is_empty()) =>
        {
            Some(format!(
                "Orca 的 OpenCode 用量上次扫描失败：{}；这里显示的是它上次成功留下的记录。",
                scan.last_scan_error.unwrap_or_default()
            ))
        }
        _ => None,
    };
    Ok(Parsed {
        days,
        projects,
        note,
    })
}

fn read_doc(path: &Path) -> Result<UsageDoc, String> {
    let bytes = fs::read(path).map_err(|error| format!("文件不可读：{error}"))?;
    let doc: UsageDoc =
        serde_json::from_slice(&bytes).map_err(|error| format!("JSON 解析失败：{error}"))?;
    if !(OPENCODE_SCHEMA_VERSION_MIN..=OPENCODE_SCHEMA_VERSION_MAX).contains(&doc.schema_version) {
        return Err(format!(
            "schemaVersion {} 不受支持（本壳读取 {}–{}）",
            doc.schema_version, OPENCODE_SCHEMA_VERSION_MIN, OPENCODE_SCHEMA_VERSION_MAX
        ));
    }
    Ok(doc)
}

/// 把 Orca 的「日 × 模型 × 项目」聚合成模型维度和项目维度两本账。
fn aggregate_rows(rows: Vec<DailyAggregate>, cutoff: &str) -> (ModelDays, ProjectDays) {
    let mut days: ModelDays = BTreeMap::new();
    let mut projects: ProjectDays = BTreeMap::new();
    for row in rows {
        let tokens = if row.total_tokens > 0 {
            row.total_tokens
        } else {
            row.input_tokens
                .saturating_add(row.output_tokens)
                .saturating_add(row.reasoning_output_tokens)
        };
        let Some(day) = row.day.filter(|day| is_day(day) && day.as_str() >= cutoff) else {
            continue;
        };
        let model = row
            .model
            .filter(|model| !model.trim().is_empty())
            .unwrap_or_else(|| "unknown".to_string());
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
    (days, projects)
}

/// 把 OpenCode 账与 Codex 账里 Orca 启动的会话求和成一张来源卡。
fn build_view(
    root: &Path,
    state: &State,
    cutoff: &str,
    today: &str,
    codex_state: Option<&super::ExternalSourceState>,
) -> ExternalToolUsage {
    let mut days = state.opencode.days.clone();
    if let Some(codex_state) = codex_state {
        for (day, models) in super::codex::orca_launched_days(codex_state, cutoff) {
            for (model, usage) in models {
                days.entry(day.clone())
                    .or_default()
                    .entry(model)
                    .or_default()
                    .add(&usage);
            }
        }
    }
    let source_path = format!(
        "{} + Codex 会话（originator=orca_desktop）",
        root.join(OPENCODE_USAGE_FILE).display()
    );
    let mut view = derive_view(LABEL, SOURCE_ID, &source_path, 0, &days, cutoff, today);
    view.projects = derive_projects(&state.opencode.projects, cutoff);

    let mut notes: Vec<String> = Vec::new();
    if let Some(note) = state.opencode.note.clone() {
        if !note.is_empty() {
            notes.push(note);
        }
    }
    if !notes.is_empty() {
        view.note = Some(notes.join(" "));
    } else if view.tokens == 0 && view.requests == 0 {
        view.note = Some(
            "近 90 天内没有读到 Orca 的 OpenCode 或 Orca 启动的 Codex 用量记录（可能还没用过这两个工具，或统计窗口内没有对话）"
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

    fn write_opencode_only(root: &Path) {
        write_json(&opencode_file(root), &opencode_fixture());
    }

    fn codex_state_with(entries: &[(&str, bool, u64)]) -> super::super::ExternalSourceState {
        let mut files = BTreeMap::new();
        for (key, orca_launched, tokens) in entries {
            let days = BTreeMap::from([(
                "2026-12-05".to_string(),
                BTreeMap::from([(
                    "custom/gpt-6.2-sol".to_string(),
                    ExternalModelDay {
                        requests: 1,
                        tokens: *tokens,
                        ..Default::default()
                    },
                )]),
            )]);
            files.insert(
                (*key).to_string(),
                super::super::ExternalFileEntry {
                    days,
                    orca_launched: *orca_launched,
                    ..Default::default()
                },
            );
        }
        super::super::ExternalSourceState {
            root: "/tmp/codex".to_string(),
            files,
            ..Default::default()
        }
    }

    const CUTOFF: &str = "2026-11-01";
    const TODAY: &str = "2026-12-05";

    #[test]
    fn opencode_fixture_maps_model_project_and_reported_cost() {
        let dir = TempDir::new("fixture");
        write_opencode_only(dir.path());

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None, None);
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
            scanned.complete,
            "只读 OpenCode 账，缺 Codex 聚合账不再影响完整性"
        );
    }

    #[test]
    fn opencode_schema_v7_is_supported_and_maps_like_v8() {
        let dir = TempDir::new("schema-v7");
        write_json(&opencode_file(dir.path()), &opencode_v7_fixture());

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None, None);
        assert!(
            !scanned.state.orca.opencode.days.is_empty(),
            "v7 的 OpenCode 账必须被接受"
        );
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

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None, None);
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
    fn merges_opencode_with_orca_launched_codex_sessions_only() {
        let dir = TempDir::new("both");
        write_opencode_only(dir.path());
        let codex = codex_state_with(&[
            ("rollout-orca.jsonl", true, 67507),
            ("rollout-chatgpt.jsonl", false, 99999),
        ]);

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None, Some(&codex));
        let view = &scanned.view;
        assert!(scanned.complete);
        assert_eq!(
            view.tokens,
            1600 + 67507,
            "只并上 orca_desktop 会话，不把 ChatGPT 会话算进 Orca"
        );
        assert_eq!(view.requests, 3 + 1);
        assert_eq!(view.models.len(), 2);
        let codex_model = view
            .models
            .iter()
            .find(|m| m.model == "gpt-6.2-sol")
            .expect("Orca 启动的 Codex 模型必须出现");
        assert_eq!(
            codex_model.provider, "custom",
            "Codex 会话沿用自身 model_provider"
        );
        assert_eq!(codex_model.tokens, 67507);
        assert!(view.models.iter().any(|m| m.provider == "opencode-go"));
    }
    #[test]
    fn daily_aggregates_are_summed_per_model_and_kept_separate_per_project() {
        let dir = TempDir::new("daily");
        write_opencode_only(dir.path());

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None, None);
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
        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None, None);
        assert!(!scanned.complete, "没读到文件时不许当新鲜缓存");
        assert_eq!(scanned.view.tokens, 0);
        let note = scanned.view.note.as_deref().unwrap_or_default();
        assert!(note.contains("未找到 Orca 的 OpenCode 用量文件"), "{note}");
    }

    #[test]
    fn opencode_ledger_is_complete_without_codex_state() {
        let dir = TempDir::new("no-codex-state");
        write_opencode_only(dir.path());
        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None, None);
        assert_eq!(scanned.view.tokens, 1600);
        assert!(scanned.complete, "Orca 页签不依赖 Orca 的 Codex 聚合账");
    }
    #[test]
    fn corrupt_opencode_file_keeps_the_previous_ledger_and_retries_next_round() {
        let dir = TempDir::new("corrupt");
        let path = opencode_file(dir.path());
        write_opencode_only(dir.path());
        let first = scan_root(dir.path(), CUTOFF, TODAY, None, None);
        assert_eq!(first.view.tokens, 1600);
        assert!(first.complete);

        fs::write(&path, b"{ not json").expect("写坏文件应成功");
        let second = scan_root(dir.path(), CUTOFF, TODAY, Some(&first.state.orca), None);
        assert!(!second.complete, "读失败后下一轮必须重试");
        assert!(second.state.orca.opencode.stale, "读失败的账要标 stale");
        assert_eq!(
            second.state.orca.opencode.days, first.state.orca.opencode.days,
            "读失败不能把上一份账抹成 0"
        );
        assert_eq!(
            second.view.tokens, first.view.tokens,
            "读失败时保留上一份 OpenCode 账"
        );
        assert!(second
            .view
            .note
            .as_deref()
            .unwrap_or_default()
            .contains("上一轮"));

        write_opencode_only(dir.path());
        let third = scan_root(dir.path(), CUTOFF, TODAY, Some(&second.state.orca), None);
        assert!(third.complete);
        assert!(!third.state.orca.opencode.stale);
        assert_eq!(third.view.tokens, 1600);
    }

    #[test]
    fn unchanged_file_reuses_cached_ledger_without_rereading() {
        let dir = TempDir::new("cache");
        let path = opencode_file(dir.path());
        write_opencode_only(dir.path());
        let first = scan_root(dir.path(), CUTOFF, TODAY, None, None);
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

        let second = scan_root(dir.path(), CUTOFF, TODAY, Some(&first.state.orca), None);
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

            let scanned = scan_root(dir.path(), CUTOFF, TODAY, None, None);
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
    fn orca_source_reads_opencode_and_originator_codex_not_orca_codex_ledger() {
        let dir = TempDir::new("source-path");
        write_opencode_only(dir.path());
        let codex = codex_state_with(&[("rollout-orca.jsonl", true, 67507)]);
        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None, Some(&codex));
        assert!(scanned.view.source_path.contains(OPENCODE_USAGE_FILE));
        assert!(
            !scanned.view.source_path.contains(CODEX_USAGE_FILE),
            "不再读取 Orca 的全局 Codex 聚合账"
        );
        assert!(scanned.view.tokens > 0);
    }
    #[test]
    fn disabled_source_note_survives_cache_hits() {
        let dir = TempDir::new("scan-disabled");
        let mut value = opencode_fixture();
        value["scanState"]["enabled"] = serde_json::json!(false);
        write_json(&opencode_file(dir.path()), &value);

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None, None);
        assert!(scanned.complete);
        assert_eq!(scanned.view.tokens, 1600);
        let note = scanned.view.note.clone().unwrap_or_default();
        assert!(note.contains("已关闭"), "{note}");
        assert_eq!(
            scanned.state.orca.opencode.note.as_deref(),
            Some(note.as_str()),
            "提示必须随缓存保存，否则新鲜度 / size+mtime 命中时会丢"
        );

        // size + mtime 命中：不重读文件，提示仍要在。
        let cached = scan_root(dir.path(), CUTOFF, TODAY, Some(&scanned.state.orca), None);
        assert!(cached.complete);
        assert!(cached
            .view
            .note
            .as_deref()
            .unwrap_or_default()
            .contains("已关闭"));

        // 90 秒新鲜度命中：同样只从缓存建视图。
        let state = wrap(dir.path(), scanned.state.orca.clone());
        let fresh = view_from_state(&state, CUTOFF, TODAY, None);
        assert!(fresh.note.as_deref().unwrap_or_default().contains("已关闭"));
    }

    #[test]
    fn scan_error_note_survives_cache_hits() {
        let dir = TempDir::new("scan-error");
        let mut value = opencode_fixture();
        value["scanState"]["lastScanError"] = serde_json::json!("permission denied");
        write_json(&opencode_file(dir.path()), &value);

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None, None);
        assert!(scanned.complete);
        let note = scanned.view.note.clone().unwrap_or_default();
        assert!(note.contains("上次扫描失败"), "{note}");
        assert!(note.contains("permission denied"), "{note}");

        let cached = scan_root(dir.path(), CUTOFF, TODAY, Some(&scanned.state.orca), None);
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

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None, None);
        assert_eq!(
            scanned.view.tokens, 125,
            "缺 totalTokens 时兜底必须包含推理 token"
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
