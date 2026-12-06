//! 外部 agent 工具的对话 token 用量：ChatGPT 页签的 Codex（CLI / Desktop）、
//! MiniMax 页签的本机 MiniMax 运行时库，以及 Orca 页签的 OpenCode + Codex 账。
//!
//! ## 这一份与内核那份账目是两回事
//!
//! [`crate::usage::local`] 记的是**内核自己写**的会话文件，按实例存；而这一份
//! 只读**别家 agent 工具**留在本机用户目录里的账。两者的 provider 命名空间不同、
//! **总量口径也不同**（Codex 报的 `cached_input_tokens` 是 `input_tokens` 的
//! **子集**，内核那套是各分量并列相加），所以它们**不混进同一份日序列**——
//! 详情页里是两块独立展示，各自按自己的口径算总量。
//!
//! ## 一次只扫一个来源
//!
//! 用户要在「模型用量」窗口选择来源页签（ChatGPT / MiniMax / Orca），选中的
//! 那一个来源按壳模式持久化（`shell/<mode>/usage-external-sources.json`）。
//! 这与「Codex 额度」那条「显式许可」的纪律同源：读的是别家工具留在本机的
//! 数据，**不是**模型登录的一部分；页签是单选，未选中的来源一个字节都不碰。
//! 旧版三布尔设置会按「第一个为 true 的来源」迁移到页签，全 false 时默认
//! ChatGPT；迁移结果直接落盘，用户选择不会因为升级丢失。
//!
//! ## 目录约定
//!
//! | 来源 | 读哪儿 | 形态 |
//! | --- | --- | --- |
//! | ChatGPT → Codex | `$CODEX_HOME`（默认 `~/.codex`）的 `sessions/**/*.jsonl.zst` 与 `archived_sessions/*.jsonl.zst` | zstd 压的 JSONL，每行一个 JSON |
//! | MiniMax | `~/.minimax/v2/sqlite/runtime-state.sqlite` 的 `local_runtime_token_usage` 表；老版本另有 `~/.minimax/sqlite.db` 的 `token_usage` 表。桌面端与 mcode CLI 共用，本壳单独启动的 MiniMax 工作台实例另有实例目录，不在这一份里 | SQLite |
//! | Orca | Orca 的 userData 目录（Windows `%APPDATA%\orca`、macOS `~/Library/Application Support/orca`、Linux `$XDG_CONFIG_HOME/orca`）下的 `orca-opencode-usage.json` 与 `orca-codex-usage.json` | Orca 自己聚合好的 JSON（OpenCode `schemaVersion` 7 / 8、Codex `schemaVersion` 7） |
//!
//! 三个来源的**扫描实现各自独立**（`codex.rs` / `minimax.rs` / `orca.rs`）：文件格式、
//! 增量策略、失败语义都不同，硬塞进一个模块只会互相迁就。
//!
//! **按启动入口归因，每条会话只计一次**：
//!
//! - Orca 页签收它的 **OpenCode 账**与 **Orca 启动的 Codex 账**（`orca-codex-usage.json`），
//!   所以页签里会同时出现 OpenCode 与 OpenAI 模型，这是预期。
//! - ChatGPT 页签仍直扫 `~/.codex/sessions`，但排除 Orca Codex 账 `sessions[].sessionId`
//!   里出现过的会话。join 键是 rollout 文件名末尾的 uuid（与 Orca 的 `sessionId` 同构）。
//!   排除集合只影响视图，不改写 Codex 的逐文件缓存；Orca 账变了只重建排除集合。
//! - 两边 join 不上的部分不猜：Orca 的 `sessions` 列表（带 sessionId）与日聚合合计对不上时，
//!   在页签提示里如实写明「部分旧会话可能无法排除」。
//!
//! **覆盖条**：每个外部页签底部列出本机来源的覆盖状态——精确 / 仅额度 / 无数据 / 未安装。
//! Gemini 只有 Antigravity 套餐额度（无逐会话 token）、Copilot 无本机用量数据、Claude
//! 未安装或未接入时都显式写出。合计只覆盖已列来源，不给「看起来完整」的总数。
//!
//! 旧的「Orca 不读 `orca-codex-usage.json`」规则来自两个账没有可靠共同键的时代；现在
//! 选择的是**会话级归因**而不是请求级去重：Orca 启动的会话整条归 Orca，其余 Codex
//! 会话整条归 ChatGPT，因此不需要 `response_id` 对齐。

pub(crate) mod codex;
pub(crate) mod minimax;
pub(crate) mod orca;

// 日归属口径是**两份账目共用**的机制（内核那份与外部这份）：口径版本、
// 「哪几天的归属变过」的判定、旧口径的取法都在 `usage::attribution`。
// 这里重导出一次，下面的子模块照旧用 `super::X` 引用。
#[cfg(test)]
pub(crate) use super::attribution::shifted_zone_offset;
pub(crate) use super::attribution::{
    attribution_shift, day_under, platform_offset, stored_attribution, AttributionShift, OffsetOf,
    ATTRIBUTION_VERSION,
};

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use time::format_description::FormatItem;
use time::macros::format_description;

use crate::shell::error::AppError;
use crate::shell::{paths, settings, state};

/// 统计窗口（天，含今天）。与内核那份账目同口径：超过的记录自动丢弃。
pub const RETENTION_DAYS: u64 = 90;

/// 缓存文档的 schema 版本。结构变了就 +1，旧文档按「整体重扫」处理。
///
/// v3（2026-12-06）：Codex 逐文件账增加会话 uuid，Orca 来源拆成两份账，
/// 并多出「Orca 启动的 Codex 会话索引」。旧缓存没有这些字段，必须重扫。
/// v4（2026-12-06 复审）：会话 uuid 允许一个文件名里出现多个（fork 文件），
/// 旧字段只能存末尾一个，继续用会漏排除 fork 文件。
const STATE_SCHEMA: u32 = 4;

/// 外部来源的**新鲜度窗口**（毫秒）。
///
/// 与内核那份账目同档（`usage::local::FRESH_SCAN_INTERVAL_MS` = 90s）：窗口内
/// 的重复调用直接用缓存里的账建视图，**一个字节都不碰磁盘**。
///
/// 为什么需要它：外部来源的扫描不是免费的——MiniMax 那边即使有增量缓存，
/// 打开那份 2 GB 的库也要几百毫秒，而「模型用量」窗口的打开、刷新、切页签
/// 都会触发一次扫描。没有窗口时，连着开两次窗就是两次真扫。
///
/// 窗口内**不新鲜**的两种情形都要作废：跨了本地日历日（「今日用量」是按日历
/// 日算的，昨天的缓存里的「今天」是昨天的），以及上一轮**没读全**（空账被当成
/// 「已读过」缓存下来，那个来源的用量会从此一直是 0）。
pub const FRESH_SCAN_INTERVAL_MS: u64 = 90_000;

/// 用户选中的外部来源。
///
/// 这既是**持久化的偏好**，也是**单次扫描的请求**：前端把当前页签映射成
/// 这里的一份布尔值，后端只扫为 true 的那个来源（其余一个字节都不读）。
/// 新界面是单选，但字段保留三个布尔值，是为了兼容旧版「三个勾选框」写下的
/// 文件；读取时统一经 [`Self::single_selection`] 归一。
#[derive(Serialize, Deserialize, Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct ExternalSources {
    /// ChatGPT 页签：Codex（CLI / Desktop）的会话用量。
    #[serde(default)]
    pub codex: bool,
    /// MiniMax 页签：本机 MiniMax 运行时的用量库（桌面端与 mcode CLI 共用）。
    #[serde(default)]
    pub minimax: bool,
    /// Orca 页签：Orca 自己汇总的 OpenCode 与 Orca 启动的 Codex 账。
    #[serde(default)]
    pub orca: bool,
}

impl ExternalSources {
    /// 把旧版多选设置归一成单选页签。
    ///
    /// 旧值里第一个为 true 的来源就是升级后选中的页签（ChatGPT → MiniMax →
    /// Orca）；三个都为 false 时默认 ChatGPT。这个顺序与前端
    /// `EXTERNAL_SOURCE_TABS` 一致，迁移不能把用户的选择丢掉。
    pub(crate) fn single_selection(self) -> Self {
        if self.codex {
            Self {
                codex: true,
                ..Default::default()
            }
        } else if self.minimax {
            Self {
                minimax: true,
                ..Default::default()
            }
        } else if self.orca {
            Self {
                orca: true,
                ..Default::default()
            }
        } else {
            Self {
                codex: true,
                ..Default::default()
            }
        }
    }

    pub(super) fn allowed_for(self, requested: Option<Self>) -> Self {
        let limit = requested.unwrap_or(self);
        Self {
            codex: self.codex && limit.codex,
            minimax: self.minimax && limit.minimax,
            orca: self.orca && limit.orca,
        }
    }

    /// 有没有选中任何来源。
    pub fn any(self) -> bool {
        self.codex || self.minimax || self.orca
    }
}

/// 一个外部来源的用量汇总（详情页里一张卡）。
#[derive(Serialize, Clone, Default)]
pub struct ExternalToolUsage {
    /// 来源 id：`codex` / `minimax` / `orca`。前端拿它做 key，别拿界面名。
    pub source: String,
    /// 后端界面名：「Codex」/「MiniMax」/「Orca」。前端页签按 `source`
    /// 映射成用户入口名（ChatGPT / MiniMax / Orca），这个字段只是来源自己的
    /// 显示名。
    pub label: String,
    /// 读的是哪儿（目录或文件）。**空串** = 没找到这个来源的数据。
    pub source_path: String,
    /// 扫到的**会话文件**数。
    ///
    /// **MiniMax 与 Orca 恒为 0**：前者是一份 SQLite，后者是一份
    /// Orca 自己聚合好的 JSON，都没有「一个会话一个文件」这个概念（2026-10-24
    /// 评审发现此前这里塞的是数据库行数，界面却按「个会话文件」渲染——行数与
    /// 请求次数本来就是同一个数，等于把同一个数字换个名字再显示一遍）。前端
    /// 据此**不显示这一项**。
    pub tracked_files: usize,
    /// 窗口内的总 token。**各来源按自己的口径算**（见模块文档）。
    pub tokens: u64,
    /// 窗口内的请求次数（一次模型调用 = 一次）。
    pub requests: u64,
    pub input: u64,
    pub output: u64,
    /// 缓存命中 token。**Codex 的这个数是 `input` 的子集**（别再相加）。
    pub cache_read: u64,
    pub cache_write: u64,
    /// 窗口内有用量记录的天数。
    pub active_days: u64,
    /// 因**启动入口归因**而未计入本页签的会话数。目前只有 ChatGPT 页签会
    /// 排除 Orca 启动的 Codex 会话（它们整条归 Orca 页签）。0 = 没有排除。
    #[serde(default)]
    pub excluded_sessions: u64,
    /// Orca 账里有、但本机 Codex 会话文件里**找不到**的会话数。这些会话无法
    /// 排除，界面必须说出来；不能静默当成「已归因」。
    #[serde(default)]
    pub unmatched_sessions: u64,
    /// 文件名里解析不出 uuid 的 Codex 会话文件数。它们无法参与归因排除。
    #[serde(default)]
    pub unidentified_files: u64,
    /// 本机来源覆盖状态（精确 / 仅额度 / 无数据 / 未安装）。每个外部页签
    /// 底部都用它显式写出缺口，不让合计看起来像「全都统计到了」。
    #[serde(default)]
    pub coverage: Vec<ExternalCoverage>,
    /// 按 tokens 降序。
    pub models: Vec<ExternalModelUsage>,
    /// 按 tokens 降序的项目明细。目前只有 Orca 提供（Orca 的日聚合带
    /// `projectLabel`）；其他来源为空，序列化时整项省略。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<ExternalProjectUsage>,
    /// 升序，恒覆盖整个窗口（零日补零）——与内核那份的日序列同构。
    pub days: Vec<ExternalDayUsage>,
    /// 要告诉用户的一句话（没装 / 读失败 / 数据可能不是最新的 / 窗口内没有
    /// 记录）。`None` = 一切正常。
    ///
    /// **不是「有没有数据」的开关**：数据在不在看 `tokens` 与 `requests`。
    /// 这里是「有什么话要说」。
    pub note: Option<String>,
}

/// 一个本机来源在覆盖条上的状态。
#[derive(Serialize, Clone, Default)]
pub struct ExternalCoverage {
    /// 来源 id：`codex` / `minimax` / `orca` / `gemini` / `copilot` / `claude`。
    pub source: String,
    /// 界面名。
    pub label: String,
    /// `exact` / `quota_only` / `no_data` / `not_installed`。
    /// 前端映射成「精确 / 仅额度 / 无数据 / 未安装」，不在这里写死中文。
    pub status: String,
    /// 一句话说清覆盖到哪、缺什么。**必填**：覆盖条不是装饰，缺什么要写出来。
    pub detail: String,
}

/// 单个模型的合计。
#[derive(Serialize, Clone, Default)]
pub struct ExternalModelUsage {
    /// `provider/model`（与内核那份同构；provider 缺失时整串当模型名）。
    pub key: String,
    pub provider: String,
    pub model: String,
    pub requests: u64,
    pub tokens: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// 来源自己报的费用（美元）。`None` = 来源没报；**绝不由本壳估算**。
    /// 目前只有 Orca 的 OpenCode 账会带，Codex / MiniMax 恒为空
    /// （序列化时省略，前端契约不变）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_cost_usd: Option<f64>,
}

/// 单个项目的合计（目前只有 Orca 提供）。字段与 [`ExternalModelUsage`]
/// 同形，只是 `provider/model` 换成 Orca 的 `projectKey` / `projectLabel`。
#[derive(Serialize, Clone, Default)]
pub struct ExternalProjectUsage {
    /// Orca 的 `projectKey`（`worktree:<id>` / `cwd:<path>` / `unscoped`）。
    pub key: String,
    /// Orca 的 `projectLabel`（界面上的项目名）。
    pub label: String,
    pub requests: u64,
    pub tokens: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_cost_usd: Option<f64>,
}

/// 单日用量。与 [`crate::usage::local::DayUsageView`] 同构，好让前端复用同一
/// 套切片 / 堆叠 / 热力图函数。
#[derive(Serialize, Clone, Default)]
pub struct ExternalDayUsage {
    /// 本地日历日 `YYYY-MM-DD`。
    pub date: String,
    pub tokens: u64,
    pub requests: u64,
    pub models: BTreeMap<String, u64>,
}

/// 「一天 × 一个模型」在外部来源上的账。
///
/// **与内核那份 [`crate::usage::local::ModelDay`] 分开**：内核那份的总量是
/// 各分量**并列相加**（`input + output + cache_read + cache_write`），而 Codex
/// 报的 `cached_input_tokens` 是 `input_tokens` 的**子集**、它自己报的
/// `total_tokens` 也不等于各分量之和（`crs` provider 尤其如此）。所以这里
/// **多存一个 `tokens`**：那是该来源**自己报**的总量，读的时候直接取，
/// 绝不拿分量重算。
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct ExternalModelDay {
    #[serde(default)]
    pub requests: u64,
    /// 该来源自己报的总量。
    #[serde(default)]
    pub tokens: u64,
    #[serde(default)]
    pub input: u64,
    #[serde(default)]
    pub output: u64,
    #[serde(default)]
    pub cache_read: u64,
    #[serde(default)]
    pub cache_write: u64,
    /// 来源自己报的费用（美元）。`None` = 来源没报，绝不估算。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_cost_usd: Option<f64>,
}

impl ExternalModelDay {
    fn add(&mut self, other: &Self) {
        self.requests += other.requests;
        self.tokens += other.tokens;
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
        // 与 Orca 自己的合并规则一致：两边都没报费用时保持空；有一边报了
        // 就只加报出来的部分，**不补估算值**。
        self.estimated_cost_usd = merge_cost(self.estimated_cost_usd, other.estimated_cost_usd);
    }
}

/// 费用合计：`None + None = None`，否则把已知部分相加（与 Orca 的
/// `estimatedCostUsd` 合并语义一致）。
fn merge_cost(left: Option<f64>, right: Option<f64>) -> Option<f64> {
    match (left, right) {
        (None, None) => None,
        (left, right) => Some(left.unwrap_or(0.0) + right.unwrap_or(0.0)),
    }
}

/// 一个文件在账目里的位置（Codex 侧的增量单元）。
///
/// Codex 的会话文件是**每次保存整体重写**的（单帧 zstd，压缩字节每次全变），
/// 压缩层做不了增量——能用的只有「文件变了就整个重扫」。于是这里存
/// **大小 + mtime**：两者都与账目记录的一致就复用，不一致就重扫这个文件并
/// **整条替换**它的账（不做加法，所以重扫不会把同一段用量数两遍）。
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct ExternalFileEntry {
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub mtime_ms: u64,
    /// 该文件贡献的「天 × 模型」账。
    #[serde(default)]
    pub days: BTreeMap<String, BTreeMap<String, ExternalModelDay>>,
    /// 这些天是按**哪一版日归属口径**算出来的（0 = 旧状态文件没记 ⇒ v1）。
    ///
    /// 口径变了要重算的是「归属确实变过的那几天」，不是整份重扫——先得
    /// 知道这份账是按哪一版算的（见 [`stored_attribution`]）。
    #[serde(default)]
    pub attribution: u32,
    /// 带响应 ID 的请求在合并所有文件时才去重；分支文件可以单独新增或删除。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub responses: BTreeMap<String, (String, String, ExternalModelDay)>,
    /// rollout 文件名里的会话 uuid（可能不止一个）。
    ///
    /// 例：`rollout-2026-10-18T18-52-59-<uuid>.jsonl.zst`；fork / 继续会话的
    /// 文件名可能同时带两个 uuid（`<父uuid>_<子uuid>`）。Orca 的 Codex 账用
    /// `sessionId` 标记它启动的会话，ChatGPT 页签只要在文件名里看到**任意一个**
    /// 命中就整条排除。旧缓存没有这个字段，`STATE_SCHEMA` 升级后会整体重扫补上。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub session_ids: Vec<String>,
    /// **这一份账没读全**（读失败 / 解压中途坏帧）。
    ///
    /// 标记为真的条目**下一轮一定会重扫**：它带着上一次读到的账（别让用户
    /// 看到数字凭空少一块），但**不享受「大小与 mtime 没变就跳过」的优待**——
    /// 那正是「读失败一次就永久归零」的成因（2026-10-24 评审发现）。
    #[serde(default)]
    pub stale: bool,
}

/// Orca 的 Codex 账里出现过的会话索引（ChatGPT 归因排除集合）。
///
/// 这是**派生缓存**：整份都能从 `orca-codex-usage.json` 重算。按 `size + mtime`
/// 复用；读失败时保留上一份排除集合并标 `stale`，下一轮重读——不能把「读不到」
/// 当成「没有 Orca 会话」，那样会把同一段用量在 ChatGPT 页签再算一遍。
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct CodexAttribution {
    /// Orca userData 根目录。变了就整体重读。
    #[serde(default)]
    pub root: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub mtime_ms: u64,
    /// Orca 的 Codex 账 `sessions[].sessionId`。
    #[serde(default)]
    pub session_ids: BTreeSet<String>,
    /// 会话列表合计（用于和日聚合对账，发现「旧会话不在 sessionId 列表里」）。
    #[serde(default)]
    pub sessions_total_tokens: u64,
    /// 日聚合合计。
    #[serde(default)]
    pub daily_total_tokens: u64,
    /// 上一次读取失败：下一轮必须重读，不能按 `size + mtime` 复用。
    #[serde(default)]
    pub stale: bool,
}

impl CodexAttribution {
    /// 会话列表与日聚合对不上：说明有日账来自不在 `sessions` 里的旧会话，
    /// 那些会话无法按 sessionId 从 ChatGPT 页签排除。
    ///
    /// **任一非零且不相等**就判定：`sessions` 为空、日聚合非空同样是漏报
    /// 场景，不能要求 `sessions_total_tokens > 0`。
    fn has_unattributed_tokens(&self) -> bool {
        (self.sessions_total_tokens > 0 || self.daily_total_tokens > 0)
            && self.sessions_total_tokens != self.daily_total_tokens
    }
}

/// Codex 侧的缓存：源根目录 + 每个文件的账。
#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
pub struct ExternalSourceState {
    /// 源根目录。变了就整体重扫（换机器 / 换 `CODEX_HOME`）。
    #[serde(default)]
    pub root: String,
    /// 相对路径 → 该文件的账（**Codex 专用**）。
    #[serde(default)]
    pub files: BTreeMap<String, ExternalFileEntry>,
    /// 表名 → 该表的增量账（**MiniMax 专用**）。
    ///
    /// 与 `files` 并存而不合并成一个结构：两个来源的增量单元形状不同（Codex
    /// 是「文件」，MiniMax 是「表」），硬塞进同一个字段只会互相迁就。
    #[serde(default)]
    pub tables: BTreeMap<String, MinimaxTableState>,
    /// **Orca 专用**：一份聚合 JSON 的文件状态 + 日/项目账。
    ///
    /// 与 `files` / `tables` 并存而不合并：Orca 的增量单元是「一份整体重写的
    /// 聚合 JSON」，且需要同时保留模型与项目两个维度。
    #[serde(default, skip_serializing_if = "orca::State::is_empty")]
    pub orca: orca::State,
    /// 新鲜度凭据：这份状态什么时候扫出来的、扫全了没有。
    #[serde(default)]
    pub freshness: SourceFreshness,
}

/// 一个来源的**新鲜度凭据**。
///
/// 新鲜度窗口按毫秒算，但「今日用量」是按**日历日**算的——跨零点时同一份缓存
/// 里的「今天」已经是昨天，这份缓存必须作废（所以除了时刻还要记日历日）。
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct SourceFreshness {
    /// 上次扫描的时刻（毫秒）。
    #[serde(default)]
    pub scanned_at_ms: u64,
    /// 上次扫描时的本地日历日 `YYYY-MM-DD`。
    #[serde(default)]
    pub scanned_date: String,
    /// 这一轮**读全了没有**。
    ///
    /// 没读全就不许把这份状态当新鲜缓存用：空账一旦被当成「已读过」缓存下来，
    /// 那个来源的用量会从此一直是 0（2026-10-24 评审在 Codex 侧踩过同一个坑，
    /// 那边的解法是逐文件标 `stale`；这里是整源级的同一道闸）。
    #[serde(default)]
    pub complete: bool,
}

impl SourceFreshness {
    /// 这份缓存现在能不能直接用（**不碰磁盘**）。
    pub fn is_fresh(&self, now_ms: u64, today: &str) -> bool {
        self.complete
            && self.scanned_at_ms > 0
            && self.scanned_date == today
            && now_ms.saturating_sub(self.scanned_at_ms) < FRESH_SCAN_INTERVAL_MS
    }
}

/// MiniMax 一张用量表的增量账。
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct MinimaxTableState {
    /// **已经计入账目的最大 ts**（毫秒，含）。
    ///
    /// 下一轮只读 `ts > 它` 的行——这就是增量扫描的下界。
    #[serde(default)]
    pub high_water_ts: u64,
    /// 表里的**总行数**（不限于统计窗口内）。
    ///
    /// 用来发现「库被换掉 / 被重写」：正常情况下这个数只会**增加**，且增加的
    /// 正好是这一轮新读到的行数。对不上就整表重扫——宁可多扫一次，不可少算。
    #[serde(default)]
    pub rows_total: u64,
    /// 上一轮**实际从库里读了多少行**。
    ///
    /// 增量成功时它等于「新增的那几行」；一旦等于整表行数，说明这一轮退化成
    /// 了全量重扫——账虽然对，但慢。留着它是为了让这件事**看得见**（诊断与判据
    /// 都靠它），而不是只能靠猜。
    #[serde(default)]
    pub scanned_rows: u64,
    /// 账目（日期 × 模型）。
    #[serde(default)]
    pub days: BTreeMap<String, BTreeMap<String, ExternalModelDay>>,
    /// 这些天是按**哪一版日归属口径**算出来的（0 = 旧状态文件没记 ⇒ v1）。
    ///
    /// 口径变了要重算的是「归属确实变过的那几天」，不是整份重扫——先得
    /// 知道这份账是按哪一版算的（见 [`stored_attribution`]）。
    #[serde(default)]
    pub attribution: u32,
}

/// 一个来源扫完的产物。
pub(crate) struct SourceScan {
    /// 给界面看的那张卡。
    pub view: ExternalToolUsage,
    /// 写回缓存的状态。
    pub state: ExternalSourceState,
    /// 这一轮**读全了没有**（没读全 ⇒ 这份状态不许当新鲜缓存用）。
    pub complete: bool,
}

/// 外部来源的扫描缓存（**派生数据**，丢了可以重算）。
#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
pub struct ExternalStateDoc {
    #[serde(default)]
    pub schema: u32,
    #[serde(default)]
    pub retention_days: u64,
    #[serde(default)]
    pub last_scanned_at_ms: u64,
    /// 来源 id → 该来源的账。
    #[serde(default)]
    pub sources: BTreeMap<String, ExternalSourceState>,
    /// ChatGPT 归因排除集合：Orca 的 Codex 账里出现过的 sessionId。
    ///
    /// 与 `sources["orca"]` 分开：只选了 ChatGPT 页签时不会扫 Orca 的完整账，
    /// 但仍要读这份很小的会话索引，才能把 Orca 启动的 Codex 会话整条排除。
    #[serde(default)]
    pub codex_attribution: CodexAttribution,
}

fn state_ctx() -> state::StateCtx {
    state::StateCtx {
        corrupt: |reason| format!("外部工具用量缓存损坏（{reason}）。已丢弃缓存并重新扫描"),
        kind: AppError::Usage,
    }
}

/// 用户选中的来源存哪儿：按壳模式隔离（与「Codex 额度」那条许可同一形状）。
fn sources_path() -> PathBuf {
    paths::shell_dir(settings::current_mode()).join("usage-external-sources.json")
}

/// 扫描缓存存哪儿：同样按壳模式隔离——它跟内核那份账目**不按实例**分家
/// （外部工具的数据是**本机用户级**的，与跑的是哪个实例无关）。
fn state_path() -> PathBuf {
    paths::shell_dir(settings::current_mode()).join("usage-external-state.json")
}

/// 读回用户选中的来源，并把旧版多选文件迁移成单选页签。
///
/// 文件不存在 / 三个都为 false 时默认 ChatGPT：新界面始终有一个页签处于选中
/// 状态，不存在「哪个来源都不选」的界面态。迁移结果落盘一次，之后读到的就是
/// 单来源；写失败只说明下次还要再迁一次，不影响本次扫描。
pub(crate) fn saved_sources() -> ExternalSources {
    let saved = state::load_lossy::<ExternalSources>(&sources_path());
    let selected = saved.single_selection();
    if selected != saved {
        state::save_best_effort(&sources_path(), &selected);
    }
    selected
}

/// 持久化用户选中的来源；旧式多选请求也在这里归一成单选。
pub(crate) fn save_sources(sources: ExternalSources) -> Result<ExternalSources, String> {
    let selected = sources.single_selection();
    state::save(&sources_path(), &selected, state_ctx()).map_err(|e| e.to_string())?;
    Ok(selected)
}

/// 缓存文档的读写。损坏时**整体丢弃重扫**——这份文档整份都能从会话文件重算，
/// 拒绝读写只会让用户的统计凭空消失。
///
/// **schema 变了也一样整体重扫**（2026-10-24 补上：这条此前只写在注释里，
/// 没实现——旧文档的字段名变了以后，`#[serde(default)]` 会把缺的字段默默补成
/// 0，于是拿一份**半旧半新**的账继续用，比全量重扫更坏）。作废时留一条
/// shell 事件，说清「为什么这轮数字变了」。
fn load_state() -> ExternalStateDoc {
    let (doc, corrupted): (ExternalStateDoc, _) = state::load_rebuildable(&state_path());
    if let Some(reason) = corrupted {
        crate::shell::shell_events::record(
            "usage-external-state",
            &format!(
                "外部工具用量缓存损坏，已从零重扫（{reason}）：{}",
                state_path().display()
            ),
        );
        return ExternalStateDoc::default();
    }
    if doc.schema != STATE_SCHEMA {
        crate::shell::shell_events::record(
            "usage-external-state",
            &format!(
                "外部工具用量缓存版本变了（{} → {STATE_SCHEMA}），已从零重扫：{}",
                doc.schema,
                state_path().display()
            ),
        );
        return ExternalStateDoc::default();
    }
    doc
}

/// Codex 的本机数据目录：遵循 `CODEX_HOME`，未设置时用 `<home>/.codex`。
///
/// 刻意**不**搜索其它目录——Codex 自己在别处放副本（如 `~/.mavis/codex-auth.json`
/// 那种）不代表那是它的会话目录，认错地方等于读到另一份数据。
pub(crate) fn codex_root() -> Option<PathBuf> {
    codex_root_from(std::env::var_os("CODEX_HOME"), paths::dirs_home())
}

/// [`codex_root`] 的可测形态：判断全在这里，环境变量由调用方读出传入。
fn codex_root_from(codex_home: Option<OsString>, home: PathBuf) -> Option<PathBuf> {
    codex_root_probe_from(codex_home, home).0
}

/// 覆盖条用的 Codex 根探测：除了有效路径，还要把 `CODEX_HOME` 相对路径的
/// **原始值**带出来。相对路径在 `codex_root_from` 里会被拒绝，覆盖条不能
/// 悄悄回退到 `~/.codex`，必须显示「路径无效/无法检测」。
fn codex_root_probe() -> (Option<PathBuf>, Option<String>) {
    codex_root_probe_from(std::env::var_os("CODEX_HOME"), paths::dirs_home())
}

fn codex_root_probe_from(
    codex_home: Option<OsString>,
    home: PathBuf,
) -> (Option<PathBuf>, Option<String>) {
    match codex_home.filter(|value| !value.is_empty()) {
        Some(value) => {
            let path = PathBuf::from(&value);
            if path.is_absolute() {
                (Some(path), None)
            } else {
                (None, Some(value.to_string_lossy().into_owned()))
            }
        }
        None => (Some(home.join(".codex")), None),
    }
}

/// MiniMax desktop 的本机数据目录。
///
/// `~/.minimax` 是当前的位置；`~/.mavis` 是老名字（这台机器上它是
/// `~/.minimax` 的软链接），认两个是为了不把「换过目录的用户」判成没装。
pub(crate) fn minimax_root() -> Option<PathBuf> {
    let home = paths::dirs_home();
    for name in [".minimax", ".mavis"] {
        let candidate = home.join(name);
        if candidate.is_dir() {
            return Some(candidate);
        }
    }
    None
}

/// 窗口的第一天（本地日历日）。
pub(crate) fn cutoff_date_string(now_ms: u64) -> String {
    local_date_string_of_ms(now_ms.saturating_sub((RETENTION_DAYS - 1) * 86_400_000))
}

/// epoch 毫秒 → 本地日历日 `YYYY-MM-DD`。
pub(crate) fn local_date_string_of_ms(ms: u64) -> String {
    crate::shell::localtime::local_date_string(
        std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms),
    )
}

/// 窗口内的每一天（升序，含首尾）。窗口外的日期不产出。
pub(crate) fn window_dates(cutoff: &str, today: &str) -> Vec<String> {
    const DAY_FORMAT: &[FormatItem<'static>] = format_description!("[year]-[month]-[day]");
    let mut dates = Vec::new();
    let mut cursor = time::Date::parse(cutoff, DAY_FORMAT).ok();
    let end = time::Date::parse(today, DAY_FORMAT).ok();
    while let Some(date) = cursor {
        dates.push(date.format(DAY_FORMAT).unwrap_or_default());
        if Some(date) == end {
            break;
        }
        match date.next_day() {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    dates
}

/// 把「天 × 模型」的账求和成视图。
///
/// 与 [`crate::usage::local::derive_view`] 同一形状：日序列恒覆盖整个窗口
/// （零日补零），模型按 tokens 降序。
pub(crate) fn derive_view(
    label: &str,
    source: &str,
    source_path: &str,
    tracked_files: usize,
    days_by_model: &BTreeMap<String, BTreeMap<String, ExternalModelDay>>,
    cutoff: &str,
    today: &str,
) -> ExternalToolUsage {
    let mut models: BTreeMap<String, ExternalModelUsage> = BTreeMap::new();
    // 日期 → (总量, 请求数, 按模型的量)
    let mut by_day: BTreeMap<String, (u64, u64, BTreeMap<String, u64>)> = BTreeMap::new();
    let mut totals = ExternalModelUsage::default();
    for (day, per_model) in days_by_model {
        if day.as_str() < cutoff {
            continue;
        }
        let day_bucket = by_day.entry(day.clone()).or_insert((0, 0, BTreeMap::new()));
        for (key, model_day) in per_model {
            let model = models.entry(key.clone()).or_insert_with(|| {
                let (provider, model) = key.split_once('/').unwrap_or((key.as_str(), ""));
                ExternalModelUsage {
                    key: key.clone(),
                    provider: provider.to_string(),
                    model: model.to_string(),
                    ..Default::default()
                }
            });
            model.requests += model_day.requests;
            model.tokens += model_day.tokens;
            model.input += model_day.input;
            model.output += model_day.output;
            model.cache_read += model_day.cache_read;
            model.cache_write += model_day.cache_write;
            model.estimated_cost_usd =
                merge_cost(model.estimated_cost_usd, model_day.estimated_cost_usd);
            totals.requests += model_day.requests;
            totals.tokens += model_day.tokens;
            totals.input += model_day.input;
            totals.output += model_day.output;
            totals.cache_read += model_day.cache_read;
            totals.cache_write += model_day.cache_write;
            totals.estimated_cost_usd =
                merge_cost(totals.estimated_cost_usd, model_day.estimated_cost_usd);
            day_bucket.0 += model_day.tokens;
            day_bucket.1 += model_day.requests;
            *day_bucket.2.entry(key.clone()).or_insert(0) += model_day.tokens;
        }
    }
    let days: Vec<ExternalDayUsage> = window_dates(cutoff, today)
        .into_iter()
        .map(|date| {
            let (tokens, requests, models) =
                by_day.remove(&date).unwrap_or((0, 0, BTreeMap::new()));
            ExternalDayUsage {
                date,
                tokens,
                requests,
                models,
            }
        })
        .collect();
    let mut models: Vec<ExternalModelUsage> = models.into_values().collect();
    models.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.key.cmp(&b.key)));
    let active_days = days.iter().filter(|d| d.requests > 0).count() as u64;
    ExternalToolUsage {
        source: source.to_string(),
        label: label.to_string(),
        source_path: source_path.to_string(),
        tracked_files,
        tokens: totals.tokens,
        requests: totals.requests,
        input: totals.input,
        output: totals.output,
        cache_read: totals.cache_read,
        cache_write: totals.cache_write,
        active_days,
        excluded_sessions: 0,
        unmatched_sessions: 0,
        unidentified_files: 0,
        coverage: Vec::new(),
        models,
        projects: Vec::new(),
        days,
        note: None,
    }
}

/// ISO 8601 时刻（`2026-10-13T14:49:08.080Z`）→ 本地日历日 `YYYY-MM-DD`。
///
/// Codex 的行内 `timestamp` 是 **UTC** 的 ISO 8601 串；归属到哪个日历日必须
/// 换算到用户本地时区再取日期——Codex 的目录名（`sessions/2026/10/13/`）是
/// **会话开始**那天，一个会话跨午夜时会横跨多个日历日。
pub(crate) fn local_day_from_iso(timestamp: &str, offset_of: OffsetOf) -> Option<String> {
    let parsed =
        time::OffsetDateTime::parse(timestamp, &time::format_description::well_known::Rfc3339)
            .ok()?;
    // 偏移按**记录发生时刻**取：Windows 侧走逐年规则（见 shell::localtime），
    // 不用当前生效的那一套——否则跨年的时间戳会被归到上一年。
    let offset = offset_of(ATTRIBUTION_VERSION, parsed);
    parsed
        .to_offset(offset)
        .format(&format_description!("[year]-[month]-[day]"))
        .ok()
}

/// 扫描用户选中的来源，返回每个来源一张卡。
///
/// `sources` 里的每一项都会被扫——**没选中的来源不读它的完整账**。唯一例外：
/// 选了 ChatGPT 页签时会读 Orca **Codex 账的会话索引**（`sessions[].sessionId`），
/// 否则无法把 Orca 启动的会话从 ChatGPT 页签排除；索引按大小 + mtime 缓存。
///
/// ## 新鲜度窗口
///
/// 窗口内（[`FRESH_SCAN_INTERVAL_MS`]，且还是同一个本地日历日、且上一轮读全了）
/// 的重复调用不访问外部来源目录：读取本壳缓存后借用账目建视图。`force`（用户点了「刷新」）
/// 无视窗口——显式刷新必须真的重扫。
pub(crate) fn scan(sources: ExternalSources, now_ms: u64, force: bool) -> Vec<ExternalToolUsage> {
    let cutoff = cutoff_date_string(now_ms);
    let today = local_date_string_of_ms(now_ms);
    let mut doc = load_state();
    let mut out = Vec::new();
    let mut dirty = false;

    // ChatGPT 的归因排除集合。只在选了 ChatGPT 时准备；只选 Orca / MiniMax
    // 时不需要，也就不会读 Orca 的 Codex 账。
    let (excluded_codex_sessions, attribution_warning, attribution_changed) = if sources.codex {
        refresh_codex_attribution(&mut doc)
    } else {
        (BTreeSet::new(), None, false)
    };
    dirty |= attribution_changed;

    if sources.codex {
        let mut view = match cached_view_excluding(
            &doc,
            codex::SOURCE_ID,
            &cutoff,
            &today,
            now_ms,
            force,
            &excluded_codex_sessions,
        ) {
            Some(view) => view,
            None => {
                let scanned = codex::scan(
                    &cutoff,
                    &today,
                    now_ms,
                    doc.sources.get(codex::SOURCE_ID),
                    platform_offset,
                    &excluded_codex_sessions,
                );
                doc.sources.insert(
                    codex::SOURCE_ID.to_string(),
                    stamp(scanned.state, now_ms, &today, scanned.complete),
                );
                dirty = true;
                scanned.view
            }
        };
        if let Some(warning) = &attribution_warning {
            append_note(&mut view, warning);
        }
        out.push(view);
    }
    if sources.minimax {
        match cached_view(&doc, minimax::SOURCE_ID, &cutoff, &today, now_ms, force) {
            Some(view) => out.push(view),
            None => {
                let scanned = minimax::scan(
                    &cutoff,
                    &today,
                    doc.sources.get(minimax::SOURCE_ID),
                    platform_offset,
                );
                out.push(scanned.view);
                doc.sources.insert(
                    minimax::SOURCE_ID.to_string(),
                    stamp(scanned.state, now_ms, &today, scanned.complete),
                );
                dirty = true;
            }
        }
    }
    if sources.orca {
        match cached_view(&doc, orca::SOURCE_ID, &cutoff, &today, now_ms, force) {
            Some(view) => out.push(view),
            None => {
                let scanned = orca::scan(&cutoff, &today, doc.sources.get(orca::SOURCE_ID));
                out.push(scanned.view);
                doc.sources.insert(
                    orca::SOURCE_ID.to_string(),
                    stamp(scanned.state, now_ms, &today, scanned.complete),
                );
                dirty = true;
            }
        }
    }

    let coverage = coverage_items();
    for view in &mut out {
        view.coverage = coverage.clone();
    }

    if dirty {
        doc.schema = STATE_SCHEMA;
        doc.retention_days = RETENTION_DAYS;
        doc.last_scanned_at_ms = now_ms;
        // 缓存是派生数据：写失败只丢一次全量重扫，不该阻断调用方。
        state::save_best_effort(&state_path(), &doc);
    }
    out
}

/// 把一句话追加到来源提示里（已有提示就空一格接在后面）。
fn append_note(view: &mut ExternalToolUsage, sentence: &str) {
    view.note = Some(match view.note.take() {
        Some(note) if !note.is_empty() => format!("{note} {sentence}"),
        _ => sentence.to_string(),
    });
}

/// 读 Orca 的 Codex 会话索引（按 `size + mtime` 复用）。
///
/// 返回 `(排除集合, 提示, 缓存是否变了)`。提示只在两种情况下出现：
/// 索引读失败（沿用上一轮排除集合）、或会话列表与日聚合对不上（部分旧会话
/// 无法排除）。两者都**不猜**：不在日志里编数字，也不假装排除完整。
fn refresh_codex_attribution(
    doc: &mut ExternalStateDoc,
) -> (BTreeSet<String>, Option<String>, bool) {
    let Some(root) = orca::user_data_root() else {
        // 没有 Orca userData 根 = 本机没有 Orca 账可排除；这不是错误。
        return (BTreeSet::new(), None, false);
    };
    refresh_codex_attribution_at(doc, &root)
}

/// [`refresh_codex_attribution`] 的可测形态：根目录由调用方给出。
fn refresh_codex_attribution_at(
    doc: &mut ExternalStateDoc,
    root: &std::path::Path,
) -> (BTreeSet<String>, Option<String>, bool) {
    let root_text = root.to_string_lossy().into_owned();
    let path = root.join(orca::CODEX_USAGE_FILE);
    let reset_if_other_root = |doc: &mut ExternalStateDoc| {
        if doc.codex_attribution.root != root_text {
            doc.codex_attribution = CodexAttribution {
                root: root_text.clone(),
                ..Default::default()
            };
            true
        } else {
            false
        }
    };
    let mut changed = reset_if_other_root(doc);

    let meta = match std::fs::metadata(&path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // 文件不存在 = Orca 还没生成 Codex 账，或者用户根本没装 Orca。
            // 此时**不能**沿用旧排除集合：Orca 页签也没有这份 Codex 账，
            // 再排除就会让这些会话在两个页签里都消失。
            if !doc.codex_attribution.session_ids.is_empty()
                || doc.codex_attribution.size != 0
                || doc.codex_attribution.stale
            {
                doc.codex_attribution = CodexAttribution {
                    root: root_text,
                    ..Default::default()
                };
                changed = true;
            }
            return (BTreeSet::new(), None, changed);
        }
        Err(error) => {
            let ids = doc.codex_attribution.session_ids.clone();
            let warning = Some(format!(
                "Orca 的 Codex 会话索引读取失败（{error}）；本轮沿用上次的排除集合。"
            ));
            return (ids, warning, changed);
        }
    };
    let size = meta.len();
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|mtime| mtime.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    if !doc.codex_attribution.stale
        && doc.codex_attribution.size == size
        && doc.codex_attribution.mtime_ms == mtime_ms
    {
        let warning = doc
            .codex_attribution
            .has_unattributed_tokens()
            .then(unattributed_warning);
        return (doc.codex_attribution.session_ids.clone(), warning, changed);
    }

    match orca::read_codex_session_index(&path) {
        Ok(index) => {
            doc.codex_attribution = CodexAttribution {
                root: root_text,
                size,
                mtime_ms,
                session_ids: index.session_ids,
                sessions_total_tokens: index.sessions_total_tokens,
                daily_total_tokens: index.daily_total_tokens,
                stale: false,
            };
            let warning = doc
                .codex_attribution
                .has_unattributed_tokens()
                .then(unattributed_warning);
            (doc.codex_attribution.session_ids.clone(), warning, true)
        }
        Err(reason) => {
            doc.codex_attribution.size = size;
            doc.codex_attribution.mtime_ms = mtime_ms;
            doc.codex_attribution.stale = true;
            (
                doc.codex_attribution.session_ids.clone(),
                Some(format!(
                    "Orca 的 Codex 会话索引读取失败（{reason}）；本轮沿用上次的排除集合。"
                )),
                true,
            )
        }
    }
}

fn unattributed_warning() -> String {
    "Orca 的 Codex 会话列表与日聚合合计不一致；部分旧会话无法按 sessionId 排除。".to_string()
}

/// 这一轮能不能直接用缓存里的账建视图（**不碰磁盘**）。
///
/// `force`（用户点了「刷新」）无视窗口——显式刷新必须真的重扫。
///
/// 窗口内还要满足两件事：还是**同一个本地日历日**（「今日用量」按日历日算，
/// 昨天的缓存里的「今天」是昨天的），以及上一轮**读全了**（没读全就不许把
/// 空账当成「已读过」缓存下来）。
fn cached_view(
    doc: &ExternalStateDoc,
    source: &str,
    cutoff: &str,
    today: &str,
    now_ms: u64,
    force: bool,
) -> Option<ExternalToolUsage> {
    cached_view_excluding(doc, source, cutoff, today, now_ms, force, &BTreeSet::new())
}

/// 带 Codex 归因排除集合的 [`cached_view`]。只有 ChatGPT 页签需要排除集合。
fn cached_view_excluding(
    doc: &ExternalStateDoc,
    source: &str,
    cutoff: &str,
    today: &str,
    now_ms: u64,
    force: bool,
    excluded_codex_sessions: &BTreeSet<String>,
) -> Option<ExternalToolUsage> {
    if force {
        return None;
    }
    let state = doc.sources.get(source)?;
    if !state.freshness.is_fresh(now_ms, today) {
        return None;
    }
    match source {
        codex::SOURCE_ID => Some(codex::view_from_state(
            state,
            cutoff,
            today,
            excluded_codex_sessions,
        )),
        minimax::SOURCE_ID => Some(minimax::view_from_state(state, cutoff, today)),
        orca::SOURCE_ID => Some(orca::view_from_state(state, cutoff, today)),
        _ => None,
    }
}

/// 给一次扫描的结果盖上新鲜度凭据。
fn stamp(
    mut state: ExternalSourceState,
    now_ms: u64,
    today: &str,
    complete: bool,
) -> ExternalSourceState {
    state.freshness = SourceFreshness {
        scanned_at_ms: now_ms,
        scanned_date: today.to_string(),
        complete,
    };
    state
}

/// 本机来源覆盖条。**每个外部页签底部都显示同一份**：它讲的是「这台机器上
/// 我们到底读得到哪些来源」，不是当前页签自己的能力。
///
/// 状态只有四种（前端映射成中文）：`exact` 精确、`quota_only` 仅额度、
/// `no_data` 无数据、`not_installed` 未安装。**状态必须由本机实际数据得出**：
/// 哪个根目录 / 账 / 数据库 / CLI 存在，才给对应的档位；`detail` 里同时写出
/// 检测到的路径或「未检测到」的依据。合计只覆盖标为「精确」的来源。
fn coverage_items() -> Vec<ExternalCoverage> {
    coverage_items_for(coverage_probe())
}

/// 覆盖判定需要探测的本机位置。生产路径由 [`coverage_probe`] 填；测试可以用
/// 临时目录构造，绝不碰用户真实数据目录。
#[derive(Default)]
struct CoverageProbe {
    codex_root: Option<PathBuf>,
    /// `CODEX_HOME` 设了但不是绝对路径：显示路径无效，不回退 `~/.codex`。
    codex_invalid: Option<String>,
    minimax_root: Option<PathBuf>,
    orca_root: Option<PathBuf>,
    /// `Some(依据)` = 检测到 agy 配置或 Antigravity 数据目录。
    antigravity: Option<String>,
    /// Copilot 数据目录（`~/.copilot`）；是否真的存在在判定时查。
    copilot_root: Option<PathBuf>,
    /// Claude Code 数据目录（`CLAUDE_CONFIG_DIR` 或 `~/.claude`）。
    claude_root: Option<PathBuf>,
    /// `CLAUDE_CONFIG_DIR` 设了但不是绝对路径：显示路径无效，不回退 `~/.claude`。
    claude_invalid: Option<String>,
}

fn coverage_probe() -> CoverageProbe {
    let home = paths::dirs_home();
    let (codex_root, codex_invalid) = codex_root_probe();
    let (claude_root, claude_invalid) = claude_config_probe();
    CoverageProbe {
        codex_root,
        codex_invalid,
        minimax_root: minimax_root(),
        orca_root: orca::user_data_root(),
        antigravity: antigravity_evidence(&home),
        copilot_root: Some(home.join(".copilot")),
        claude_root,
        claude_invalid,
    }
}

fn coverage_items_for(probe: CoverageProbe) -> Vec<ExternalCoverage> {
    let (codex_status, codex_detail) = if let Some(invalid) = &probe.codex_invalid {
        (
            "no_data",
            format!(
                "CODEX_HOME 路径无效（{invalid}）：必须是绝对路径，无法检测；未回退到 ~/.codex。"
            ),
        )
    } else {
        let codex_path = probe
            .codex_root
            .clone()
            .unwrap_or_else(|| paths::dirs_home().join(".codex"));
        if codex_path.is_dir() {
            (
                "exact",
                format!(
                    "检测到 Codex 数据目录：{}；读取本机会话，Orca 启动的会话归 Orca 页签。",
                    codex_path.display()
                ),
            )
        } else {
            (
                "not_installed",
                format!("未检测到 Codex 数据目录：{}。", codex_path.display()),
            )
        }
    };
    let codex = ExternalCoverage {
        source: "codex".into(),
        label: "ChatGPT".into(),
        status: codex_status.into(),
        detail: codex_detail,
    };

    let minimax_root = probe
        .minimax_root
        .clone()
        .unwrap_or_else(|| paths::dirs_home().join(".minimax"));
    let minimax_db = minimax_usage_db(&minimax_root);
    let minimax = ExternalCoverage {
        source: "minimax".into(),
        label: "MiniMax".into(),
        status: if minimax_db.is_some() {
            "exact".into()
        } else if minimax_root.is_dir() {
            "no_data".into()
        } else {
            "not_installed".into()
        },
        detail: match &minimax_db {
            Some(db) => format!(
                "检测到 MiniMax 用量库：{}；含 Orca 启动的 mcode，不含本壳另起的实例。",
                db.display()
            ),
            None if minimax_root.is_dir() => format!(
                "检测到 MiniMax 数据目录：{}；但未找到用量库（v2/sqlite/runtime-state.sqlite 或 sqlite.db）。",
                minimax_root.display()
            ),
            None => format!("未检测到 MiniMax 数据目录：{}。", minimax_root.display()),
        },
    };

    let orca_root = probe
        .orca_root
        .clone()
        .unwrap_or_else(|| "Orca userData".into());
    let orca_files = orca_usage_files(&orca_root);
    let orca = ExternalCoverage {
        source: "orca".into(),
        label: "Orca".into(),
        status: if !orca_files.is_empty() {
            "exact".into()
        } else if orca_root.is_dir() {
            "no_data".into()
        } else {
            "not_installed".into()
        },
        detail: if !orca_files.is_empty() {
            format!(
                "检测到 Orca 用量账：{}；OpenCode 与 Orca 启动的 Codex。",
                orca_files
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join("、")
            )
        } else if orca_root.is_dir() {
            format!(
                "检测到 Orca 数据目录：{}；但未找到 OpenCode / Codex 用量账（在 Orca 里打开一次用量页后才会生成）。",
                orca_root.display()
            )
        } else {
            format!("未检测到 Orca 数据目录：{}。", orca_root.display())
        },
    };

    let gemini = ExternalCoverage {
        source: "gemini".into(),
        label: "Gemini".into(),
        status: if probe.antigravity.is_some() {
            "quota_only".into()
        } else {
            "not_installed".into()
        },
        detail: match &probe.antigravity {
            Some(basis) => {
                format!("检测到 Antigravity 数据：{basis}；只有套餐额度，没有逐会话 token。")
            }
            None => "未检测到 agy / Antigravity 数据。".into(),
        },
    };

    let copilot_path = probe
        .copilot_root
        .clone()
        .unwrap_or_else(|| paths::dirs_home().join(".copilot"));
    let copilot = ExternalCoverage {
        source: "copilot".into(),
        label: "Copilot".into(),
        status: if copilot_path.exists() {
            "no_data".into()
        } else {
            "not_installed".into()
        },
        detail: if copilot_path.exists() {
            format!(
                "检测到 Copilot 数据路径：{}；尚未接入本机用量记录。",
                copilot_path.display()
            )
        } else {
            format!("未检测到 Copilot 数据路径：{}。", copilot_path.display())
        },
    };

    let (claude_status, claude_detail) = if let Some(invalid) = &probe.claude_invalid {
        (
            "no_data",
            format!(
                "CLAUDE_CONFIG_DIR 路径无效（{invalid}）：必须是绝对路径，无法检测；未回退到 ~/.claude。"
            ),
        )
    } else {
        let claude_path = probe
            .claude_root
            .clone()
            .unwrap_or_else(|| paths::dirs_home().join(".claude"));
        if claude_path.exists() {
            (
                "no_data",
                format!(
                    "检测到 Claude Code 数据路径：{}；尚未接入 token 统计。",
                    claude_path.display()
                ),
            )
        } else {
            (
                "not_installed",
                format!("未检测到 Claude Code 数据路径：{}。", claude_path.display()),
            )
        }
    };
    let claude = ExternalCoverage {
        source: "claude".into(),
        label: "Claude".into(),
        status: claude_status.into(),
        detail: claude_detail,
    };

    vec![codex, minimax, orca, gemini, copilot, claude]
}

/// MiniMax 用量库：当前版本与老版本二选一，存在即可读。
fn minimax_usage_db(root: &Path) -> Option<PathBuf> {
    ["v2/sqlite/runtime-state.sqlite", "sqlite.db"]
        .into_iter()
        .map(|relative| root.join(relative))
        .find(|path| path.is_file())
}

fn orca_usage_files(root: &Path) -> Vec<PathBuf> {
    [orca::OPENCODE_USAGE_FILE, orca::CODEX_USAGE_FILE]
        .into_iter()
        .map(|name| root.join(name))
        .filter(|path| path.is_file())
        .collect()
}

/// Claude Code 的数据目录：`CLAUDE_CONFIG_DIR`（绝对路径）优先，否则 `~/.claude`。
/// 只认存在性，不读内容。相对路径会被拒绝，覆盖条要显示无效而不是回退默认值。
fn claude_config_probe() -> (Option<PathBuf>, Option<String>) {
    claude_config_probe_from(std::env::var_os("CLAUDE_CONFIG_DIR"), paths::dirs_home())
}

fn claude_config_probe_from(
    config_dir: Option<OsString>,
    home: PathBuf,
) -> (Option<PathBuf>, Option<String>) {
    match config_dir.filter(|value| !value.is_empty()) {
        Some(value) => {
            let path = PathBuf::from(&value);
            if path.is_absolute() {
                (Some(path), None)
            } else {
                (None, Some(value.to_string_lossy().into_owned()))
            }
        }
        None => (Some(home.join(".claude")), None),
    }
}

/// agy / Antigravity 的可读依据：用户确认过的 CLI 配置，或本机 Antigravity
/// 数据目录。两者都没有就按「未安装」处理，不假装有额度可读。
fn antigravity_evidence(home: &Path) -> Option<String> {
    if let Some(credential) = crate::usage::subscription_antigravity::resolved() {
        if let Some(program) = credential.value {
            return Some(format!("已确认 agy CLI：{program}"));
        }
    }
    let candidates = vec![
        home.join(".gemini").join("antigravity"),
        home.join(".antigravity"),
    ];
    #[cfg(target_os = "windows")]
    let candidates = {
        let mut candidates = candidates;
        if let Some(app_data) = std::env::var_os("APPDATA") {
            candidates.push(PathBuf::from(app_data).join("Antigravity"));
        }
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
            candidates.push(PathBuf::from(local_app_data).join("Antigravity"));
        }
        candidates
    };
    candidates
        .into_iter()
        .find(|path| path.is_dir())
        .map(|path| path.display().to_string())
}

/// 设置用户选中的外部来源。
///
/// 权限在 `allow-usage-viewer`（模型用量窗口）。这是**唯一**的写入口：
/// 前端切换页签都走它，选中来源按壳模式持久化。
#[tauri::command]
pub async fn set_usage_external_sources(
    sources: ExternalSources,
) -> Result<ExternalSources, String> {
    crate::commands::blocking(move || save_sources(sources)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::attribution::{ATTRIBUTION_LEGACY, ATTRIBUTION_OWN_YEAR};

    #[test]
    fn codex_root_follows_codex_home_then_home_dot_codex() {
        // 断言里的字面路径必须**在本平台也是绝对路径**：`is_absolute` 在 Windows
        // 上要求盘符前缀，`/Users/...` 只算「有根」不算「绝对」——照抄 Unix 字面量
        // 的这版测试在 Windows CI 上必红（2026-10-25 连红 11 次的正是它，本地
        // macOS 全绿掩盖了这一点）。
        let (home, custom) = if cfg!(target_os = "windows") {
            (
                PathBuf::from(r"C:\Users\tester"),
                PathBuf::from(r"C:\codex-data"),
            )
        } else {
            (PathBuf::from("/Users/tester"), PathBuf::from("/opt/codex"))
        };
        assert_eq!(
            codex_root_from(None, home.clone()),
            Some(home.join(".codex"))
        );
        assert_eq!(
            codex_root_from(Some(custom.clone().into_os_string()), home.clone()),
            Some(custom)
        );
        // 空串视作没设——否则 `CODEX_HOME=` 会把根目录解析成相对路径。
        assert_eq!(
            codex_root_from(Some(OsString::new()), home.clone()),
            Some(home.join(".codex"))
        );
        // 相对路径直接拒绝：读别人产品的目录，猜错比读不到更糟。
        assert_eq!(
            codex_root_from(Some(OsString::from("relative")), home),
            None
        );
    }

    /// 造一份「刚扫过、读全了」的缓存文档。
    fn fresh_doc(now_ms: u64, today: &str) -> ExternalStateDoc {
        let mut days: BTreeMap<String, BTreeMap<String, ExternalModelDay>> = BTreeMap::new();
        days.entry("2026-10-24".to_string()).or_default().insert(
            "codex/gpt".to_string(),
            ExternalModelDay {
                requests: 2,
                tokens: 300,
                input: 100,
                output: 50,
                cache_read: 150,
                cache_write: 0,
                estimated_cost_usd: None,
            },
        );
        ExternalStateDoc {
            schema: STATE_SCHEMA,
            retention_days: RETENTION_DAYS,
            last_scanned_at_ms: now_ms,
            sources: BTreeMap::from([(
                codex::SOURCE_ID.to_string(),
                ExternalSourceState {
                    root: "/tmp/codex".to_string(),
                    files: BTreeMap::from([(
                        "sessions/a.jsonl.zst".to_string(),
                        ExternalFileEntry {
                            size: 1,
                            mtime_ms: 1,
                            days,
                            ..Default::default()
                        },
                    )]),
                    tables: BTreeMap::new(),
                    orca: Default::default(),
                    freshness: SourceFreshness {
                        scanned_at_ms: now_ms,
                        scanned_date: today.to_string(),
                        complete: true,
                    },
                },
            )]),
            codex_attribution: Default::default(),
        }
    }

    fn coverage_item<'a>(items: &'a [ExternalCoverage], source: &str) -> &'a ExternalCoverage {
        items
            .iter()
            .find(|item| item.source == source)
            .unwrap_or_else(|| panic!("覆盖条缺 {source}"))
    }

    /// 覆盖条：状态必须由本机实际数据得出，数据不存在时显示未安装 / 无数据。
    ///
    /// 这是复审指出的关键：不能把 ChatGPT / MiniMax / Orca / Gemini / Copilot
    /// 写死成精确或仅额度。测试用临时目录构造 probe，不碰用户真实数据。
    #[test]
    fn coverage_bar_is_derived_from_local_data_presence() {
        let home = std::env::temp_dir().join(format!(
            "dsh-xlink-usage-coverage-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();

        let probe = |home: &Path| CoverageProbe {
            codex_root: Some(home.join(".codex")),
            codex_invalid: None,
            minimax_root: Some(home.join(".minimax")),
            orca_root: Some(home.join("orca")),
            antigravity: None,
            copilot_root: Some(home.join(".copilot")),
            claude_root: Some(home.join(".claude")),
            claude_invalid: None,
        };

        // 什么都没装：六项都必须是未安装，且依据里写出探测位置。
        let empty = coverage_items_for(probe(&home));
        for source in ["codex", "minimax", "orca", "gemini", "copilot", "claude"] {
            assert_eq!(
                coverage_item(&empty, source).status,
                "not_installed",
                "{source} 数据不存在时不能假装已安装"
            );
            assert!(
                coverage_item(&empty, source).detail.contains("未检测到"),
                "{source} 要写出未检测到的依据：{}",
                coverage_item(&empty, source).detail
            );
        }

        // 把 data source 逐个造出来：每个状态都必须跟着实际存在性变化。
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::create_dir_all(home.join(".minimax/v2/sqlite")).unwrap();
        std::fs::write(home.join(".minimax/v2/sqlite/runtime-state.sqlite"), b"").unwrap();
        std::fs::create_dir_all(home.join("orca")).unwrap();
        std::fs::write(home.join("orca").join(orca::OPENCODE_USAGE_FILE), b"{}").unwrap();
        std::fs::write(home.join("orca").join(orca::CODEX_USAGE_FILE), b"{}").unwrap();
        std::fs::create_dir_all(home.join(".copilot")).unwrap();

        let installed = coverage_items_for(CoverageProbe {
            antigravity: Some("测试 Antigravity 数据目录".into()),
            ..probe(&home)
        });
        assert_eq!(coverage_item(&installed, "codex").status, "exact");
        assert_eq!(coverage_item(&installed, "minimax").status, "exact");
        assert_eq!(coverage_item(&installed, "orca").status, "exact");
        assert_eq!(coverage_item(&installed, "gemini").status, "quota_only");
        assert_eq!(coverage_item(&installed, "copilot").status, "no_data");
        assert_eq!(coverage_item(&installed, "claude").status, "not_installed");
        assert!(coverage_item(&installed, "codex")
            .detail
            .contains("检测到 Codex 数据目录"));
        assert!(
            coverage_item(&installed, "minimax")
                .detail
                .contains("含 Orca 启动的 mcode"),
            "MiniMax 口径要明确包含 Orca 启动的 mcode"
        );
        assert!(coverage_item(&installed, "orca")
            .detail
            .contains("检测到 Orca 用量账"));
        assert!(coverage_item(&installed, "gemini")
            .detail
            .contains("没有逐会话 token"));
        assert!(coverage_item(&installed, "copilot")
            .detail
            .contains("尚未接入"));

        // 已装 Claude、但未接入：已安装目录存在 ⇒ 无数据；不是未安装。
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        let claude = coverage_items_for(probe(&home));
        assert_eq!(coverage_item(&claude, "claude").status, "no_data");
        assert!(coverage_item(&claude, "claude")
            .detail
            .contains("尚未接入 token 统计"));

        // 数据目录在、但用量库 / 账本不在：无数据，不能报「精确」。
        let no_data_home = home.join("no-data");
        std::fs::create_dir_all(no_data_home.join(".minimax")).unwrap();
        std::fs::create_dir_all(no_data_home.join("orca")).unwrap();
        let no_data = coverage_items_for(CoverageProbe {
            codex_root: Some(no_data_home.join(".codex")),
            codex_invalid: None,
            minimax_root: Some(no_data_home.join(".minimax")),
            orca_root: Some(no_data_home.join("orca")),
            antigravity: None,
            copilot_root: Some(no_data_home.join(".copilot")),
            claude_root: Some(no_data_home.join(".claude")),
            claude_invalid: None,
        });
        assert_eq!(coverage_item(&no_data, "minimax").status, "no_data");
        assert_eq!(coverage_item(&no_data, "orca").status, "no_data");
        assert!(coverage_item(&no_data, "minimax")
            .detail
            .contains("未找到用量库"));
        assert!(coverage_item(&no_data, "orca")
            .detail
            .contains("未找到 OpenCode / Codex 用量账"));

        let _ = std::fs::remove_dir_all(&home);
    }

    /// `CODEX_HOME` / `CLAUDE_CONFIG_DIR` 设成相对路径时，覆盖条要显示
    /// 「路径无效/无法检测」，**不能**偷偷回退 `~/.codex` / `~/.claude`。
    #[test]
    fn coverage_invalid_env_paths_are_not_silently_replaced_by_defaults() {
        let home = std::env::temp_dir().join(format!(
            "dsh-xlink-usage-invalid-paths-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::create_dir_all(home.join(".claude")).unwrap();

        // 纯函数这一层：相对路径返回 None + 原始值，默认路径只在未设置时出现。
        let (root, invalid) =
            codex_root_probe_from(Some(OsString::from("relative/codex")), home.clone());
        assert_eq!(root, None, "相对 CODEX_HOME 不能被当成有效路径");
        assert_eq!(invalid.as_deref(), Some("relative/codex"));
        let (root, invalid) = codex_root_probe_from(None, home.clone());
        assert_eq!(root, Some(home.join(".codex")));
        assert_eq!(invalid, None);

        let (root, invalid) =
            claude_config_probe_from(Some(OsString::from("relative/claude")), home.clone());
        assert_eq!(root, None, "相对 CLAUDE_CONFIG_DIR 不能被当成有效路径");
        assert_eq!(invalid.as_deref(), Some("relative/claude"));
        let (root, invalid) = claude_config_probe_from(None, home.clone());
        assert_eq!(root, Some(home.join(".claude")));
        assert_eq!(invalid, None);

        let items = coverage_items_for(CoverageProbe {
            codex_root: None,
            codex_invalid: Some("relative/codex".into()),
            minimax_root: Some(home.join(".minimax")),
            orca_root: Some(home.join("orca")),
            antigravity: None,
            copilot_root: Some(home.join(".copilot")),
            claude_root: None,
            claude_invalid: Some("relative/claude".into()),
        });
        let codex = coverage_item(&items, "codex");
        assert_eq!(codex.status, "no_data");
        assert!(
            codex.detail.contains("CODEX_HOME 路径无效"),
            "{}",
            codex.detail
        );
        assert!(
            codex.detail.contains("未回退到 ~/.codex"),
            "{}",
            codex.detail
        );
        let claude = coverage_item(&items, "claude");
        assert_eq!(claude.status, "no_data");
        assert!(
            claude.detail.contains("CLAUDE_CONFIG_DIR 路径无效"),
            "{}",
            claude.detail
        );
        assert!(
            claude.detail.contains("未回退到 ~/.claude"),
            "{}",
            claude.detail
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    /// Orca Codex 账的 `sessions` 为空、日聚合非空时，ChatGPT 页签也必须
    /// 把差额说出来；不能因为「会话列表是空的」就放过。
    #[test]
    fn codex_attribution_flags_empty_sessions_with_daily_aggregates() {
        let dir = std::env::temp_dir().join(format!(
            "dsh-xlink-usage-attribution-empty-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(orca::CODEX_USAGE_FILE),
            serde_json::to_vec(&serde_json::json!({
                "schemaVersion": 7,
                "sessions": [],
                "dailyAggregates": [{
                    "day": "2026-12-05",
                    "model": "gpt-6.2-sol",
                    "eventCount": 1,
                    "totalTokens": 10
                }]
            }))
            .unwrap(),
        )
        .unwrap();

        let mut doc = ExternalStateDoc::default();
        let (ids, warning, changed) = refresh_codex_attribution_at(&mut doc, &dir);
        assert!(ids.is_empty());
        assert!(changed);
        assert!(doc.codex_attribution.has_unattributed_tokens());
        assert!(warning
            .as_deref()
            .unwrap_or_default()
            .contains("会话列表与日聚合合计不一致"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Orca Codex 会话索引：按大小 + mtime 缓存；读失败沿用上一轮排除集合；
    /// 文件消失时清空（Orca 页签也没有这份账了，不能把会话从两边同时抹掉）。
    #[test]
    fn codex_attribution_index_caches_excludes_and_survives_read_failures() {
        let dir = std::env::temp_dir().join(format!(
            "dsh-xlink-usage-attribution-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(orca::CODEX_USAGE_FILE);
        let session_id = "01a24429-109e-7900-8d57-b5b34c6ce2d9";
        std::fs::write(
            &path,
            serde_json::to_vec(&serde_json::json!({
                "schemaVersion": 7,
                "sessions": [{ "sessionId": session_id, "totalTokens": 10 }],
                "dailyAggregates": [{
                    "day": "2026-12-05",
                    "model": "gpt-6.2-sol",
                    "eventCount": 1,
                    "totalTokens": 10
                }]
            }))
            .unwrap(),
        )
        .unwrap();

        let mut doc = ExternalStateDoc::default();
        let (ids, warning, changed) = refresh_codex_attribution_at(&mut doc, &dir);
        assert!(changed, "第一次读索引要落缓存");
        assert!(warning.is_none());
        assert!(ids.contains(session_id));

        let (again, warning, changed) = refresh_codex_attribution_at(&mut doc, &dir);
        assert_eq!(again, ids);
        assert!(warning.is_none());
        assert!(!changed, "大小 + mtime 没变就不该重写缓存");

        std::fs::write(&path, b"{ not json").unwrap();
        let (kept, warning, changed) = refresh_codex_attribution_at(&mut doc, &dir);
        assert_eq!(kept, ids, "读失败沿用上一轮排除集合");
        assert!(changed);
        assert!(doc.codex_attribution.stale);
        assert!(warning
            .as_deref()
            .unwrap_or_default()
            .contains("沿用上次的排除集合"));

        std::fs::remove_file(&path).unwrap();
        let (empty, warning, changed) = refresh_codex_attribution_at(&mut doc, &dir);
        assert!(empty.is_empty(), "文件消失就不能再排除这些会话");
        assert!(warning.is_none());
        assert!(changed);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 旧版三个勾选框 → 单选页签：第一个为 true 的来源被保留，全 false 时
    /// 默认 ChatGPT。顺序必须与前端 `EXTERNAL_SOURCE_TABS` 一致。
    #[test]
    fn old_multi_source_preferences_migrate_to_the_first_selected_tab() {
        assert_eq!(
            ExternalSources {
                codex: true,
                minimax: true,
                orca: true,
            }
            .single_selection(),
            ExternalSources {
                codex: true,
                ..Default::default()
            }
        );
        assert_eq!(
            ExternalSources {
                codex: false,
                minimax: true,
                orca: true,
            }
            .single_selection(),
            ExternalSources {
                minimax: true,
                ..Default::default()
            }
        );
        assert_eq!(
            ExternalSources {
                codex: false,
                minimax: false,
                orca: true,
            }
            .single_selection(),
            ExternalSources {
                orca: true,
                ..Default::default()
            }
        );
        assert_eq!(
            ExternalSources::default().single_selection(),
            ExternalSources {
                codex: true,
                ..Default::default()
            },
            "全 false 的旧设置默认选中 ChatGPT，不能丢成「哪个来源都不选」"
        );
    }

    /// 迁移结果要真的落盘：下次打开不能又按旧的多选文件扫一遍。
    #[test]
    fn saved_sources_persist_the_migrated_single_selection() {
        let home = std::env::temp_dir().join(format!(
            "dsh-xlink-usage-sources-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&home);
        let guard = crate::tests::scoped_xlink_home(&home);
        let path = sources_path();
        std::fs::create_dir_all(path.parent().expect("应能解析父目录")).unwrap();
        std::fs::write(
            &path,
            "{\n  \"codex\": false,\n  \"minimax\": true,\n  \"orca\": true\n}\n",
        )
        .unwrap();

        let saved = saved_sources();
        assert_eq!(
            saved,
            ExternalSources {
                minimax: true,
                ..Default::default()
            },
            "旧文件里第一个为 true 的来源是 MiniMax"
        );
        assert_eq!(
            state::load_lossy::<ExternalSources>(&path),
            saved,
            "迁移后的单来源必须写回磁盘，不能每次读取都重新解释旧文件"
        );

        drop(guard);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn audit_old_window_cannot_expand_saved_consent() {
        let saved = ExternalSources {
            codex: false,
            minimax: true,
            orca: false,
        };
        assert_eq!(saved.allowed_for(None), saved);
        assert!(!saved
            .allowed_for(Some(ExternalSources {
                codex: true,
                minimax: false,
                orca: true,
            }))
            .any());
        // Orca 也受同一道许可闸约束：已保存里没勾，请求里勾了也不能扫。
        let orca_only = ExternalSources {
            codex: false,
            minimax: false,
            orca: true,
        };
        assert_eq!(
            orca_only.allowed_for(Some(orca_only)),
            orca_only,
            "用户显式选中 Orca 后才允许扫"
        );
        assert!(!ExternalSources::default()
            .allowed_for(Some(orca_only))
            .any());
    }

    const NOW: u64 = 1_792_876_800_000;

    /// 窗口内：**吃缓存建视图，一个字节都不碰磁盘**。
    ///
    /// 这条钉的是「连着开两次窗 = 两次真扫」那个缺口：外部来源的扫描不是免费
    /// 的（MiniMax 那张表全量扫要 1s 上下），窗口内必须直接用缓存。
    #[test]
    fn a_fresh_cache_serves_the_view_without_touching_the_disk() {
        let doc = fresh_doc(NOW, "2026-10-24");
        let view = cached_view(
            &doc,
            codex::SOURCE_ID,
            "2026-10-01",
            "2026-10-24",
            NOW,
            false,
        )
        .expect("窗口内的缓存应当直接建视图");
        assert_eq!(view.tokens, 300);
        assert_eq!(view.requests, 2);
    }

    #[test]
    fn a_fresh_response_ledger_is_deduplicated_on_repeated_views() {
        let mut doc = fresh_doc(NOW, "2026-10-24");
        let state = doc.sources.get_mut(codex::SOURCE_ID).unwrap();
        let responses = BTreeMap::from([(
            "response-id".into(),
            (
                "2026-10-24".into(),
                "codex/gpt".into(),
                ExternalModelDay {
                    requests: 1,
                    tokens: 12,
                    ..Default::default()
                },
            ),
        )]);
        state
            .files
            .get_mut("sessions/a.jsonl.zst")
            .unwrap()
            .responses = responses.clone();
        state.files.insert(
            "sessions/fork.jsonl.zst".into(),
            ExternalFileEntry {
                responses,
                ..Default::default()
            },
        );
        for _ in 0..2 {
            let view = cached_view(
                &doc,
                codex::SOURCE_ID,
                "2026-10-01",
                "2026-10-24",
                NOW,
                false,
            )
            .unwrap();
            assert_eq!(view.requests, 3);
            assert_eq!(view.tokens, 312);
        }
    }

    /// 用户点了「刷新」：**无视窗口**，必须真扫。
    #[test]
    fn an_explicit_refresh_ignores_the_freshness_window() {
        let doc = fresh_doc(NOW, "2026-10-24");
        assert!(
            cached_view(
                &doc,
                codex::SOURCE_ID,
                "2026-10-01",
                "2026-10-24",
                NOW,
                true
            )
            .is_none(),
            "显式刷新必须无视新鲜度窗口"
        );
    }

    /// 出了窗口：必须真扫。
    #[test]
    fn a_cache_older_than_the_window_is_not_served() {
        let doc = fresh_doc(NOW, "2026-10-24");
        let later = NOW + FRESH_SCAN_INTERVAL_MS;
        assert!(
            cached_view(
                &doc,
                codex::SOURCE_ID,
                "2026-10-01",
                "2026-10-24",
                later,
                false
            )
            .is_none(),
            "窗口外必须重扫"
        );
    }

    /// **跨了本地日历日**：缓存里的「今天」已经是昨天，必须作废。
    ///
    /// 新鲜度窗口按毫秒算（90s），而「今日用量」按日历日算——23:59:50 扫的
    /// 缓存，00:00:10 拿来用，「今日」就整整差了一天。
    #[test]
    fn a_cache_from_another_day_is_not_served() {
        let doc = fresh_doc(NOW, "2026-10-24");
        assert!(
            cached_view(
                &doc,
                codex::SOURCE_ID,
                "2026-10-01",
                "2026-10-25",
                NOW,
                false
            )
            .is_none(),
            "跨了日历日的缓存必须作废"
        );
    }

    /// 上一轮**没读全**：不许当新鲜缓存用。
    ///
    /// 空账一旦被当成「已读过」缓存下来，那个来源的用量会从此一直是 0
    /// （2026-10-24 评审在 Codex 侧踩过同一个坑，那边是逐文件标 `stale`）。
    #[test]
    fn an_incomplete_scan_is_never_served_as_fresh() {
        let mut doc = fresh_doc(NOW, "2026-10-24");
        if let Some(state) = doc.sources.get_mut(codex::SOURCE_ID) {
            state.freshness.complete = false;
        }
        assert!(
            cached_view(
                &doc,
                codex::SOURCE_ID,
                "2026-10-01",
                "2026-10-24",
                NOW,
                false
            )
            .is_none(),
            "没读全的一轮不许被当成新鲜缓存"
        );
    }

    /// Orca 也走同一道新鲜度窗口：窗口内从缓存建视图，不碰它的 JSON。
    #[test]
    fn a_fresh_orca_cache_serves_the_orca_view() {
        let mut doc = fresh_doc(NOW, "2026-10-24");
        doc.sources.insert(
            orca::SOURCE_ID.to_string(),
            ExternalSourceState {
                root: "/tmp/orca".to_string(),
                orca: orca::State {
                    opencode: orca::Ledger {
                        days: BTreeMap::from([(
                            "2026-10-24".to_string(),
                            BTreeMap::from([(
                                "opencode-go/deepseek".to_string(),
                                ExternalModelDay {
                                    requests: 1,
                                    tokens: 42,
                                    ..Default::default()
                                },
                            )]),
                        )]),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                freshness: SourceFreshness {
                    scanned_at_ms: NOW,
                    scanned_date: "2026-10-24".to_string(),
                    complete: true,
                },
                ..Default::default()
            },
        );
        let view = cached_view(
            &doc,
            orca::SOURCE_ID,
            "2026-10-01",
            "2026-10-24",
            NOW,
            false,
        )
        .expect("窗口内的 Orca 缓存应当直接建视图");
        assert_eq!(view.tokens, 42);
        assert_eq!(view.source, "orca");
    }

    /// 没有缓存的那个来源：不能拿别的来源的缓存凑数。
    #[test]
    fn a_source_without_a_cache_is_never_served() {
        let doc = fresh_doc(NOW, "2026-10-24");
        assert!(
            cached_view(
                &doc,
                minimax::SOURCE_ID,
                "2026-10-01",
                "2026-10-24",
                NOW,
                false
            )
            .is_none(),
            "没扫过的来源必须真扫"
        );
    }

    #[test]
    fn window_dates_covers_the_whole_window_including_today() {
        let dates = window_dates("2026-07-27", "2026-10-24");
        assert_eq!(dates.len(), 90);
        assert_eq!(dates.first().map(String::as_str), Some("2026-07-27"));
        assert_eq!(dates.last().map(String::as_str), Some("2026-10-24"));
    }

    #[test]
    fn derive_view_sums_models_and_zero_fills_the_window() {
        let mut days: BTreeMap<String, BTreeMap<String, ExternalModelDay>> = BTreeMap::new();
        days.entry("2026-10-23".to_string()).or_default().insert(
            "minimax/MiniMax-M3".to_string(),
            ExternalModelDay {
                requests: 2,
                tokens: 300,
                input: 100,
                output: 50,
                cache_read: 150,
                cache_write: 0,
                estimated_cost_usd: None,
            },
        );
        let view = derive_view(
            "MiniMax",
            "minimax",
            "/tmp/x",
            0,
            &days,
            "2026-10-20",
            "2026-10-24",
        );
        assert_eq!(view.tokens, 300);
        assert_eq!(view.requests, 2);
        assert_eq!(view.active_days, 1);
        assert_eq!(view.days.len(), 5, "窗口内的每一天都要有一格");
        assert_eq!(view.days[0].date, "2026-10-20");
        assert_eq!(view.days[0].tokens, 0, "零日补零");
        assert_eq!(view.days[3].tokens, 300);
        assert_eq!(view.models.len(), 1);
        assert_eq!(view.models[0].provider, "minimax");
        assert_eq!(view.models[0].model, "MiniMax-M3");
    }

    #[test]
    fn derive_view_drops_days_outside_the_window() {
        let mut days: BTreeMap<String, BTreeMap<String, ExternalModelDay>> = BTreeMap::new();
        days.entry("2026-01-01".to_string()).or_default().insert(
            "codex/gpt".to_string(),
            ExternalModelDay {
                requests: 1,
                tokens: 999,
                ..Default::default()
            },
        );
        let view = derive_view(
            "Codex",
            "codex",
            "/tmp/y",
            1,
            &days,
            "2026-10-20",
            "2026-10-24",
        );
        assert_eq!(view.tokens, 0, "窗口外的账不进汇总");
        assert_eq!(view.days.len(), 5);
    }

    /// 序列化出来的字段名是**跨语言契约**：前端模板按这些名字读
    /// （`src.tokens` / `m.provider` / `row.date`…）。改名时前端不会报任何错——
    /// `{{ formatTokens(undefined) }}` 渲染成 "0"，界面看着「用量是 0」，实则字段
    /// 对不上。前端那侧有对应的判据（`ui/test/usageExternal.test.js`），这里是
    /// 后端这侧把字段清单钉住，两边各钉一头。
    ///
    /// **改名时两处一起改**：这里钉的字段清单，和 `UsageWindow.vue` 里的读法。
    #[test]
    fn serialized_field_names_are_the_cross_language_contract() {
        let tool = serde_json::to_value(ExternalToolUsage {
            source: "codex".into(),
            label: "Codex".into(),
            source_path: "/tmp/y".into(),
            tracked_files: 1,
            tokens: 2,
            requests: 3,
            input: 4,
            output: 5,
            cache_read: 6,
            cache_write: 7,
            active_days: 8,
            excluded_sessions: 1,
            unmatched_sessions: 1,
            unidentified_files: 1,
            coverage: vec![ExternalCoverage {
                source: "gemini".into(),
                label: "Gemini".into(),
                status: "quota_only".into(),
                detail: "只有额度".into(),
            }],
            models: Vec::new(),
            projects: Vec::new(),
            days: Vec::new(),
            note: None,
        })
        .expect("序列化成 JSON");
        let mut tool_keys: Vec<&str> = tool
            .as_object()
            .expect("是个对象")
            .keys()
            .map(|k| k.as_str())
            .collect();
        tool_keys.sort_unstable();
        assert_eq!(
            tool_keys,
            vec![
                "active_days",
                "cache_read",
                "cache_write",
                "coverage",
                "days",
                "excluded_sessions",
                "input",
                "label",
                "models",
                "note",
                "output",
                "requests",
                "source",
                "source_path",
                "tokens",
                "tracked_files",
                "unidentified_files",
                "unmatched_sessions",
            ],
            "ExternalToolUsage 的字段名是对外契约，改名要连前端一起改"
        );

        let model = serde_json::to_value(ExternalModelUsage {
            key: "openai/gpt".into(),
            provider: "openai".into(),
            model: "gpt".into(),
            requests: 1,
            tokens: 2,
            input: 3,
            output: 4,
            cache_read: 5,
            cache_write: 6,
            estimated_cost_usd: None,
        })
        .expect("序列化成 JSON");
        let mut model_keys: Vec<&str> = model
            .as_object()
            .expect("是个对象")
            .keys()
            .map(|k| k.as_str())
            .collect();
        model_keys.sort_unstable();
        assert_eq!(
            model_keys,
            vec![
                "cache_read",
                "cache_write",
                "input",
                "key",
                "model",
                "output",
                "provider",
                "requests",
                "tokens",
            ],
            "ExternalModelUsage 的字段名是对外契约"
        );

        let day = serde_json::to_value(ExternalDayUsage {
            date: "2026-10-24".into(),
            tokens: 1,
            requests: 2,
            models: BTreeMap::new(),
        })
        .expect("序列化成 JSON");
        let mut day_keys: Vec<&str> = day
            .as_object()
            .expect("是个对象")
            .keys()
            .map(|k| k.as_str())
            .collect();
        day_keys.sort_unstable();
        assert_eq!(
            day_keys,
            vec!["date", "models", "requests", "tokens"],
            "ExternalDayUsage 的字段名是对外契约"
        );
    }

    /// 口径变了：**只重算偏移确实变过的那几天**。
    ///
    /// 合成规则下 2024 年的基准差从 -5h 变成 -4h ⇒ 2024 年每一天的本地午夜
    /// 都挪了 ⇒ 那 366 天都要重算；2025 年的午夜没挪 ⇒ 一个字节都不必动。
    /// 这就是「精准重算」的判据：不是无条件整表重扫。
    #[test]
    fn only_the_days_whose_midnight_moved_are_affected() {
        let shift = attribution_shift(
            ATTRIBUTION_LEGACY,
            ATTRIBUTION_OWN_YEAR,
            "2024-01-01",
            "2024-12-31",
            shifted_zone_offset,
        );
        assert_eq!(
            shift
                .days
                .iter()
                .filter(|day| day.starts_with("2024"))
                .count(),
            366,
            "2024 年每一天的午夜都挪了：{:?}",
            shift.days
        );
        assert!(
            !shift.days.iter().any(|day| day.starts_with("2025")),
            "2025 年的午夜没挪，不必重算：{:?}",
            shift.days
        );
        assert!(
            !shift.days.iter().any(|day| day.starts_with("2023-06")),
            "2023 年 6 月的午夜没挪，不必重算：{:?}",
            shift.days
        );
        assert_eq!(
            shift.spans.len(),
            1,
            "连续受影响的日子合成一段回读区间：{:?}",
            shift.spans
        );
    }

    /// 口径没变 ⇒ 没有要重算的时段（不做无用功，也不回读来源）。
    #[test]
    fn an_unchanged_attribution_rule_marks_nothing() {
        let same = attribution_shift(
            ATTRIBUTION_LEGACY,
            ATTRIBUTION_LEGACY,
            "2024-01-01",
            "2024-12-31",
            shifted_zone_offset,
        );
        assert!(same.days.is_empty(), "口径没变就没有要重算的日子");
        assert!(same.spans.is_empty(), "口径没变就不该回读任何时段");
        // **自带对照**：同一套规则下，口径不一致的那一年**要**算出要重算的
        // 日子。没有这条对照，「shift 永远返回空」也能让本条判据变绿。
        let changed = attribution_shift(
            ATTRIBUTION_LEGACY,
            ATTRIBUTION_OWN_YEAR,
            "2024-01-01",
            "2024-12-31",
            shifted_zone_offset,
        );
        assert!(
            !changed.days.is_empty(),
            "对照：口径变了的日子必须被算出来，否则这条判据是恒绿的"
        );

        // 两版口径在 2025 年结果一致（那年没改基准差）⇒ 同样不用重算。
        let unchanged_year = attribution_shift(
            ATTRIBUTION_LEGACY,
            ATTRIBUTION_OWN_YEAR,
            "2025-01-01",
            "2025-12-31",
            shifted_zone_offset,
        );
        assert!(
            unchanged_year.days.is_empty(),
            "偏移没变过的时段不必重算：{:?}",
            unchanged_year.days
        );
    }

    /// 窗口末日的右边界挪动时，重算要覆盖午夜两侧的完整日桶。
    #[test]
    fn trailing_midnight_shift_rebuilds_both_full_buckets() {
        let shift = attribution_shift(
            ATTRIBUTION_LEGACY,
            ATTRIBUTION_OWN_YEAR,
            "2024-06-01",
            "2024-06-14",
            crate::usage::attribution::one_day_shifted_offset,
        );
        assert_eq!(
            shift.days.iter().map(String::as_str).collect::<Vec<_>>(),
            vec!["2024-06-14", "2024-06-15"]
        );
        assert_eq!(
            shift.spans,
            vec![(
                time::macros::datetime!(2024-06-14 05:00 UTC).unix_timestamp() * 1000,
                time::macros::datetime!(2024-06-16 05:00 UTC).unix_timestamp() * 1000,
            )]
        );
    }
}
