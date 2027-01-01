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

/// 只认 insert 直接子项的 id。注释、嵌套模型或其他插件的同名字段不代表路由已经就位。
fn provider_row(text: &str) -> Result<Option<serde_yaml::Value>, String> {
    if !text.contains(OPENDESIGN_ROW_ID) {
        return Ok(None);
    }
    let patches: serde_yaml::Value =
        serde_yaml::from_str(text).map_err(|_| "无法解析 OpenDesign 路由配置".to_string())?;
    let Some(items) = patches.as_sequence() else {
        if patches.is_null() {
            return Ok(None);
        }
        return Err("OpenDesign 路由配置顶层不是列表".into());
    };
    Ok(items
        .iter()
        .filter_map(|item| item["insert"].as_sequence())
        .flatten()
        .find(|row| row["id"] == OPENDESIGN_ROW_ID)
        .cloned())
}

/// 已有 profile 设置优先；首次迁移保留 home 里用户编辑过的模型和其他配置。
pub(crate) fn ensure_opendesign_wiring(existing: &str, home: &str) -> Result<String, String> {
    if provider_row(existing)?.is_some() {
        // 只升级上一版壳生成的受管行；用户改过的行保持原样。
        let legacy = legacy_wiring_block();
        if existing.contains(&legacy) {
            return Ok(existing.replacen(&legacy, &opendesign_wiring_block(), 1));
        }
        return Ok(existing.to_string());
    }
    if !looks_like_patch_list(existing) {
        return Err("cordis.patch.yml 顶层不是 patch 列表，不追加 OpenDesign 路由".into());
    }
    let block = opendesign_wiring_block();
    if let Some(row) = provider_row(home)? {
        if provider_row(&legacy_wiring_block())?.as_ref() != Some(&row)
            && provider_row(&block)?.as_ref() != Some(&row)
        {
            let block =
                serde_yaml::to_string(&[std::collections::BTreeMap::from([("insert", [row])])])
                    .map_err(|_| "无法迁移自定义 OpenDesign 路由".to_string())?;
            return Ok(append_row(existing, &block));
        }
    }
    Ok(append_row(existing, &block))
}

fn line_has_row_id(line: &str) -> bool {
    let trimmed = line.trim();
    let trimmed = trimmed.strip_prefix("- ").unwrap_or(trimmed).trim_start();
    let Some(rest) = trimmed.strip_prefix("id:") else {
        return false;
    };
    let value = rest.split('#').next().unwrap_or(rest).trim();
    value.trim_matches(['\'', '"']) == OPENDESIGN_ROW_ID
}

fn is_list_item(line: &str) -> bool {
    let trimmed = line
        .trim_start_matches([' ', '\t'])
        .trim_end_matches(['\r', '\n']);
    trimmed == "-" || trimmed.starts_with("- ") || trimmed.starts_with("-\t")
}

fn indent_width(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

fn trim_trailing_separators(lines: &[&str], start: usize, end: usize) -> usize {
    let mut trimmed = end;
    while trimmed > start + 1 {
        let line = lines[trimmed - 1].trim();
        if line.is_empty() || line.starts_with('#') {
            trimmed -= 1;
        } else {
            break;
        }
    }
    trimmed
}

/// 摘掉 home patch 里按行 id 认出的 OpenDesign 插入行（兼容 CRLF、用户改过字段与重复残留），
/// 保留其他 patch 项；删空时返回顶层空列表，不能让内核读到只有注释/空串。
pub(crate) fn remove_home_wiring(existing: &str) -> Option<String> {
    let lines: Vec<&str> = existing.split_inclusive('\n').collect();
    let mut items: Vec<(usize, usize)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let bare = line.trim_end_matches(['\r', '\n']);
        if bare.starts_with("- ") || bare == "-" || bare.starts_with("-\t") {
            if let Some(last) = items.last_mut() {
                last.1 = index;
            }
            items.push((index, lines.len()));
        }
    }
    let mut removals: Vec<(usize, usize)> = Vec::new();
    for (start, end) in items {
        if lines[start].trim_start().starts_with("- insert:") {
            let child_indent = (start + 1..end)
                .filter(|&index| is_list_item(lines[index]))
                .map(|index| indent_width(lines[index]))
                .filter(|&indent| indent > 0)
                .min();
            let Some(child_indent) = child_indent else {
                continue;
            };
            let row_starts: Vec<usize> = (start + 1..end)
                .filter(|&index| {
                    is_list_item(lines[index]) && indent_width(lines[index]) == child_indent
                })
                .collect();
            let mut rows: Vec<(usize, usize)> = Vec::new();
            for (position, &row_start) in row_starts.iter().enumerate() {
                let row_end = row_starts.get(position + 1).copied().unwrap_or(end);
                if lines[row_start..row_end].iter().any(|line| {
                    (indent_width(line) == child_indent || indent_width(line) == child_indent + 2)
                        && line_has_row_id(line)
                }) {
                    rows.push((
                        row_start,
                        trim_trailing_separators(&lines, row_start, row_end),
                    ));
                }
            }
            if !rows.is_empty() && rows.len() == row_starts.len() {
                removals.push((start, trim_trailing_separators(&lines, start, end)));
            } else {
                removals.extend(rows);
            }
        }
    }
    if removals.is_empty() {
        return None;
    }
    removals.sort_unstable();
    let mut next = String::with_capacity(existing.len());
    let mut cursor = 0usize;
    for (start, end) in removals {
        if start > cursor {
            for line in &lines[cursor..start] {
                next.push_str(line);
            }
        }
        cursor = cursor.max(end);
    }
    for line in &lines[cursor..] {
        next.push_str(line);
    }
    let meaningful = next
        .lines()
        .any(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'));
    if !meaningful {
        return Some("[]\n".into());
    }
    match serde_yaml::from_str::<serde_yaml::Value>(&next) {
        Ok(serde_yaml::Value::Sequence(_)) => Some(next),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wiring_is_idempotent_and_contains_route_config() {
        let first = ensure_opendesign_wiring("# head\n", "").unwrap();
        assert!(first.contains(OPENDESIGN_ROW_ID));
        assert!(first.contains("provider: xlink-opendesign"));
        assert!(first.contains("apiKeyEnv: OPENDESIGN_API_KEY"));
        assert!(first.contains("baseURL: https://amr-link.open-design.ai/v1"));
        assert!(first.contains("          - id: gpt-6-luna"));
        assert_eq!(ensure_opendesign_wiring(&first, "").unwrap(), first);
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
        let upgraded = ensure_opendesign_wiring(&legacy, "").unwrap();
        assert!(upgraded.contains("reasoningEfforts:"));
        assert!(upgraded.contains("\"off\": \"none\""));
        assert!(upgraded.contains("          - id: seed-2.2-turbo\n            reasoningEfforts:"));
        assert_eq!(ensure_opendesign_wiring(&upgraded, "").unwrap(), upgraded);
        let customized = legacy.replace("displayName: OpenDesign", "displayName: Custom OD");
        assert_eq!(
            ensure_opendesign_wiring(&customized, "").unwrap(),
            customized
        );
    }

    #[test]
    fn wiring_refuses_non_list_files_and_keeps_foreign_rows() {
        assert!(ensure_opendesign_wiring("schema_version: 1\n", "").is_err());
        let user = "- id: user-plugin\n  name: custom\n";
        let next = ensure_opendesign_wiring(user, "").unwrap();
        assert!(next.starts_with(user));
        assert!(next.contains(OPENDESIGN_ROW_ID));
        assert_eq!(ensure_opendesign_wiring(&next, "").unwrap(), next);
    }

    #[test]
    fn opendesign_migration_preserves_profile_edits_and_ignores_unrelated_ids() {
        let home = opendesign_wiring_block().replace("OpenDesign", "旧配置");
        let profile = home.replace("旧配置", "实例配置");
        assert_eq!(ensure_opendesign_wiring(&profile, &home).unwrap(), profile);
        let unrelated = format!(
            "# {OPENDESIGN_ROW_ID}\n- insert:\n    - id: other\n      config:\n        models:\n          - id: {OPENDESIGN_ROW_ID}\n"
        );
        assert!(remove_home_wiring(&unrelated).is_none());
        let migrated = ensure_opendesign_wiring(&unrelated, &home).unwrap();
        assert!(migrated.starts_with(&unrelated));
        assert!(migrated.contains("旧配置"));
        let legacy = legacy_wiring_block().replace('\n', "\r\n");
        assert_eq!(
            ensure_opendesign_wiring("[]\n", &legacy).unwrap(),
            opendesign_wiring_block()
        );
        assert!(
            ensure_opendesign_wiring(&format!("- insert: [\n# {OPENDESIGN_ROW_ID}"), &home)
                .is_err()
        );
    }

    #[test]
    fn home_wiring_removal_is_id_by_id_and_handles_crlf_and_duplicates() {
        let header = "# dsh-xlink managed cordis patch\n";
        let skill = "- insert:\n    - id: xlink-skill-filesystem\n      name: '@deepseek-ai/dsh-skill-filesystem'\n";
        let wired = format!("{header}{skill}\n{}", opendesign_wiring_block());
        let stripped = remove_home_wiring(&wired).expect("应迁出");
        assert_eq!(
            stripped.trim_end_matches('\n'),
            format!("{header}{skill}").trim_end_matches('\n')
        );
        let legacy = format!("{header}{skill}\n{}", legacy_wiring_block());
        let stripped = remove_home_wiring(&legacy).expect("旧版受管行应被迁出");
        assert_eq!(
            stripped.trim_end_matches('\n'),
            format!("{header}{skill}").trim_end_matches('\n')
        );
        assert!(remove_home_wiring(&format!("{header}{skill}")).is_none());

        // 只剩注释头和 OpenDesign 行：删完必须是顶层空数组，不能留下纯注释。
        let only = format!("{header}{}", opendesign_wiring_block());
        let emptied = remove_home_wiring(&only).expect("只剩行时应迁出");
        assert_eq!(emptied, "[]\n");
        assert!(serde_yaml::from_str::<serde_yaml::Value>(&emptied)
            .unwrap()
            .is_sequence());

        // CRLF + 用户改过的字段也按 id 删掉；其他行与换行风格保留。
        let customized = wired
            .replace('\n', "\r\n")
            .replace("displayName: OpenDesign", "displayName: Custom OD");
        let cleaned = remove_home_wiring(&customized).expect("CRLF + 改字段应迁出");
        assert!(!cleaned.contains(OPENDESIGN_ROW_ID));
        assert!(cleaned.contains("xlink-skill-filesystem"));
        assert!(cleaned.contains("\r\n"));
        assert!(serde_yaml::from_str::<serde_yaml::Value>(&cleaned)
            .unwrap()
            .is_sequence());

        // 重复残留全部删干净，别的 insert 项保留。
        let other = "- insert:\n    - id: xlink-other\n      name: '@deepseek-ai/other'\n";
        let duplicated = format!(
            "{header}{skill}\n{}\n{other}\n{}",
            opendesign_wiring_block(),
            legacy_wiring_block()
        );
        let cleaned = remove_home_wiring(&duplicated).expect("重复块应全删");
        assert!(!cleaned.contains(OPENDESIGN_ROW_ID));
        assert!(cleaned.contains("xlink-skill-filesystem"));
        assert!(cleaned.contains("xlink-other"));
        assert!(serde_yaml::from_str::<serde_yaml::Value>(&cleaned)
            .unwrap()
            .is_sequence());

        // 同一个 insert 块内的其他行不能被连坐。
        let rows = opendesign_wiring_block();
        let rows = rows.strip_prefix("- insert:\n").unwrap();
        let mixed = format!(
            "{header}- insert:\n    - id: xlink-other\n      name: '@deepseek-ai/other'\n{rows}"
        );
        let cleaned = remove_home_wiring(&mixed).expect("同行其他行应保留");
        assert!(!cleaned.contains(OPENDESIGN_ROW_ID));
        assert!(cleaned.contains("xlink-other"));
        assert!(serde_yaml::from_str::<serde_yaml::Value>(&cleaned)
            .unwrap()
            .is_sequence());
    }
}
