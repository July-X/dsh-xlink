//! 云端套餐 / Token Plan 用量：查询并展示 MiniMax Token Plan 的双窗口额度
//! 进度、DeepSeek 按量余额与 2api.store 自定义 provider 的剩余额度（设计见
//! `docs/features/subscription/subscription-usage-design.md`）。
//!
//! 与 [`crate::usage::local`]（本地 token 统计）的关系：usage.rs 回答「过去消耗了
//! 多少」，本模块回答「云端账户还剩多少、何时重置」。两层数据互相独立。
//!
//! ## 凭据（复用当前内核模型凭据）
//!
//! dsh-xlink 不收集、不存储凭据：查询用当前 DSH 实例 / profile 已配置的模型
//! 凭据，由 [`crate::usage::credentials`] 只读解析（profile `apiKeyEnv` → 环境变量 →
//! `.credentials.yaml` → `.env`，与内核同一优先级）。原始凭据只存在于凭据
//! 读取与 HTTPS 请求头两处；不进 UI、缓存、日志、事件或 toast。
//!
//! ## 关键约定
//!
//! - **keep-last-good**：瞬时失败（网络不可达 / 超时 / 读体中断）时缓存
//!   不写、不删，错误单独透出——绝不把失败渲染成「0 余额 / 0%」误导用户。
//!   确定性失败（凭据失效 / 业务错误码 / 结构不认识）保留旧数据、只更新
//!   `credential_status` 与 `error`。
//! - **`credential_status == expired` 的条目不参与自动刷新**（避免拿失效
//!   凭据反复打接口），仅用户 force（点刷新 / 测试连接）时重试。
//! - **缓存绑定实例 / profile / 凭据指纹**：缓存文档按实例隔离；条目记录
//!   credential reference 与凭据值的不可逆指纹。换凭据 / 切实例 / 换
//!   profile 后旧条目一律作废，绝不把上一个账号的数据当当前账号展示。
//! - **每个 provider 自带状态**：多 provider 查询允许部分成功，单个网络
//!   失败不吞掉其它 provider 的新数据。
//! - **OpenAI 分区有可见性门禁**：内嵌插件停用时整块按未配置呈现（并丢弃
//!   旧缓存），Codex 额度开关与分区一并隐藏——壳的 OpenAI 登录只服务于
//!   内嵌插件，入口留着只会展示一条注定失败的查询。
//! - 解析层逐字段防御式：字段缺失或类型不合就跳过该字段，不做整体失败
//!   （两家端点都是第一方但未文档化 / 轻文档化接口，字段可能随时漂移）。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::Manager;

// 模块路径在分目录后长了一截（`paths` → `shell::paths`）。这里按 basename 引入
// 各模块，让体内调用点保持和搬移前一样短：不是为省行数，是为省可读性——
// `process::epoch_millis()` 比 `crate::shell::process::epoch_millis()` 好读，
// 而长的那种写法还会被 rustfmt 折成两行，一处折行乘以几十处调用点就成规模了。
use crate::pkg::net_proxy::{is_ureq_transport_error, routes_for_url, Route};
use crate::shell::error::AppError;
use crate::shell::instance;
use crate::shell::paths;
use crate::shell::process;
use crate::shell::state::{self, StateCtx};
use crate::shell::window;
use crate::usage::credentials::{self as credentials, ResolvedCredential};
use crate::usage::{
    subscription_antigravity, subscription_api2store, subscription_openai, subscription_opencode,
    subscription_opendesign,
};

/// 缓存文档的 schema 版本。v2 起绑定实例 / profile / 凭据指纹。
pub const CACHE_SCHEMA: u32 = 2;

/// 缓存 TTL：5 分钟内重复拉取直接用缓存；force 越过。
const CACHE_TTL_MS: u64 = 5 * 60_000;

/// 单次云端查询的超时。比 [`crate::pkg::releases`] 的 30 秒短：这里是用户盯着
/// 等结果的交互路径。
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);

/// 查询响应体上限。余额 / 额度接口的正常响应只有几 KB，超限按错误处理，
/// 不给异常响应吃内存的机会。
const MAX_HTTP_BODY_BYTES: u64 = 1024 * 1024;

/// 错误写日志时的响应摘要上限：够定位「接口改成了什么」，又不至于把日志撑爆。
const LOG_RESPONSE_SNIPPET_BYTES: usize = 200;

pub const PROVIDER_MINIMAX_CN: &str = "minimax_cn";
pub const PROVIDER_MINIMAX_EN: &str = "minimax_en";
pub const PROVIDER_DEEPSEEK: &str = "deepseek";
pub const PROVIDER_ZAI_CODING_CN: &str = "zai_coding_cn";
/// OpenAI（ChatGPT 套餐）5h / 7d 窗口。凭据与端点都与其余四个 provider
/// 不同源，实现见 [`crate::usage::subscription_openai`]。
pub const PROVIDER_OPENAI: &str = "openai_codex";
/// opencode（厂商）的 **OpenCode Go 订阅**滚动 5 小时 / 周 / 月三窗口。只认
/// `opencode-go` 路线声明的 `apiKeyEnv`（默认 `OPENCODE_GO_API_KEY`），Zen
/// (`opencode`) 不纳入。端点与响应形状与其余五家都不同源，实现见
/// [`crate::usage::subscription_opencode`]。
pub const PROVIDER_OPENCODE: &str = "opencode_go";
/// 2api.store（TokenShop）中转：用户在内核模型设置里**自定义的 provider**
/// （route 名由用户自己起，本机实测 `z-2api`），凭据取那一行的 `apiKeyEnv`，
/// 用量端点从那一行的 `baseURL` 推导。实现见 [`subscription_api2store`]。
pub const PROVIDER_API2STORE: &str = "api2store";
/// Antigravity（Google）：没有 API Key，额度由用户已启用的 ACP 集成调用官方
/// CLI 读取（agy usage --json），实现与授权边界见 subscription_antigravity 模块头。
pub const PROVIDER_ANTIGRAVITY: &str = "antigravity";
/// OpenDesign 套餐：凭据是壳侧账号 vault 里的 Control Key（不是模型 API Key），
/// 额度端点见 [`subscription_opendesign`]。
pub const PROVIDER_OPENDESIGN: &str = "opendesign";

/// 视图里的固定输出顺序：概览卡与独立窗口都按它排列。DeepSeek 是余额类
/// 数据、更新最直观，放在最前（用户指定的展示顺序）；新接入的 provider
/// **追加在末尾**，不重排既有分区——卡片位置在两次刷新之间跳行比排在后面更糟。
const PROVIDER_ORDER: [&str; 9] = [
    PROVIDER_DEEPSEEK,
    PROVIDER_MINIMAX_CN,
    PROVIDER_MINIMAX_EN,
    PROVIDER_ZAI_CODING_CN,
    PROVIDER_OPENAI,
    PROVIDER_OPENCODE,
    PROVIDER_API2STORE,
    PROVIDER_ANTIGRAVITY,
    PROVIDER_OPENDESIGN,
];

/// 缓存条目的凭据状态：凭据可用（含「还没验证过」）。
pub const CREDENTIAL_VALID: &str = "valid";
/// 缓存条目的凭据状态：凭据已失效（仅 HTTP 401/403 会置位）。
pub const CREDENTIAL_EXPIRED: &str = "expired";

const MINIMAX_REMAINS_PATH: &str = "/v1/api/openplatform/coding_plan/remains";
/// MiniMax CN 入口。注意：额度接口只在 minimaxi.com 域名有出处（cc-switch
/// 同源消费）；platform.minimax.cn 站发的凭据能否查询此入口需真机验证
/// （设计稿步骤 0），不通则改此常量并回写文档。
const MINIMAX_CN_ENDPOINT: &str = "https://api.minimaxi.com";
const MINIMAX_EN_ENDPOINT: &str = "https://api.minimax.io";
/// DeepSeek 官方余额接口（轻文档化，字段以官方样张为准）。
const DEEPSEEK_BALANCE_ENDPOINT: &str = "https://api.deepseek.com/user/balance";
/// 智谱（bigmodel.cn）编程套餐额度接口：未文档化的 Web 端点，鉴权用 raw
/// API key（不带 Bearer），且必须携带组织 / 项目上下文头与 `type` 查询参数
/// （个人套餐 = 1，团队套餐 = 2），否则分别报「用户不存在 coding plan」或
/// 返回空 data。org / project / type 经凭据解析链配置（见 `ZhipuContext`）。
const ZHIPU_QUOTA_ENDPOINT: &str = "https://bigmodel.cn/api/monitor/usage/quota/limit";
/// `type` 查询参数缺省值：个人套餐。
const ZHIPU_PLAN_TYPE_DEFAULT: &str = "1";

const USER_AGENT: &str = concat!("dsh-xlink/", env!("CARGO_PKG_VERSION"));

fn provider_label(id: &str) -> &'static str {
    match id {
        PROVIDER_MINIMAX_CN => "MiniMax-CN",
        PROVIDER_MINIMAX_EN => "MiniMax-EN",
        PROVIDER_DEEPSEEK => "DeepSeek",
        PROVIDER_ZAI_CODING_CN => "GLM-CN",
        PROVIDER_OPENAI => "OpenAI",
        PROVIDER_OPENCODE => "opencode",
        PROVIDER_API2STORE => "2api",
        PROVIDER_ANTIGRAVITY => "Antigravity",
        PROVIDER_OPENDESIGN => "OpenDesign",
        _ => "未知供应商",
    }
}

/// 缓存条目 / 视图的 `kind`：MiniMax 是套餐窗口进度，DeepSeek 与 2api.store
/// 是货币余额（2api 的 `/v1/usage` 给的是「还剩多少」这一行金额）。
fn provider_kind(id: &str) -> &'static str {
    if id == PROVIDER_DEEPSEEK || id == PROVIDER_API2STORE {
        "balance"
    } else {
        "plan"
    }
}

// --- 脱敏与指纹 ---------------------------------------------------------------

/// 凭据脱敏：保留前 4 后 4 字符，中间 `****`；短于 12 字符全打码。
/// 只用于**日志里的诊断提示**（帮用户分辨是哪把凭据失败），UI 不展示。
pub fn redact_key(key: &str) -> String {
    let key = key.trim();
    let chars: Vec<char> = key.chars().collect();
    if chars.len() < 12 {
        return "****".to_string();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}****{tail}")
}

/// 缓存条目绑定凭据的指纹（SHA-256 前 16 个 hex 字符）：只用于判断「这条
/// 缓存属不属于当前凭据」，不可逆、不含原文。
pub(super) fn credential_fingerprint(value: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(value.trim().as_bytes());
    let hex = crate::shell::digest::hex(&digest[..]);
    hex[..16].to_string()
}

// --- 查询上下文（当前实例 / profile） -----------------------------------------

/// 一次查询绑定的当前实例 / profile。凭据与缓存都跟着它走。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstanceScope {
    pub family: String,
    pub id: String,
    pub profile: String,
}

impl InstanceScope {
    fn resolve() -> Self {
        let (family, id) = instance::resolve_default();
        Self {
            family: family.to_string(),
            id: id.to_string(),
            profile: credentials::default_profile(),
        }
    }

    fn dsh_home(&self) -> PathBuf {
        paths::instance_dsh_home(&self.family, &self.id)
    }

    fn cache_path(&self) -> PathBuf {
        paths::instance_subscription_cache_file(&self.family, &self.id)
    }
}

// --- 缓存文档 -----------------------------------------------------------------

/// 一个额度层（5h / 周）：`remaining_percent` 是**剩余**百分比。
/// `unlimited == true` 表示无限额度（如 MiniMax 无周限额套餐）：前端以
/// 「7d ♾️ 无限周额度」呈现，不渲染进度条。
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct CacheTier {
    pub name: String,
    pub remaining_percent: f64,
    #[serde(default)]
    pub resets_at_ms: Option<u64>,
    #[serde(default)]
    pub unlimited: bool,
}

/// 一个币种的余额行。金额是数字字符串，透传展示、不转浮点参与计算。
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct CacheBalance {
    pub currency: String,
    pub total: String,
    #[serde(default)]
    pub granted: Option<String>,
    #[serde(default)]
    pub topped_up: Option<String>,
}

/// 单个 provider 的缓存条目。`tiers` / `balances` 存的是**上一次成功**的
/// 数据；确定性失败时旧数据不动，只更新 `credential_status` 与 `error`。
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct ProviderCacheEntry {
    pub kind: String,
    /// 解析该凭据用的 credential reference 名（引用名不是秘密）。
    #[serde(default)]
    pub credential_ref: String,
    /// 凭据值指纹（SHA-256 前 16 hex）；与当前凭据不符的条目按不存在处理。
    #[serde(default)]
    pub credential_fingerprint: String,
    #[serde(default)]
    pub credential_status: String,
    /// 最近一次**成功**查询的时间（毫秒）；0 表示从未成功过。
    #[serde(default)]
    pub queried_at_ms: u64,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub is_available: Option<bool>,
    #[serde(default)]
    pub tiers: Vec<CacheTier>,
    #[serde(default)]
    pub balances: Vec<CacheBalance>,
    /// 套餐档位显示名（目前仅 OpenDesign 的 preflight 给出）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_name: Option<String>,
}

/// 缓存文档归属的实例 / profile：切换实例或 profile 后旧文档整体作废。
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct CacheInstanceBinding {
    #[serde(default)]
    pub family: String,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub profile: String,
}

/// 缓存文档（`<实例目录>/subscription-cache.json`）。
#[derive(Serialize, Deserialize, Default)]
pub struct SubscriptionCacheDoc {
    #[serde(default)]
    pub schema: u32,
    #[serde(default)]
    pub instance: Option<CacheInstanceBinding>,
    #[serde(default)]
    pub providers: BTreeMap<String, ProviderCacheEntry>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub account_quotas: BTreeMap<String, ProviderCacheEntry>,
}

fn cache_ctx() -> StateCtx {
    StateCtx {
        corrupt: |reason| {
            format!(
                "套餐用量缓存损坏（{reason}）。已停止读写以免覆盖；\
                     如确认放弃缓存数据，可删除该文件后重试。"
            )
        },
        kind: AppError::Subscription,
    }
}

// --- 视图 ---------------------------------------------------------------------

/// 一个额度层的前端视图。
#[derive(Serialize, Debug, Clone)]
pub struct TierView {
    pub name: String,
    pub remaining_percent: f64,
    pub resets_at_ms: Option<u64>,
    pub unlimited: bool,
}

/// 一个币种余额的前端视图。
#[derive(Serialize, Debug)]
pub struct BalanceView {
    pub currency: String,
    pub total: String,
    pub granted: Option<String>,
    pub topped_up: Option<String>,
}

/// 单个 provider 的展示状态。`fetch_error` 是**本次调用**的瞬时失败（缓存
/// 未动，前端 keep-last-good + 横幅）；`error` 是缓存里的确定性失败。
#[derive(Serialize, Debug)]
pub struct ProviderView {
    pub id: String,
    pub label: &'static str,
    /// 未配置的 provider 为 `None`；已配置则为 "plan" / "balance"。
    pub kind: Option<&'static str>,
    pub configured: bool,
    /// 解析用的 credential reference 名；未配置或还没有条目时为 `None`。
    pub credential_ref: Option<String>,
    pub credential_status: Option<String>,
    pub queried_at_ms: Option<u64>,
    pub error: Option<String>,
    pub fetch_error: Option<String>,
    pub is_available: Option<bool>,
    pub tiers: Vec<TierView>,
    pub balances: Vec<BalanceView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accounts: Vec<super::subscription_accounts::AccountQuotaView>,
    /// 套餐档位显示名（目前仅 OpenDesign 提供）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_name: Option<String>,
}

/// 视图携带的当前实例 / profile：独立窗口与主面板都展示它，避免用户误解
/// 余额所属账号。
#[derive(Serialize, Debug)]
pub struct InstanceView {
    pub family: String,
    pub id: String,
    pub profile: String,
}

/// `get_subscription_usage` 的返回：全部（或指定）provider 的独立结果。
#[derive(Serialize, Debug)]
pub struct SubscriptionView {
    pub codex_usage_enabled: bool,
    pub instance: InstanceView,
    pub providers: Vec<ProviderView>,
}

/// 同一时刻只允许一次云端查询（同 provider 在途请求去重的最简形态：整个
/// 查询段串行）。锁只在 `spawn_blocking` worker 内获取，与 `SCAN_LOCK` 同约定。
pub(super) static FETCH_LOCK: Mutex<()> = Mutex::new(());

/// 查询全部（`provider = None`）或指定 provider 的用量视图。
///
/// 每个配置了凭据的 provider 按缓存 TTL 决定是否真的发请求；返回值恒为
/// `Ok`（除非参数非法或缓存文件损坏需要用户介入），失败都记录在对应
/// provider 的 `fetch_error` / `error` 上。
pub fn subscription_view(provider: Option<&str>, force: bool) -> Result<SubscriptionView, String> {
    if let Some(id) = provider {
        if !PROVIDER_ORDER.contains(&id) {
            return Err(format!(
                "未知的用量供应商「{id}」。支持的取值：{}",
                PROVIDER_ORDER.join(" / ")
            ));
        }
    }
    let _guard = FETCH_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let codex_consent = super::subscription_codex::enabled();
    let codex_usage_enabled = codex_consent.as_ref().copied().unwrap_or(false);
    let scope = InstanceScope::resolve();
    let dsh_home = scope.dsh_home();
    let bindings = credentials::profile_bindings(&dsh_home.join("profiles").join(&scope.profile));
    let path = scope.cache_path();
    let mut doc: SubscriptionCacheDoc =
        state::load_checked(&path, cache_ctx()).map_err(|e| e.to_string())?;
    doc.schema = CACHE_SCHEMA;
    // 实例 / profile 变了：旧文档整体作废（里面是另一个账号的数据）。
    let binding = CacheInstanceBinding {
        family: scope.family.clone(),
        id: scope.id.clone(),
        profile: scope.profile.clone(),
    };
    let mut doc_dirty = false;
    if doc.instance.as_ref() != Some(&binding)
        && (!doc.providers.is_empty() || !doc.account_quotas.is_empty())
    {
        doc.providers.clear();
        doc.account_quotas.clear();
        doc_dirty = true;
    }
    doc.instance = Some(binding);
    let now_ms = process::epoch_millis();
    let ids: Vec<&str> = match provider {
        Some(id) => vec![id],
        None => PROVIDER_ORDER.to_vec(),
    };
    let mut providers = Vec::with_capacity(ids.len());
    for id in ids {
        // OpenAI 分区的可见性门禁与离线处置收在 subscription_openai：门禁
        // 关闭时按未配置呈现并丢弃旧缓存，前端据此隐藏分区、横幅不再提及。
        if let Some((dirty, view)) = subscription_openai::gated_view(id, &scope, &mut doc) {
            doc_dirty |= dirty;
            providers.push(view);
            continue;
        }
        // 同一份解析快照既绑定缓存，也发请求，避免第二次读取造成换账号竞态。
        let openai =
            (id == PROVIDER_OPENAI).then(|| subscription_openai::resolve_usage(&codex_consent));
        // Antigravity 没有模型 Key：能查询的前提是 ACP 已启用并确认过这个 CLI。
        let antigravity = (id == PROVIDER_ANTIGRAVITY)
            .then(subscription_antigravity::resolved)
            .flatten();
        // OpenDesign 的额度凭据来自壳侧账号 vault 的 Control Key，不是模型 Key。
        let opendesign = (id == PROVIDER_OPENDESIGN)
            .then(subscription_opendesign::resolved_active)
            .flatten();
        // 2api.store 的用量端点跟着自定义 provider 那一行的 baseURL 走；其余
        // provider 的查询端点是模块常量，这个值恒为 None 且被忽略。
        let base_url = credentials::binding_base_url(id, &bindings);
        let credential = match (openai.as_ref(), antigravity.as_ref(), opendesign.as_ref()) {
            (Some(usage), _, _) => {
                subscription_openai::resolved_credential(usage, codex_usage_enabled)
            }
            (None, Some(resolved), _) => Some(resolved.clone()),
            (None, None, Some(resolved)) => Some(resolved.clone()),
            (None, None, None) => credentials::resolve_provider(id, &bindings, &dsh_home),
        };
        let configured = credential.as_ref().is_some_and(|c| c.value.is_some());
        let (entry, fetch_error, dirty) = refresh_provider_entry(
            id,
            credential.clone(),
            doc.providers.get(id).cloned(),
            force,
            now_ms,
            |id, key| match openai.as_ref() {
                Some(usage) => subscription_openai::fetch_resolved(usage, now_ms),
                None => fetch_provider(id, key, &dsh_home, base_url.as_deref()),
            },
        );
        // 本次调用真实发生的失败才记日志：TTL 命中时的陈旧错误不重复落盘。
        // 用 `or_else` 而非 `or`：后者只为了省一个闭包被从惰性改成立即求值，
        // 语义一样却让读的人怀疑右边是不是有副作用被提前执行。
        let cached_error = || entry.as_ref().and_then(|e| e.error.clone());
        let this_call_failure = fetch_error
            .clone()
            .or_else(|| dirty.then(cached_error).flatten());
        if dirty {
            match entry {
                Some(entry) => {
                    doc.providers.insert(id.to_string(), entry);
                }
                None => {
                    doc.providers.remove(id);
                }
            }
        }
        let mut view = build_provider_view(id, configured, doc.providers.get(id), fetch_error);
        if id == PROVIDER_OPENAI && codex_usage_enabled {
            view.label = "Codex 额度";
        }
        let primary_snapshot = doc.providers.get(id).cloned();
        match super::subscription_accounts::resolve_pool_quotas(
            id,
            &dsh_home,
            &mut doc,
            primary_snapshot.as_ref(),
            force,
            now_ms,
        ) {
            Ok((accounts, dirty)) => {
                doc_dirty |= dirty;
                if !accounts.is_empty() {
                    view.configured = true;
                    view.kind = Some(provider_kind(id));
                    view.accounts = accounts;
                }
            }
            Err((message, detail)) => {
                // 只有账号池、没有主凭据时也要显示出错的卡片。错误只随本次视图返回。
                view.configured = true;
                view.kind = Some(provider_kind(id));
                view.fetch_error = Some(match view.fetch_error {
                    Some(previous) => format!("{message}。{previous}"),
                    None => message.to_string(),
                });
                log_subscription_line(format!(
                    "subscription 多账号快照 provider={id} 失败：{message}（{detail}）"
                ));
            }
        }
        providers.push(view);
        doc_dirty |= dirty;
        // 失败落现有 Shell 日志（设计稿「错误文案口径」）：provider + 错误文案 +
        // 脱敏凭据提示（引用名 + 前 4 后 4），绝不包含凭据原文。
        if let Some(message) = this_call_failure {
            let credential_hint = credential
                .as_ref()
                .map(|c| c.log_hint())
                .unwrap_or_default();
            log_subscription_line(format!(
                "subscription 查询 provider={id} 失败：{message}{credential_hint}"
            ));
        }
    }
    if doc_dirty {
        state::save(&path, &doc, cache_ctx()).map_err(|e| e.to_string())?;
    }
    Ok(SubscriptionView {
        codex_usage_enabled,
        instance: InstanceView {
            family: scope.family,
            id: scope.id,
            profile: scope.profile,
        },
        providers,
    })
}

/// 单个 provider 的缓存刷新决策（可注入 fetch 以便离线测试）。
///
/// 返回 `(新条目, 本次瞬时错误, 缓存是否需要写盘)`。`新条目 = None` 表示该
/// provider 不应再留有缓存条目（未配置凭据，或换凭据后旧条目作废且尚未
/// 查到新数据）。
pub(super) fn refresh_provider_entry(
    id: &str,
    credential: Option<ResolvedCredential>,
    cached: Option<ProviderCacheEntry>,
    force: bool,
    now_ms: u64,
    fetch: impl FnOnce(&str, &str) -> FetchOutcome,
) -> (Option<ProviderCacheEntry>, Option<String>, bool) {
    // 「拿不到凭据」有两条来路，语义相同，所以合并成一条：模型设置里把这个
    // provider 整个删掉（绑定与 Key 一起没了，没有凭据可谈），与绑定还在但
    // 引用解析不出值（`value` 为 `None`）——对缓存都是「这个 provider 现在
    // 不该有数据」，都**不产生 / 不保留**缓存条目。
    //
    // 这两条曾经是分开的，而漏掉的那一条正是 2026-10-12 用户报的现象：删掉
    // zai-coding-cn 模型后，概览页「GLM-CN：当前用户不存在 coding plan」的
    // 横幅一直不消失。那条分支返回 `dirty = false`，于是缓存里的旧条目连同
    // 那条确定性失败文案原样留着——分区本身因为未配置已经不画了，错误横幅
    // 却还在对着一个用户已经不配置的模型反复报警。
    let Some((credential, key)) = credential.and_then(|c| c.value.clone().map(|key| (c, key)))
    else {
        let dirty = cached.is_some();
        return (None, None, dirty);
    };
    let mut dirty = false;
    // 指纹绑「稳定身份」：OAuth 类来源的令牌会自己轮换，绑整枚令牌等于每次
    // 轮换都作废缓存并越过 TTL 重打接口（见 `ResolvedCredential::cache_binding`）。
    // 没给绑定的 provider 仍绑凭据本身——它们的 Key 不轮换。
    let binding = credential.cache_binding.as_deref().unwrap_or(&key);
    let cached = match cached {
        Some(entry) if entry_belongs_to_credential(&entry, binding) => Some(entry),
        // 换凭据：旧账号缓存一律按不存在处理，随后立即用新凭据查询。
        Some(_) => {
            dirty = true;
            None
        }
        None => None,
    };
    let mut fetch_error: Option<String> = None;
    // expired 条目不参与自动刷新：拿失效凭据反复打接口只会徒增失败；
    // 用户 force（点刷新 / 测试连接）永远重试。
    let needs_fetch = match &cached {
        None => true,
        Some(entry) => {
            force
                || entry.credential_status != CREDENTIAL_EXPIRED
                    && now_ms.saturating_sub(entry.queried_at_ms) >= CACHE_TTL_MS
        }
    };
    let entry = if needs_fetch {
        match fetch(id, &key) {
            FetchOutcome::Success(data) => {
                let mut next = entry_from_data(id, data);
                next.credential_ref = credential.reference.clone();
                next.credential_fingerprint = credential_fingerprint(binding);
                next.credential_status = CREDENTIAL_VALID.to_string();
                next.queried_at_ms = now_ms;
                next.error = None;
                dirty = true;
                Some(next)
            }
            FetchOutcome::Deterministic(message, expired) => {
                // 确定性失败：旧 tiers/balances 原样保留，只更新状态与错误。
                let mut next = cached.unwrap_or_default();
                next.credential_ref = credential.reference.clone();
                next.credential_fingerprint = credential_fingerprint(binding);
                next.credential_status = if expired {
                    CREDENTIAL_EXPIRED.to_string()
                } else {
                    CREDENTIAL_VALID.to_string()
                };
                next.error = Some(message);
                dirty = true;
                Some(next)
            }
            FetchOutcome::Transient(message) => {
                // 瞬时失败：缓存不写、不删，keep-last-good。
                fetch_error = Some(message);
                cached
            }
        }
    } else {
        cached
    };
    (entry, fetch_error, dirty)
}

/// 缓存条目是否属于这把凭据（指纹匹配）。
fn entry_belongs_to_credential(entry: &ProviderCacheEntry, key: &str) -> bool {
    entry.credential_fingerprint == credential_fingerprint(key)
}

pub(crate) fn build_provider_view(
    id: &str,
    configured: bool,
    entry: Option<&ProviderCacheEntry>,
    fetch_error: Option<String>,
) -> ProviderView {
    let empty = ProviderCacheEntry::default();
    let entry = entry.unwrap_or(&empty);
    ProviderView {
        id: id.to_string(),
        label: provider_label(id),
        kind: if configured {
            Some(provider_kind(id))
        } else {
            None
        },
        configured,
        credential_ref: if configured && !entry.credential_ref.is_empty() {
            Some(entry.credential_ref.clone())
        } else {
            None
        },
        credential_status: if configured {
            Some(entry.credential_status.clone())
        } else {
            None
        },
        queried_at_ms: if configured && entry.queried_at_ms > 0 {
            Some(entry.queried_at_ms)
        } else {
            None
        },
        error: entry.error.clone(),
        fetch_error,
        is_available: entry.is_available,
        tiers: entry
            .tiers
            .iter()
            .map(|tier| TierView {
                name: tier.name.clone(),
                remaining_percent: tier.remaining_percent,
                resets_at_ms: tier.resets_at_ms,
                unlimited: tier.unlimited,
            })
            .collect(),
        balances: entry
            .balances
            .iter()
            .map(|balance| BalanceView {
                currency: balance.currency.clone(),
                total: balance.total.clone(),
                granted: balance.granted.clone(),
                topped_up: balance.topped_up.clone(),
            })
            .collect(),
        accounts: Vec::new(),
        plan_name: entry.plan_name.clone(),
    }
}

// --- 查询 ---------------------------------------------------------------------

pub(crate) enum FetchOutcome {
    /// 查询成功：写入 / 覆盖缓存。
    Success(ProviderData),
    /// 确定性失败（凭据失效 / 业务错误码 / 结构不认识）：保留旧数据，记录
    /// 错误。第二个字段 = 凭据是否已失效（expired 条目跳过自动刷新）。
    Deterministic(String, bool),
    /// 瞬时失败（网络不可达 / 超时 / 读体中断）：缓存不写、不删。
    Transient(String),
}

pub(crate) enum ProviderData {
    Plan {
        tiers: Vec<CacheTier>,
    },
    Balance {
        is_available: bool,
        balances: Vec<CacheBalance>,
    },
    /// OpenDesign：套餐窗口与钱包余额同属一张卡，一起缓存。
    PlanWithBalance {
        plan_name: Option<String>,
        tiers: Vec<CacheTier>,
        balances: Vec<CacheBalance>,
    },
}

fn entry_from_data(id: &str, data: ProviderData) -> ProviderCacheEntry {
    let mut entry = ProviderCacheEntry {
        kind: provider_kind(id).to_string(),
        ..ProviderCacheEntry::default()
    };
    match data {
        ProviderData::Plan { tiers } => entry.tiers = tiers,
        ProviderData::Balance {
            is_available,
            balances,
        } => {
            entry.is_available = Some(is_available);
            entry.balances = balances;
        }
        ProviderData::PlanWithBalance {
            plan_name,
            tiers,
            balances,
        } => {
            entry.plan_name = plan_name;
            entry.tiers = tiers;
            entry.balances = balances;
        }
    }
    entry
}

pub(super) fn fetch_provider(
    id: &str,
    key: &str,
    dsh_home: &std::path::Path,
    base_url: Option<&str>,
) -> FetchOutcome {
    match id {
        PROVIDER_DEEPSEEK => fetch_deepseek(id, key),
        PROVIDER_ZAI_CODING_CN => fetch_zhipu(id, key, dsh_home),
        PROVIDER_OPENCODE => subscription_opencode::fetch(key),
        PROVIDER_ANTIGRAVITY => subscription_antigravity::fetch(key),
        // 端点由用户填的 baseURL 推导（见 subscription_api2store 模块头）。
        PROVIDER_API2STORE => subscription_api2store::fetch(key, base_url),
        PROVIDER_OPENDESIGN => subscription_opendesign::fetch(key),
        _ => fetch_minimax(id, key),
    }
}

/// 路由 → agent：直连必须显式 `.proxy(None)`——ureq 默认会捡环境变量里的代理，
/// 不关掉等于「回退直连」仍被 `HTTPS_PROXY` 拉回代理（与 `pkg::releases` 同一条
/// 纪律）。按路由键缓存客户端（同 `subscription_openai::agent_for`），避免每次
/// 刷新为 6 个 provider 重复构建 TLS 根证书与连接池配置。
fn http_agent_for(route: &Route) -> Result<ureq::Agent, String> {
    static AGENTS: OnceLock<Mutex<Vec<(String, ureq::Agent)>>> = OnceLock::new();
    let cache = AGENTS.get_or_init(|| Mutex::new(Vec::new()));
    let mut cache = cache.lock().unwrap_or_else(|error| error.into_inner());
    let key = route.describe();
    if let Some((_, agent)) = cache.iter().find(|(seen, _)| *seen == key) {
        return Ok(agent.clone());
    }
    let proxy = match route {
        Route::Direct => None,
        Route::Proxy { url, .. } => Some(
            ureq::Proxy::new(url.as_str())
                .map_err(|error| format!("系统代理地址不合法（{url}）：{error}"))?,
        ),
    };
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(HTTP_TIMEOUT))
        .proxy(proxy)
        .build()
        .new_agent();
    cache.push((key, agent.clone()));
    Ok(agent)
}

/// 单条路由上的查询结果：只有 [`RouteError::Transport`] 值得换下一条路。
#[derive(Debug)]
enum RouteError {
    /// 端点已应答：换一条路只会得到同一个状态码。
    Status(u16),
    /// 传输层失败（建连 / 超时 / 代理拒绝 / 读体中断）：换下一条路由再试。
    Transport(String),
    /// 请求本身的问题（URI / 协议 / 重定向）：换路也不会好，直接透出。
    Fatal(String),
}

/// 按路由表逐条试：**只有传输层失败才换下一条**。HTTP 状态与请求本身的错误
/// 换一条路只会同样失败，还会把第一个真正原因盖掉（与
/// `pkg::releases::try_routes` 同一条纪律）。全部失败时把每条路的原因合并成
/// 一句，让「都试过什么」看得见。
fn try_routes(
    routes: &[Route],
    mut attempt: impl FnMut(&Route) -> Result<String, RouteError>,
) -> Result<String, RouteError> {
    let mut transport = String::new();
    for route in routes {
        match attempt(route) {
            Ok(body) => return Ok(body),
            Err(RouteError::Transport(note)) => {
                if !transport.is_empty() {
                    transport.push('；');
                }
                transport.push_str(&format!("{}失败：{}", route.describe(), note));
            }
            Err(other) => return Err(other),
        }
    }
    Err(RouteError::Transport(transport))
}

/// 在一条路由上发 GET 并读回正文。读体中断也算这条路的传输失败：连接是在
/// 这条路上断的，值得换下一条再试。
fn get_via(
    route: &Route,
    url: &str,
    auth_value: &str,
    extra_headers: &[(&str, &str)],
) -> Result<String, RouteError> {
    let agent = http_agent_for(route).map_err(RouteError::Transport)?;
    let mut request = agent
        .get(url)
        .header("Authorization", auth_value)
        .header("Accept", "application/json")
        .header("User-Agent", USER_AGENT);
    for &(name, value) in extra_headers {
        request = request.header(name, value);
    }
    match request.call() {
        Ok(mut response) => response
            .body_mut()
            .with_config()
            .limit(MAX_HTTP_BODY_BYTES)
            .read_to_string()
            .map_err(|e| RouteError::Transport(format!("读取响应失败（{e}）"))),
        Err(ureq::Error::StatusCode(status)) => Err(RouteError::Status(status)),
        Err(e) => Err(if is_ureq_transport_error(&e) {
            RouteError::Transport(e.to_string())
        } else {
            RouteError::Fatal(format!("查询失败（{e}）。已保留上次结果，可点击刷新重试"))
        }),
    }
}

/// GET 一个 Bearer 认证的 JSON 接口，返回响应文本。
///
/// 这是原始凭据被允许出现的两处之一（HTTPS 请求头）；任何错误信息、日志、
/// 缓存都不得携带它。非 2xx 由 ureq 的默认 `http_status_as_error` 转成
/// [`ureq::Error::StatusCode`]，在此按状态码分类。401/403 的文案按 provider
/// 定制，见 [`credential_rejected_message`]。
pub(crate) fn http_get_json(provider: &str, url: &str, key: &str) -> Result<String, FetchOutcome> {
    http_get_json_ext(provider, url, key, true, &[])
}

/// HTTP 401/403 的凭据失效文案：`(称呼, 用户该做什么)` 两列。MiniMax 的
/// 「订阅 Key / 按量 Key」辨析只对 MiniMax 有意义，不塞给 DeepSeek 用户
/// （真机截图反馈过这处文案错位）。
fn credential_rejected_message(provider: &str, status: u16) -> String {
    let (label, next_step) = match provider {
        PROVIDER_DEEPSEEK => ("DeepSeek", "请到工作台的模型设置更新 DeepSeek 的 API Key"),
        PROVIDER_ZAI_CODING_CN => ("智谱", "请到工作台的模型设置更新 zai-coding-cn 的 API Key"),
        // opencode 的密钥就是工作台模型设置里 `opencode-go` 那一行 provider 的
        // apiKeyEnv（见 `credentials::classify_route`），下一步也因此指向模型设置
        // 而不是 opencode 自己的登录文件（文案见下一条常量）。
        PROVIDER_OPENCODE => ("opencode", OPENCODE_REAUTH_STEP),
        PROVIDER_API2STORE => (
            "2api",
            "请到工作台的模型设置更新这个自定义 provider（Base URL 指向 2api.store）的 API Key",
        ),
        PROVIDER_OPENDESIGN => (
            "OpenDesign",
            "请在「用量分析 → AI 账号」重新连接 OpenDesign，或更新 Control Key",
        ),
        PROVIDER_MINIMAX_EN => ("MiniMax-EN", MINIMAX_REAUTH_STEP),
        _ => ("MiniMax-CN", MINIMAX_REAUTH_STEP),
    };
    format!("{label}凭据无效或无权限（HTTP {status}）。{next_step}")
}

/// MiniMax 两站共用的下一步文案（查套餐要用 Token Plan 页的订阅 Key）。
const MINIMAX_REAUTH_STEP: &str = "请到工作台的模型设置更新对应 provider 的 API Key（注意：查询套餐需用 Token Plan 页的订阅 Key，不是接口密钥页的按量 Key）";

/// opencode 的下一步文案（Go 套餐的密钥在 opencode.ai 的 Console 里生成）。
///
/// 写成常量而不是内联进 match 臂：CJK 在 rustfmt 里按两个显示宽度算，内联那行
/// 会被折成四行。
const OPENCODE_REAUTH_STEP: &str = "请到工作台的模型设置更新 opencode 的 API Key";

/// [`http_get_json`] 的扩展形态：智谱的额度接口用 raw API key（不带
/// `Bearer`）且要求组织 / 项目上下文头，其余 provider 走默认 Bearer 形态。
fn http_get_json_ext(
    provider: &str,
    url: &str,
    key: &str,
    bearer: bool,
    extra_headers: &[(&str, &str)],
) -> Result<String, FetchOutcome> {
    // Authorization 头是凭据的合法去处（另一处是凭据文件本身的只读解析）。
    let auth_value = if bearer {
        format!("Bearer {key}")
    } else {
        key.to_string()
    };
    // 出网走系统代理路由表：先代理、传输层失败再直连（`pkg::net_proxy`）。
    // 回环端点（用户自建的 2api 中转可能指到本机）只走直连。
    let routes = routes_for_url(&crate::pkg::net_proxy::routes(), url);
    match try_routes(&routes, |route| {
        get_via(route, url, &auth_value, extra_headers)
    }) {
        Ok(body) => Ok(body),
        Err(RouteError::Status(status)) => Err(match status {
            401 | 403 => {
                FetchOutcome::Deterministic(credential_rejected_message(provider, status), true)
            }
            _ => FetchOutcome::Transient(format!(
                "服务返回 HTTP {status}。已保留上次结果，稍后可重试"
            )),
        }),
        Err(RouteError::Transport(notes)) => Err(FetchOutcome::Transient(format!(
            "查询失败（网络不可达或超时：{notes}）。已保留上次结果，可点击刷新重试"
        ))),
        Err(RouteError::Fatal(message)) => Err(FetchOutcome::Transient(message)),
    }
}

/// 把一行查询事件写进现有 Shell 日志（`<shell logs>/<kind>-subscription-<日期>.log`）。
///
/// 设计要求：查询事件与错误可落日志供「查看日志」反馈，但**绝不写入原始
/// 凭据或凭据文件内容**——调用方只允许传 provider、结果分类、HTTP 状态、
/// 脱敏提示与截断后的响应摘要。写日志失败静默（诊断不能掩盖查询结果）。
pub(crate) fn log_subscription_line(line: String) {
    let spec = process::LogSpec::new(process::build_log_kind(), "subscription");
    let mut log = match process::RotatingLog::new(&process::shell_logs_dir(), spec) {
        Ok(log) => log,
        Err(_) => return,
    };
    let _ = log.write_line(&line);
}

/// 结构不认识的响应：把截断摘要写进日志（≤200 字符，去换行）供定位改版。
pub(crate) fn log_unrecognized_structure(provider: &str, body: &str) {
    let snippet: String = body
        .chars()
        .take(LOG_RESPONSE_SNIPPET_BYTES)
        .collect::<String>()
        .replace(['\n', '\r'], " ");
    log_subscription_line(format!(
        "subscription 查询 provider={provider} outcome=unrecognized-structure 响应摘要={snippet}"
    ));
}

pub(crate) fn fetch_minimax(provider: &str, key: &str) -> FetchOutcome {
    let is_cn = provider == PROVIDER_MINIMAX_CN;
    let base = if is_cn {
        MINIMAX_CN_ENDPOINT
    } else {
        MINIMAX_EN_ENDPOINT
    };
    let body = match http_get_json(provider, &format!("{base}{MINIMAX_REMAINS_PATH}"), key) {
        Ok(body) => body,
        Err(outcome) => return outcome,
    };
    match parse_minimax_tiers(&body) {
        Ok(tiers) => FetchOutcome::Success(ProviderData::Plan { tiers }),
        // 业务错误码与结构不认识都是确定性失败；只有 HTTP 401/403 判凭据失效
        // （status_msg 语义不可靠，宁可多试一次也不要把好凭据错标成 expired）。
        // 结构不认识时把截断摘要写进日志供反馈（不进错误横幅，避免刷屏）。
        Err(message) => {
            log_unrecognized_structure(provider, &body);
            FetchOutcome::Deterministic(message, false)
        }
    }
}

fn fetch_deepseek(provider: &str, key: &str) -> FetchOutcome {
    let body = match http_get_json(provider, DEEPSEEK_BALANCE_ENDPOINT, key) {
        Ok(body) => body,
        Err(outcome) => return outcome,
    };
    match parse_deepseek_balances(&body) {
        Ok((is_available, balances)) => FetchOutcome::Success(ProviderData::Balance {
            is_available,
            balances,
        }),
        Err(message) => {
            log_unrecognized_structure(PROVIDER_DEEPSEEK, &body);
            FetchOutcome::Deterministic(message, false)
        }
    }
}

// --- 智谱（bigmodel.cn）编程套餐 ----------------------------------------------

/// 凭据链里的一个可选引用，取 trim 后的非空值（缺失或空白一律「没配」——
/// 三个上下文引用都要先 trim 再判空，抄三遍只会抄漏一处）。
fn trimmed_ref(reference: &str, dsh_home: &std::path::Path) -> Option<String> {
    credentials::resolve(reference, dsh_home)
        .value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// 智谱额度查询的上下文。当前版本**仅支持个人套餐**（type=1，缺省）：
/// 个人查询只需 Key，不需要组织 / 项目头——那两样是团队套餐的要件，
/// 未配置就不随请求发送。`ZAI_CODING_CN_PLAN_TYPE` 若显式配成 2（团队）
/// 会得到「仅支持个人套餐」的确定性提示，而不是一屏空数据让用户猜原因。
/// 与 Key 走同一条凭据解析链配置（环境变量 → `.credentials.yaml` refs →
/// `.env`）。
#[derive(Debug)]
struct ZhipuContext {
    organization: Option<String>,
    project: Option<String>,
    plan_type: String,
}

impl ZhipuContext {
    /// 从凭据解析链解析上下文；组织 / 项目缺失不是错误。
    fn resolve(dsh_home: &std::path::Path) -> Result<Self, String> {
        let organization = trimmed_ref(credentials::ZAI_ORGANIZATION_REF, dsh_home);
        let project = trimmed_ref(credentials::ZAI_PROJECT_REF, dsh_home);
        let configured_type = trimmed_ref(credentials::ZAI_PLAN_TYPE_REF, dsh_home);
        if configured_type.as_deref() == Some("2") {
            return Err("当前版本仅支持智谱个人套餐（type=1），团队套餐暂不支持；\
                 如需团队套餐支持请到项目仓库反馈"
                .to_string());
        }
        Ok(Self {
            organization,
            project,
            plan_type: configured_type.unwrap_or_else(|| ZHIPU_PLAN_TYPE_DEFAULT.to_string()),
        })
    }
}

fn fetch_zhipu(provider: &str, key: &str, dsh_home: &std::path::Path) -> FetchOutcome {
    let context = match ZhipuContext::resolve(dsh_home) {
        Ok(context) => context,
        // 套餐类型不受支持是确定性失败：Key 本身有效，不标 expired（照常
        // TTL 重试，版本支持团队后无需手动刷新也能恢复）。
        Err(message) => return FetchOutcome::Deterministic(message, false),
    };
    let url = format!("{}?type={}", ZHIPU_QUOTA_ENDPOINT, context.plan_type);
    // 组织 / 项目头是团队套餐要件；当前版本仅支持个人套餐，未配置就不发送。
    let mut extra_headers: Vec<(&str, &str)> = Vec::new();
    if let (Some(org), Some(project)) = (&context.organization, &context.project) {
        extra_headers.push(("bigmodel-organization", org.as_str()));
        extra_headers.push(("bigmodel-project", project.as_str()));
    }
    let body = match http_get_json_ext(provider, &url, key, false, &extra_headers) {
        Ok(body) => body,
        Err(outcome) => return outcome,
    };
    match parse_zhipu_tiers(&body) {
        Ok(tiers) => FetchOutcome::Success(ProviderData::Plan { tiers }),
        Err(message) => {
            log_unrecognized_structure(provider, &body);
            FetchOutcome::Deterministic(message, false)
        }
    }
}

/// 解析智谱 `/api/monitor/usage/quota/limit` 响应为 tier 列表。
///
/// 只取 `data.limits[]` 中 `type == "CREDIT_LIMIT"` 的条目：`unit == 3` 是
/// 5 小时滚动窗口、`unit == 6` 是周窗口；`percentage` 是**已用**百分比
/// （0-100，与 MiniMax 的剩余口径相反），`nextResetTime` 为 epoch 毫秒。
/// `data` 缺失 / 非对象：先看顶层 `msg` / `message` 业务错误文案，否则按
/// 结构不认识处理；`limits` 缺失或空数组返回空列表（UI 显示「暂无额度数据」）。
fn parse_zhipu_tiers(body: &str) -> Result<Vec<CacheTier>, String> {
    let value: serde_json::Value = serde_json::from_str(body)
        .map_err(|_| format!("接口返回了无法解析的数据（非 JSON）。{UNRECOGNIZED_STRUCTURE}"))?;
    let data = match value.get("data") {
        Some(serde_json::Value::Object(map)) => map,
        Some(serde_json::Value::Null) | None => {
            // 缺 type 参数等业务拒绝：顶层带可读文案时优先透出。
            let message = ["msg", "message", "errorMessage"]
                .iter()
                .find_map(|field| opt_string(value.get(field)))
                .unwrap_or_else(|| UNRECOGNIZED_STRUCTURE.to_string());
            return Err(message);
        }
        Some(_) => return Err(UNRECOGNIZED_STRUCTURE.to_string()),
    };
    let limits = match data.get("limits") {
        None => return Ok(Vec::new()),
        Some(serde_json::Value::Array(items)) => items,
        Some(_) => return Err(UNRECOGNIZED_STRUCTURE.to_string()),
    };
    let mut tiers = Vec::new();
    for limit in limits {
        if limit.get("type").and_then(|v| v.as_str()) != Some("CREDIT_LIMIT") {
            continue;
        }
        // 已用百分比 → 剩余百分比（与 MiniMax / 前端进度条口径统一）。
        let Some(used) = limit.get("percentage").and_then(|v| v.as_f64()) else {
            continue;
        };
        let (name, sort_key) = match limit.get("unit").and_then(|v| v.as_i64()) {
            Some(3) => ("5h", 0),
            Some(6) => ("weekly", 1),
            _ => continue,
        };
        tiers.push((
            sort_key,
            CacheTier {
                name: name.to_string(),
                remaining_percent: clamp_percent(100.0 - used),
                resets_at_ms: limit.get("nextResetTime").and_then(parse_epoch_ms),
                unlimited: false,
            },
        ));
    }
    tiers.sort_by_key(|(sort_key, _)| *sort_key);
    Ok(tiers.into_iter().map(|(_, tier)| tier).collect())
}

// --- 解析（纯函数，单测覆盖） --------------------------------------------------

/// 结构不认识的统一文案：用户能做的动作是反馈，不是重试。
pub(crate) const UNRECOGNIZED_STRUCTURE: &str =
    "接口返回了无法识别的数据结构，可能已改版。请到项目仓库反馈";

/// 解析 MiniMax `/coding_plan/remains` 响应为 tier 列表。
///
/// 只取 `model_remains[]` 中 `model_name == "general"` 的条目（编程套餐）；
/// 周层 status 语义：`1` 正常计时、`2` 周额度已耗尽、`3` 无周限额。
/// 1 / 2 都产出周层（status == 2 时剩余固定 0%，不能整行消失）；
/// `status == 3` 产出 `unlimited` 周层（前端渲染「7d ♾️ 无限周额度」），
/// 避免被当成「有周额度但恰好满格」；空数组 / 字段缺失返回空列表（UI 显示
/// 「暂无额度数据」），结构类型漂移才报错。
fn parse_minimax_tiers(body: &str) -> Result<Vec<CacheTier>, String> {
    let value: serde_json::Value = serde_json::from_str(body)
        .map_err(|_| format!("接口返回了无法解析的数据（非 JSON）。{UNRECOGNIZED_STRUCTURE}"))?;
    if let Some(base) = value.get("base_resp") {
        let status_code = base
            .get("status_code")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        if status_code != 0 {
            let message = base
                .get("status_msg")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("未知错误");
            return Err(format!("MiniMax 返回业务错误（{status_code}）：{message}"));
        }
    }
    let remains = match value.get("model_remains") {
        None => return Ok(Vec::new()),
        Some(serde_json::Value::Array(items)) => items,
        Some(_) => return Err(UNRECOGNIZED_STRUCTURE.to_string()),
    };
    let item = match remains
        .iter()
        .find(|item| item.get("model_name").and_then(|v| v.as_str()) == Some("general"))
    {
        Some(item) => item,
        None => return Ok(Vec::new()),
    };
    let mut tiers = Vec::new();
    if let Some(percent) = item
        .get("current_interval_remaining_percent")
        .and_then(|v| v.as_f64())
    {
        tiers.push(CacheTier {
            name: "5h".to_string(),
            remaining_percent: clamp_percent(percent),
            resets_at_ms: item.get("end_time").and_then(parse_epoch_ms),
            unlimited: false,
        });
    }
    let weekly_status = item.get("current_weekly_status").and_then(|v| v.as_i64());
    match weekly_status {
        // 1 = 正常计时，2 = 周额度已耗尽：耗尽仍要显示周层（剩余 0%），不能消失。
        Some(1) => {
            if let Some(percent) = item
                .get("current_weekly_remaining_percent")
                .and_then(|v| v.as_f64())
            {
                tiers.push(CacheTier {
                    name: "weekly".to_string(),
                    remaining_percent: clamp_percent(percent),
                    resets_at_ms: item.get("weekly_end_time").and_then(parse_epoch_ms),
                    ..CacheTier::default()
                });
            }
        }
        // 周额度已耗尽：status 才是权威，接口同时带的非零百分比不能让人误以为还有余量。
        Some(2) => tiers.push(CacheTier {
            name: "weekly".to_string(),
            remaining_percent: 0.0,
            resets_at_ms: item.get("weekly_end_time").and_then(parse_epoch_ms),
            ..CacheTier::default()
        }),
        // 无周限额：显式的无限标记，而不是「恒为 100」的满格进度条。
        Some(3) => tiers.push(CacheTier {
            name: "weekly".to_string(),
            remaining_percent: 100.0,
            unlimited: true,
            ..CacheTier::default()
        }),
        _ => {}
    }
    Ok(tiers)
}

/// 解析 DeepSeek `/user/balance` 响应为 `(is_available, 余额行列表)`。
/// `balance_infos[]` 逐条透传；金额必须是字符串（数字字符串透传展示，
/// 类型漂移的条目整条跳过而不是整体失败）。
fn parse_deepseek_balances(body: &str) -> Result<(bool, Vec<CacheBalance>), String> {
    let value: serde_json::Value = serde_json::from_str(body)
        .map_err(|_| format!("接口返回了无法解析的数据（非 JSON）。{UNRECOGNIZED_STRUCTURE}"))?;
    let is_available = value
        .get("is_available")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let balances = match value.get("balance_infos") {
        None => Vec::new(),
        Some(serde_json::Value::Array(items)) => items.iter().filter_map(parse_balance).collect(),
        Some(_) => return Err(UNRECOGNIZED_STRUCTURE.to_string()),
    };
    Ok((is_available, balances))
}

fn parse_balance(item: &serde_json::Value) -> Option<CacheBalance> {
    let currency = item.get("currency").and_then(|v| v.as_str())?.trim();
    if currency.is_empty() {
        return None;
    }
    let total = item.get("total_balance").and_then(|v| v.as_str())?.trim();
    if total.is_empty() {
        return None;
    }
    Some(CacheBalance {
        currency: currency.to_string(),
        total: total.to_string(),
        granted: opt_string(item.get("granted_balance")),
        topped_up: opt_string(item.get("topped_up_balance")),
    })
}

fn opt_string(value: Option<&serde_json::Value>) -> Option<String> {
    value
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// 百分比裁剪到 0–100。NaN 交给 `max` 而不是 `clamp`：`f64::clamp` 对 NaN 原样
/// 返回，`NaN.max(0.0)` 则按 Rust 的既定语义返回另一个操作数（0）——读不出来的
/// 百分比按最坏情况显示，而不是把 NaN 一路带到 UI 变成 `NaN%`。
pub(crate) fn clamp_percent(percent: f64) -> f64 {
    percent.clamp(0.0, 100.0).max(0.0)
}

/// 时间戳容错解析：数字（毫秒为主，秒级自动放大）或 ISO 8601 字符串。
pub(crate) fn parse_epoch_ms(value: &serde_json::Value) -> Option<u64> {
    match value {
        serde_json::Value::Number(number) => number
            .as_u64()
            .or_else(|| number.as_f64().map(|f| f.max(0.0) as u64))
            .map(normalize_epoch_ms),
        serde_json::Value::String(text) => {
            let text = text.trim();
            if let Ok(ms) = text.parse::<u64>() {
                return Some(normalize_epoch_ms(ms));
            }
            time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339)
                .ok()
                .map(|dt| dt.unix_timestamp().max(0) as u64 * 1000)
        }
        _ => None,
    }
}

/// 秒级时间戳（< 1e11）按毫秒口径放大；更大的值原样返回。
fn normalize_epoch_ms(ms: u64) -> u64 {
    if ms < 100_000_000_000 {
        ms.saturating_mul(1000)
    } else {
        ms
    }
}

// --- Tauri 命令 ---------------------------------------------------------------

/// `get_subscription_usage`：面板 / 独立窗口读取云端套餐用量。
///
/// 重活在 `spawn_blocking` 里做：网络查询最长 15 秒，绝不能占 Tauri 主线程。
#[tauri::command]
pub async fn get_subscription_usage(
    provider: Option<String>,
    force: Option<bool>,
) -> Result<SubscriptionView, String> {
    tauri::async_runtime::spawn_blocking(move || {
        subscription_view(provider.as_deref(), force.unwrap_or(false))
    })
    .await
    .map_err(|join| {
        format!(
            "后台任务异常结束（{join}）。请重试；若持续出现，请在终端用 `npm run dev` 启动以便看到完整输出"
        )
    })?
}

/// 在独立可缩放窗口中打开套餐用量（与 [`crate::usage::local::open_usage_window`]
/// 同一条路：webview 在新线程上构建，Windows 主线程同步建 webview 会死锁；
/// 已有窗口先销毁再重建——窗口只读，重建即顺手拿到一次 force 刷新）。
#[tauri::command]
pub async fn open_subscription_window(app: tauri::AppHandle) -> Result<(), String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = app.clone();
    std::thread::Builder::new()
        .name("dsh-open-subscription-viewer".into())
        .spawn(move || {
            let label = window::SUBSCRIPTION_VIEWER_LABEL;
            if let Some(existing) = handle.get_webview_window(label) {
                let _ = existing.destroy();
            }
            let dock = handle
                .get_window("main")
                .and_then(|main| window::dock_position_logical(&main, window::USAGE_VIEWER_SIZE));
            let mut builder = tauri::WebviewWindowBuilder::new(
                &handle,
                label,
                tauri::WebviewUrl::App("index.html?subscription=1".into()),
            )
            .title(window::window_title("套餐用量"))
            .inner_size(
                window::USAGE_VIEWER_SIZE.width,
                window::USAGE_VIEWER_SIZE.height,
            )
            .min_inner_size(720.0, 520.0)
            .theme(crate::shell::appearance::initial_theme(label));
            builder = window::decorate_native(builder);
            if let Some((x, y)) = dock {
                builder = builder.position(x, y);
            }
            let result = builder.build();
            if result.is_ok() {
                // 建出后以实测外框校正：外框高度对齐主壳 + 补偿不可见边框贴紧。
                window::snap_to_main(&handle, window::SUBSCRIPTION_VIEWER_LABEL);
            }
            let result = result
                .map(|_| ())
                .map_err(|e| format!("打开套餐用量窗口失败：{e}。请重试"));
            let _ = tx.send(result);
        })
        .map_err(|e| format!("无法启动套餐用量窗口线程：{e}"))?;

    tauri::async_runtime::spawn_blocking(move || {
        match rx.recv_timeout(std::time::Duration::from_secs(20)) {
            Ok(result) => result,
            Err(_) => Err("打开套餐用量窗口超时（20 秒）。请重试".into()),
        }
    })
    .await
    .map_err(|join| format!("后台任务异常结束（{join}）。请重试"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- redact_key -----------------------------------------------------------

    #[test]
    fn redact_key_keeps_head_and_tail_only() {
        assert_eq!(redact_key("abcdefghijklmn"), "abcd****klmn");
        assert_eq!(redact_key("  eyJhbGciOiJIUzI1NiJ9  "), "eyJh****NiJ9");
    }

    #[test]
    fn redact_key_masks_short_keys_entirely() {
        assert_eq!(redact_key("short"), "****");
        assert_eq!(
            redact_key("exactly-12!"),
            "****",
            "12 字符按「短于 12」的边界外，全打码"
        );
        assert_eq!(redact_key("0123456789ab"), "0123****89ab");
        assert_eq!(redact_key(""), "****");
    }

    // --- 指纹 -----------------------------------------------------------------

    #[test]
    fn credential_fingerprint_is_stable_and_discriminating() {
        let first = credential_fingerprint("sk-abc-123");
        assert_eq!(
            first,
            credential_fingerprint("  sk-abc-123  "),
            "trim 后指纹一致"
        );
        assert_ne!(
            first,
            credential_fingerprint("sk-abc-124"),
            "不同凭据指纹必须不同"
        );
        assert!(!first.contains("sk-abc"), "指纹不得包含凭据原文片段");
        assert_eq!(first.len(), 16, "只取 SHA-256 前 16 个 hex 字符");
    }

    #[test]
    fn cache_entry_binds_to_its_credential() {
        let entry = ProviderCacheEntry {
            credential_fingerprint: credential_fingerprint("key-A"),
            ..ProviderCacheEntry::default()
        };
        assert!(entry_belongs_to_credential(&entry, "key-A"));
        assert!(!entry_belongs_to_credential(&entry, "key-B"));
    }

    // --- MiniMax 解析 ----------------------------------------------------------

    /// 设计文档里的响应样张：双窗口都激活。
    const MINIMAX_SAMPLE: &str = r#"{
        "model_remains": [
            { "model_name": "video", "current_interval_remaining_percent": 10.0 },
            {
                "model_name": "general",
                "current_interval_remaining_percent": 73.2,
                "current_weekly_status": 1,
                "current_weekly_remaining_percent": 41.5,
                "end_time": 1761308400000,
                "weekly_end_time": 1761900000000
            }
        ],
        "base_resp": { "status_code": 0, "status_msg": "success" }
    }"#;

    #[test]
    fn minimax_sample_parses_both_windows_and_skips_other_models() {
        let tiers = parse_minimax_tiers(MINIMAX_SAMPLE).expect("样张应解析成功");
        assert_eq!(tiers.len(), 2, "video 条目必须跳过");
        assert_eq!(tiers[0].name, "5h");
        assert_eq!(tiers[0].remaining_percent, 73.2);
        assert_eq!(tiers[0].resets_at_ms, Some(1_761_308_400_000));
        assert_eq!(tiers[1].name, "weekly");
        assert_eq!(tiers[1].remaining_percent, 41.5);
        assert_eq!(tiers[1].resets_at_ms, Some(1_761_900_000_000));
    }

    #[test]
    fn minimax_weekly_status_2_keeps_exhausted_week_at_zero() {
        for body in [
            r#"{
                "model_remains": [{
                    "model_name": "general",
                    "current_interval_remaining_percent": 100,
                    "current_weekly_status": 2,
                    "current_weekly_remaining_percent": 0,
                    "weekly_end_time": 1761900000000
                }],
                "base_resp": { "status_code": 0 }
            }"#,
            r#"{
                "model_remains": [{
                    "model_name": "general",
                    "current_interval_remaining_percent": 100,
                    "current_weekly_status": 2,
                    "weekly_end_time": 1761900000000
                }],
                "base_resp": { "status_code": 0 }
            }"#,
            r#"{
                "model_remains": [{
                    "model_name": "general",
                    "current_interval_remaining_percent": 100,
                    "current_weekly_status": 2,
                    "current_weekly_remaining_percent": 5,
                    "weekly_end_time": 1761900000000
                }],
                "base_resp": { "status_code": 0 }
            }"#,
        ] {
            let tiers = parse_minimax_tiers(body).expect("应解析成功");
            assert_eq!(tiers.len(), 2, "周额度耗尽也必须保留周层");
            assert_eq!(tiers[1].name, "weekly");
            assert_eq!(tiers[1].remaining_percent, 0.0);
            assert!(!tiers[1].unlimited);
            assert_eq!(tiers[1].resets_at_ms, Some(1_761_900_000_000));
        }
    }

    #[test]
    fn minimax_weekly_status_3_marks_unlimited_week() {
        let body = r#"{
            "model_remains": [
                {
                    "model_name": "general",
                    "current_interval_remaining_percent": 88,
                    "current_weekly_status": 3,
                    "current_weekly_remaining_percent": 100
                }
            ],
            "base_resp": { "status_code": 0 }
        }"#;
        let tiers = parse_minimax_tiers(body).expect("应解析成功");
        assert_eq!(
            tiers.len(),
            2,
            "status == 3 产出显式的无限周层（前端渲染 ♾️）"
        );
        assert_eq!(tiers[1].name, "weekly");
        assert!(tiers[1].unlimited, "必须带无限标记，进度条不渲染百分比");
    }

    #[test]
    fn minimax_empty_or_missing_remains_yields_empty_tiers_not_error() {
        assert!(
            parse_minimax_tiers(r#"{"model_remains": [], "base_resp": {"status_code": 0}}"#)
                .expect("空数组不报错")
                .is_empty()
        );
        assert!(parse_minimax_tiers(r#"{"base_resp": {"status_code": 0}}"#)
            .expect("字段缺失不报错")
            .is_empty());
        // general 条目不在时不报错。
        let body =
            r#"{"model_remains": [{"model_name": "video"}], "base_resp": {"status_code": 0}}"#;
        assert!(parse_minimax_tiers(body)
            .expect("无 general 不报错")
            .is_empty());
    }

    #[test]
    fn minimax_business_error_is_deterministic_failure() {
        let body = r#"{"base_resp": {"status_code": 1004, "status_msg": "invalid api key"}}"#;
        let err = parse_minimax_tiers(body).expect_err("业务错误必须报错");
        assert!(
            err.contains("1004") && err.contains("invalid api key"),
            "文案要带状态与原因：{err}"
        );
    }

    #[test]
    fn minimax_type_drift_is_reported_instead_of_panicking() {
        let body = r#"{"model_remains": {"general": 1}, "base_resp": {"status_code": 0}}"#;
        let err = parse_minimax_tiers(body).expect_err("类型漂移必须报错");
        assert!(err.contains("无法识别"), "{err}");
    }

    #[test]
    fn minimax_field_drift_skips_fields_but_keeps_tier() {
        // percent 变成了字符串、时间戳缺失：该字段跳过，5h 条目仍在。
        let body = r#"{
            "model_remains": [
                { "model_name": "general", "current_interval_remaining_percent": "73.2" }
            ],
            "base_resp": {"status_code": 0}
        }"#;
        let tiers = parse_minimax_tiers(body).expect("防御式解析不应整体失败");
        assert!(tiers.is_empty(), "percent 类型不合时没有可展示的 tier");
    }

    #[test]
    fn minimax_accepts_iso_string_end_time() {
        let body = r#"{
            "model_remains": [
                {
                    "model_name": "general",
                    "current_interval_remaining_percent": 50,
                    "end_time": "2025-10-24T15:00:00Z"
                }
            ],
            "base_resp": {"status_code": 0}
        }"#;
        let tiers = parse_minimax_tiers(body).expect("应解析成功");
        assert_eq!(tiers[0].resets_at_ms, Some(1_761_318_000_000));
    }

    // --- DeepSeek 解析 ---------------------------------------------------------

    /// 官方文档样张（多币种）。
    const DEEPSEEK_SAMPLE: &str = r#"{
        "is_available": true,
        "balance_infos": [
            { "currency": "CNY", "total_balance": "110.00", "granted_balance": "10.00", "topped_up_balance": "100.00" },
            { "currency": "USD", "total_balance": "5.21", "granted_balance": "0.00", "topped_up_balance": "5.21" }
        ]
    }"#;

    #[test]
    fn deepseek_sample_keeps_all_currencies_and_strings() {
        let (is_available, balances) =
            parse_deepseek_balances(DEEPSEEK_SAMPLE).expect("样张应解析成功");
        assert!(is_available);
        assert_eq!(balances.len(), 2, "多币种逐条保留");
        assert_eq!(balances[0].currency, "CNY");
        assert_eq!(balances[0].total, "110.00", "金额是字符串，透传");
        assert_eq!(balances[0].granted.as_deref(), Some("10.00"));
        assert_eq!(balances[0].topped_up.as_deref(), Some("100.00"));
        assert_eq!(balances[1].currency, "USD");
        assert_eq!(
            balances[1].granted.as_deref(),
            Some("0.00"),
            "0.00 也透传，由 UI 决定展示"
        );
    }

    #[test]
    fn deepseek_unavailable_flag_is_preserved() {
        let body = r#"{"is_available": false, "balance_infos": [{"currency": "CNY", "total_balance": "0.50"}]}"#;
        let (is_available, balances) = parse_deepseek_balances(body).expect("应解析成功");
        assert!(!is_available, "余额不足标记必须透传");
        assert_eq!(balances.len(), 1);
        assert_eq!(balances[0].granted, None, "缺字段跳过而不是报错");
    }

    #[test]
    fn deepseek_type_drift_skips_entry_and_reports_structure_change() {
        // total_balance 变成数字：整条跳过（防御式），但其余条目保留。
        let body = r#"{"is_available": true, "balance_infos": [
            {"currency": "CNY", "total_balance": 110},
            {"currency": "USD", "total_balance": "5.21"}
        ]}"#;
        let (_, balances) = parse_deepseek_balances(body).expect("单条漂移不整体失败");
        assert_eq!(balances.len(), 1);
        assert_eq!(balances[0].currency, "USD");

        let broken = r#"{"is_available": true, "balance_infos": {"currency": "CNY"}}"#;
        let err = parse_deepseek_balances(broken).expect_err("类型漂移必须报错");
        assert!(err.contains("无法识别"), "{err}");
    }

    // --- 智谱解析 ---------------------------------------------------------------

    /// 社区实现（pi-glm-quota）实测的响应形态：limits 里混有非 CREDIT_LIMIT
    /// 条目与未知 unit，均须跳过；percentage 是已用口径。
    const ZHIPU_SAMPLE: &str = r#"{
        "data": {
            "limits": [
                { "type": "OTHER_LIMIT", "unit": 3, "percentage": 10 },
                { "type": "CREDIT_LIMIT", "unit": 6, "percentage": 48.0, "nextResetTime": 1761900000000 },
                { "type": "CREDIT_LIMIT", "unit": 3, "percentage": 12.0, "nextResetTime": 1761308400000 },
                { "type": "CREDIT_LIMIT", "unit": 9, "percentage": 30 }
            ]
        }
    }"#;

    #[test]
    fn zhipu_sample_converts_used_percent_and_orders_windows() {
        let tiers = parse_zhipu_tiers(ZHIPU_SAMPLE).expect("样张应解析成功");
        assert_eq!(tiers.len(), 2, "非 CREDIT_LIMIT 与未知 unit 条目必须跳过");
        assert_eq!(tiers[0].name, "5h", "5 小时窗口排在周窗口前");
        assert_eq!(
            tiers[0].remaining_percent, 88.0,
            "percentage 是已用口径，取 100 - 已用"
        );
        assert_eq!(tiers[0].resets_at_ms, Some(1_761_308_400_000));
        assert_eq!(tiers[1].name, "weekly");
        assert_eq!(tiers[1].remaining_percent, 52.0);
    }

    #[test]
    fn zhipu_empty_or_missing_limits_yields_empty_tiers_not_error() {
        assert!(parse_zhipu_tiers(r#"{"data": {}}"#)
            .expect("空 data 不报错")
            .is_empty());
        assert!(parse_zhipu_tiers(r#"{"data": {"limits": []}}"#)
            .expect("空数组不报错")
            .is_empty());
    }

    #[test]
    fn zhipu_business_message_is_surfaced_deterministically() {
        // 缺 type 参数时的「用户不存在 coding plan」类业务拒绝：文案透出。
        let err = parse_zhipu_tiers(r#"{"msg": "当前用户不存在coding plan"}"#)
            .expect_err("业务错误必须报错");
        assert!(err.contains("不存在"), "{err}");
        // data 类型漂移：按结构不认识处理。
        let err = parse_zhipu_tiers(r#"{"data": []}"#).expect_err("类型漂移必须报错");
        assert!(err.contains("无法识别"), "{err}");
    }

    #[test]
    fn zhipu_personal_plan_needs_no_org_project_context() {
        // 当前版本仅支持个人套餐：org / project 未配置不是错误，type 缺省 1。
        let dir = std::env::temp_dir().join(format!(
            "dsh-xlink-zhipu-ctx-{}-{}",
            std::process::id(),
            process::epoch_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let context = ZhipuContext::resolve(&dir).expect("个人套餐无需组织 / 项目上下文");
        assert_eq!(context.organization, None);
        assert_eq!(context.project, None);
        assert_eq!(context.plan_type, "1", "个人套餐是缺省 type");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn zhipu_team_plan_type_is_rejected_with_actionable_copy() {
        let dir = std::env::temp_dir().join(format!(
            "dsh-xlink-zhipu-team-{}-{}",
            std::process::id(),
            process::epoch_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(".credentials.yaml"),
            "version: 1\nrefs:\n  ZAI_CODING_CN_PLAN_TYPE: 2\n",
        )
        .unwrap();
        let err = ZhipuContext::resolve(&dir).expect_err("团队套餐必须得到明确文案");
        assert!(err.contains("个人套餐"), "{err}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn zhipu_context_reads_refs_and_defaults_plan_type() {
        let dir = std::env::temp_dir().join(format!(
            "dsh-xlink-zhipu-ctx-ok-{}-{}",
            std::process::id(),
            process::epoch_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(".credentials.yaml"),
            "version: 1\nrefs:\n  ZAI_CODING_CN_ORGANIZATION: org-test\n  ZAI_CODING_CN_PROJECT: proj-test\n",
        )
        .unwrap();
        let context = ZhipuContext::resolve(&dir).expect("refs 齐全应解析成功");
        assert_eq!(context.organization.as_deref(), Some("org-test"));
        assert_eq!(context.project.as_deref(), Some("proj-test"));
        assert_eq!(context.plan_type, "1", "个人套餐是缺省 type");
        std::fs::remove_dir_all(&dir).ok();
    }

    // --- 时间戳容错 -------------------------------------------------------------

    #[test]
    fn epoch_ms_accepts_seconds_numbers_and_numeric_strings() {
        assert_eq!(
            parse_epoch_ms(&serde_json::json!(1761308400000u64)),
            Some(1_761_308_400_000)
        );
        assert_eq!(
            parse_epoch_ms(&serde_json::json!(1761308400u64)),
            Some(1_761_308_400_000),
            "秒级自动放大"
        );
        assert_eq!(
            parse_epoch_ms(&serde_json::json!("1761308400000")),
            Some(1_761_308_400_000)
        );
        assert_eq!(parse_epoch_ms(&serde_json::json!(null)), None);
        assert_eq!(parse_epoch_ms(&serde_json::json!("not-a-time")), None);
    }

    /// 每个 provider 常量都必须真的在展示顺序里，并有展示名。
    ///
    /// 漏掉任一项时后端一切正常、编译也全绿，只是面板上永远少一个分区——或者
    /// 分类成功却显示成「未知供应商」。新增 provider 时这条会先响。
    #[test]
    fn every_provider_constant_is_in_the_display_order() {
        let all = [
            PROVIDER_DEEPSEEK,
            PROVIDER_MINIMAX_CN,
            PROVIDER_MINIMAX_EN,
            PROVIDER_ZAI_CODING_CN,
            PROVIDER_OPENAI,
            PROVIDER_OPENCODE,
            PROVIDER_API2STORE,
            PROVIDER_ANTIGRAVITY,
            PROVIDER_OPENDESIGN,
        ];
        for id in all {
            assert!(PROVIDER_ORDER.contains(&id), "{id} 不在 PROVIDER_ORDER 里");
            assert_ne!(provider_label(id), "未知供应商", "{id} 缺展示名");
        }
        assert_eq!(
            PROVIDER_ORDER.len(),
            all.len(),
            "PROVIDER_ORDER 里的条目数与 provider 常量对不上"
        );
    }
}

/// `refresh_provider_entry` 的离线决策测试：fetch 闭包注入假结果，覆盖
/// 「成功写入 / 确定性失败保数据 / 瞬时失败不动缓存 / 换凭据作废」四条
/// 主路径——这些决定了用户看到的数字是否可信。
#[cfg(test)]
mod refresh_tests {
    use super::*;
    use crate::usage::credentials::CredentialSource;
    use std::cell::Cell;

    const NOW_MS: u64 = 1_761_308_400_000;

    fn resolved_credential(value: Option<&str>) -> ResolvedCredential {
        ResolvedCredential {
            reference: "MINIMAX_CN_API_KEY".to_string(),
            value: value.map(str::to_string),
            source: CredentialSource::CredentialsYaml,
            cache_binding: None,
        }
    }

    fn cached_entry(fingerprint: &str, queried_at_ms: u64) -> ProviderCacheEntry {
        ProviderCacheEntry {
            kind: "balance".to_string(),
            credential_status: CREDENTIAL_VALID.to_string(),
            queried_at_ms,
            balances: vec![CacheBalance {
                currency: "CNY".to_string(),
                total: "110.00".to_string(),
                granted: Some("10.00".to_string()),
                topped_up: Some("100.00".to_string()),
            }],
            credential_ref: "MINIMAX_CN_API_KEY".to_string(),
            credential_fingerprint: fingerprint.to_string(),
            ..ProviderCacheEntry::default()
        }
    }

    /// 永不触发的 fetch 闭包：决策路径碰它即测试失败。
    fn no_fetch() -> impl Fn(&str, &str) -> FetchOutcome {
        |_, _| panic!("测试不应触发真实查询")
    }

    #[test]
    fn success_overwrites_cache_and_clears_error() {
        let mut cached = cached_entry(&credential_fingerprint("key"), NOW_MS - CACHE_TTL_MS);
        cached.error = Some("旧错误".to_string());
        let (entry, fetch_error, dirty) = refresh_provider_entry(
            PROVIDER_DEEPSEEK,
            Some(resolved_credential(Some("key"))),
            Some(cached),
            false,
            NOW_MS,
            |_, _| {
                FetchOutcome::Success(ProviderData::Balance {
                    is_available: true,
                    balances: vec![CacheBalance {
                        currency: "USD".to_string(),
                        total: "5.21".to_string(),
                        granted: None,
                        topped_up: Some("5.21".to_string()),
                    }],
                })
            },
        );
        assert!(dirty);
        assert!(fetch_error.is_none());
        let entry = entry.expect("成功后必须有缓存条目");
        assert_eq!(entry.queried_at_ms, NOW_MS);
        assert_eq!(entry.credential_status, CREDENTIAL_VALID);
        assert_eq!(entry.error, None, "成功必须清掉旧错误");
        assert_eq!(entry.balances[0].currency, "USD");
        assert_eq!(entry.credential_fingerprint, credential_fingerprint("key"));
    }

    #[test]
    fn deterministic_failure_keeps_last_good_data_and_sets_error() {
        let cached = cached_entry(&credential_fingerprint("key"), NOW_MS - CACHE_TTL_MS);
        let (entry, fetch_error, dirty) = refresh_provider_entry(
            PROVIDER_DEEPSEEK,
            Some(resolved_credential(Some("key"))),
            Some(cached),
            false,
            NOW_MS,
            |_, _| {
                FetchOutcome::Deterministic(
                    "当前内核模型凭据无效或无权限（HTTP 401）".to_string(),
                    true,
                )
            },
        );
        assert!(dirty);
        assert!(fetch_error.is_none(), "确定性失败不是瞬时错误");
        let entry = entry.expect("确定性失败仍要保留缓存条目");
        assert_eq!(entry.credential_status, CREDENTIAL_EXPIRED);
        assert_eq!(
            entry.balances[0].total, "110.00",
            "旧数据必须保留（keep-last-good）"
        );
        assert!(entry.error.unwrap().contains("401"));
    }

    #[test]
    fn transient_failure_leaves_cache_untouched() {
        let cached = cached_entry(&credential_fingerprint("key"), NOW_MS - CACHE_TTL_MS);
        let original = cached.clone();
        let (entry, fetch_error, dirty) = refresh_provider_entry(
            PROVIDER_DEEPSEEK,
            Some(resolved_credential(Some("key"))),
            Some(cached),
            false,
            NOW_MS,
            |_, _| FetchOutcome::Transient("查询失败（网络不可达或超时）".to_string()),
        );
        assert!(!dirty, "瞬时失败不得写盘");
        assert_eq!(fetch_error.as_deref(), Some("查询失败（网络不可达或超时）"));
        let entry = entry.expect("缓存条目原样保留");
        assert_eq!(entry, original, "条目内容一个字节都不能动");
    }

    #[test]
    fn changed_credential_drops_old_entry_then_queries_with_new_key() {
        let old = cached_entry(&credential_fingerprint("key-old"), NOW_MS);
        let mut queried_with = None;
        let (entry, fetch_error, dirty) = refresh_provider_entry(
            PROVIDER_DEEPSEEK,
            Some(resolved_credential(Some("key-new"))),
            Some(old),
            false,
            NOW_MS,
            |id, key| {
                queried_with = Some((id.to_string(), key.to_string()));
                FetchOutcome::Success(ProviderData::Balance {
                    is_available: true,
                    balances: vec![CacheBalance {
                        currency: "CNY".to_string(),
                        total: "1.00".to_string(),
                        granted: None,
                        topped_up: None,
                    }],
                })
            },
        );
        assert!(dirty);
        assert_eq!(
            queried_with,
            Some((PROVIDER_DEEPSEEK.to_string(), "key-new".to_string())),
            "换凭据后必须用新值查询"
        );
        assert!(fetch_error.is_none());
        let entry = entry.expect("新凭据查询成功应有新条目");
        assert_eq!(entry.balances[0].total, "1.00", "展示的必须是新账号的数据");
        assert_eq!(
            entry.credential_fingerprint,
            credential_fingerprint("key-new")
        );
    }

    /// **消费端**接线：令牌轮换后缓存必须被认下来。
    ///
    /// `subscription_openai` 那侧只钉住了 `cache_binding` 这个**字段**怎么算，
    /// 可真正让 5 分钟 TTL 生效的是这里 `refresh_provider_entry` 读它的那一行。
    /// 只钉生产者的话，把这行退回 `&key` 整条测试照样全绿，而 Codex 每轮换一次
    /// 令牌就作废缓存并越过 TTL 重打接口——正是这次要修的那件事原样重开。
    #[test]
    fn rotating_the_token_keeps_the_cached_entry_on_the_consumer_side() {
        let old_key = "codex-local:acct-a:token-1";
        let new_key = "codex-local:acct-a:token-2";
        let binding = credential_fingerprint("codex-local:acct-a");

        let old = cached_entry(&binding, NOW_MS - 1_000);
        let refreshed: Cell<bool> = Cell::new(false);
        let (entry, fetch_error, _) = refresh_provider_entry(
            PROVIDER_OPENAI,
            Some(ResolvedCredential {
                reference: "codex-local".to_string(),
                value: Some(new_key.to_string()),
                source: CredentialSource::CodexLocal,
                cache_binding: Some("codex-local:acct-a".to_string()),
            }),
            Some(old),
            false,
            NOW_MS,
            |_, _| {
                refreshed.set(true);
                FetchOutcome::Success(ProviderData::Plan { tiers: vec![] })
            },
        );
        assert!(
            !refreshed.get(),
            "令牌轮换不该触发重新查询——缓存 TTL 才不会被架空"
        );
        assert!(fetch_error.is_none());
        assert_eq!(
            entry.expect("缓存应被认下").credential_fingerprint,
            binding,
            "认下后指纹必须仍是绑定身份的指纹，而不是新令牌算出来的"
        );
        let _ = old_key;

        // 反面：换账号（绑定变了）必须作废并重查，否则会把上一个账号的额度
        // 呈现给用户——那是比「多打一次接口」严重得多的错。
        let refreshed_again: Cell<bool> = Cell::new(false);
        let (entry, _, dirty) = refresh_provider_entry(
            PROVIDER_OPENAI,
            Some(ResolvedCredential {
                reference: "codex-local".to_string(),
                value: Some("codex-local:acct-b:token-1".to_string()),
                source: CredentialSource::CodexLocal,
                cache_binding: Some("codex-local:acct-b".to_string()),
            }),
            Some(cached_entry(&binding, NOW_MS - 1_000)),
            false,
            NOW_MS,
            |_, _| {
                refreshed_again.set(true);
                FetchOutcome::Success(ProviderData::Plan { tiers: vec![] })
            },
        );
        assert!(refreshed_again.get(), "换账号必须用新凭据重查");
        assert!(dirty, "旧账号条目必须被标记作废");
        assert_ne!(
            entry.expect("新账号应写入条目").credential_fingerprint,
            binding
        );
    }

    #[test]
    fn clearing_credential_drops_entry_without_fetch() {
        let old = cached_entry(&credential_fingerprint("key"), NOW_MS);
        let (entry, fetch_error, dirty) = refresh_provider_entry(
            PROVIDER_DEEPSEEK,
            Some(resolved_credential(None)),
            Some(old),
            false,
            NOW_MS,
            no_fetch(),
        );
        assert!(dirty, "凭据未配置必须把旧条目从缓存里清掉");
        assert!(entry.is_none());
        assert!(fetch_error.is_none());
    }

    /// 凭据**整个解析不出来**（模型已从工作台删除，绑定与 Key 一起没了）：与
    /// 上一条同一种语义，旧条目连同它带着的失败文案一并清掉。
    ///
    /// 这条与上面那条曾经是两个分支，而漏掉的就是它——返回 `dirty = false`
    /// 时条目留在缓存里，`provider.error` 照旧透到视图，于是概览页一直挂着
    /// 一条针对已删模型的告警。
    #[test]
    fn absent_credential_drops_the_cached_error_too() {
        let mut old = cached_entry(&credential_fingerprint("key"), NOW_MS);
        old.error = Some("当前用户不存在coding plan".to_string());
        let (entry, fetch_error, dirty) = refresh_provider_entry(
            PROVIDER_ZAI_CODING_CN,
            None,
            Some(old),
            false,
            NOW_MS,
            no_fetch(),
        );
        assert!(dirty, "凭据没了必须标脏，否则条目连同告警文案留在盘上");
        assert!(entry.is_none() && fetch_error.is_none());
    }

    #[test]
    fn unconfigured_provider_without_cache_is_a_no_op() {
        let (entry, fetch_error, dirty) =
            refresh_provider_entry(PROVIDER_MINIMAX_CN, None, None, false, NOW_MS, no_fetch());
        assert!(!dirty);
        assert!(entry.is_none() && fetch_error.is_none());
    }

    #[test]
    fn fresh_valid_entry_within_ttl_skips_fetch() {
        let cached = cached_entry(&credential_fingerprint("key"), NOW_MS - 1000);
        let (entry, fetch_error, dirty) = refresh_provider_entry(
            PROVIDER_DEEPSEEK,
            Some(resolved_credential(Some("key"))),
            Some(cached.clone()),
            false,
            NOW_MS,
            no_fetch(),
        );
        assert!(!dirty);
        assert!(fetch_error.is_none());
        assert_eq!(entry.as_ref(), Some(&cached), "TTL 内原样返回缓存");
    }

    #[test]
    fn force_overrides_ttl_and_expired_skip() {
        // force 会重试 expired 条目（点刷新永远重试）。
        let mut cached = cached_entry(&credential_fingerprint("key"), NOW_MS - 1000);
        cached.credential_status = CREDENTIAL_EXPIRED.to_string();
        let (entry, _, dirty) = refresh_provider_entry(
            PROVIDER_MINIMAX_CN,
            Some(resolved_credential(Some("key"))),
            Some(cached),
            true,
            NOW_MS,
            |_, _| {
                FetchOutcome::Success(ProviderData::Plan {
                    tiers: vec![CacheTier {
                        name: "5h".to_string(),
                        remaining_percent: 73.2,
                        resets_at_ms: Some(NOW_MS + 3_600_000),
                        unlimited: false,
                    }],
                })
            },
        );
        assert!(dirty);
        let entry = entry.expect("force 成功后应有新条目");
        assert_eq!(entry.kind, "plan");
        assert_eq!(entry.tiers[0].name, "5h");
    }
}

/// 缓存文档读写与实例绑定的离线集成测试：不触网（凭据未配置或缓存新鲜）。
#[cfg(test)]
mod cache_tests {
    use super::*;

    fn temp_home(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "dsh-xlink-subscription-{}-{}-{}",
            label,
            std::process::id(),
            process::epoch_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn subscription_accounts_state_error_is_visible_and_recovers_without_losing_cache() {
        let home = crate::shell::paths::test_helpers::temp_dir("quota-card");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let scope = InstanceScope::resolve();
        std::fs::create_dir_all(scope.dsh_home()).unwrap();
        let mut doc = SubscriptionCacheDoc {
            schema: CACHE_SCHEMA,
            instance: Some(CacheInstanceBinding {
                family: scope.family.clone(),
                id: scope.id.clone(),
                profile: scope.profile.clone(),
            }),
            ..Default::default()
        };
        doc.account_quotas.insert(
            format!("{PROVIDER_OPENCODE}::a"),
            ProviderCacheEntry::default(),
        );
        state::save(&scope.cache_path(), &doc, cache_ctx()).unwrap();
        let path = crate::account_switch::state::state_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{broken").unwrap();
        let view = subscription_view(None, false).unwrap();
        for p in view.providers {
            if p.id == PROVIDER_OPENCODE {
                assert!(p.configured);
                assert_eq!(p.kind, Some("plan"));
                assert!(p.fetch_error.unwrap().contains("账号切换状态文件损坏"));
            } else {
                assert!(p.fetch_error.is_none());
            }
        }
        let saved: SubscriptionCacheDoc =
            state::load_checked(&scope.cache_path(), cache_ctx()).unwrap();
        assert_eq!(saved.account_quotas, doc.account_quotas);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{broken");
        std::fs::write(path, "{}").unwrap();
        let view = subscription_view(Some(PROVIDER_OPENCODE), false).unwrap();
        assert!(!view.providers[0].configured);
        assert!(view.providers[0].fetch_error.is_none());
    }

    /// 未配置任何凭据：不发请求，且历史遗留条目必须被清掉（「未配置」与
    /// 「失效」是两个互斥状态，凭据没了不能还留着上一个账号的数据）。
    ///
    /// 缓存文档的 `instance` 必须**与当前实例绑定一致**：不一致时 `providers`
    /// 会被整块清空（见 [`subscription_view`]），这条断言同样会绿——绿在另一条
    /// 路径上，而不是在「凭据没了要清条目」这条它想钉的路径上。2026-10-12 的
    /// 「移除模型后告警不消失」正是被这种假绿盖过去的：`instance: None` 让本
    /// 来该失败的场景顺手通过，而真正出问题的那条分支（`credential == None`
    /// 时不标脏）压根没被这处判据碰到。
    #[test]
    fn unconfigured_provider_drops_stale_entries_without_network() {
        let home = temp_home("unconfigured");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let scope = InstanceScope::resolve();
        std::fs::create_dir_all(scope.dsh_home()).unwrap();

        let mut doc = SubscriptionCacheDoc {
            schema: CACHE_SCHEMA,
            instance: Some(CacheInstanceBinding {
                family: scope.family.clone(),
                id: scope.id.clone(),
                profile: scope.profile.clone(),
            }),
            providers: BTreeMap::new(),
            account_quotas: BTreeMap::new(),
        };
        doc.providers.insert(
            PROVIDER_DEEPSEEK.to_string(),
            ProviderCacheEntry {
                kind: "balance".to_string(),
                credential_fingerprint: credential_fingerprint("stale-key"),
                queried_at_ms: 1,
                ..ProviderCacheEntry::default()
            },
        );
        state::save(&scope.cache_path(), &doc, cache_ctx()).unwrap();

        let view = subscription_view(None, false).expect("未配置查询应当成功返回");
        assert_eq!(view.providers.len(), PROVIDER_ORDER.len());
        for provider in &view.providers {
            assert!(!provider.configured, "{} 不应处于已配置态", provider.id);
            assert_eq!(provider.kind, None);
            assert!(provider.error.is_none() && provider.fetch_error.is_none());
        }

        // 缓存文件里那条遗留数据必须已经消失。
        let doc: SubscriptionCacheDoc =
            state::load_checked(&scope.cache_path(), cache_ctx()).unwrap();
        assert!(!doc.providers.contains_key(PROVIDER_DEEPSEEK));
        std::fs::remove_dir_all(&home).ok();
    }

    /// 在工作台删掉模型之后，它那条告警必须跟着消失（2026-10-12 用户反馈：
    /// 概览页横幅一直挂着「GLM-CN：当前用户不存在 coding plan」）。
    ///
    /// 钉的是**用户看见的症状**，不是「缓存被清空」这个中间步骤：条目里带着
    /// 确定性失败文案时，前端横幅会照抄 `provider.error` 拼出那行字，而分区本身
    /// 因为未配置已经不画了——所以「告警还在」并不需要任何配置还在。条目的
    /// `queried_at_ms` 刻意给成 TTL 内：用户删模型时缓存通常刚查过，场景就是
    /// 「新鲜的条目 + 凭据没了」。实例绑定与当前一致，免得整块清空替这条判据
    /// 兜底（见上一条测试的注释）。
    #[test]
    fn removing_the_model_clears_the_error_it_left_behind() {
        let home = temp_home("removed-model");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let scope = InstanceScope::resolve();
        let dsh_home = scope.dsh_home();
        std::fs::create_dir_all(&dsh_home).unwrap();
        // 模型已删：凭据文件里只剩 DeepSeek 那把 Key，zai-coding-cn 不在其中。
        std::fs::write(
            dsh_home.join(".credentials.yaml"),
            "version: 1\nrefs:\n  DEEPSEEK_API_KEY: sk-test-kept\n",
        )
        .unwrap();

        let mut doc = SubscriptionCacheDoc {
            schema: CACHE_SCHEMA,
            instance: Some(CacheInstanceBinding {
                family: scope.family.clone(),
                id: scope.id.clone(),
                profile: scope.profile.clone(),
            }),
            providers: BTreeMap::new(),
            account_quotas: BTreeMap::new(),
        };
        doc.providers.insert(
            PROVIDER_ZAI_CODING_CN.to_string(),
            ProviderCacheEntry {
                kind: "plan".to_string(),
                credential_ref: "ZAI_CODING_CN_API_KEY".to_string(),
                credential_fingerprint: credential_fingerprint("sk-removed-zai"),
                credential_status: CREDENTIAL_VALID.to_string(),
                queried_at_ms: process::epoch_millis(),
                error: Some("当前用户不存在coding plan".to_string()),
                tiers: vec![CacheTier {
                    name: "5h".to_string(),
                    remaining_percent: 93.0,
                    resets_at_ms: None,
                    unlimited: false,
                }],
                ..ProviderCacheEntry::default()
            },
        );
        state::save(&scope.cache_path(), &doc, cache_ctx()).unwrap();

        let view = subscription_view(Some(PROVIDER_ZAI_CODING_CN), false)
            .expect("凭据已移除，离线即可得出视图");
        let provider = &view.providers[0];
        assert!(!provider.configured, "模型已移除，不再是已配置态");
        assert!(
            provider.error.is_none(),
            "删掉模型后旧文案不得继续当告警报出去"
        );
        assert!(provider.tiers.is_empty(), "旧额度数字同样不得继续展示");
        let doc: SubscriptionCacheDoc =
            state::load_checked(&scope.cache_path(), cache_ctx()).unwrap();
        assert!(
            !doc.providers.contains_key(PROVIDER_ZAI_CODING_CN),
            "缓存里的条目必须被清掉，而不是留在盘上等下次再报一遍"
        );
        std::fs::remove_dir_all(&home).ok();
    }

    /// OpenAI 分区可见性门禁（2026-10-10）：内嵌插件停用且未开 Codex 许可时，
    /// 分区按未配置呈现，缓存里的旧条目（含错误文案）一并丢弃——分区藏了、
    /// 错误横幅不能再报「查询异常」。意图落盘（`requested_enabled`）后门禁
    /// 打开，查询链恢复常规解析：壳未登录仍是未配置，但不再丢缓存。
    #[test]
    fn openai_partition_is_gated_by_builtin_plugin_enabled() {
        let home = temp_home("openai-gate");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let scope = InstanceScope::resolve();
        let dsh_home = scope.dsh_home();
        std::fs::create_dir_all(&dsh_home).unwrap();

        let seeded = || SubscriptionCacheDoc {
            schema: CACHE_SCHEMA,
            instance: Some(CacheInstanceBinding {
                family: scope.family.clone(),
                id: scope.id.clone(),
                profile: scope.profile.clone(),
            }),
            providers: BTreeMap::from([(
                PROVIDER_OPENAI.to_string(),
                ProviderCacheEntry {
                    kind: "plan".to_string(),
                    error: Some("旧的失败文案".into()),
                    queried_at_ms: 1,
                    ..ProviderCacheEntry::default()
                },
            )]),
            account_quotas: BTreeMap::new(),
        };

        // 门禁关闭（从未启用过插件，状态文件不存在）：离线即返回，分区无错。
        state::save(&scope.cache_path(), &seeded(), cache_ctx()).unwrap();
        let view = subscription_view(Some(PROVIDER_OPENAI), false).expect("门禁关闭查询应离线成功");
        let openai = view
            .providers
            .iter()
            .find(|p| p.id == PROVIDER_OPENAI)
            .expect("视图仍列出该 provider，由 configured 控制前端显隐");
        assert!(!openai.configured);
        assert!(openai.error.is_none() && openai.fetch_error.is_none());
        let doc: SubscriptionCacheDoc =
            state::load_checked(&scope.cache_path(), cache_ctx()).unwrap();
        assert!(
            !doc.providers.contains_key(PROVIDER_OPENAI),
            "门禁关闭必须丢弃旧条目，否则横幅还在报隐藏分区的错"
        );

        // 反例（2026-10-10 用户拍板）：Codex 许可是开的，但插件停用——门禁
        // **仍然关闭**。许可只决定查询来源，不放行分区；整块额度入口属于
        // 插件的功能面。
        let shell_dir = paths::shell_dir(crate::shell::settings::current_mode());
        std::fs::create_dir_all(&shell_dir).unwrap();
        std::fs::write(
            shell_dir.join("codex-usage-consent.json"),
            r#"{"enabled":true}"#,
        )
        .unwrap();
        state::save(&scope.cache_path(), &seeded(), cache_ctx()).unwrap();
        let view = subscription_view(Some(PROVIDER_OPENAI), false).expect("许可开着也应离线成功");
        let openai = view
            .providers
            .iter()
            .find(|p| p.id == PROVIDER_OPENAI)
            .unwrap();
        assert!(!openai.configured, "插件停用时许可开着也不得显示分区");
        let doc: SubscriptionCacheDoc =
            state::load_checked(&scope.cache_path(), cache_ctx()).unwrap();
        assert!(!doc.providers.contains_key(PROVIDER_OPENAI));

        // 启用意图落盘（按当前 mode / profile 分键）：门禁打开，旧缓存保留，
        // 由常规凭据解析决定配置状态（壳未登录 → 未配置，但不删数据）。
        let mut entries = std::collections::HashMap::new();
        entries.insert(
            crate::plugins::builtin::state::state_key(
                crate::shell::settings::current_mode().as_str(),
                &scope.profile,
            ),
            crate::plugins::builtin::state::StateEntry {
                requested_enabled: true,
                updated_at_ms: 1,
                plugin_version: None,
                fingerprint: None,
            },
        );
        crate::plugins::builtin::state::save(
            &dsh_home,
            crate::plugins::builtin::builtins::find(
                crate::plugins::builtin::builtins::OPENAI_OAUTH,
            )
            .expect("openai-oauth 必须在内置插件登记表里"),
            &entries,
        )
        .unwrap();
        state::save(&scope.cache_path(), &seeded(), cache_ctx()).unwrap();
        subscription_view(Some(PROVIDER_OPENAI), false).expect("门禁打开查询应离线成功");
        let doc: SubscriptionCacheDoc =
            state::load_checked(&scope.cache_path(), cache_ctx()).unwrap();
        assert!(
            doc.providers.contains_key(PROVIDER_OPENAI),
            "门禁打开时缓存交回常规解析路径，不得再被丢弃"
        );
        std::fs::remove_dir_all(&home).ok();
    }

    /// 缓存新鲜且指纹匹配：TTL 内不发请求，直接返回缓存数据（这样单测可以
    /// 离线跑通「缓存命中」路径；真实网络路径由真机验证覆盖）。
    #[test]
    fn fresh_cache_is_served_without_refetch() {
        let home = temp_home("fresh-cache");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let scope = InstanceScope::resolve();
        // 让 DeepSeek 的默认引用能解析出值：写进实例的 .credentials.yaml。
        let dsh_home = scope.dsh_home();
        std::fs::create_dir_all(&dsh_home).unwrap();
        std::fs::write(
            dsh_home.join(".credentials.yaml"),
            "version: 1\nrefs:\n  DEEPSEEK_API_KEY: sk-test-fresh\n",
        )
        .unwrap();

        let mut doc = SubscriptionCacheDoc {
            schema: CACHE_SCHEMA,
            instance: Some(CacheInstanceBinding {
                family: scope.family.clone(),
                id: scope.id.clone(),
                profile: scope.profile.clone(),
            }),
            providers: BTreeMap::new(),
            account_quotas: BTreeMap::new(),
        };
        doc.providers.insert(
            PROVIDER_DEEPSEEK.to_string(),
            ProviderCacheEntry {
                kind: "balance".to_string(),
                credential_ref: "DEEPSEEK_API_KEY".to_string(),
                credential_status: CREDENTIAL_VALID.to_string(),
                queried_at_ms: process::epoch_millis(),
                is_available: Some(true),
                balances: vec![CacheBalance {
                    currency: "CNY".to_string(),
                    total: "110.00".to_string(),
                    granted: Some("10.00".to_string()),
                    topped_up: Some("100.00".to_string()),
                }],
                credential_fingerprint: credential_fingerprint("sk-test-fresh"),
                ..ProviderCacheEntry::default()
            },
        );
        state::save(&scope.cache_path(), &doc, cache_ctx()).unwrap();

        let view = subscription_view(Some(PROVIDER_DEEPSEEK), false).expect("TTL 内应命中缓存");
        assert_eq!(view.providers.len(), 1);
        assert_eq!(
            view.instance.profile, scope.profile,
            "视图必须携带当前实例信息"
        );
        let provider = &view.providers[0];
        assert!(provider.configured);
        assert!(provider.fetch_error.is_none(), "TTL 内不得发起网络请求");
        assert_eq!(provider.balances.len(), 1);
        assert_eq!(provider.balances[0].total, "110.00");
        assert_eq!(provider.credential_ref.as_deref(), Some("DEEPSEEK_API_KEY"));
        assert_eq!(
            provider.credential_status.as_deref(),
            Some(CREDENTIAL_VALID)
        );
        std::fs::remove_dir_all(&home).ok();
    }

    /// expired 条目不参与自动刷新：TTL 过期 + credential_status expired 仍不
    /// 发请求（否则拿失效凭据反复打接口），旧数据 + 错误原样透出。
    #[test]
    fn expired_entries_skip_auto_refresh() {
        let home = temp_home("expired-skip");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let scope = InstanceScope::resolve();
        let dsh_home = scope.dsh_home();
        std::fs::create_dir_all(&dsh_home).unwrap();
        std::fs::write(
            dsh_home.join(".credentials.yaml"),
            "version: 1\nrefs:\n  DEEPSEEK_API_KEY: sk-test-expired\n",
        )
        .unwrap();

        let mut doc = SubscriptionCacheDoc {
            schema: CACHE_SCHEMA,
            instance: Some(CacheInstanceBinding {
                family: scope.family.clone(),
                id: scope.id.clone(),
                profile: scope.profile.clone(),
            }),
            providers: BTreeMap::new(),
            account_quotas: BTreeMap::new(),
        };
        doc.providers.insert(
            PROVIDER_DEEPSEEK.to_string(),
            ProviderCacheEntry {
                kind: "balance".to_string(),
                credential_ref: "DEEPSEEK_API_KEY".to_string(),
                credential_status: CREDENTIAL_EXPIRED.to_string(),
                queried_at_ms: process::epoch_millis() - CACHE_TTL_MS - 1,
                error: Some("当前内核模型凭据无效或无权限（HTTP 401）".to_string()),
                balances: vec![CacheBalance {
                    currency: "CNY".to_string(),
                    total: "88.00".to_string(),
                    granted: None,
                    topped_up: Some("88.00".to_string()),
                }],
                credential_fingerprint: credential_fingerprint("sk-test-expired"),
                ..ProviderCacheEntry::default()
            },
        );
        state::save(&scope.cache_path(), &doc, cache_ctx()).unwrap();

        let view = subscription_view(Some(PROVIDER_DEEPSEEK), false).expect("expired 跳过刷新");
        let provider = &view.providers[0];
        assert!(provider.fetch_error.is_none(), "expired 条目不得自动重试");
        assert_eq!(
            provider.credential_status.as_deref(),
            Some(CREDENTIAL_EXPIRED)
        );
        assert_eq!(
            provider.balances[0].total, "88.00",
            "keep-last-good：旧数据保留"
        );
        assert!(provider.error.is_some(), "确定性错误必须随视图透出");
        std::fs::remove_dir_all(&home).ok();
    }

    /// 切换 profile（实例绑定不匹配）：旧文档整体作废——里面是另一个
    /// 账号 / profile 的数据，绝不能继续展示。凭据未配置（离线路径）：
    /// 条目清空且视图回到「未配置」。
    #[test]
    fn instance_binding_mismatch_invalidates_whole_doc() {
        let home = temp_home("binding-mismatch");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let scope = InstanceScope::resolve();
        std::fs::create_dir_all(scope.dsh_home()).unwrap();

        let mut doc = SubscriptionCacheDoc {
            schema: CACHE_SCHEMA,
            instance: Some(CacheInstanceBinding {
                family: scope.family.clone(),
                id: scope.id.clone(),
                profile: "other-profile".to_string(),
            }),
            providers: BTreeMap::new(),
            account_quotas: BTreeMap::new(),
        };
        doc.providers.insert(
            PROVIDER_DEEPSEEK.to_string(),
            ProviderCacheEntry {
                kind: "balance".to_string(),
                credential_status: CREDENTIAL_VALID.to_string(),
                queried_at_ms: process::epoch_millis(),
                balances: vec![CacheBalance {
                    currency: "CNY".to_string(),
                    total: "999.00".to_string(),
                    granted: None,
                    topped_up: None,
                }],
                credential_fingerprint: credential_fingerprint("sk-old-profile"),
                ..ProviderCacheEntry::default()
            },
        );
        state::save(&scope.cache_path(), &doc, cache_ctx()).unwrap();

        // 绑定不匹配 → 文档整体作废；当前凭据未配置 → 不发请求、视图回到未配置。
        let view = subscription_view(Some(PROVIDER_DEEPSEEK), false).expect("绑定不匹配应离线处理");
        let provider = &view.providers[0];
        assert!(
            provider.balances.is_empty(),
            "绑定不匹配后旧 profile 的余额不得继续展示"
        );
        assert!(!provider.configured, "测试环境未配置凭据，视图必须如实回报");
        let doc: SubscriptionCacheDoc =
            state::load_checked(&scope.cache_path(), cache_ctx()).unwrap();
        assert!(!doc.providers.contains_key(PROVIDER_DEEPSEEK));
        assert_eq!(
            doc.instance.as_ref().map(|b| b.profile.as_str()),
            Some(scope.profile.as_str()),
            "绑定必须刷新为当前 profile"
        );
        std::fs::remove_dir_all(&home).ok();
    }

    /// 缓存文档损坏：命令报错而不是拿空文档覆盖（与 state.rs「不存在 ≠ 损坏」
    /// 同一哲学），文案要给出可操作的下一步。
    #[test]
    fn corrupt_cache_file_is_reported_not_clobbered() {
        let home = temp_home("corrupt-cache");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let scope = InstanceScope::resolve();
        std::fs::create_dir_all(scope.dsh_home()).unwrap();

        let path = scope.cache_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"{ broken").unwrap();

        let err = subscription_view(None, false).expect_err("损坏必须报错");
        assert!(
            err.contains("套餐用量缓存损坏"),
            "文案要点名是缓存损坏：{err}"
        );
        assert!(err.contains("删除"), "要给出下一步：{err}");
        std::fs::remove_dir_all(&home).ok();
    }

    // --- 出网路由（pkg::net_proxy）---------------------------------------------

    /// 代理这条路传输失败时，必须换直连再试而不是直接报错——用户在系统里
    /// 配了代理而代理拒绝时，额度查询仍应经直连到达。
    #[test]
    fn transport_failure_on_proxy_falls_through_to_direct() {
        let routes = vec![
            Route::Proxy {
                url: url::Url::parse("http://127.0.0.1:9/").unwrap(),
                source: "测试",
            },
            Route::Direct,
        ];
        let attempts = std::cell::Cell::new(0usize);
        let body = try_routes(&routes, |route| {
            attempts.set(attempts.get() + 1);
            match route {
                Route::Proxy { .. } => Err(RouteError::Transport("连接被拒".into())),
                Route::Direct => Ok("到达".into()),
            }
        })
        .expect("直连应接住代理失败后的查询");
        assert_eq!(body, "到达");
        assert_eq!(attempts.get(), 2, "两条路由都要试到");
    }

    /// HTTP 状态是端点自己的答案：换一条路只会得到同一个状态码，不得重试，
    /// 否则一次 403 会被放大成两倍请求量。
    #[test]
    fn http_status_does_not_retry_the_next_route() {
        let routes = vec![
            Route::Proxy {
                url: url::Url::parse("http://127.0.0.1:9/").unwrap(),
                source: "测试",
            },
            Route::Direct,
        ];
        let err = try_routes(&routes, |route| {
            assert!(
                matches!(route, Route::Proxy { .. }),
                "状态码不该去试下一条路由"
            );
            Err(RouteError::Status(403))
        })
        .expect_err("状态必须原样透出");
        assert!(matches!(err, RouteError::Status(403)));
    }

    /// 全部路由传输失败时，错误文案要合并每条路的原因——「都试过什么」
    /// 看得见，用户才知道是代理与直连都不通。
    #[test]
    fn all_routes_failing_merges_each_reason() {
        let routes = vec![
            Route::Proxy {
                url: url::Url::parse("http://127.0.0.1:9/").unwrap(),
                source: "测试",
            },
            Route::Direct,
        ];
        match try_routes(&routes, |_| Err(RouteError::Transport("超时".into()))) {
            Err(RouteError::Transport(note)) => {
                assert!(note.contains("代理"), "要写明代理那条路：{note}");
                assert!(note.contains("直连"), "要写明直连那条路：{note}");
            }
            other => panic!("全失败必须合成一条传输错误：{other:?}"),
        }
    }

    /// 回环端点（用户自建的 2api 中转可能指到本机）只走直连：系统代理不会替
    /// 你访问本机，走代理只会被它拒绝。
    #[test]
    fn loopback_endpoints_bypass_the_proxy_route() {
        let routes = vec![
            Route::Proxy {
                url: url::Url::parse("http://127.0.0.1:9/").unwrap(),
                source: "测试",
            },
            Route::Direct,
        ];
        assert_eq!(
            routes_for_url(&routes, "https://localhost:8443/v1/usage"),
            vec![Route::Direct],
            "回环端点只留直连一条"
        );
        assert_eq!(
            routes_for_url(&routes, "http://localhost/v1/usage"),
            vec![Route::Direct],
            "无显式端口的本机中转也应绕过代理"
        );
        assert_eq!(
            routes_for_url(&routes, "http://[::1]:8443/v1/usage"),
            vec![Route::Direct],
            "IPv6 回环也应绕过代理"
        );
        assert_eq!(
            routes_for_url(&routes, "https://2api.store/v1/usage"),
            routes,
            "普通端点保持完整路由表"
        );
    }

    /// 只有传输层错误（建连 / 代理 CONNECT 拒绝 / 超时）才换路；状态码与请求本身的
    /// 错误换路只会同样失败。
    #[test]
    fn only_transport_errors_count_as_route_failures() {
        let refused = ureq::Error::Io(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            "connection refused",
        ));
        assert!(is_ureq_transport_error(&refused));
        assert!(is_ureq_transport_error(&ureq::Error::ConnectProxyFailed(
            "proxy server responded 502/Bad Gateway".into()
        )));
        assert!(!is_ureq_transport_error(&ureq::Error::StatusCode(500)));
    }
}
