//! Preflight for the Antigravity host and workbench plugin against an installed DSH tree.
use std::path::{Component, Path};

use semver::Version;
use serde_json::Value;

use crate::plugins::builtin::peers::{package_path, package_version};

const MIN_VERSION: &str = "0.2.3-alpha.3";

#[derive(Debug)]
pub(crate) enum IncompatibleKernel {
    MissingKernel,
    InvalidVersion,
    VersionTooOld(Version),
    MissingCapability(String),
}

impl IncompatibleKernel {
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::MissingKernel => "kernel_missing",
            Self::InvalidVersion => "invalid_version",
            Self::VersionTooOld(_) => "version_too_old",
            Self::MissingCapability(_) => "capability_missing",
        }
    }
}

impl std::fmt::Display for IncompatibleKernel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingKernel => f.write_str("当前 DSH 内核未安装或入口缺失"),
            Self::InvalidVersion => f.write_str("无法读取有效的 DSH 内核版本号"),
            Self::VersionTooOld(version) => {
                write!(f, "DSH 内核 {version} 低于最低版本 {MIN_VERSION}")
            }
            Self::MissingCapability(reason) => f.write_str(reason),
        }
    }
}

fn check_version(version: &str) -> Result<(), IncompatibleKernel> {
    let version = Version::parse(version).map_err(|_| IncompatibleKernel::InvalidVersion)?;
    let minimum = Version::parse(MIN_VERSION).expect("valid minimum DSH version");
    if version.cmp_precedence(&minimum).is_lt() {
        return Err(IncompatibleKernel::VersionTooOld(version));
    }
    Ok(())
}

fn entry_target<'a>(value: &'a Value, conditions: &[&str]) -> Option<&'a str> {
    match value {
        Value::String(target) => Some(target),
        Value::Object(entries) => conditions.iter().find_map(|key| {
            entries
                .get(*key)
                .and_then(|value| entry_target(value, conditions))
        }),
        Value::Array(entries) => entries
            .iter()
            .find_map(|value| entry_target(value, conditions)),
        _ => None,
    }
}

fn read_entry(kernel: &Path, package: &str, subpath: &str) -> Result<String, String> {
    let root = package_path(kernel, package);
    let manifest = std::fs::read(root.join("package.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .ok_or_else(|| format!("缺少或无法读取内核包 {package}"))?;
    let conditions: &[&str] = if subpath == "./client" {
        &["browser", "import", "default"]
    } else {
        &["node", "import", "default"]
    };
    let target = match manifest.get("exports") {
        Some(exports) if subpath == "." && exports.get(".").is_none() => {
            entry_target(exports, conditions)
        }
        Some(exports) => exports
            .get(subpath)
            .and_then(|entry| entry_target(entry, conditions)),
        None if subpath == "." => manifest["main"].as_str(),
        None => None,
    }
    .ok_or_else(|| format!("{package} 缺少入口导出 {subpath}"))?;
    let relative = Path::new(target.strip_prefix("./").unwrap_or(target));
    if !relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(format!("{package} 的入口导出 {subpath} 无效"));
    }
    std::fs::read_to_string(root.join(relative))
        .map_err(|_| format!("{package} 的入口导出 {subpath} 不可读取"))
}

fn has_export(source: &str, name: &str) -> bool {
    // DSH hosts use ESM; browser modules expose named exports inside the loader factory.
    source
        .match_indices(&format!("exports.{name}"))
        .any(|(offset, matched)| {
            source[offset + matched.len()..]
                .trim_start()
                .starts_with('=')
        })
        || source.split("export ").skip(1).any(|tail| {
            let tail = tail.trim_start();
            if let Some((list, _)) = tail.strip_prefix('{').and_then(|tail| tail.split_once('}')) {
                return list
                    .split(',')
                    .any(|item| item.split_whitespace().last() == Some(name));
            }
            let tail = tail.strip_prefix("async ").unwrap_or(tail);
            ["function ", "class ", "const ", "let ", "var "]
                .iter()
                .any(|kind| {
                    tail.strip_prefix(kind).is_some_and(|decl| {
                        decl.trim_start()
                            .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '$')
                            .next()
                            == Some(name)
                    })
                })
        })
}

pub(crate) fn probe(kernel: &Path) -> Result<(), IncompatibleKernel> {
    let version = package_version(kernel, "dsh").map_err(|_| IncompatibleKernel::InvalidVersion)?;
    check_version(&version)?;
    for (package, subpath, exports, markers) in CAPABILITIES {
        let source =
            read_entry(kernel, package, subpath).map_err(IncompatibleKernel::MissingCapability)?;
        for name in *exports {
            if !has_export(&source, name) {
                return Err(IncompatibleKernel::MissingCapability(format!(
                    "{package} 缺少导出 {name}"
                )));
            }
        }
        for marker in *markers {
            if !source.contains(marker) {
                return Err(IncompatibleKernel::MissingCapability(format!(
                    "{package} 缺少能力 {marker}"
                )));
            }
        }
    }
    Ok(())
}

// Inspect entry points selected by the manifests. Avoid running installed package code during
// preflight, including when the settings page just wants a compatibility status.
type Capability = (
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
);
const CAPABILITIES: &[Capability] = &[
    (
        "dsh-agent-preset-registry",
        ".",
        &[],
        // `defaultId` is the public getter the persona follow path reads. The
        // private `definitions` map is best-effort only: the host catches a
        // missing/changed shape and sends no role block instead of failing the
        // turn, so it is deliberately not a hard capability here.
        &["agentPresets", "defaultId", "presetForSession"],
    ),
    (
        "dsh-skill-filesystem",
        ".",
        &["apply"],
        &["registerProvider"],
    ),
    (
        "dsh-llm",
        ".",
        &["LlmAdapter", "LlmError"],
        &["registerAdapter"],
    ),
    ("dsh-session", ".", &["appendPluginRecord"], &[]),
    (
        "dsh-api-session-controller",
        ".",
        &[],
        &["sessionController", "resolveAgent"],
    ),
    ("dsh-api-session-controller", "./client", &[], &[]),
    (
        "dsh-client-ui-slots",
        "./client",
        &[],
        &["inject", "register", "entries", "subscribe"],
    ),
    (
        "dsh-client-ui-conversation",
        "./client",
        &[],
        &[
            "uiConversation",
            "conversation.input.left",
            "conversation.input.dock",
            "conversation.input.permission",
        ],
    ),
    (
        "dsh-client-ui-model-selection",
        "./client",
        &[],
        &[
            "modelDirectories",
            "conversation.input.model.options",
            "conversation.input.model.pane",
        ],
    ),
    (
        "dsh-client-ui-chat",
        "./client",
        &[],
        &["conversation.chat.node", "reasoning-delta", "useDisclosure"],
    ),
    (
        "dsh-client-ui-approval",
        "./client",
        &[],
        &["conversation.approval.card"],
    ),
    (
        "dsh-client-ui-permission-presets",
        "./client",
        &[],
        &["permissionCatalog"],
    ),
    (
        "dsh-client-ui-primitives",
        "./client",
        &[
            "Button",
            "DisclosureRow",
            "Menu",
            "RiskConfirmation",
            "IconChevronDownOutlineRegular",
            "IconCodeOutlineRegular",
            "PermissionIconFullAccessMedium",
            "PermissionIconFullAccessRegular",
            "PermissionIconReadOnlyMedium",
            "PermissionIconReadOnlyRegular",
            "PermissionIconWorkspaceWriteMedium",
            "PermissionIconWorkspaceWriteRegular",
            "PermissionIconAutoReviewMedium",
            "PermissionIconAutoReviewRegular",
        ],
        &[],
    ),
];

#[cfg(test)]
pub(crate) fn write_capability_fixture(kernel: &Path) {
    for (package, subpath, exports, markers) in CAPABILITIES {
        let root = package_path(kernel, package);
        std::fs::create_dir_all(&root).unwrap();
        let manifest_path = root.join("package.json");
        let mut manifest = std::fs::read(&manifest_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .unwrap_or_else(|| serde_json::json!({"version":"1.0.0"}));
        let entry = if *subpath == "." {
            "./host.js"
        } else {
            "./client.js"
        };
        manifest["exports"][subpath] = serde_json::json!({"default": entry});
        std::fs::write(manifest_path, manifest.to_string()).unwrap();
        let source = format!(
            "export {{ {} }};\n{}",
            exports.join(", "),
            markers.join("\n")
        );
        std::fs::write(root.join(entry), source).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_floor_uses_semver_precedence_including_newer_prereleases() {
        for (version, supported) in [
            ("0.2.2", false),
            ("0.2.3-alpha.2", false),
            ("0.2.3-alpha.3", true),
            ("0.2.3-alpha.3+windows", true),
            ("0.2.3-alpha.10", true),
            ("0.2.3-rc.1", true),
            ("0.2.3", true),
            ("0.2.4-alpha.1", true),
            ("1.0.0", true),
            ("nightly", false),
            ("0.2.3-alpha.03", false),
            ("", false),
        ] {
            assert_eq!(check_version(version).is_ok(), supported, "{version}");
        }
        assert_eq!(
            check_version("0.2.3-alpha.2").unwrap_err().code(),
            "version_too_old"
        );
        assert_eq!(
            check_version("nightly").unwrap_err().code(),
            "invalid_version"
        );
    }

    #[test]
    fn agent_preset_probe_requires_public_default_id_but_not_private_definitions() {
        let (_, _, _, markers) = CAPABILITIES
            .iter()
            .find(|(package, ..)| *package == "dsh-agent-preset-registry")
            .expect("agent preset registry capability");
        assert!(markers.contains(&"defaultId"));
        assert!(
            !markers.contains(&"definitions"),
            "definitions 是私有形状，host 已容错；不要把它升级成硬门禁"
        );
    }

    #[test]
    fn probes_public_exports_and_rejects_internal_names_as_exports() {
        assert!(has_export(
            "export { makeRecord as appendPluginRecord };",
            "appendPluginRecord"
        ));
        assert!(has_export(
            "export async function appendPluginRecord() {}",
            "appendPluginRecord"
        ));
        assert!(has_export(
            "exports.DisclosureRow = Widget",
            "DisclosureRow"
        ));
        assert!(!has_export(
            "function appendPluginRecord() {} export { appendPluginRecord as other };",
            "appendPluginRecord"
        ));
        assert!(!has_export(
            "export { appendPluginRecordV2 };",
            "appendPluginRecord"
        ));
        assert!(!has_export(
            "exports.DisclosureRowV2 = Widget",
            "DisclosureRow"
        ));
    }
}
