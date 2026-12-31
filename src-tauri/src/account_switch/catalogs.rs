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

fn pi_ai_data_dir(kernel_root: &Path) -> PathBuf {
    kernel_root.join("node_modules/@earendil-works/pi-ai/dist/providers/data")
}

/// 从当前实例数据目录里挑一个真正带了 pi-ai provider data 的已安装内核。
///
/// 顺序：active.txt（壳实际使用的内核）→ 注册表记录的 kernel_version → 已安装列表。
/// 注册表版本在实例升级/切换后可能滞后（本机 dev 实例就出现记录为 0.1.7-rc.1、
/// active.txt 为 0.4.0-rc.1 的情况），所以绝不能把注册表版本排在 active.txt 前面；
/// 每个候选都要求 pi-ai 数据目录存在，失效的旧版本会继续向后回退。
fn kernel_root_with_pi_ai(
    data_dir: &Path,
    active: Option<String>,
    recorded: Option<String>,
) -> Option<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    let mut preferred = Vec::new();
    if let Some(version) = active {
        preferred.push(version);
    }
    if let Some(version) = recorded {
        preferred.push(version);
    }
    for installed in crate::kernel::lifecycle::list_installed(data_dir) {
        preferred.push(installed.version);
    }
    for version in preferred {
        let version = version.trim();
        if version.is_empty() || !seen.insert(version.to_string()) {
            continue;
        }
        let root = crate::kernel::lifecycle::kernel_dir(data_dir, version);
        if pi_ai_data_dir(&root).is_dir() {
            return Some(root);
        }
    }
    None
}

fn current_kernel_root() -> Option<PathBuf> {
    let registry = crate::shell::instance::load_registry().ok();
    let id = crate::shell::instance::current_instance_id();
    let record = registry.as_ref().and_then(|registry| registry.get(&id));
    let family = record
        .map(|record| record.kernel_family.as_str())
        .unwrap_or("dsh");
    let data_dir = crate::kernel::lifecycle::data_dir(family);
    kernel_root_with_pi_ai(
        &data_dir,
        crate::kernel::lifecycle::read_active(&data_dir),
        record.and_then(|record| record.kernel_version.clone()),
    )
}

fn offline_catalogs(chatgpt_sub: Option<&str>) -> HashMap<String, Vec<RelayCatalogModel>> {
    let mut catalogs = HashMap::new();
    if let Some(root) = current_kernel_root() {
        let data_dir = pi_ai_data_dir(&root);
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
    fn kernel_root_prefers_active_and_falls_back_to_valid_installed() {
        let dir = crate::shell::paths::test_helpers::temp_dir("relay-catalog-root");
        let data = "node_modules/@earendil-works/pi-ai/dist/providers/data";
        let bin = "node_modules/@deepseek-ai/dsh/lib/bin.js";
        for version in ["active", "recorded", "installed"] {
            let root = crate::kernel::lifecycle::kernel_dir(&dir, version);
            std::fs::create_dir_all(root.join(data)).unwrap();
            std::fs::create_dir_all(root.join("node_modules/@deepseek-ai/dsh/lib")).unwrap();
            std::fs::write(root.join(bin), "").unwrap();
        }
        let active =
            kernel_root_with_pi_ai(&dir, Some("active".into()), Some("recorded".into())).unwrap();
        assert_eq!(
            active,
            crate::kernel::lifecycle::kernel_dir(&dir, "active"),
            "active.txt 必须优先于可能滞后的注册表版本"
        );
        let fallback =
            kernel_root_with_pi_ai(&dir, Some("missing".into()), Some("recorded".into())).unwrap();
        assert_eq!(
            fallback,
            crate::kernel::lifecycle::kernel_dir(&dir, "recorded")
        );
        std::fs::remove_dir_all(crate::kernel::lifecycle::kernel_dir(&dir, "active")).unwrap();
        std::fs::remove_dir_all(crate::kernel::lifecycle::kernel_dir(&dir, "recorded")).unwrap();
        let installed =
            kernel_root_with_pi_ai(&dir, Some("missing".into()), Some("missing".into())).unwrap();
        assert_eq!(
            installed,
            crate::kernel::lifecycle::kernel_dir(&dir, "installed")
        );
        let _ = std::fs::remove_dir_all(dir);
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
