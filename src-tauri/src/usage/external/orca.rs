//! Orca 自己维护的 OpenCode 用量。
//!
//! ## 读哪一份、为什么不读 Orca 的 Codex 账
//!
//! Orca 在它的 userData 目录里维护四份 **agent 用量缓存**（`orca-claude-usage.json`
//! / `orca-codex-usage.json` / `orca-opencode-usage.json` / `orca-muse-usage.json`）。
//! 本模块只读 `orca-opencode-usage.json`：
//!
//! - Orca 的 Codex 用量来自 `~/.codex/sessions`，与 [`super::codex`] 直扫的
//!   **是同一批会话文件**（2026-12-06 本机核对 `orca-codex-usage-sources.json`：
//!   19 个来源路径全部位于 `C:\Users\zxx\.codex\sessions`）。两边都收就会把
//!   同一段 Codex 用量数两遍。
//! - **无法做请求级去重**：`codex.rs` 的去重键是 rollout 里的 `response_id`；
//!   Orca 的日聚合只有 `day/model/project/eventCount`，它的逐文件缓存也只暴露
//!   `turnId|timestamp + total/last` 形式的 `ownedEventKeys`，拿不到响应 ID。
//!   没有共同键就不该猜，Codex 继续只由 `codex.rs` 统计。
//!
//! 因此「Orca」这个来源在界面上只代表 **Orca 的 OpenCode 用量**，不会碰
//! `orca-codex-usage.json`。Claude / Muse 的缓存本机不存在，且不属于本任务
//! 要补的来源，也不读。
//!
//! ## 文件形态与更新时机
//!
//! `orca-opencode-usage.json` 是 Orca **自己聚合完成后的结果**（`schemaVersion`
//! 8）：`dailyAggregates` 按「日 × 模型 × 项目」存好 `eventCount` / 各 token
//! 分量 / `totalTokens` / `estimatedCostUsd`，`scanState` 记 `enabled`、
//! 上次扫描起止与错误。Orca 在用户打开它自己的用量视图时按需刷新，正常路径
//! 有 **5 分钟节流**（`refresh(false)`），显式刷新才越过；所以本文件不是实时
//! 流，Xlink 侧只能「打开/刷新时读到当时已经聚合好的快照」。
//!
//! **schema 是 Orca 的内部缓存契约，不是稳定 API**：Orca 自己的读取器在
//! `schemaVersion` 不匹配时会丢弃整份缓存重建。这里同样只认
//! [`SCHEMA_VERSION`]（8），不猜未知版本；版本对不上时保留上一份账并如实提示，
//! 等本壳跟进后再读。
//!
//! ## 口径
//!
//! - Orca 的 `inputTokens` **包含**缓存读与缓存写（它的 `cachedInputTokens`
//!   是输入的一部分），与 Codex 的 `cached ⊂ input` 同族；总量取 Orca 自己报的
//!   `totalTokens`，不拿分量重算。
//! - `eventCount` 是一次模型调用；Orca 已跨它扫描的多个 OpenCode 数据库按
//!   session 认领去重，本模块不再二次去重。
//! - 项目名用 Orca 的 `projectLabel`，模型键用 Orca 的 `model`（即 `modelKey`）。
//! - `estimatedCostUsd` 原样保留：来源没报就是 `None`，**不自己估算**。
//!
//! ## 增量策略
//!
//! 这份 JSON 是**整体重写**的，压缩/行级增量都不适用。和 Codex 的文件级增量
//! 同一形状：缓存记 **大小 + mtime**，两者都没变就复用上一份账；变了就整份
//! 重读并**整份替换**（不做加法）。读失败（文件被占用 / 正在重写 / JSON 损坏）
//! 时保留上一次的账并标 `stale`，下一轮强制重读——不能把空账缓存成「已读过」。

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

/// 界面名。这个来源只统计 Orca 的 OpenCode 账，Codex 仍由「Codex」来源统计。
const LABEL: &str = "Orca";

/// Orca userData 目录下的 OpenCode 用量文件。
const USAGE_FILE: &str = "orca-opencode-usage.json";

/// 本壳能读的 `schemaVersion`。Orca 是内部缓存契约，版本不匹配就如实提示，
/// 不按 `serde(default)` 把缺字段默默补成 0 继续用。
pub const SCHEMA_VERSION: u32 = 8;

/// Orca 来源的增量账（存在 [`super::ExternalSourceState::orca`]）。
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct State {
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
    /// 静默消失；卡片会从「有提示」跳回柱状图，下一次真扫又跳回来。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// 上一次读取没成功：下一轮必须重读，不能按「大小 + mtime 没变」复用。
    #[serde(default)]
    pub stale: bool,
}

impl State {
    /// 空状态不落盘（Codex / MiniMax 的来源状态里不该多出一个空对象）。
    /// **只有 note 的状态也不算空**：提示本身就是缓存命中时要保留的内容。
    pub fn is_empty(&self) -> bool {
        self.size == 0
            && self.mtime_ms == 0
            && self.days.is_empty()
            && self.projects.is_empty()
            && self.note.is_none()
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

/// 扫 Orca 的 OpenCode 聚合文件，产出用量视图 + 新的缓存状态。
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
    let path = Path::new(&state.root).join(USAGE_FILE);
    build_view(&path.to_string_lossy(), &state.orca, cutoff, today)
}

/// 扫一个 Orca userData 目录（测试可传临时目录，不碰真实数据）。
fn scan_root(root: &Path, cutoff: &str, today: &str, cached: Option<&State>) -> super::SourceScan {
    let path = root.join(USAGE_FILE);
    let source_path = path.to_string_lossy().into_owned();
    let meta = match fs::metadata(&path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return unavailable(
                Some(root),
                &format!(
                    "未找到 Orca 的 OpenCode 用量文件：{}（在 Orca 里打开一次用量页后才会生成）",
                    path.display()
                ),
            );
        }
        Err(error) => {
            return failed(
                root,
                cached,
                0,
                0,
                cutoff,
                today,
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
        // 命中缓存时**不解析文件**，提示只能从缓存里取；否则 `scanState`
        // 关闭 / 上次扫描失败的说明会在第二次进入时消失（卡片跟着从提示
        // 跳回柱状图，再下次真扫又跳回来）。
        let view = build_view(&source_path, cached, cutoff, today);
        return super::SourceScan {
            view,
            state: wrap(root, cached.clone()),
            complete: true,
        };
    }

    match read_usage_file(&path, cutoff) {
        Ok(parsed) => {
            let state = State {
                size,
                mtime_ms,
                days: parsed.days,
                projects: parsed.projects,
                note: parsed.note,
                stale: false,
            };
            let view = build_view(&source_path, &state, cutoff, today);
            super::SourceScan {
                view,
                state: wrap(root, state),
                complete: true,
            }
        }
        Err(reason) => failed(root, cached, size, mtime_ms, cutoff, today, &reason),
    }
}

/// 读失败：保留上一份账（别让数字凭空少一块），标 `stale` 让下一轮重读。
fn failed(
    root: &Path,
    cached: Option<&State>,
    size: u64,
    mtime_ms: u64,
    cutoff: &str,
    today: &str,
    reason: &str,
) -> super::SourceScan {
    let mut state = cached.cloned().unwrap_or_default();
    state.size = size;
    state.mtime_ms = mtime_ms;
    state.stale = true;
    let path = root.join(USAGE_FILE);
    let source_path = path.to_string_lossy().into_owned();
    let note = if state.days.is_empty() && state.projects.is_empty() {
        format!("读取 Orca 的 OpenCode 用量失败（{reason}）；下一轮会重试。")
    } else {
        format!(
            "读取 Orca 的 OpenCode 用量失败（{reason}）；这里显示上一轮读到的账，下一轮会重试。"
        )
    };
    state.note = Some(note);
    let view = build_view(&source_path, &state, cutoff, today);
    super::SourceScan {
        view,
        state: wrap(root, state),
        complete: false,
    }
}

/// 目录 / 文件不存在时的占位视图（不把「没找到」缓存成「已读过」）。
fn unavailable(root: Option<&Path>, reason: &str) -> super::SourceScan {
    let path = root
        .map(|root| root.join(USAGE_FILE))
        .unwrap_or_else(|| PathBuf::from(USAGE_FILE));
    super::SourceScan {
        view: ExternalToolUsage {
            source: SOURCE_ID.to_string(),
            label: LABEL.to_string(),
            source_path: path.to_string_lossy().into_owned(),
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
}

fn read_usage_file(path: &Path, cutoff: &str) -> Result<Parsed, String> {
    let bytes = fs::read(path).map_err(|error| format!("文件不可读：{error}"))?;
    let doc: UsageDoc =
        serde_json::from_slice(&bytes).map_err(|error| format!("JSON 解析失败：{error}"))?;
    if doc.schema_version != SCHEMA_VERSION {
        return Err(format!(
            "schemaVersion {} 不受支持（本壳读取 {SCHEMA_VERSION}）",
            doc.schema_version
        ));
    }
    let Some(rows) = doc.daily_aggregates else {
        return Err("缺少 dailyAggregates 数组".to_string());
    };
    let (days, projects) = aggregate_rows(rows, cutoff);
    let note = match doc.scan_state {
        Some(scan) if scan.enabled == Some(false) => {
            Some("Orca 的用量统计当前已关闭；这里显示的是它上次留下的记录。".to_string())
        }
        Some(scan)
            if scan
                .last_scan_error
                .as_deref()
                .is_some_and(|e| !e.is_empty()) =>
        {
            Some(format!(
                "Orca 上次扫描失败：{}；这里显示的是它上次成功留下的记录。",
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

/// 把 Orca 的「日 × 模型 × 项目」聚合成模型维度和项目维度两本账。
fn aggregate_rows(rows: Vec<DailyAggregate>, cutoff: &str) -> (ModelDays, ProjectDays) {
    let mut days: ModelDays = BTreeMap::new();
    let mut projects: ProjectDays = BTreeMap::new();
    for row in rows {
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

/// 把「天 × 模型」和「天 × 项目」的账求和成一张外部来源卡。
fn build_view(source_path: &str, state: &State, cutoff: &str, today: &str) -> ExternalToolUsage {
    let mut view = derive_view(LABEL, SOURCE_ID, source_path, 0, &state.days, cutoff, today);
    view.projects = derive_projects(&state.projects, cutoff);
    if let Some(note) = state.note.clone() {
        view.note = Some(note);
    } else if view.tokens == 0 && view.requests == 0 {
        view.note = Some(
            "近 90 天内没有读到 Orca 的 OpenCode 用量记录（可能还没在 Orca 里用过 OpenCode，或统计窗口内没有对话）"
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

#[derive(Deserialize)]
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

    fn usage_file(root: &Path) -> PathBuf {
        root.join(USAGE_FILE)
    }

    fn fixture() -> serde_json::Value {
        serde_json::json!({
            "schemaVersion": 8,
            "worktreeFingerprint": "[]",
            "sessions": [{
                "sessionId": "ses_orca",
                "eventCount": 3,
                "totalInputTokens": 1500,
                "totalCachedInputTokens": 900,
                "totalOutputTokens": 80,
                "totalReasoningOutputTokens": 20,
                "totalTokens": 1600,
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

    const CUTOFF: &str = "2026-11-01";
    const TODAY: &str = "2026-12-05";

    #[test]
    fn schema_v8_fixture_maps_model_project_and_reported_cost() {
        let dir = TempDir::new("fixture");
        write_json(&usage_file(dir.path()), &fixture());

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None);
        let view = &scanned.view;

        assert_eq!(view.source, "orca");
        assert_eq!(view.label, "Orca");
        assert_eq!(
            view.tracked_files, 0,
            "Orca 是聚合 JSON，没有逐会话文件概念"
        );
        assert!(view.source_path.ends_with(USAGE_FILE));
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
        assert!(scanned.complete);
    }

    #[test]
    fn daily_aggregates_are_summed_per_model_and_kept_separate_per_project() {
        let dir = TempDir::new("daily");
        write_json(&usage_file(dir.path()), &fixture());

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
    fn missing_file_is_reported_and_not_cached_as_fresh() {
        let dir = TempDir::new("missing");
        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None);
        assert!(!scanned.complete, "没读到文件时不许当新鲜缓存");
        assert_eq!(scanned.view.tokens, 0);
        assert!(scanned
            .view
            .note
            .as_deref()
            .unwrap_or_default()
            .contains("未找到 Orca 的 OpenCode 用量文件"));
    }

    #[test]
    fn corrupt_file_keeps_the_previous_ledger_and_retries_next_round() {
        let dir = TempDir::new("corrupt");
        let path = usage_file(dir.path());
        write_json(&path, &fixture());
        let first = scan_root(dir.path(), CUTOFF, TODAY, None);
        assert_eq!(first.view.tokens, 1600);
        assert!(first.complete);

        fs::write(&path, b"{ not json").expect("写坏文件应成功");
        let second = scan_root(dir.path(), CUTOFF, TODAY, Some(&first.state.orca));
        assert!(!second.complete, "读失败后下一轮必须重试");
        assert!(second.state.orca.stale, "读失败的账要标 stale");
        assert_eq!(
            second.view.tokens, first.view.tokens,
            "读失败不能把上一份账抹成 0"
        );
        assert!(second
            .view
            .note
            .as_deref()
            .unwrap_or_default()
            .contains("上一轮"));

        write_json(&path, &fixture());
        let third = scan_root(dir.path(), CUTOFF, TODAY, Some(&second.state.orca));
        assert!(third.complete);
        assert!(!third.state.orca.stale);
        assert_eq!(third.view.tokens, 1600);
    }

    #[test]
    fn unchanged_file_reuses_cached_ledger_without_rereading() {
        let dir = TempDir::new("cache");
        let path = usage_file(dir.path());
        write_json(&path, &fixture());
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
        let dir = TempDir::new("schema");
        let mut value = fixture();
        value["schemaVersion"] = serde_json::json!(9);
        write_json(&usage_file(dir.path()), &value);

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None);
        assert!(!scanned.complete);
        assert_eq!(scanned.view.tokens, 0);
        let note = scanned.view.note.as_deref().unwrap_or_default();
        assert!(note.contains("schemaVersion 9"), "{note}");
        assert!(note.contains("不受支持"), "{note}");
    }

    #[test]
    fn orca_source_never_reads_the_codex_usage_file() {
        let dir = TempDir::new("no-codex");
        write_json(&usage_file(dir.path()), &fixture());
        // 同一目录里放一份 Codex 账：Orca 来源只认 OpenCode 文件，读它就会
        // 把 ~/.codex 的会话重复计一遍。
        write_json(
            &dir.path().join("orca-codex-usage.json"),
            &serde_json::json!({
                "schemaVersion": 7,
                "dailyAggregates": [{
                    "day": "2026-12-05",
                    "model": "gpt-6.2-sol",
                    "projectKey": "worktree:alpha",
                    "projectLabel": "xlink-codex",
                    "eventCount": 1,
                    "inputTokens": 999,
                    "totalTokens": 999
                }]
            }),
        );

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None);
        assert_eq!(scanned.view.tokens, 1600, "不能把 Codex 文件也算进来");
        assert!(scanned.view.models.iter().all(|m| !m.key.contains("gpt")));
        assert!(scanned
            .view
            .source_path
            .ends_with("orca-opencode-usage.json"));
    }

    #[test]
    fn disabled_source_note_survives_cache_hits() {
        let dir = TempDir::new("scan-disabled");
        let mut value = fixture();
        value["scanState"]["enabled"] = serde_json::json!(false);
        write_json(&usage_file(dir.path()), &value);

        let scanned = scan_root(dir.path(), CUTOFF, TODAY, None);
        assert!(scanned.complete, "文件本身读全了，只是 Orca 侧没在更新");
        assert_eq!(scanned.view.tokens, 1600);
        let note = scanned.view.note.clone().unwrap_or_default();
        assert!(note.contains("已关闭"), "{note}");
        assert_eq!(
            scanned.state.orca.note.as_deref(),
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
        let mut value = fixture();
        value["scanState"]["lastScanError"] = serde_json::json!("permission denied");
        write_json(&usage_file(dir.path()), &value);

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
            &usage_file(dir.path()),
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
    fn day_strings_must_be_real_calendar_days() {
        assert!(is_day("2026-12-05"));
        assert!(!is_day("2026-13-05"));
        assert!(!is_day("2026-1-05"));
        assert!(!is_day("garbage"));
        assert!(!is_day("2026/12/05"));
    }
}
