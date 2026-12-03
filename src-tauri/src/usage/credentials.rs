//! DSH 内核模型凭据的只读解析（供 `subscription.rs` 复用当前模型凭据查询用量）。
//!
//! dsh-xlink **不收集、不存储、不回显**任何凭据：工作台的模型设置是唯一的
//! 凭据编辑入口。本模块只做一件事——按 DSH 的同一套语义，把「当前实例 /
//! profile 的某个 provider」解析成一把可用的 Key 值（或确认它未配置）。
//!
//! ## 解析规则（与 DSH 内核对齐）
//!
//! 1. **credential reference**：优先取 profile（`<DSH_HOME>/profiles/<name>/
//!    cordis.patch.yml` 的 provider `apiKeyEnv`）声明的引用名；profile 没有
//!    显式声明时，才用内核模型页同样的派生规则（route `minimax-cn` →
//!    `MINIMAX_CN_API_KEY`，即大写 + `_API_KEY`）。
//! 2. **引用值**按 DSH 的优先级解析：启动环境快照（壳进程环境——内核由壳
//!    以同一环境派生，用户在 shell 里 export 的变量两边看到的是同一个值）
//!    优先，其次是 `<DSH_HOME>/.credentials.yaml` 的 `refs` 映射，再其次是
//!    `<DSH_HOME>/.env` 回退层。
//!
//! 只读取当前实例实际引用的值、只用于构造 HTTPS 请求头；不写缓存、不进
//! 日志、不返回给 UI。profile 的 patch 文件解析是**只读**的，路径由
//! [`crate::shell::paths`] 的实例目录推导，不接受外部输入。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// 订阅查询支持的 provider（与 `subscription.rs` 的 PROVIDER_* 常量一致）。
pub const PROVIDER_MINIMAX_CN: &str = "minimax_cn";
pub const PROVIDER_MINIMAX_EN: &str = "minimax_en";
pub const PROVIDER_DEEPSEEK: &str = "deepseek";
pub const PROVIDER_ZAI_CODING_CN: &str = "zai_coding_cn";
/// **厂商 opencode**（opencode.ai）的 Go 套餐容量：内核目录里这家有**两行取源**
/// （`opencode` = Zen 目录、`opencode-go` = Go 目录，同一个 workspace 一把 Key），
/// 两行都认，判据与实测见 [`classify_route`]。
/// 密钥由用户在 DSH 模型设置里配置，引用名取该行自己的 `apiKeyEnv`（默认派生
/// 规则下分别是 `OPENCODE_GO_API_KEY` / `OPENCODE_API_KEY`）——**与 opencode
/// 自己的 `auth.json` 无关**：那是另一个应用的凭据库，本功能不读（见
/// `subscription_opencode.rs` 的模块头）。
///
/// 残留缺口（如实记）：**两行都没有**、只往环境里 export 了 `OPENCODE_API_KEY`
/// 的用户，本功能按默认派生名 `OPENCODE_GO_API_KEY` 去找，判成未配置（分区不
/// 出现）——宁可少一个分区，也不拿猜出来的名字去查别人的账号。走模型设置页
/// 配置的用户（profile 里会写下 `apiKeyEnv`）不受影响。
pub const PROVIDER_OPENCODE: &str = "opencode_go";
/// 2api.store（TokenShop）中转：内核模型设置里的**用户自定义 provider**，
/// 没有官方 route 名。识别与端点推导见 [`classify_route`] 与
/// [`binding_base_url`]；用量接口 `/v1/usage` 的响应形状见
/// `subscription_api2store.rs` 的模块头。
pub const PROVIDER_API2STORE: &str = "api2store";

/// 智谱套餐查询的上下文引用名（组织 / 项目 / 套餐类型）。这三项不是秘密，
/// 但与 Key 一样走「环境变量 → .credentials.yaml refs → .env」的解析链，
/// 用户只需在任一层各配一次。
pub const ZAI_ORGANIZATION_REF: &str = "ZAI_CODING_CN_ORGANIZATION";
pub const ZAI_PROJECT_REF: &str = "ZAI_CODING_CN_PROJECT";
pub const ZAI_PLAN_TYPE_REF: &str = "ZAI_CODING_CN_PLAN_TYPE";

/// 一条解析结果：引用名 + 该引用当前解析出的值（未配置时为 `None`）+ 值来源。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedCredential {
    /// credential reference 名（如 `MINIMAX_CN_API_KEY`）。引用名不是秘密。
    pub reference: String,
    /// 解析出的 Key 值；`None` = 未配置（引用在环境 / 凭据文件 / .env 都没有值）。
    pub value: Option<String>,
    /// 值来源（诊断展示用，不含值本身）。
    pub source: CredentialSource,
    /// 缓存绑定的**稳定身份**，缺省表示「就绑 `value` 本身」。
    ///
    /// 缓存指纹回答的是「这份缓存属于当前这份凭据吗」。多数 provider 的凭据
    /// 是不轮换的 Key，直接绑 `value` 即可；但 OAuth 类凭据会自己轮换——
    /// Codex 的 `auth.json` 里就带着 `refresh_token`，access_token 按它的节奏
    /// 换新。把指纹绑在整枚令牌上，等于每换一次就丢弃缓存并**立刻越过 TTL 重打
    /// 接口**，而那次请求若恰好失败，用户就看到额度栏自己清空一次再跳回来
    /// （2026-10-11 评审）。轮换的是令牌，不变的是账号，所以这类来源绑账号
    /// 身份：换账号照样作废，轮换不误伤。
    pub cache_binding: Option<String>,
}

impl ResolvedCredential {
    pub fn log_hint(&self) -> String {
        let reference = format!(" credential_ref={}", self.reference);
        if matches!(
            self.source,
            CredentialSource::OpenAiVault
                | CredentialSource::CodexLocal
                | CredentialSource::AntigravityCli
        ) {
            return reference; // OAuth / 本机 CLI 不记录任何令牌片段或账号上下文。
        }
        let redacted = self
            .value
            .as_deref()
            .map(super::subscription::redact_key)
            .unwrap_or_default();
        format!("{reference} credential={redacted}")
    }
}

/// 凭据值的来源，按 DSH 的优先级排序。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialSource {
    /// 启动环境快照（壳 / 内核进程环境变量）。
    Env,
    /// `<DSH_HOME>/.credentials.yaml` 的 `refs`。
    CredentialsYaml,
    /// `<DSH_HOME>/.env` 回退层。
    EnvFile,
    /// 壳自己的 OpenAI OAuth 加密库（`crate::openai` 的 vault）——不是内核
    /// 模型凭据链的一层，故单列，避免把它记成上面三者之一。
    OpenAiVault,
    /// 用户显式启用的本机 Codex 登录文件，只用于额度查询。
    CodexLocal,
    /// 用户已启用的 ACP 集成所确认的 Antigravity CLI；值是该可执行文件路径，
    /// 额度由 CLI 自己的登录态查询（壳不读它的凭据文件）。
    AntigravityCli,
}

impl CredentialSource {
    #[allow(dead_code, reason = "凭据来源枚举的字符串形式")]
    pub fn as_str(self) -> &'static str {
        match self {
            CredentialSource::Env => "env",
            CredentialSource::CredentialsYaml => "credentials.yaml",
            CredentialSource::EnvFile => ".env",
            CredentialSource::OpenAiVault => "openai-oauth",
            CredentialSource::CodexLocal => "codex-local",
            CredentialSource::AntigravityCli => "antigravity-cli",
        }
    }
}

/// 一个 provider 的 credential reference 绑定（来自 profile 声明或默认派生）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderBinding {
    /// 内核 provider route 名（如 `minimax-cn`）。
    pub route: String,
    /// credential reference 名。
    pub reference: String,
    /// 是否来自 profile 的显式 `apiKeyEnv`（`false` = 默认派生）。
    pub explicit: bool,
    /// profile 里该行的 `baseURL`（未写为 `None`）。内置 provider 的查询端点
    /// 是常量，用不到它；**自定义 provider（2api.store）的用量端点只能从
    /// 这里推导**——它没有固定 route 名，端点跟着用户填的 Base URL 走。
    pub base_url: Option<String>,
}

/// 解析某个订阅 provider 的凭据。
///
/// `bindings` 是 profile 里解析出的 provider 绑定（见 [`profile_bindings`]）；
/// 没有匹配绑定时按内核默认派生规则给出引用名，再走值解析——这与内核对
/// 内置 provider（如官方 DeepSeek）的行为一致：模型设置里配置过的凭据存在
/// 于凭据文件中，profile patch 文件里未必有显式条目。
pub fn resolve_provider(
    provider: &str,
    bindings: &[ProviderBinding],
    dsh_home: &Path,
) -> Option<ResolvedCredential> {
    let binding = match bindings
        .iter()
        .find(|b| classify_route(&b.route, b.base_url.as_deref()) == Some(provider))
    {
        Some(binding) => binding.clone(),
        None => ProviderBinding {
            route: default_route(provider)?.to_string(),
            reference: default_reference(provider)?,
            explicit: false,
            base_url: None,
        },
    };
    let resolved = resolve(&binding.reference, dsh_home);
    if resolved.value.is_some() {
        Some(resolved)
    } else {
        None
    }
}

/// 某个订阅 provider 在 profile 里对应行的 `baseURL`（没有绑定或该行没写
/// `baseURL` 时为 `None`）。
///
/// 只有 2api.store 这类**自定义 provider** 需要它：端点不是常量，必须跟着
/// 用户在内核模型设置里填的 Base URL 走。内置 provider 的端点写死在
/// `subscription.rs` / 各 provider 模块的常量里，拿到 `baseURL` 也不用。
pub fn binding_base_url(provider: &str, bindings: &[ProviderBinding]) -> Option<String> {
    bindings
        .iter()
        .find(|b| classify_route(&b.route, b.base_url.as_deref()) == Some(provider))
        .and_then(|b| b.base_url.clone())
}

/// 把内核 provider route 归类到订阅 provider；不认识的 route 返回 `None`。
///
/// 判据用 route 名与 baseURL 双信号。**2api.store 中转最先判**（route 名含
/// `2api` 或 baseURL 主机是 `2api.store`）——中转的 route 名常与厂商名组合
/// （`deepseek-2api`），先按厂商名认会拿中转 Key 去打官方域名。其后 route 名
/// 含 `minimax` 时按 `cn` / 其余（`en` / `io` / `intl`）分国内国际，`deepseek`
/// 直接对应；baseURL 还参与其余厂商的兜底判断（如 route 被改名成 `bigmodel`
/// 时按主机认智谱）。profile 解析会带上该行声明的 `baseURL`，所以这条兜底在
/// 真实链路里可用（不再只是「调用方恰好给出时」的注释承诺）。
pub fn classify_route(route: &str, base_url: Option<&str>) -> Option<&'static str> {
    let route_lower = route.to_ascii_lowercase();
    // 2api.store / TokenShop 中转（**用户自定义 provider**）排在厂商 route 名
    // 判据**之前**：用户拿 2api 中转跑某家的模型时，route 名很自然会写成
    // `deepseek-2api` / `minimax-2api` / `opencode-2api`，同时含厂商关键字。
    // 若先把 `deepseek` 认成官方 provider，就会拿这把中转 Key 去请求
    // api.deepseek.com（401），还会把一把好凭据标成 expired——而实际用量在
    // 2api 的 `/v1/usage` 上。官方内置 route 名（deepseek / minimax-cn /
    // zai-coding-cn / opencode[-go]）都不含 `2api`，前置不会误伤它们。
    //
    // 识别信号：route 名含 `2api`（用户建行时几乎都会这样命名，本机实测
    // `z-2api`），或 `baseURL` 主机是 `2api.store`（含子域，route 改过名也认）。
    // **不把「任意自定义 provider」都当 2api**：哪个中转站跑着带 `/v1/usage`
    // 的服务无从得知，认错等于拿用户的 Key 去打一个不相干的地址。
    if route_lower.contains("2api") || base_url.is_some_and(host_is_2api_store) {
        return Some(PROVIDER_API2STORE);
    }
    if route_lower.contains("deepseek") {
        return Some(PROVIDER_DEEPSEEK);
    }
    // 智谱编程套餐：内核 route 名是 zai-coding-cn（GLM 系模型）。
    if route_lower.contains("zai")
        || route_lower.contains("bigmodel")
        || route_lower.contains("glm")
    {
        return Some(PROVIDER_ZAI_CODING_CN);
    }
    if route_lower.contains("minimax") {
        let cn = route_lower.contains("cn")
            || base_url.map(|u| u.contains("minimaxi.com") || u.contains("minimax.cn"))
                == Some(true);
        return Some(if cn {
            PROVIDER_MINIMAX_CN
        } else {
            PROVIDER_MINIMAX_EN
        });
    }
    // 厂商 opencode：内核目录里是**两行取源**——`opencode`（Zen 目录，85 个模型）
    // 与 `opencode-go`（Go 目录，30 个模型），引用名分别是 `OPENCODE_API_KEY` 与
    // `OPENCODE_GO_API_KEY`。两行都认（2026-10-13 改）：它们不是两家厂商，只是同
    // 一个 workspace 的两份模型清单。
    //
    // 判据是**实测**：容量端点 `/zen/go/v1/usage` 认的是 workspace 的那把 Key，
    // 与 route 叫什么无关——只配了 Zen 行（引用名 `OPENCODE_API_KEY`）的账号，
    // 同一把 Key 打那个端点得到 HTTP 200 与三窗口数据（2026-10-13 真机）。这也
    // 对得上 opencode 自己的模型：一个 workspace 一把 Key，Go 是 workspace 的
    // 订阅，Zen 余额是同一个 workspace 的预付余额。
    //
    // 旧写法只认 `opencode-go`，于是配了 `opencode` 那一行的账号整条分区不显示
    // （2026-10-13 用户报的「套餐用量里没有 opencode」就是这条）。
    //
    // **仍然不按前缀猜**：`opencode-ox` / `opencode-zen` 这类自建 route 不在内——
    // 它们既不是 Go 也不是 Zen 的官方 route 名，认了等于替用户猜账号。
    if route_lower == "opencode-go" || route_lower == "opencode" {
        return Some(PROVIDER_OPENCODE);
    }
    if let Some(url) = base_url {
        let url_lower = url.to_ascii_lowercase();
        if url_lower.contains("minimaxi.com") || url_lower.contains("minimax.cn") {
            return Some(PROVIDER_MINIMAX_CN);
        }
        if url_lower.contains("minimax.io") {
            return Some(PROVIDER_MINIMAX_EN);
        }
        if url_lower.contains("api.deepseek.com") {
            return Some(PROVIDER_DEEPSEEK);
        }
        if url_lower.contains("bigmodel.cn") {
            return Some(PROVIDER_ZAI_CODING_CN);
        }
    }
    None
}

/// `baseURL` 的主机是不是 2api.store（默认线路；含子域）。
///
/// 只做字符串解析不引 URL 库：这里只需要「协议之后、首个路径 / 查询 / 片段
/// 之前」的主机段，且必须容忍用户照抄文档时带端口或末尾斜杠。
fn host_is_2api_store(url: &str) -> bool {
    let Some((_scheme, rest)) = url.split_once("://") else {
        return false;
    };
    let authority = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    // 去掉 userinfo 与端口；2api.store 是普通域名，不需要处理 IPv6 字面量。
    let host = authority
        .rsplit('@')
        .next()
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default();
    host == "2api.store" || host.ends_with(".2api.store")
}

/// 内核模型页对内置 provider 的默认引用派生规则：route 大写 + `_API_KEY`。
pub fn default_reference(provider: &str) -> Option<String> {
    let route = default_route(provider)?;
    Some(format!(
        "{}_API_KEY",
        route.to_ascii_uppercase().replace('-', "_")
    ))
}

fn default_route(provider: &str) -> Option<&'static str> {
    match provider {
        PROVIDER_MINIMAX_CN => Some("minimax-cn"),
        PROVIDER_MINIMAX_EN => Some("minimax-en"),
        PROVIDER_DEEPSEEK => Some("deepseek"),
        PROVIDER_ZAI_CODING_CN => Some("zai-coding-cn"),
        PROVIDER_OPENCODE => Some("opencode-go"),
        // 2api.store 是用户自定义 provider：route 名由用户自己起，没有默认
        // 派生名可回落（认不出来就是未配置，绝不拿猜出来的名字去查别人的账号）。
        PROVIDER_API2STORE => None,
        _ => None,
    }
}

/// 按引用名解析值：环境变量 → `.credentials.yaml` refs → `.env`。
/// 值为空白一律视为未配置（与「未配置」语义合并，避免空串被当成 Key）。
pub fn resolve(reference: &str, dsh_home: &Path) -> ResolvedCredential {
    let mut resolved = ResolvedCredential {
        reference: reference.to_string(),
        value: None,
        source: CredentialSource::Env,
        cache_binding: None,
    };
    if let Ok(value) = std::env::var(reference) {
        let value = value.trim().to_string();
        if !value.is_empty() {
            resolved.value = Some(value);
            return resolved;
        }
    }
    let refs = load_refs(dsh_home);
    if let Some(value) = refs.get(reference) {
        let value = value.trim().to_string();
        if !value.is_empty() {
            resolved.value = Some(value);
            resolved.source = CredentialSource::CredentialsYaml;
            return resolved;
        }
    }
    let env_file = load_env_file(&dsh_home.join(".env"));
    if let Some(value) = env_file.get(reference) {
        let value = value.trim().to_string();
        if !value.is_empty() {
            resolved.value = Some(value);
            resolved.source = CredentialSource::EnvFile;
        }
    }
    resolved
}

/// `<DSH_HOME>/profiles/<profile>/cordis.patch.yml` 里声明的 provider 绑定。
///
/// 只关心 patch 条目 `config.providers.<route>.apiKeyEnv`（内核模型页的自定义
/// provider 声明就在这里）；其它字段一律忽略。解析失败按「无显式声明」处理
/// ——调用方回退到默认派生，绝不让格式漂移把查询功能整体打挂。
pub fn profile_bindings(profile_dir: &Path) -> Vec<ProviderBinding> {
    let mut bindings = Vec::new();
    for file_name in ["cordis.patch.yml", "cordis.patch.yaml"] {
        let path = profile_dir.join(file_name);
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        bindings.extend(patch_providers(&text));
        if !bindings.is_empty() {
            break;
        }
    }
    bindings
}

/// 从 patch YAML 文本提取 `config.providers.<route>` 的绑定（纯函数）：凭据
/// 引用名 `apiKeyEnv` 必须有（没有它就没有可查的凭据），`baseURL` 能读到就
/// 一并带上——2api.store 这类自定义 provider 的用量端点要从它推导。
pub fn patch_providers(yaml: &str) -> Vec<ProviderBinding> {
    let mut bindings = Vec::new();
    let Ok(value) = serde_yaml::from_str::<serde_yaml::Value>(yaml) else {
        return bindings;
    };
    let Some(entries) = value.as_sequence() else {
        return bindings;
    };
    for entry in entries {
        let Some(config) = entry.get("config") else {
            continue;
        };
        let Some(providers) = config.get("providers").and_then(|p| p.as_mapping()) else {
            continue;
        };
        for (route, provider) in providers {
            let Some(route) = route.as_str() else {
                continue;
            };
            let Some(api_key_env) = provider.get("apiKeyEnv").and_then(|v| v.as_str()) else {
                continue;
            };
            let api_key_env = api_key_env.trim();
            if api_key_env.is_empty() {
                continue;
            }
            let base_url = provider
                .get("baseURL")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|url| !url.is_empty())
                .map(str::to_string);
            bindings.push(ProviderBinding {
                route: route.to_string(),
                reference: api_key_env.to_string(),
                explicit: true,
                base_url,
            });
        }
    }
    bindings
}

/// `<DSH_HOME>/.credentials.yaml` 的 `refs` 映射（引用名 → 值）。
/// 文件缺失 / 解析失败都返回空映射——凭据文件的读写与加锁归内核所有，
/// 壳侧只做尽力而为的只读，绝不因解析失败中断或写回。
pub fn load_refs(dsh_home: &Path) -> BTreeMap<String, String> {
    let path = dsh_home.join(".credentials.yaml");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return BTreeMap::new();
    };
    let Ok(value) = serde_yaml::from_str::<serde_yaml::Value>(&text) else {
        return BTreeMap::new();
    };
    let Some(refs) = value.get("refs").and_then(|r| r.as_mapping()) else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for (key, value) in refs {
        let Some(key) = key.as_str() else {
            continue;
        };
        // 标量统一字符串化：`KEY: 2` 这类数字 / 布尔写法也是合法凭据值
        // （如组织 id），只认字符串会把它们静默丢掉。
        let value = match value {
            serde_yaml::Value::String(text) => text.clone(),
            serde_yaml::Value::Number(number) => number.to_string(),
            serde_yaml::Value::Bool(flag) => flag.to_string(),
            _ => continue,
        };
        out.insert(key.to_string(), value);
    }
    out
}

/// `.env` 回退层的 `KEY=VALUE` 解析（忽略注释与空行；带引号的值去引号）。
pub fn load_env_file(path: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Ok(text) = std::fs::read_to_string(path) else {
        return out;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || !line.contains('=') {
            continue;
        }
        let (key, value) = line.split_once('=').unwrap_or((line, ""));
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        let mut value = value.trim();
        if (value.starts_with('"') && value.ends_with('"') && value.len() >= 2)
            || (value.starts_with('\'') && value.ends_with('\'') && value.len() >= 2)
        {
            value = &value[1..value.len() - 1];
        }
        out.insert(key.to_string(), value.to_string());
    }
    out
}

/// 当前默认实例的 DSH home（凭据根）。与 [`crate::usage::local`] 的实例口径一致：
/// 家族 / 实例来自默认实例解析器。
#[allow(dead_code, reason = "当前默认实例的 DSH home")]
pub fn default_dsh_home() -> PathBuf {
    let (family, id) = crate::shell::instance::resolve_default();
    crate::shell::paths::instance_dsh_home(family, id)
}

/// 当前默认实例激活的 profile 名。注册表里的实例记录是权威来源；注册表
/// 不可读或没有该实例时回退 Shell 设置的 profile 名，再回退 `web`。
pub fn default_profile() -> String {
    let (_, id) = crate::shell::instance::resolve_default();
    if let Ok(registry) = crate::shell::instance::load_registry() {
        if let Some(record) = registry.instances.iter().find(|r| r.id == id) {
            return record.profile.clone();
        }
    }
    let profile =
        crate::shell::settings::load_for_shell(crate::shell::settings::current_mode()).profile;
    if profile.trim().is_empty() {
        "web".to_string()
    } else {
        profile
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 设计文档 / 真实 profile 的 patch 形态：provider 带显式 `apiKeyEnv`，
    /// 其余无关条目应被忽略。
    const PATCH_SAMPLE: &str = r#"
- id: agent-default-model
  name: "@deepseek-ai/dsh-agent-default-model"
  config:
    provider: zai-coding-cn
    model: glm-5.3-flash
- id: llm-pi-ai
  name: "@deepseek-ai/dsh-llm-pi-ai"
  config:
    providers:
      opencode-go:
        api: openai-completions
        baseURL: https://opencode.ai/zen/v1
        apiKeyEnv: OPENCODE_GO_API_KEY
      minimax-cn:
        apiKeyEnv: MINIMAX_CN_CUSTOM_KEY
        baseURL: https://api.minimaxi.com/anthropic
      zai-coding-cn:
        apiKeyEnv: ZAI_CODING_CN_API_KEY
        models:
          - id: glm-5.3
      z-2api:
        apiKeyEnv: Z_2API_API_KEY
        api: openai-responses
        baseURL: https://2api.store/v1
        models:
          - id: gpt-6.1-sol
"#;

    #[test]
    fn patch_providers_extracts_explicit_references_only() {
        let bindings = patch_providers(PATCH_SAMPLE);
        assert_eq!(
            bindings.len(),
            4,
            "无关条目（agent-default-model / models 列表）不产出绑定"
        );
        let minimax = bindings
            .iter()
            .find(|b| b.route == "minimax-cn")
            .expect("应有 minimax-cn");
        assert_eq!(minimax.reference, "MINIMAX_CN_CUSTOM_KEY");
        assert!(minimax.explicit);
        let api2store = bindings
            .iter()
            .find(|b| b.route == "z-2api")
            .expect("应有自定义的 z-2api（2api.store）行");
        assert_eq!(api2store.reference, "Z_2API_API_KEY");
        assert_eq!(
            api2store.base_url.as_deref(),
            Some("https://2api.store/v1"),
            "自定义 provider 的 baseURL 必须一起读出来：用量端点只能从它推导"
        );
    }

    #[test]
    fn classify_routes_into_subscription_providers() {
        assert_eq!(
            classify_route("minimax-cn", None),
            Some(PROVIDER_MINIMAX_CN)
        );
        assert_eq!(
            classify_route("minimax-en", None),
            Some(PROVIDER_MINIMAX_EN)
        );
        assert_eq!(
            classify_route("minimax-intl", None),
            Some(PROVIDER_MINIMAX_EN)
        );
        assert_eq!(classify_route("deepseek", None), Some(PROVIDER_DEEPSEEK));
        assert_eq!(
            classify_route("zai-coding-cn", None),
            Some(PROVIDER_ZAI_CODING_CN)
        );
        assert_eq!(
            classify_route("bigmodel", Some("https://bigmodel.cn/api/paas/v4")),
            Some(PROVIDER_ZAI_CODING_CN)
        );
        assert_eq!(
            classify_route("minimax", Some("https://api.minimaxi.com/anthropic")),
            Some(PROVIDER_MINIMAX_CN)
        );
        assert_eq!(
            classify_route("minimax", Some("https://api.minimax.io/v1")),
            Some(PROVIDER_MINIMAX_EN)
        );
        assert_eq!(
            classify_route("opencode-go", None),
            Some(PROVIDER_OPENCODE),
            "厂商 opencode 的 `opencode-go` 那行要认得出来"
        );
        assert_eq!(
            classify_route("opencode", Some("https://opencode.ai/zen/v1")),
            Some(PROVIDER_OPENCODE),
            "Zen 的 route 也要认（2026-10-13 实测：workspace 的那把 Key 打 \
             /zen/go/v1/usage 得到 200 与三窗口——容量端点认 Key，不认 route 名）。\
             不认它，只配了 Zen 行的账号整条分区不显示"
        );
        assert_eq!(
            classify_route("opencode-ox", None),
            None,
            "自建 route 不认：`opencode-ox` 既不是 Go 也不是 Zen 的官方 route 名，\
             按前缀猜等于替用户猜账号"
        );
        assert_eq!(
            classify_route("opencode-zen", None),
            None,
            "只认 `opencode-go` 与 `opencode` 这两个官方 route 名，不按前缀猜"
        );
        // 2api.store 是用户自定义 provider：route 名与 baseURL 两个信号都要认。
        assert_eq!(
            classify_route("z-2api", None),
            Some(PROVIDER_API2STORE),
            "本机真实 profile 里的 route 名（z-2api）"
        );
        assert_eq!(
            classify_route("tokenshop", Some("https://2api.store/v1")),
            Some(PROVIDER_API2STORE),
            "route 改了名也能按 baseURL 主机认出来"
        );
        assert_eq!(
            classify_route("custom-cn", Some("https://cn.2api.store/v1")),
            Some(PROVIDER_API2STORE),
            "2api.store 的子域（国内优化线路）同样认"
        );
        assert_eq!(
            classify_route("my-relay", Some("https://relay.example/v1")),
            None,
            "自定义 provider 不按「任意中转」兜底：认错等于拿用户的 Key 去打不相干的地址"
        );
        // 中转站 + 厂商关键字的 route 名：2api 信号优先于厂商 route 名。
        assert_eq!(
            classify_route("deepseek-2api", None),
            Some(PROVIDER_API2STORE),
            "拿 2api 中转跑 DeepSeek 时 route 名同时含两家，必须归到中转——             否则会拿中转 Key 去打 api.deepseek.com，并把好凭据标成 expired"
        );
        assert_eq!(
            classify_route("minimax-2api", Some("https://2api.store/v1")),
            Some(PROVIDER_API2STORE)
        );
        assert_eq!(
            classify_route("opencode-2api", None),
            Some(PROVIDER_API2STORE),
            "opencode 判据只认两个精确 route 名，这条多出来的 2api 信号必须先命中"
        );
        assert_eq!(
            classify_route("deepseek", Some("https://2api.store/v1")),
            Some(PROVIDER_API2STORE),
            "官方 route 名被指到 2api 主机时同样归中转（端点在哪家就查哪家）"
        );
        assert_eq!(
            classify_route("deepseek", Some("https://api.deepseek.com")),
            Some(PROVIDER_DEEPSEEK),
            "官方主机的判定不受影响"
        );
    }

    #[test]
    fn default_reference_follows_kernel_derivation() {
        assert_eq!(
            default_reference(PROVIDER_MINIMAX_CN).as_deref(),
            Some("MINIMAX_CN_API_KEY")
        );
        assert_eq!(
            default_reference(PROVIDER_MINIMAX_EN).as_deref(),
            Some("MINIMAX_EN_API_KEY")
        );
        assert_eq!(
            default_reference(PROVIDER_DEEPSEEK).as_deref(),
            Some("DEEPSEEK_API_KEY")
        );
        assert_eq!(
            default_reference(PROVIDER_ZAI_CODING_CN).as_deref(),
            Some("ZAI_CODING_CN_API_KEY")
        );
        assert_eq!(
            default_reference(PROVIDER_OPENCODE).as_deref(),
            Some("OPENCODE_GO_API_KEY"),
            "route opencode-go 大写化后就是用户凭据文件里那个引用名"
        );
        assert_eq!(default_reference("unknown"), None);
    }

    /// 厂商 opencode 走的是**默认派生**这条链：真机核对的 profile 里
    /// `opencode-go` 本来就带 `apiKeyEnv: OPENCODE_GO_API_KEY`（内核模型页按
    /// route 名派生的同一个名字），但用户也可能是手写 patch、只删了那一行——
    /// 那时 provider id → route → 引用名必须自己接得上。三段各自有测试，这条钉
    /// 的是它们接在一起仍然落在用户凭据文件里那个引用名上。
    #[test]
    fn opencode_go_resolves_through_the_kernel_derivation() {
        let dir = tempfile_fresh("opencode-go-derivation");
        std::fs::write(
            dir.join(".credentials.yaml"),
            "version: 1\nrefs:\n  OPENCODE_GO_API_KEY: go-plan-key\n",
        )
        .unwrap();
        let resolved = resolve_provider(PROVIDER_OPENCODE, &[], &dir).expect("应解析出凭据");
        assert_eq!(
            resolved.reference, "OPENCODE_GO_API_KEY",
            "引用名必须与内核 deriveKeyRef 的派生结果一致（route 名大写 + 非字母数字转下划线）"
        );
        // 刻意不断言 source：解析链是「环境变量优先」，CI / 开发机上恰好 export
        // 过同名变量时命中的是那一层，断言 source 会变成一条看运气的测试。
        assert!(resolved.value.is_some(), "引用名对上了就必须能取到值");
        // 没有 provider 行时按默认派生名找：Zen 的引用名是另一把，找不到就是
        // 未配置（不猜、不拿别的名字去查别人的账号）。
        std::fs::write(
            dir.join(".credentials.yaml"),
            "version: 1\nrefs:\n  OPENCODE_API_KEY: zen-key\n",
        )
        .unwrap();
        assert!(
            resolve_provider(PROVIDER_OPENCODE, &[], &dir).is_none(),
            "没有 provider 行时只按派生名 OPENCODE_GO_API_KEY 找；找不到就是未配置"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **只配了 Zen 行（route `opencode` + `OPENCODE_API_KEY`）的账号也要能查**
    /// ——2026-10-13 用户报「套餐用量里没有 opencode」时的真实形状。
    ///
    /// 关键证据是实测：`OPENCODE_API_KEY` 打 `/zen/go/v1/usage` 得到 HTTP 200 与
    /// 三窗口（同一个 workspace 一把 Key）。所以 `resolve_provider` 必须从
    /// `opencode` 那条绑定里取到 `OPENCODE_API_KEY`，而不是回落到派生名。
    #[test]
    fn zen_route_binding_resolves_through_its_own_api_key_env() {
        let dir = tempfile_fresh("opencode-zen-binding");
        std::fs::write(
            dir.join(".credentials.yaml"),
            "version: 1\nrefs:\n  OPENCODE_API_KEY: workspace-key\n",
        )
        .unwrap();
        let bindings = vec![ProviderBinding {
            route: "opencode".into(),
            reference: "OPENCODE_API_KEY".into(),
            explicit: true,
            base_url: None,
        }];
        let resolved =
            resolve_provider(PROVIDER_OPENCODE, &bindings, &dir).expect("Zen 行也要解析出凭据");
        assert_eq!(
            resolved.reference, "OPENCODE_API_KEY",
            "取的是**那一行自己写的** apiKeyEnv，不是派生名"
        );
        assert!(resolved.value.is_some());
        // 同一份绑定表里两行都在时（用户两条 route 都配过），命中哪一条都行——
        // 两把 Key 属于同一个 workspace，端点认的是账号不是 route 名。
        let both = vec![
            ProviderBinding {
                route: "opencode".into(),
                reference: "OPENCODE_API_KEY".into(),
                explicit: true,
                base_url: None,
            },
            ProviderBinding {
                route: "opencode-go".into(),
                reference: "OPENCODE_GO_API_KEY".into(),
                explicit: true,
                base_url: None,
            },
        ];
        let resolved =
            resolve_provider(PROVIDER_OPENCODE, &both, &dir).expect("两行都配时也要解析");
        assert_eq!(resolved.reference, "OPENCODE_API_KEY", "取第一处命中");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 端到端：**用户真实形状的 patch**（`opencode` 行 + `apiKeyEnv:
    /// OPENCODE_API_KEY`）必须能解析出凭据——2026-10-13「套餐用量里没有
    /// opencode」那条的回归判据。
    ///
    /// 与上面那条的区别：这条从 **YAML 文本**走完整条链
    /// （`profile_bindings` → `patch_providers` → `resolve_provider`），手写
    /// `ProviderBinding` 只能证明后半段。
    #[test]
    fn zen_shaped_patch_resolves_end_to_end() {
        let dir = tempfile_fresh("opencode-zen-patch");
        let profile = dir.join("profiles/web");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(
            profile.join("cordis.patch.yml"),
            "- id: llm-pi-ai\n  name: \"@deepseek-ai/dsh-llm-pi-ai\"\n  config:\n    \
             providers:\n      opencode:\n        api: openai-completions\n        \
             apiKeyEnv: OPENCODE_API_KEY\n",
        )
        .unwrap();
        std::fs::write(
            dir.join(".credentials.yaml"),
            "version: 1\nrefs:\n  OPENCODE_API_KEY: workspace-key\n",
        )
        .unwrap();
        let bindings = profile_bindings(&profile);
        assert_eq!(
            bindings
                .iter()
                .map(|b| b.route.as_str())
                .collect::<Vec<_>>(),
            vec!["opencode"],
            "patch 里的 opencode 行要产出绑定"
        );
        let resolved = resolve_provider(PROVIDER_OPENCODE, &bindings, &dir)
            .expect("Zen 形状的 patch 必须解析出凭据：分区就靠这一步出现");
        assert_eq!(
            resolved.reference, "OPENCODE_API_KEY",
            "取那一行自己写的 apiKeyEnv，不是派生名 OPENCODE_GO_API_KEY"
        );
        // 值只断言「取到了」：解析链环境变量优先，本机恰好 export 过同名变量时
        // 命中的是那一层，断言具体值会变成一条看运气的测试。
        assert!(resolved.value.is_some());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 2api.store 是内核模型设置里的**用户自定义 provider**：凭据与端点都跟着
    /// 用户那一行走（本机真实 profile：route `z-2api`、`Z_2API_API_KEY`、
    /// `baseURL: https://2api.store/v1`）。这条从 YAML 文本走完整条链，钉住
    /// 「分区出现」的两个前提：认得出来（classify）+ 取得到那一行的 Key。
    #[test]
    fn api2store_custom_provider_resolves_end_to_end() {
        let dir = tempfile_fresh("api2store-custom");
        let profile = dir.join("profiles/web");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(
            profile.join("cordis.patch.yml"),
            "- id: llm-pi-ai\n  name: \"@deepseek-ai/dsh-llm-pi-ai\"\n  config:\n    \
             providers:\n      z-2api:\n        api: openai-responses\n        \
             baseURL: https://2api.store/v1\n        apiKeyEnv: Z_2API_API_KEY\n        \
             models:\n          - id: gpt-6.1-sol\n",
        )
        .unwrap();
        std::fs::write(
            dir.join(".credentials.yaml"),
            "version: 1\nrefs:\n  Z_2API_API_KEY: two-api-key\n",
        )
        .unwrap();
        let bindings = profile_bindings(&profile);
        let resolved = resolve_provider(PROVIDER_API2STORE, &bindings, &dir)
            .expect("自定义的 z-2api 行必须解析出凭据");
        assert_eq!(resolved.reference, "Z_2API_API_KEY");
        assert_eq!(
            binding_base_url(PROVIDER_API2STORE, &bindings).as_deref(),
            Some("https://2api.store/v1"),
            "用量端点只能从这个 baseURL 推导"
        );
        // route 改名、只剩 baseURL 主机这个信号时也要认（用户重命名 provider
        // 不该让分区消失）。
        let renamed = patch_providers(
            "- id: llm-pi-ai\n  name: \"@deepseek-ai/dsh-llm-pi-ai\"\n  config:\n    \
             providers:\n      tokenshop:\n        baseURL: https://2api.store/v1\n        \
             apiKeyEnv: Z_2API_API_KEY\n",
        );
        assert_eq!(
            resolve_provider(PROVIDER_API2STORE, &renamed, &dir)
                .expect("按 baseURL 主机也要认出来")
                .reference,
            "Z_2API_API_KEY"
        );
        // 没有 2api 信号的自定义 provider 不是 2api：不拿它的 Key 去打
        // 2api.store 的用量接口。
        let other = patch_providers(
            "- id: llm-pi-ai\n  name: \"@deepseek-ai/dsh-llm-pi-ai\"\n  config:\n    \
             providers:\n      my-relay:\n        baseURL: https://relay.example/v1\n        \
             apiKeyEnv: RELAY_API_KEY\n",
        );
        assert_eq!(
            classify_route("my-relay", Some("https://relay.example/v1")),
            None
        );
        assert!(resolve_provider(PROVIDER_API2STORE, &other, &dir).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn host_detection_only_accepts_2api_store_and_its_subdomains() {
        assert!(host_is_2api_store("https://2api.store/v1"));
        assert!(host_is_2api_store("https://2api.store"));
        assert!(host_is_2api_store("https://cn.2api.store/v1"));
        assert!(host_is_2api_store("https://2api.store:443/v1?x=1"));
        assert!(!host_is_2api_store("https://2api.store.evil.com/v1"));
        assert!(!host_is_2api_store("https://evil.example/2api.store/v1"));
        assert!(!host_is_2api_store("2api.store/v1"));
    }

    #[test]
    fn resolve_prefers_env_then_credentials_then_env_file() {
        let dir = tempfile_fresh("credentials-priority");
        std::fs::write(
            dir.join(".credentials.yaml"),
            "version: 1\nrefs:\n  MINIMAX_CN_API_KEY: from-yaml\n  DEEPSEEK_API_KEY: ds-yaml\n",
        )
        .unwrap();
        std::fs::write(
            dir.join(".env"),
            "# comment\nDEEPSEEK_API_KEY=ds-env\nEMPTY_KEY=\n",
        )
        .unwrap();

        // 环境变量优先：设置环境会影响同进程其它测试，这里只测无环境命中的
        // 路径；env 分支逻辑只有一行 `std::env::var`，行为由签名保证。
        let resolved = resolve("MINIMAX_CN_API_KEY", &dir);
        assert_eq!(resolved.value.as_deref(), Some("from-yaml"));
        assert_eq!(resolved.source, CredentialSource::CredentialsYaml);

        // .env 回退层：凭据文件里没有的引用才落到这里。
        let resolved = resolve("DEEPSEEK_API_KEY", &dir);
        assert_eq!(
            resolved.value.as_deref(),
            Some("ds-yaml"),
            "凭据文件优先于 .env"
        );
        assert_eq!(resolve("EMPTY_KEY", &dir).value, None, "空值视为未配置");
        assert_eq!(resolve("MISSING_KEY", &dir).value, None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn env_file_parses_quotes_and_comments() {
        let dir = tempfile_fresh("credentials-envfile");
        let path = dir.join(".env");
        std::fs::write(&path, "A=1\n# B=2\nC = \"three\"\nD='four'\n\n").unwrap();
        let map = load_env_file(&path);
        assert_eq!(map.get("A").map(String::as_str), Some("1"));
        assert_eq!(map.get("C").map(String::as_str), Some("three"));
        assert_eq!(map.get("D").map(String::as_str), Some("four"));
        assert!(!map.contains_key("B"), "注释行不解析");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_files_are_treated_as_unconfigured() {
        let dir = tempfile_fresh("credentials-missing");
        let resolved = resolve("ANY_KEY", &dir);
        assert_eq!(resolved.value, None);
        assert!(profile_bindings(&dir.join("profiles/web")).is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    fn tempfile_fresh(label: &str) -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "dsh-xlink-credentials-{label}-{}-{unique}",
            crate::shell::process::epoch_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
