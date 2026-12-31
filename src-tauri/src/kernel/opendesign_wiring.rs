//! OpenDesign 的 pi-ai 自定义 provider 接线：把 `xlink-opendesign` 模型路由写进实例
//! profile 的 `cordis.patch.yml`。内核 0.4.1-alpha.1 没有 OpenDesign 内置路由；
//! `@deepseek-ai/dsh-llm-pi-ai/provider` 是内核自带的声明式入口，因此不需要改内核。
//! 行写在 profile patch 而不是 home patch：home patch 优先级更高，且 DSH 的配置编辑
//! 器不允许编辑/移除 home patch 新增的行，写在那里用户就无法在模型设置里删模型。
//!
//! 模型清单是 2026-12-31 从 `amr-api.open-design.ai/api/v1/public/model-prices` 取的
//! 静态快照（上下文/输出上限走 pi-ai 默认 1M/128k）。每模型声明 `reasoningEfforts`，
//! 让内核 `resolveModelInfo` 给出可下拉的思考档位；离线接力目录也从同一份定义生成。
//! shortcut: 模型清单是静态快照，OpenDesign 上新模型时需更新本表；或在后续版本改为
//! 读取 `/v1/models` 失败回退。

use std::path::Path;

use crate::account_switch::broker::{RelayCatalogEffort, RelayCatalogModel};
use crate::kernel::patch_file::{append_row, looks_like_patch_list};

pub(crate) const OPENDESIGN_ROUTE: &str = "xlink-opendesign";
pub(crate) const OPENDESIGN_ROW_ID: &str = "xlink-opendesign-provider";
pub(crate) const OPENDESIGN_API_KEY_ENV: &str = "OPENDESIGN_API_KEY";
pub(crate) const OPENDESIGN_MODEL_BASE_URL: &str = "https://amr-link.open-design.ai/v1";

const MODEL_IDS: [&str; 64] = [
    "claude-fable-5",
    "claude-fable-5.1",
    "claude-fable-5.2",
    "claude-haiku-5.5",
    "claude-opus-4.8",
    "claude-opus-5",
    "claude-opus-5.5",
    "claude-opus-5.6",
    "claude-sonnet-5",
    "claude-sonnet-5.5",
    "claude-sonnet-5.6",
    "deepseek-v4.1-flash",
    "deepseek-v4.1-flash-1214",
    "deepseek-v4.1-flash-eco",
    "deepseek-v4.1-flash-eco-1214",
    "deepseek-v4-flash",
    "deepseek-v4-flash-vision-exp",
    "deepseek-v4-pro",
    "gemini-3.7-flash",
    "gemini-3.8-flash",
    "gemini-4-argon",
    "gemini-4-carbon",
    "gemini-4-hydrogen",
    "gemini-4-neon",
    "glm-5.2",
    "glm-5.3-flash",
    "glm-5.3-flashx",
    "glm-5.4",
    "gpt-5.6-luna",
    "gpt-5.6-sol",
    "gpt-5.6-terra",
    "gpt-6.1-sol",
    "gpt-6.1-terra",
    "gpt-6.2-astra",
    "gpt-6.2-sol",
    "gpt-6.3-astra",
    "gpt-6-astra",
    "gpt-6-luna",
    "gpt-6-sol",
    "grok-4.5",
    "grok-4.6",
    "grok-4.7",
    "hy4",
    "hy4.1-flash",
    "hy4-flash",
    "kimi-k2.7-code",
    "kimi-k3",
    "kimi-k3.1-pro",
    "kimi-k3.2-flash",
    "kimi-k3.2-flash-eco",
    "mimo-v2.6-flash",
    "mimo-v2.6-pro",
    "minimax-m3.1-flash",
    "minimax-m4",
    "muse-ember-1.0",
    "muse-ember-1.1",
    "muse-spark-1.3",
    "muse-wonder",
    "qwen3.7-max",
    "qwen4-max",
    "seed-2.1-lite",
    "seed-2.1-pro",
    "seed-2.1-turbo",
    "seed-2.2-turbo",
];

const EFFORT_FULL: [(&str, &str); 7] = [
    ("off", "none"),
    ("minimal", "minimal"),
    ("low", "low"),
    ("medium", "medium"),
    ("high", "high"),
    ("xhigh", "xhigh"),
    ("max", "max"),
];
const EFFORT_NO_OFF: [(&str, &str); 6] = [
    ("minimal", "minimal"),
    ("low", "low"),
    ("medium", "medium"),
    ("high", "high"),
    ("xhigh", "xhigh"),
    ("max", "max"),
];
const EFFORT_GLM: [(&str, &str); 3] = [("low", "low"), ("high", "high"), ("max", "max")];

fn effort_levels(id: &str) -> &'static [(&'static str, &'static str)] {
    let lower = id.to_ascii_lowercase();
    if lower.starts_with("glm-") {
        &EFFORT_GLM
    } else if lower == "minimax-m3.1-flash" {
        &EFFORT_NO_OFF
    } else {
        &EFFORT_FULL
    }
}

fn capitalize(level: &str) -> String {
    let mut chars = level.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn wiring_header() -> String {
    format!(
        "- insert:\n    - id: {OPENDESIGN_ROW_ID}\n      name: '@deepseek-ai/dsh-llm-pi-ai/provider'\n      config:\n        provider: {OPENDESIGN_ROUTE}\n        displayName: OpenDesign\n        apiKeyEnv: {OPENDESIGN_API_KEY_ENV}\n        api: openai-completions\n        baseURL: {OPENDESIGN_MODEL_BASE_URL}\n        models:\n"
    )
}

fn opendesign_wiring_block() -> String {
    let mut block = wiring_header();
    for id in MODEL_IDS {
        block.push_str("          - id: ");
        block.push_str(id);
        block.push_str("\n            reasoningEfforts:\n");
        for (level, wire) in effort_levels(id) {
            block.push_str("              \"");
            block.push_str(level);
            block.push_str("\": \"");
            block.push_str(wire);
            block.push_str("\"\n");
        }
    }
    block
}

/// 上一版壳写进 home patch 的受管行（无 reasoningEfforts），用于升级/迁移时原子替换或摘除。
fn legacy_wiring_block() -> String {
    let mut block = wiring_header();
    for id in MODEL_IDS {
        block.push_str("          - id: ");
        block.push_str(id);
        block.push('\n');
    }
    block
}

/// 离线接力目录：与 provider 行共用同一份模型与档位定义。
pub(crate) fn relay_catalog_models() -> Vec<RelayCatalogModel> {
    MODEL_IDS
        .iter()
        .map(|id| {
            let levels = effort_levels(id);
            let efforts = levels
                .iter()
                .map(|(level, _)| RelayCatalogEffort {
                    id: (*level).to_string(),
                    name: capitalize(level),
                })
                .collect();
            let default_effort = levels
                .iter()
                .any(|(level, _)| *level == "off")
                .then(|| "off".to_string());
            RelayCatalogModel {
                id: (*id).to_string(),
                name: (*id).to_string(),
                efforts,
                default_effort,
            }
        })
        .collect()
}

/// 已安装内核是否带 `@deepseek-ai/dsh-llm-pi-ai/provider` 声明式子路径。
/// 旧内核没有该入口时不能写这条 loader 行，否则内核加载插件会失败。
pub(crate) fn kernel_supports_provider_row(kernel_root: &Path) -> bool {
    let package = kernel_root.join("node_modules/@deepseek-ai/dsh-llm-pi-ai/package.json");
    std::fs::read_to_string(package)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .is_some_and(|json| {
            json.get("exports")
                .and_then(|exports| exports.get("./provider"))
                .is_some()
        })
}

/// 返回补上 OpenDesign provider 行之后的 patch 文本；已经就位时原样返回。
/// 只追加壳自己 id 的行；顶层不是 patch 列表时不碰，避免让内核启动失败。
pub(crate) fn ensure_opendesign_wiring(existing: &str) -> Result<String, String> {
    let block = opendesign_wiring_block();
    if existing.contains(OPENDESIGN_ROW_ID) {
        if existing.contains(&block) {
            return Ok(existing.to_string());
        }
        // 只升级上一版壳生成的受管行；用户改过的行保持原样。
        let legacy = legacy_wiring_block();
        if existing.contains(&legacy) {
            return Ok(existing.replacen(&legacy, &block, 1));
        }
        return Ok(existing.to_string());
    }
    if !looks_like_patch_list(existing) {
        return Err("cordis.patch.yml 顶层不是 patch 列表，不追加 OpenDesign 路由".into());
    }
    Ok(append_row(existing, &block))
}

/// 把旧版壳写进 home patch 的受管行迁出：只摘壳自己生成的完整块（当前版或旧版），
/// 用户改过的行与认不出的结构保持原样。
pub(crate) fn remove_home_wiring(existing: &str) -> Option<String> {
    for block in [opendesign_wiring_block(), legacy_wiring_block()] {
        let Some(position) = existing.find(&block) else {
            continue;
        };
        let before = existing[..position].trim_end_matches(['\n', '\r']);
        let after = existing[position + block.len()..].trim_start_matches(['\n', '\r']);
        let mut next = String::with_capacity(existing.len());
        next.push_str(before);
        if !before.is_empty() && !after.is_empty() {
            next.push('\n');
        }
        next.push_str(after);
        if existing.ends_with('\n') && !next.is_empty() && !next.ends_with('\n') {
            next.push('\n');
        }
        return serde_yaml::from_str::<serde_yaml::Value>(&next)
            .ok()
            .map(|_| next);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wiring_is_idempotent_and_contains_route_config() {
        let first = ensure_opendesign_wiring("# head\n").unwrap();
        assert!(first.contains(OPENDESIGN_ROW_ID));
        assert!(first.contains("provider: xlink-opendesign"));
        assert!(first.contains("apiKeyEnv: OPENDESIGN_API_KEY"));
        assert!(first.contains("baseURL: https://amr-link.open-design.ai/v1"));
        assert!(first.contains("          - id: gpt-6-luna"));
        assert_eq!(ensure_opendesign_wiring(&first).unwrap(), first);
        let parsed: serde_yaml::Value = serde_yaml::from_str(&first).unwrap();
        assert!(parsed.as_sequence().is_some());
    }

    #[test]
    fn provider_row_support_requires_installed_subpath() {
        let dir = std::env::temp_dir().join(format!("xlink-od-route-{}", std::process::id()));
        let pkg = dir.join("node_modules/@deepseek-ai/dsh-llm-pi-ai/package.json");
        std::fs::create_dir_all(pkg.parent().unwrap()).unwrap();
        assert!(!kernel_supports_provider_row(&dir));
        std::fs::write(
            &pkg,
            r#"{"exports":{"./provider":"./lib/provider-row.js"}}"#,
        )
        .unwrap();
        assert!(kernel_supports_provider_row(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn opendesign_catalog_matches_wiring_efforts() {
        let models = relay_catalog_models();
        assert_eq!(models.len(), MODEL_IDS.len());
        let full = models
            .iter()
            .find(|model| model.id == "deepseek-v4.1-flash")
            .unwrap();
        let full_ids: Vec<_> = full
            .efforts
            .iter()
            .map(|effort| effort.id.as_str())
            .collect();
        assert_eq!(
            full_ids,
            ["off", "minimal", "low", "medium", "high", "xhigh", "max"]
        );
        assert_eq!(full.default_effort.as_deref(), Some("off"));
        let glm = models
            .iter()
            .find(|model| model.id == "glm-5.3-flash")
            .unwrap();
        let glm_ids: Vec<_> = glm
            .efforts
            .iter()
            .map(|effort| effort.id.as_str())
            .collect();
        assert_eq!(glm_ids, ["low", "high", "max"]);
        assert_eq!(glm.default_effort, None);
        let minimax = models
            .iter()
            .find(|model| model.id == "minimax-m3.1-flash")
            .unwrap();
        assert!(!minimax.efforts.iter().any(|effort| effort.id == "off"));
        assert!(minimax.efforts.iter().any(|effort| effort.id == "max"));
    }

    #[test]
    fn legacy_wiring_row_is_upgraded_with_efforts_but_customized_row_is_kept() {
        let legacy = format!("# head\n{}", legacy_wiring_block());
        let upgraded = ensure_opendesign_wiring(&legacy).unwrap();
        assert!(upgraded.contains("reasoningEfforts:"));
        assert!(upgraded.contains("\"off\": \"none\""));
        assert!(upgraded.contains("          - id: seed-2.2-turbo\n            reasoningEfforts:"));
        assert_eq!(ensure_opendesign_wiring(&upgraded).unwrap(), upgraded);
        let customized = legacy.replace("displayName: OpenDesign", "displayName: Custom OD");
        assert_eq!(ensure_opendesign_wiring(&customized).unwrap(), customized);
    }

    #[test]
    fn wiring_refuses_non_list_files_and_keeps_foreign_rows() {
        assert!(ensure_opendesign_wiring("schema_version: 1\n").is_err());
        let user = "- id: user-plugin\n  name: custom\n";
        let next = ensure_opendesign_wiring(user).unwrap();
        assert!(next.starts_with(user));
        assert!(next.contains(OPENDESIGN_ROW_ID));
        assert_eq!(ensure_opendesign_wiring(&next).unwrap(), next);
    }

    #[test]
    fn home_wiring_removal_takes_generated_rows_and_keeps_customized_rows() {
        let header = "# dsh-xlink managed cordis patch\n";
        let skill = "- insert:\n    - id: xlink-skill-filesystem\n      name: '@deepseek-ai/dsh-skill-filesystem'\n";
        let wired = format!("{header}{skill}\n{}", opendesign_wiring_block());
        let stripped = remove_home_wiring(&wired).expect("当前版受管行应被迁出");
        assert_eq!(stripped, format!("{header}{skill}"));
        let legacy = format!("{header}{skill}\n{}", legacy_wiring_block());
        assert_eq!(
            remove_home_wiring(&legacy).expect("旧版受管行应被迁出"),
            format!("{header}{skill}")
        );
        let customized = wired.replace("displayName: OpenDesign", "displayName: Custom OD");
        assert!(remove_home_wiring(&customized).is_none());
        assert!(remove_home_wiring(&format!("{header}{skill}")).is_none());
    }
}
