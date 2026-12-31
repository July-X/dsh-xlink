//! 接力面板的模型 / 思考档位目录来源。
//!
//! 运行中的内核在握手时会上报 `llm.listModels` 的真实目录；工作台未运行或某个
//! 路由暂时取不到目录时，这里直接从**已安装内核自带的 pi-ai provider data**、
//! Shell 的 OpenAI 目录缓存与 OpenDesign 路由声明生成离线目录，面板因此始终是
//! 下拉选择，不需要手输模型 ID。运行时目录非空时优先生效（包含用户的 profile
//! 覆盖与常用模型过滤）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::broker::{RelayCatalogEffort, RelayCatalogModel};

const PI_AI_ROUTES: [&str; 2] = ["opencode-go", "minimax-cn"];
const THINKING_LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

fn capitalize(level: &str) -> String {
    let mut chars = level.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn efforts_for_model(model: &Value) -> (Vec<RelayCatalogEffort>, Option<String>) {
    if model.get("reasoning").and_then(Value::as_bool) != Some(true) {
        return (Vec::new(), None);
    }
    let map = model.get("thinkingLevelMap").and_then(Value::as_object);
    let mut efforts = Vec::new();
    for level in THINKING_LEVELS {
        // 与内核 getSupportedThinkingLevels 同一判据：显式 null 不支持，xhigh/max
        // 只有映射里真的写了才支持；其余未声明的档位沿用 pi-ai 的默认能力。
        let supported = match map.and_then(|table| table.get(level)) {
            Some(Value::Null) => false,
            Some(_) => true,
            None => !matches!(level, "xhigh" | "max"),
        };
        if supported {
            efforts.push(RelayCatalogEffort {
                id: level.to_string(),
                name: capitalize(level),
            });
        }
    }
    let default_effort = efforts
        .iter()
        .any(|effort| effort.id == "off")
        .then(|| "off".to_string());
    (efforts, default_effort)
}

fn parse_pi_ai_catalog_body(body: &str) -> Option<Vec<RelayCatalogModel>> {
    let value: Value = serde_json::from_str(body).ok()?;
    let protocols = value.as_object()?;
    let mut seen = std::collections::HashSet::new();
    let mut models = Vec::new();
    for group in protocols.values() {
        let Some(entries) = group.as_object() else {
            continue;
        };
        for model in entries.values() {
            if model.get("type").and_then(Value::as_str) != Some("chat") {
                continue;
            }
            let Some(id) = model
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
            else {
                continue;
            };
            if !seen.insert(id.to_string()) {
                continue;
            }
            let name = model
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .unwrap_or(id)
                .to_string();
            let (efforts, default_effort) = efforts_for_model(model);
            models.push(RelayCatalogModel {
                id: id.to_string(),
                name,
                efforts,
                default_effort,
            });
        }
    }
    (!models.is_empty()).then_some(models)
}

fn read_pi_ai_catalog(path: &Path) -> Option<Vec<RelayCatalogModel>> {
    parse_pi_ai_catalog_body(&std::fs::read_to_string(path).ok()?)
}

fn current_kernel_root() -> Option<PathBuf> {
    let registry = crate::shell::instance::load_registry().ok();
    let id = crate::shell::instance::current_instance_id();
    let record = registry.as_ref().and_then(|registry| registry.get(&id));
    let family = record
        .map(|record| record.kernel_family.as_str())
        .unwrap_or("dsh");
    let data_dir = crate::kernel::lifecycle::data_dir(family);
    let version = record
        .and_then(|record| record.kernel_version.clone())
        .or_else(|| crate::kernel::lifecycle::read_active(&data_dir))
        .or_else(|| {
            crate::kernel::lifecycle::list_installed(&data_dir)
                .first()
                .map(|installed| installed.version.clone())
        })?;
    let root = crate::kernel::lifecycle::kernel_dir(&data_dir, &version);
    root.is_dir().then_some(root)
}

fn offline_catalogs(chatgpt_sub: Option<&str>) -> HashMap<String, Vec<RelayCatalogModel>> {
    let mut catalogs = HashMap::new();
    if let Some(root) = current_kernel_root() {
        let data_dir = root.join("node_modules/@earendil-works/pi-ai/dist/providers/data");
        for route in PI_AI_ROUTES {
            let path = data_dir.join(format!("{route}.json"));
            if let Some(models) = read_pi_ai_catalog(&path) {
                catalogs.insert(route.to_string(), models);
            }
        }
    }
    let paths = crate::openai::flow::shell_flow_paths();
    let openai_entries = crate::openai::catalog::offline_model_entries(&paths, chatgpt_sub);
    if !openai_entries.is_empty() {
        let models = openai_entries
            .into_iter()
            .map(|entry| RelayCatalogModel {
                id: entry.id,
                name: entry.name,
                efforts: entry
                    .efforts
                    .unwrap_or_default()
                    .into_iter()
                    .map(|effort| RelayCatalogEffort {
                        name: capitalize(&effort),
                        id: effort,
                    })
                    .collect(),
                default_effort: None,
            })
            .collect();
        catalogs.insert("xlink-openai-chatgpt".to_string(), models);
    }
    let opendesign = crate::kernel::opendesign_wiring::relay_catalog_models();
    if !opendesign.is_empty() {
        catalogs.insert("xlink-opendesign".to_string(), opendesign);
    }
    catalogs
}

fn merge_catalogs(
    mut base: HashMap<String, Vec<RelayCatalogModel>>,
    runtime: HashMap<String, Vec<RelayCatalogModel>>,
) -> HashMap<String, Vec<RelayCatalogModel>> {
    for (route, models) in runtime {
        if !models.is_empty() {
            base.insert(route, models);
        }
    }
    base
}

/// 面板看到的目录：运行时握手目录优先，缺失/空目录用离线内核目录补齐。
pub(crate) fn merged_catalogs(
    runtime: HashMap<String, Vec<RelayCatalogModel>>,
    chatgpt_sub: Option<&str>,
) -> HashMap<String, Vec<RelayCatalogModel>> {
    merge_catalogs(offline_catalogs(chatgpt_sub), runtime)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
        "anthropic-messages": {
            "chat:a": {"id":"a","name":"Model A","type":"chat","reasoning":true},
            "chat:b": {"id":"b","name":"Model B","type":"chat","reasoning":true,"thinkingLevelMap":{"off":null,"low":"low","high":"high","xhigh":"xhigh","max":null}},
            "chat:plain": {"id":"plain","name":"Plain","type":"chat","reasoning":false},
            "embed:x": {"id":"embed","type":"embedding"}
        },
        "openai-completions": {
            "chat:a": {"id":"a","name":"Duplicate","type":"chat","reasoning":true}
        }
    }"#;

    #[test]
    fn pi_ai_catalog_replicates_kernel_effort_rules() {
        let models = parse_pi_ai_catalog_body(SAMPLE).unwrap();
        assert_eq!(models.len(), 3);
        let a = models.iter().find(|model| model.id == "a").unwrap();
        assert_eq!(a.name, "Model A");
        let a_ids: Vec<_> = a.efforts.iter().map(|effort| effort.id.as_str()).collect();
        assert_eq!(a_ids, ["off", "minimal", "low", "medium", "high"]);
        assert_eq!(a.default_effort.as_deref(), Some("off"));
        let b = models.iter().find(|model| model.id == "b").unwrap();
        let b_ids: Vec<_> = b.efforts.iter().map(|effort| effort.id.as_str()).collect();
        assert_eq!(b_ids, ["minimal", "low", "medium", "high", "xhigh"]);
        assert_eq!(b.default_effort, None);
        let plain = models.iter().find(|model| model.id == "plain").unwrap();
        assert!(plain.efforts.is_empty());
        assert!(parse_pi_ai_catalog_body("not json").is_none());
        assert!(parse_pi_ai_catalog_body("{}").is_none());
    }

    #[test]
    fn runtime_catalogs_override_offline_only_when_non_empty() {
        let model = |id: &str| RelayCatalogModel {
            id: id.to_string(),
            name: id.to_string(),
            efforts: Vec::new(),
            default_effort: None,
        };
        let base = HashMap::from([
            ("opencode-go".to_string(), vec![model("offline")]),
            ("minimax-cn".to_string(), vec![model("keep")]),
        ]);
        let runtime = HashMap::from([
            ("opencode-go".to_string(), vec![model("runtime")]),
            ("minimax-cn".to_string(), Vec::new()),
        ]);
        let merged = merge_catalogs(base, runtime);
        assert_eq!(merged["opencode-go"][0].id, "runtime");
        assert_eq!(merged["minimax-cn"][0].id, "keep");
    }
}
