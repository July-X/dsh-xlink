//! 模型目录（P3，设计 §6.1 / 开发计划 §7）。
//!
//! 账号目录决定模型集合、顺序和显示名；能力元数据优先取同一响应，
//! 缺失字段才用随应用交付的精确记录补齐，不按模型名称猜测。
//! 缓存按账号分文件，拉取失败时保留最后一次成功记录。
//! `catalogRevision` 包含最终能力摘要，`capabilityRevision` 标记本地
//! 能力解析与兜底版本，Host 发送前校验两者（开发计划 §7）。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::openai::flow::{FlowPaths, FlowTransport};
use crate::openai::refresh::{ensure_fresh_access, RefreshError};
use crate::openai::transport::Failure;

/// 账号目录的拉取路径：挂在**资源主机**（`auth::OPENAI_RESOURCE`，
/// api.openai.com/v1）下——access token 签给该 resource，issuer 主机
/// （auth.openai.com）上没有这个端点（2026-10-09 实测 401）。
const MODELS_PATH: &str = "/models";

/// 能力解析与本地兜底版本，变更时递增以失效旧缓存的新鲜窗口。
pub(crate) const CAPABILITY_REVISION: u32 = 1;

/// 目录缓存新鲜窗口（秒）：窗口内的重复请求（工作台每次打开设置都会
/// listModels）直接用缓存，不反复打账号目录端点。过期后照常拉取，
/// 拉取失败仍回退缓存（原 revision，不冒充新）。
const CATALOG_FRESH_SECS: u64 = 60;

/// 随应用交付的精确能力表（P6 逐模型验收后填充；键为精确模型 id）。
const CAPABILITY_TABLE: &[(&str, Capability)] = &[];

/// 账号目录缺少能力字段时的精确兜底，来源为 Codex 官方捆绑目录。
/// GPT-6.2 记录核对 rust-v0.170.0 的 models-manager/models.json；
/// `ultra` 是 Codex 的自动委派模式，不作为本插件的 Responses 档位补录。
/// 此表不扩展账号可见集合，也不代表逐模型推理验收。
struct ModelPresentation {
    slug: &'static str,
    #[allow(dead_code, reason = "模型展示信息里保留服务端返回的 display_nam…")]
    display_name: &'static str,
    context_window: u64,
    efforts: &'static [&'static str],
}

const MODEL_PRESENTATION: &[ModelPresentation] = &[
    ModelPresentation {
        slug: "gpt-6.2-sol",
        display_name: "GPT-6.2-Sol",
        context_window: 500_000,
        efforts: &["low", "medium", "high", "xhigh", "max"],
    },
    ModelPresentation {
        slug: "gpt-6.2-astra",
        display_name: "GPT-6.2-Astra",
        context_window: 272_000,
        efforts: &["low", "medium", "high", "xhigh", "max"],
    },
    ModelPresentation {
        slug: "gpt-6.1-sol",
        display_name: "GPT-6.1 Sol",
        context_window: 272_000,
        efforts: &["low", "medium", "high", "xhigh", "max", "ultra"],
    },
    ModelPresentation {
        // 2026-10-28 从本机 Codex CLI 目录缓存（`~/.codex/models_cache.json`，
        // 与本表同源）补录：缺失时目录只给 `unknown`，composer 的「推理等级」
        // 整行消失——用户报「Codex 模型思考等级不能设置」正是这条。
        slug: "gpt-6.1-terra",
        display_name: "GPT-6.1 Terra",
        context_window: 272_000,
        efforts: &["low", "medium", "high", "xhigh", "max", "ultra"],
    },
    ModelPresentation {
        slug: "gpt-6-astra",
        display_name: "GPT-6 Astra",
        context_window: 272_000,
        efforts: &["low", "medium", "high", "xhigh", "max", "ultra"],
    },
    ModelPresentation {
        slug: "gpt-6-sol",
        display_name: "GPT-6 Sol",
        context_window: 272_000,
        efforts: &["low", "medium", "high", "xhigh", "max", "ultra"],
    },
    ModelPresentation {
        slug: "gpt-6-luna",
        display_name: "GPT-6 Luna",
        context_window: 272_000,
        efforts: &["low", "medium", "high", "xhigh", "max"],
    },
    ModelPresentation {
        slug: "gpt-5.6-sol",
        display_name: "GPT-5.6 Sol",
        context_window: 272_000,
        efforts: &["low", "medium", "high", "xhigh", "max", "ultra"],
    },
    ModelPresentation {
        slug: "gpt-5.6-terra",
        display_name: "GPT-5.6 Terra",
        context_window: 272_000,
        efforts: &["low", "medium", "high", "xhigh", "max", "ultra"],
    },
    ModelPresentation {
        slug: "gpt-5.6-luna",
        display_name: "GPT-5.6 Luna",
        context_window: 272_000,
        efforts: &["low", "medium", "high", "xhigh", "max"],
    },
];

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Capability {
    pub(crate) context_window: Option<u64>,
    /// 精确强度档位（原始字符串，与上游一一对应）。
    pub(crate) efforts: &'static [&'static str],
    pub(crate) supports_tools: bool,
}

/// 目录里一个模型的完整条目（发给 Host 的形状与 host/adapter.js 对应）。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CatalogEntry {
    pub(crate) id: String,
    pub(crate) name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) efforts: Option<Vec<String>>,
    /// 能力来源：`account-catalog` / `verified` / `codex-catalog` / `unknown`。
    #[serde(default)]
    pub(crate) capability: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Catalog {
    pub(crate) revision: String,
    pub(crate) capability_revision: u32,
    pub(crate) entries: Vec<CatalogEntry>,
    /// 拉取时刻（Unix 秒）；新鲜窗口内的后续请求直接用缓存。
    #[serde(default)]
    pub(crate) fetched_at: u64,
}

/// 目录错误：`NotSignedIn` 是目录的**空态**（未登录是前置常态，工作台
/// 不当警告展示）；`Reauth` 要求重新登录；`Message` 稍后重试（用缓存兜底）。
#[derive(Debug)]
pub(crate) enum CatalogError {
    NotSignedIn,
    Reauth(String),
    Message(String),
}

impl CatalogError {
    pub(crate) fn message(&self) -> String {
        match self {
            CatalogError::NotSignedIn => "尚未登录；请先在工作台登录".into(),
            CatalogError::Reauth(detail) => detail.clone(),
            CatalogError::Message(detail) => detail.clone(),
        }
    }
}

fn catalog_cache_path(paths: &FlowPaths, sub: &str) -> PathBuf {
    paths.mode_dir.join(format!("catalog-{sub}.json"))
}

/// 取可用目录：登录 → 令牌新鲜 → 拉取 → 合并能力表 → 落缓存。
/// 拉取失败时回退**最后一次成功缓存**（带原 revision 与时间戳语义——
/// Host 侧按 revision 判断新鲜度，不会把旧目录当成新的）。
pub(crate) fn load_catalog(
    paths: &FlowPaths,
    deps: &impl FlowTransport,
    mode: &str,
) -> Result<Catalog, CatalogError> {
    load_catalog_with(paths, deps, mode, false)
}

/// `force = true` 跳过新鲜窗口（工作台「刷新模型列表」动作）。
pub(crate) fn load_catalog_with(
    paths: &FlowPaths,
    deps: &impl FlowTransport,
    mode: &str,
    force: bool,
) -> Result<Catalog, CatalogError> {
    let tokens = ensure_fresh_access(paths, deps, mode)
        .map_err(|error| match error {
            RefreshError::ReauthRequired(detail) => {
                CatalogError::Reauth(format!("授权已失效（{detail}）；请重新登录"))
            }
            RefreshError::Message(detail) => CatalogError::Message(detail),
        })?
        .ok_or(CatalogError::NotSignedIn)?;

    let now = deps.now_unix();
    // 新鲜窗口：工作台每次打开设置都会 listModels，窗口内的重复请求
    // 直接用缓存（设计 §6.1 离线缓存语义；窗口外照常拉取）。
    if !force {
        if let Some(cached) = cached_catalog(paths, &tokens.sub) {
            if cached.capability_revision == CAPABILITY_REVISION
                && now.saturating_sub(cached.fetched_at) < CATALOG_FRESH_SECS
            {
                return Ok(cached);
            }
        }
    }

    let url = format!("{}{MODELS_PATH}", paths.models_base);
    let fetched = fetch_with_token(deps, &url, &tokens.access_token)?;
    let entries: Vec<CatalogEntry> = fetched.models.into_iter().map(merge_capability).collect();
    // 同数量模型也可能换档位，不能再只靠服务端 revision 或条目数判新鲜。
    let encoded = serde_json::to_vec(&entries)
        .map_err(|error| CatalogError::Message(format!("模型能力目录无法编码：{error}")))?;
    let digest = Sha256::digest(encoded);
    let revision = format!(
        "{}-{}",
        fetched.revision,
        crate::shell::digest::hex(&digest[..])
    );
    let catalog = Catalog {
        revision,
        capability_revision: CAPABILITY_REVISION,
        entries,
        fetched_at: now,
    };
    let cache = catalog_cache_path(paths, &tokens.sub);
    // 缓存写失败不失败目录（缓存只是兜底），但要留痕。
    if let Err(error) = std::fs::write(
        &cache,
        format!("{}\n", serde_json::to_string(&catalog).unwrap_or_default()),
    ) {
        let line = format!("模型目录缓存写入失败（{}）：{error}", cache.display());
        crate::shell::shell_events::record("openai-catalog", &line);
    }
    Ok(catalog)
}

/// 取目录并在**拉取失败（非授权问题）**时回退活跃账号的最后一次成功缓存
/// （带回退目录自己的 revision，不冒充新）。`serve_payload` 的兜底与常用模型
/// 选择命令都读这一份——两份口径各写一遍时，界面上的勾选状态会与桥接载荷
/// 不一致，而那种不一致没有任何症状。
pub(crate) fn load_catalog_with_cache(
    paths: &FlowPaths,
    deps: &impl FlowTransport,
    mode: &str,
) -> Result<Catalog, CatalogError> {
    match load_catalog(paths, deps, mode) {
        Ok(catalog) => Ok(catalog),
        Err(CatalogError::Message(detail)) => {
            let sub = crate::openai::flow::account_view(paths, deps, mode)
                .ok()
                .flatten()
                .map(|view| view.sub);
            match sub.as_deref().and_then(|sub| cached_catalog(paths, sub)) {
                Some(catalog) => Ok(catalog),
                None => Err(CatalogError::Message(detail)),
            }
        }
        Err(other) => Err(other),
    }
}

/// 桥接 `/v1/models` 的载荷（Host `bridge.js` 的契约形状：`{revision,
/// selected, models}`；revision 把目录与能力表两个版本拼在一起，Host 发送前
/// 校验）。拉取失败时回退缓存（见 [`load_catalog_with_cache`]）；连缓存都没有
/// 才报错——错误码与文案给 Host 分类用。
///
/// `selected` 是**常用模型的生效集合**（用户在设置页勾选的那一份，见
/// [`crate::openai::selection`]）。Host 只用它过滤 `listModels`：`resolveModel`
/// 与推理仍走完整目录，取消勾选不会让正在用该模型的会话发不出消息。
pub(crate) fn serve_payload(
    paths: &FlowPaths,
    deps: &impl FlowTransport,
    mode: &str,
) -> Result<String, (u16, String)> {
    match load_catalog_with_cache(paths, deps, mode) {
        Ok(catalog) => Ok(catalog_to_payload(
            &catalog,
            &active_selection(paths, &catalog),
        )),
        // 未登录 → **空目录载荷（200）**：未登录是前置常态，工作台的模型
        // 选择器不该为它显示「加载失败」（2026-10-09 用户反馈）；登录后
        // 同一端点自然给出真实模型。
        Err(CatalogError::NotSignedIn) => Ok(catalog_to_payload(
            &Catalog {
                revision: String::from("-"),
                capability_revision: CAPABILITY_REVISION,
                entries: Vec::new(),
                fetched_at: 0,
            },
            &[],
        )),
        Err(CatalogError::Reauth(detail)) => Err((401, detail)),
        // 不在载荷里嵌「已回退」说明：Host 契约形状固定，追加字段会制造两份
        // 解析路径；回退语义由原 revision 表达（Host 按 revision 判断新鲜度，
        // 旧目录不会冒充新的）。
        Err(CatalogError::Message(detail)) => Err((503, format!("模型目录不可用：{detail}"))),
    }
}

/// 生效的常用模型集合（偏好文件 ∩ 当前目录；规则见 `selection`）。
fn active_selection(paths: &FlowPaths, catalog: &Catalog) -> Vec<String> {
    crate::openai::selection::effective(catalog, crate::openai::selection::load(paths).as_deref())
}

fn catalog_to_payload(catalog: &Catalog, selected: &[String]) -> String {
    serde_json::json!({
        "revision": format!("{}|cap{}", catalog.revision, catalog.capability_revision),
        "selected": selected,
        "models": catalog.entries.iter().map(|entry| serde_json::json!({
            "id": entry.id,
            "name": entry.name,
            "contextWindow": entry.context_window,
            // Host 适配器的契约是**档位对象**（{id, name}，smoke 桩同形状）：
            // 内核校验 effort.id/name 必须是非空字符串且不重复。注意
            // `entry.efforts` 是 Option：`.iter().flatten()` 才是逐档位迭代——
            // 漏了 flatten 会把整个 Vec 当一个元素产出（id 变成数组 →
            // 内核侧 String 化成逗号拼接串，2026-10-09 实测）。
            "efforts": entry.efforts.iter().flatten().map(|effort| serde_json::json!({
                "id": effort,
                "name": effort,
            })).collect::<Vec<_>>(),
            "capability": entry.capability,
        })).collect::<Vec<_>>(),
    })
    .to_string()
}

/// 只读缓存（诊断与「拉取失败但能看到上次目录」的展示用）。
pub(crate) fn cached_catalog(paths: &FlowPaths, sub: &str) -> Option<Catalog> {
    let text = std::fs::read_to_string(catalog_cache_path(paths, sub)).ok()?;
    serde_json::from_str(&text).ok()
}

/// 离线模型目录：优先活跃账号的最后一次成功缓存，没有缓存时回退随应用交付的
/// 精确模型表。不读网络，供接力面板在 Workbench 未运行时也能提供动态选项。
pub(crate) fn offline_model_entries(paths: &FlowPaths, sub: Option<&str>) -> Vec<CatalogEntry> {
    if let Some(catalog) = sub.and_then(|sub| cached_catalog(paths, sub)) {
        if !catalog.entries.is_empty() {
            return catalog.entries;
        }
    }
    MODEL_PRESENTATION
        .iter()
        .map(|presentation| CatalogEntry {
            id: presentation.slug.to_string(),
            name: presentation.display_name.to_string(),
            context_window: Some(presentation.context_window),
            efforts: Some(
                presentation
                    .efforts
                    .iter()
                    .map(|effort| (*effort).to_string())
                    .collect(),
            ),
            capability: "offline".to_string(),
        })
        .collect()
}

struct FetchedModel {
    id: String,
    name: String,
    context_window: Option<u64>,
    efforts: Option<Vec<String>>,
}

struct Fetched {
    revision: String,
    models: Vec<FetchedModel>,
}

/// 拉取账号目录及可选的 Codex 形状能力字段；缺字段可兜底，非法字段不能冒充缺失。
fn fetch_with_token(
    deps: &impl FlowTransport,
    url: &str,
    access_token: &str,
) -> Result<Fetched, CatalogError> {
    let text = deps
        .get_json_with_auth(url, access_token)
        .map_err(|failure| match failure {
            Failure::Status(401, _) | Failure::Status(403, _) => {
                CatalogError::Reauth("模型目录请求被拒绝（令牌可能已失效）；请重新登录".into())
            }
            other => CatalogError::Message(other.message(&[])),
        })?;
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|error| CatalogError::Message(format!("目录响应不是有效 JSON：{error}")))?;
    let list = value
        .get("data")
        .or_else(|| value.get("models"))
        .and_then(|v| v.as_array())
        .ok_or_else(|| {
            CatalogError::Message("目录响应形状不认识（既无 data 也无 models 数组）".into())
        })?;
    let mut models = Vec::new();
    for item in list {
        let Some(id) = item
            .get("id")
            .or_else(|| item.get("slug"))
            .and_then(|v| v.as_str())
        else {
            continue;
        };
        if item.get("visibility").and_then(|v| v.as_str()) != Some("list") {
            continue;
        }
        let name = item
            .get("display_name")
            .or_else(|| item.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or(id)
            .to_string();
        let context_window = match item.get("context_window") {
            None | Some(serde_json::Value::Null) => None,
            Some(value) => Some(
                value
                    .as_u64()
                    .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)
                    .ok_or_else(|| {
                        CatalogError::Message(format!(
                            "模型 {id} 的 context_window 必须是 JavaScript 安全范围内的正整数"
                        ))
                    })?,
            ),
        };
        let invalid_efforts = || {
            CatalogError::Message(format!(
                "模型 {id} 的 supported_reasoning_levels 必须是 effort 非空且不重复的对象数组"
            ))
        };
        let efforts = match item.get("supported_reasoning_levels") {
            None | Some(serde_json::Value::Null) => None,
            Some(value) => {
                let levels = value.as_array().ok_or_else(invalid_efforts)?;
                let mut efforts = Vec::<String>::with_capacity(levels.len());
                for level in levels {
                    let effort = level
                        .get("effort")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .ok_or_else(invalid_efforts)?;
                    if efforts.iter().any(|known| known == effort) {
                        return Err(invalid_efforts());
                    }
                    efforts.push(effort.to_string());
                }
                Some(efforts)
            }
        };
        models.push(FetchedModel {
            id: id.to_string(),
            name,
            context_window,
            efforts,
        });
    }
    // 无上游 revision 时仍会在合并后补最终能力摘要。
    let revision = value
        .get("revision")
        .map(|v| v.to_string())
        .unwrap_or_else(|| format!("count-{}", models.len()));
    Ok(Fetched { revision, models })
}

/// 服务端能力逐字段优先；显式空档位覆盖兜底，绝不补出服务端已撤销的档位。
fn merge_capability(model: FetchedModel) -> CatalogEntry {
    let has_server_metadata = model.context_window.is_some() || model.efforts.is_some();
    let mut entry = if let Some((_, capability)) =
        CAPABILITY_TABLE.iter().find(|(id, _)| *id == model.id)
    {
        CatalogEntry {
            id: model.id,
            name: model.name,
            context_window: capability.context_window,
            efforts: if capability.efforts.is_empty() {
                None
            } else {
                Some(capability.efforts.iter().map(|s| s.to_string()).collect())
            },
            capability: "verified".into(),
        }
    } else {
        let presentation = MODEL_PRESENTATION.iter().find(|p| p.slug == model.id);
        CatalogEntry {
            id: model.id,
            name: model.name,
            context_window: presentation.map(|p| p.context_window),
            efforts: presentation.map(|p| p.efforts.iter().map(|s| s.to_string()).collect()),
            capability: presentation.map_or_else(|| "unknown".into(), |_| "codex-catalog".into()),
        }
    };
    entry.context_window = model.context_window.or(entry.context_window);
    entry.efforts = model.efforts.or(entry.efforts);
    if has_server_metadata {
        entry.capability = "account-catalog".into();
    }
    entry
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openai::flow::tests::{flow_test_paths, MockIssuer};
    use crate::openai::http::{read_request, write_response};
    use std::net::TcpListener;

    use std::sync::atomic::AtomicBool;

    /// 带鉴权的目录 mock：`/v1/models` 校验 Bearer 后回固定清单。
    /// 挂在 MockIssuer 同款回环模式上（独立小服务，校验不到就 401）。
    fn serve_models_once(body: &'static str, expect_token: &'static str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let Ok(request) = read_request(&mut stream) else {
                    continue;
                };
                if request.path != MODELS_PATH {
                    let _ = write_response(&mut stream, 404, "application/json", "{}");
                    continue;
                }
                let authorized = request
                    .headers
                    .get("authorization")
                    .is_some_and(|value| value == &format!("Bearer {expect_token}"));
                if !authorized {
                    let _ = write_response(&mut stream, 401, "application/json", "{}");
                    continue;
                }
                let _ = write_response(&mut stream, 200, "application/json", body);
            }
        });
        port
    }

    #[test]
    fn catalog_merge_and_cache_roundtrip() {
        let issuer = MockIssuer::spawn();
        let transport = issuer.transport();
        let paths = flow_test_paths("catalog", issuer.port());
        let cancel = AtomicBool::new(false);
        crate::openai::flow::run_authorize(&paths, &transport, "release", &cancel).unwrap();

        // 目录 mock 独立端口：真实会挂在 issuer 基址，测试里 issuer_base
        // 已被 authorize 用掉——直接换一个 FlowPaths 指向 models mock，
        // vault 复用同一个（同 mode_dir）。
        let models_port = serve_models_once(
            r#"{"data":[{"slug":"gpt-6.1-sol","visibility":"list","display_name":"Server Sol"},{"slug":"gpt-6.1-terra","visibility":"list","display_name":"Server Terra"},{"slug":"gpt-reserve","visibility":"list","display_name":"Reserve"},{"slug":"gpt-6.1-sol-x","visibility":"list","display_name":"Future"}]}"#,
            "at-1",
        );
        let mut catalog_paths = paths.clone();
        catalog_paths.models_base = format!("http://127.0.0.1:{models_port}");
        let catalog = load_catalog(&catalog_paths, &transport, "release").unwrap();
        assert_eq!(catalog.capability_revision, CAPABILITY_REVISION);
        // 未收录的 slug 仍保留为 `unknown`（不猜能力、不带档位），
        // 名称、容量与推理档位来自 Codex 官方目录元数据。
        assert_eq!(catalog.entries.len(), 4);
        let entry = &catalog.entries[0];
        assert_eq!(entry.id, "gpt-6.1-sol");
        assert_eq!(entry.name, "Server Sol");
        assert_eq!(entry.capability, "codex-catalog");
        assert_eq!(entry.context_window, Some(272_000));
        assert_eq!(
            entry.efforts.as_deref(),
            Some(
                [
                    "low".to_string(),
                    "medium".to_string(),
                    "high".to_string(),
                    "xhigh".to_string(),
                    "max".to_string(),
                    "ultra".to_string(),
                ]
                .as_slice()
            )
        );
        // `gpt-6.1-terra` 2026-10-28 补录：此前它只落 `unknown`，宿主适配器
        // 因此不给 reasoning，composer 的「推理等级」整行消失（用户报的缺陷）。
        let terra = catalog
            .entries
            .iter()
            .find(|entry| entry.id == "gpt-6.1-terra")
            .expect("补录后 gpt-6.1-terra 必须带能力元数据");
        assert_eq!(terra.name, "Server Terra");
        assert_eq!(terra.capability, "codex-catalog");
        assert_eq!(terra.context_window, Some(272_000));
        assert_eq!(
            terra.efforts.as_deref(),
            Some(
                [
                    "low".to_string(),
                    "medium".to_string(),
                    "high".to_string(),
                    "xhigh".to_string(),
                    "max".to_string(),
                    "ultra".to_string(),
                ]
                .as_slice()
            )
        );
        // 缓存落盘且可回读。
        let cached = cached_catalog(&catalog_paths, "mock-sub-1").unwrap();
        assert_eq!(cached, catalog);

        // 桥接载荷的档位必须是**对象数组**（{id, name}，字符串值）——Host
        // 适配器按 effort.id / effort.name 取值；曾因 Option::iter 漏
        // flatten 把整个 Vec 塞进单元素，id 退化成数组 → 内核侧串接成一个
        // 档位（2026-10-09 实测）。
        let payload: serde_json::Value =
            serde_json::from_str(&catalog_to_payload(&catalog, &[])).unwrap();
        let efforts = payload["models"][0]["efforts"].as_array().unwrap();
        assert_eq!(efforts.len(), 6);
        for (index, effort) in efforts.iter().enumerate() {
            assert_eq!(
                effort["id"].as_str().unwrap(),
                ["low", "medium", "high", "xhigh", "max", "ultra"][index]
            );
            assert_eq!(
                effort["name"].as_str().unwrap(),
                effort["id"].as_str().unwrap()
            );
        }
        // 补录的 terra 也要在**桥接载荷**里带齐 6 档（Host 适配器只认这个
        // 数组；单测查了目录但漏载荷，会让 reasonings 在最后一步退回空）。
        let terra_payload = payload["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|model| model["id"] == "gpt-6.1-terra")
            .expect("载荷里缺少 gpt-6.1-terra");
        assert_eq!(terra_payload["capability"], "codex-catalog");
        assert_eq!(terra_payload["efforts"].as_array().unwrap().len(), 6);
    }

    /// 载荷里的 `selected` 就是**生效的常用模型集合**：没设置过偏好时默认收窄到
    /// 带能力元数据的条目（界面上的「推荐」），设置过则按偏好取交集。Host 只
    /// 用这一项过滤 `listModels`，所以它错了只有一种症状——会话选择器里多出
    /// （或少掉）几条模型。
    #[test]
    fn payload_carries_the_effective_model_selection() {
        let issuer = MockIssuer::spawn();
        let transport = issuer.transport();
        let paths = flow_test_paths("catalog-selection", issuer.port());
        let cancel = AtomicBool::new(false);
        crate::openai::flow::run_authorize(&paths, &transport, "release", &cancel).unwrap();
        let models_port = serve_models_once(
            r#"{"data":[{"slug":"gpt-6.1-sol","visibility":"list"},{"slug":"gpt-reserve","visibility":"list"}]}"#,
            "at-1",
        );
        let mut catalog_paths = paths.clone();
        catalog_paths.models_base = format!("http://127.0.0.1:{models_port}");

        // 未设置偏好 → 只剩展示表里那一条（gpt-reserve 能力未知）。
        let payload: serde_json::Value =
            serde_json::from_str(&serve_payload(&catalog_paths, &transport, "release").unwrap())
                .unwrap();
        assert_eq!(payload["selected"], serde_json::json!(["gpt-6.1-sol"]));
        assert_eq!(payload["models"].as_array().unwrap().len(), 2);

        // 设置偏好 → 按偏好取交集（能力未知的条目也可以被勾上）。
        crate::openai::selection::save(
            &catalog_paths,
            &cached_catalog(&catalog_paths, "mock-sub-1").unwrap(),
            &["gpt-reserve".to_string()],
        )
        .unwrap();
        let payload: serde_json::Value =
            serde_json::from_str(&serve_payload(&catalog_paths, &transport, "release").unwrap())
                .unwrap();
        assert_eq!(payload["selected"], serde_json::json!(["gpt-reserve"]));
    }

    #[test]
    fn unauthorized_catalog_asks_for_relogin() {
        let issuer = MockIssuer::spawn();
        let transport = issuer.transport();
        let paths = flow_test_paths("catalog-401", issuer.port());
        let cancel = AtomicBool::new(false);
        crate::openai::flow::run_authorize(&paths, &transport, "release", &cancel).unwrap();
        // 错令牌的目录端点 → Reauth。
        let port = serve_models_once(r#"{"data":[]}"#, "wrong-token");
        let mut catalog_paths = paths.clone();
        catalog_paths.models_base = format!("http://127.0.0.1:{port}");
        match load_catalog(&catalog_paths, &transport, "release") {
            Err(CatalogError::Reauth(_)) => {}
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn gpt_6_2_fallbacks_expose_only_exact_model_efforts() {
        let deps = ShapeDeps(
            r#"{"models":[
            {"slug":"gpt-6.2-sol","visibility":"list","display_name":"Server Sol"},
            {"slug":"gpt-6.2-astra","visibility":"list"},
            {"slug":"gpt-6.2-sol-future","visibility":"list"}
        ]}"#,
        );
        let entries: Vec<_> = fetch_with_token(&deps, "http://x/v1/models", "token")
            .unwrap()
            .models
            .into_iter()
            .map(merge_capability)
            .collect();
        assert_eq!(entries[0].name, "Server Sol");
        assert_eq!(entries[0].context_window, Some(500_000));
        assert_eq!(entries[1].context_window, Some(272_000));
        let expected = ["low", "medium", "high", "xhigh", "max"].map(str::to_string);
        for entry in &entries[..2] {
            assert_eq!(entry.capability, "codex-catalog");
            assert_eq!(entry.efforts.as_deref(), Some(expected.as_slice()));
        }
        assert_eq!(entries[2].capability, "unknown");
        assert_eq!(entries[2].context_window, None);
        assert_eq!(entries[2].efforts, None);
    }

    #[test]
    fn server_capabilities_reach_cache_payload_and_request_gate() {
        let issuer = MockIssuer::spawn();
        let transport = issuer.transport();
        let paths = flow_test_paths("catalog-server-capabilities", issuer.port());
        let cancel = AtomicBool::new(false);
        crate::openai::flow::run_authorize(&paths, &transport, "release", &cancel).unwrap();
        let mut live = paths.clone();
        let port = serve_models_once(
            r#"{"revision":"same","models":[{
            "slug":"gpt-future","visibility":"list","display_name":"Future",
            "context_window":500000,
            "supported_reasoning_levels":[{"effort":"high"},{"effort":"future-effort"}]
        }]}"#,
            "at-1",
        );
        live.models_base = format!("http://127.0.0.1:{port}");
        let first = load_catalog(&live, &transport, "release").unwrap();
        let entry = &first.entries[0];
        assert_eq!(entry.capability, "account-catalog");
        assert_eq!(entry.context_window, Some(500_000));
        assert_eq!(
            entry.efforts.as_deref(),
            Some(["high".into(), "future-effort".into()].as_slice())
        );
        assert_eq!(cached_catalog(&live, "mock-sub-1").unwrap(), first);
        let payload: serde_json::Value =
            serde_json::from_str(&serve_payload(&live, &transport, "release").unwrap()).unwrap();
        assert_eq!(payload["selected"], serde_json::json!(["gpt-future"]));
        assert_eq!(payload["models"][0]["contextWindow"], 500000);
        assert_eq!(
            payload["models"][0]["efforts"],
            serde_json::json!([
                {"id":"high","name":"high"}, {"id":"future-effort","name":"future-effort"}
            ])
        );
        let envelope = serde_json::json!({
            "model":"gpt-future", "catalogRevision":payload["revision"],
            "reasoningEffort":"future-effort",
            "payload":{"model":"gpt-future","input":[],"reasoning":{"effort":"future-effort"}}
        });
        let request = crate::openai::inference::validate_request(&envelope, &first).unwrap();
        assert_eq!(request.payload["reasoning"]["effort"], "future-effort");

        // 相同上游 revision、模型 id 与数量，仅档位改变也必须使旧快照失效。
        let port = serve_models_once(
            r#"{"revision":"same","models":[{
            "slug":"gpt-future","visibility":"list","display_name":"Future",
            "context_window":500000,"supported_reasoning_levels":[{"effort":"high"}]
        }]}"#,
            "at-1",
        );
        live.models_base = format!("http://127.0.0.1:{port}");
        let second = load_catalog_with(&live, &transport, "release", true).unwrap();
        assert_ne!(second.revision, first.revision);
        assert!(matches!(
            crate::openai::inference::validate_request(&envelope, &second),
            Err(crate::openai::inference::RequestError::StaleRevision { .. })
        ));
        let mut current = envelope;
        current["catalogRevision"] = serde_json::json!(format!(
            "{}|cap{}",
            second.revision, second.capability_revision
        ));
        assert!(matches!(
            crate::openai::inference::validate_request(&current, &second),
            Err(crate::openai::inference::RequestError::EffortNotAvailable { .. })
        ));
        let repeated = load_catalog_with(&live, &transport, "release", true).unwrap();
        assert_eq!(repeated.revision, second.revision);
    }

    #[test]
    fn server_metadata_overrides_fallback_per_field_including_empty_efforts() {
        let deps = ShapeDeps(
            r#"{"models":[
            {"slug":"gpt-6.1-sol","visibility":"list","supported_reasoning_levels":[{"effort":"high"}]},
            {"slug":"gpt-6.1-terra","visibility":"list","context_window":500000,"supported_reasoning_levels":[]},
            {"slug":"gpt-6.2-sol","visibility":"list","context_window":null,"supported_reasoning_levels":null}
        ]}"#,
        );
        let entries: Vec<_> = fetch_with_token(&deps, "http://x/v1/models", "token")
            .unwrap()
            .models
            .into_iter()
            .map(merge_capability)
            .collect();
        assert_eq!(entries[0].context_window, Some(272_000));
        assert_eq!(
            entries[0].efforts.as_deref(),
            Some(["high".into()].as_slice())
        );
        assert_eq!(entries[1].context_window, Some(500_000));
        assert_eq!(entries[1].efforts, Some(vec![]));
        assert_eq!(entries[1].capability, "account-catalog");
        assert_eq!(entries[2].context_window, Some(500_000));
        assert_eq!(entries[2].capability, "codex-catalog");
        assert_eq!(entries[2].efforts.as_ref().unwrap().len(), 5);
        let catalog = Catalog {
            revision: "test".into(),
            capability_revision: CAPABILITY_REVISION,
            entries,
            fetched_at: 0,
        };
        let payload: serde_json::Value =
            serde_json::from_str(&catalog_to_payload(&catalog, &[])).unwrap();
        assert_eq!(payload["models"][1]["efforts"], serde_json::json!([]));
    }

    #[test]
    fn malformed_server_capabilities_are_rejected_instead_of_using_fallback() {
        for metadata in [
            r#""context_window":0"#,
            r#""context_window":-1"#,
            r#""context_window":1.5"#,
            r#""context_window":"500000""#,
            r#""context_window":9007199254740992"#,
            r#""supported_reasoning_levels":{}"#,
            r#""supported_reasoning_levels":"high""#,
            r#""supported_reasoning_levels":[{}]"#,
            r#""supported_reasoning_levels":[{"effort":""}]"#,
            r#""supported_reasoning_levels":[{"effort":1}]"#,
            r#""supported_reasoning_levels":[{"effort":"high"},{"effort":"high"}]"#,
        ] {
            let body = format!(
                r#"{{"models":[{{"slug":"gpt-6.2-sol","visibility":"list",{metadata}}}]}}"#
            );
            let result = fetch_with_token(&ShapeDeps(&body), "http://x/v1/models", "token");
            let Err(CatalogError::Message(message)) = result else {
                panic!("应拒绝 {metadata}")
            };
            assert!(message.contains("gpt-6.2-sol"), "{message}");
            assert!(
                message.contains(metadata.split('"').nth(1).unwrap()),
                "{message}"
            );
        }
    }

    #[test]
    fn fetched_shape_accepts_data_and_models_keys() {
        let deps = ShapeDeps(r#"{"models":[{"slug":"gpt-z","visibility":"list"}]}"#);
        let fetched = fetch_with_token(&deps, "http://x/v1/models", "token").unwrap();
        assert_eq!(fetched.models.len(), 1);
        assert_eq!(fetched.models[0].id, "gpt-z");
        assert_eq!(fetched.models[0].name, "gpt-z");
    }

    struct ShapeDeps<'a>(&'a str);

    impl crate::openai::flow::FlowTransport for ShapeDeps<'_> {
        fn get_json(&self, _url: &str) -> Result<String, Failure> {
            Ok(self.0.to_string())
        }
        fn get_json_with_auth(&self, _url: &str, _bearer: &str) -> Result<String, Failure> {
            Ok(self.0.to_string())
        }
        fn post_json(&self, _: &str, _: &str) -> Result<String, Failure> {
            unreachable!()
        }
        fn post_form(&self, _: &str, _: &[(&str, &str)]) -> Result<String, Failure> {
            unreachable!()
        }
        fn open_browser(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn now_unix(&self) -> u64 {
            1_700_000_000
        }
        fn keyring_get(&self, _: &str, _: &str) -> crate::openai::vault::GetResult {
            Err("凭据库不可用".to_string())
        }
        fn keyring_put(&self, _: &str, _: &str, _: &str) -> Result<(), String> {
            Ok(())
        }
    }
}

#[cfg(test)]
mod serve_tests {
    use super::*;
    use crate::openai::flow::tests::{flow_test_paths, MockIssuer};
    use crate::openai::http::{read_request, write_response};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicBool;

    fn serve_models(body: &'static str, token: &'static str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let Ok(request) = read_request(&mut stream) else {
                    continue;
                };
                let ok = request
                    .headers
                    .get("authorization")
                    .is_some_and(|v| v == &format!("Bearer {token}"));
                if !ok {
                    let _ = write_response(&mut stream, 401, "application/json", "{}");
                    continue;
                }
                let _ = write_response(&mut stream, 200, "application/json", body);
            }
        });
        port
    }

    /// 目录源失败（非授权问题）→ 回退最后一次成功缓存，载荷 revision 不变；
    /// 连缓存都没有 → 503。
    #[test]
    fn serve_payload_falls_back_to_cache_then_503() {
        let issuer = MockIssuer::spawn();
        let transport = issuer.transport();
        let paths = flow_test_paths("serve-fb", issuer.port());
        let cancel = AtomicBool::new(false);
        crate::openai::flow::run_authorize(&paths, &transport, "release", &cancel).unwrap();
        let models_port = serve_models(
            r#"{"data":[{"id":"gpt-6.1-sol","visibility":"list","display_name":"GPT-6.1 Sol"}]}"#,
            "at-1",
        );
        let mut live = paths.clone();
        live.models_base = format!("http://127.0.0.1:{models_port}");
        let payload = serve_payload(&live, &transport, "release").unwrap();
        assert!(payload.contains("GPT-6.1 Sol"));
        let parsed_payload: serde_json::Value = serde_json::from_str(&payload).unwrap();
        let revision_with_cache = parsed_payload["revision"].as_str().unwrap().to_string();

        // 目录源挂掉（死端口）：回退缓存，revision 与上次一致。
        let mut dead = paths.clone();
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let dead_port = probe.local_addr().unwrap().port();
        drop(probe);
        dead.models_base = format!("http://127.0.0.1:{dead_port}");
        // 注意：死端口让发现文档（issuer 基址）失败——load_catalog 里
        // ensure_fresh_access 未过期会短路（不触网），随后目录拉取才触网。
        let fallback = serve_payload(&dead, &transport, "release").unwrap();
        let parsed_fallback: serde_json::Value = serde_json::from_str(&fallback).unwrap();
        let revision = parsed_fallback["revision"].as_str().unwrap().to_string();
        assert_eq!(revision, revision_with_cache);
        assert!(fallback.contains("GPT-6.1 Sol"));
    }

    /// 未登录 → **空目录载荷（200）**：前置常态不是故障，工作台模型
    /// 选择器不该为它显示「加载失败」（2026-10-09 用户反馈）。
    #[test]
    fn serve_payload_without_login_is_empty_catalog() {
        let issuer = MockIssuer::spawn();
        let transport = issuer.transport();
        let paths = flow_test_paths("serve-nologin", issuer.port());
        let payload = serve_payload(&paths, &transport, "release").unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(
            parsed["revision"].as_str().unwrap(),
            format!("-|cap{CAPABILITY_REVISION}")
        );
        assert_eq!(
            parsed["models"].as_array().unwrap().len(),
            0,
            "未登录的目录是空态，不是错误"
        );
    }
}

#[cfg(test)]
mod fresh_window_tests {
    use super::*;
    use crate::openai::flow::tests::{flow_test_paths, MockIssuer};
    use crate::openai::http::{read_request, write_response};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    /// 带命中计数的目录 mock：断言「窗口内不触网」的观察点。
    fn serve_counting(body: &'static str, token: &'static str, hits: Arc<AtomicUsize>) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let Ok(request) = read_request(&mut stream) else {
                    continue;
                };
                if request.headers.get("authorization").map(|v| v.as_str())
                    != Some(format!("Bearer {token}").as_str())
                {
                    let _ = write_response(&mut stream, 401, "application/json", "{}");
                    continue;
                }
                hits.fetch_add(1, Ordering::SeqCst);
                let _ = write_response(&mut stream, 200, "application/json", body);
            }
        });
        port
    }

    /// 时钟推进需要 deps 可变——用 Cell 包 now_unix 的返回值。
    #[test]
    fn fresh_window_serves_cache_without_refetch() {
        let issuer = MockIssuer::spawn();
        let transport = issuer.transport();
        let paths = flow_test_paths("fresh", issuer.port());
        let cancel = AtomicBool::new(false);
        crate::openai::flow::run_authorize(&paths, &transport, "release", &cancel).unwrap();

        let hits = Arc::new(AtomicUsize::new(0));
        let hits_for_server = Arc::clone(&hits);
        let models_port = serve_counting(
            r#"{"data":[{"id":"gpt-6.1-sol","visibility":"list","display_name":"GPT-6.1 Sol"}]}"#,
            "at-1",
            hits_for_server,
        );
        let mut catalog_paths = paths.clone();
        catalog_paths.models_base = format!("http://127.0.0.1:{models_port}");

        // 第一次：拉取并落缓存（命中 1）。
        let first = load_catalog(&catalog_paths, &transport, "release").unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(first.entries.len(), 1);
        // 第二次（窗口内）：不触网，直接命中缓存。
        let second = load_catalog(&catalog_paths, &transport, "release").unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 1, "窗口内不应再次触网");
        assert_eq!(second, first);

        let mut legacy = first;
        legacy.capability_revision = CAPABILITY_REVISION - 1;
        std::fs::write(
            catalog_cache_path(&catalog_paths, "mock-sub-1"),
            serde_json::to_vec(&legacy).unwrap(),
        )
        .unwrap();
        let upgraded = load_catalog(&catalog_paths, &transport, "release").unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 2, "旧能力版本不能命中新鲜窗口");
        assert_eq!(upgraded.capability_revision, CAPABILITY_REVISION);
    }
}
