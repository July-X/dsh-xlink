//! User preferences outlive the generated Gemini plugin row and its kernel fingerprint.
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_yaml::{Mapping, Value};
use sha2::{Digest, Sha256};

use super::{builtins::ANTIGRAVITY_NATIVE, patch_path, read_patch, wiring};
use crate::kernel::profile_manifest::PATCH_MUTATION;
use crate::shell::{instance, paths, settings};

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PresetPreferences {
    role: String,
    recall_memory: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    goal_tool: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    workspace_read: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    workspace_search: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetView {
    #[serde(flatten)]
    preferences: PresetPreferences,
    apply_state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    warning: Option<String>,
}

impl PresetPreferences {
    fn fingerprint(&self) -> String {
        let mut digest = Sha256::new();
        let role = self.role.trim_matches(|ch: char| {
            // Match the DSH host's JavaScript String.trim() when comparing applied values.
            ch == '\u{feff}' || (ch.is_whitespace() && ch != '\u{85}')
        });
        digest.update(role.as_bytes());
        digest.update([
            self.recall_memory.into(),
            self.goal_tool.into(),
            self.workspace_read.into(),
            self.workspace_search.into(),
        ]);
        crate::shell::digest::hex(&digest.finalize())
    }
}

fn default_target() -> Result<(String, PathBuf, String), String> {
    let (family, id) = instance::resolve_default();
    let profile = settings::load_for_shell(settings::current_mode()).profile;
    paths::validate_id_component(&profile)
        .map_err(|error| format!("DSH profile 名称无效：{error}；请修正壳设置后重试"))?;
    Ok((
        super::bridge::scope_key(family, id),
        paths::instance_dsh_home(family, id),
        profile,
    ))
}

pub(crate) fn get_default() -> Result<PresetView, String> {
    let _guard = crate::lock(&PATCH_MUTATION);
    let (scope, home, profile) = default_target()?;
    let legacy = read_patch(&home, &profile)
        .and_then(|patch| legacy_row(&patch, &patch_path(&home, &profile)))
        .map(|row| from_legacy(&row));
    let saved = load(&home, &profile);
    let warning = [saved.as_ref().err(), legacy.as_ref().err()]
        .into_iter()
        .flatten()
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    let preferences = saved
        .ok()
        .flatten()
        .unwrap_or_else(|| legacy.unwrap_or_default());
    Ok(view(
        &scope,
        &profile,
        preferences,
        (!warning.is_empty()).then_some(warning),
    ))
}

pub(crate) fn save_default(mut preferences: PresetPreferences) -> Result<PresetView, String> {
    let _guard = crate::lock(&PATCH_MUTATION);
    let (scope, home, profile) = default_target()?;
    let patch = read_patch(&home, &profile)?;
    legacy_row(&patch, &patch_path(&home, &profile))?;
    load(&home, &profile)?;
    preferences.role = preferences.role.trim().to_owned();
    save(&home, &profile, &preferences)?;
    Ok(view(&scope, &profile, preferences, None))
}

fn view(
    scope: &str,
    profile: &str,
    preferences: PresetPreferences,
    warning: Option<String>,
) -> PresetView {
    let apply_state = match super::bridge::applied_preset(scope, profile) {
        Some(applied) if applied == preferences.fingerprint() => "applied",
        Some(_) => "pendingRestart",
        None => "awaitingWorkbench",
    };
    PresetView {
        preferences,
        apply_state,
        warning,
    }
}

fn preferences_path(home: &Path, profile: &str) -> PathBuf {
    patch_path(home, profile).with_file_name("xlink-gemini-preset.json")
}

fn load(home: &Path, profile: &str) -> Result<Option<PresetPreferences>, String> {
    let path = preferences_path(home, profile);
    let error = |reason: &dyn std::fmt::Display| {
        format!(
            "读取 Gemini 预设失败（{}）：{reason}；请检查文件后重试",
            path.display()
        )
    };
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|err| error(&err)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(error(&err)),
    }
}

fn save(home: &Path, profile: &str, preferences: &PresetPreferences) -> Result<(), String> {
    let path = preferences_path(home, profile);
    let bytes = format!(
        "{preferences_json}\n",
        preferences_json = json(preferences)?
    );
    crate::shell::atomic_write::atomic_write_private(&path, bytes.as_bytes()).map_err(|error| {
        format!(
            "保存 Gemini 预设失败（{}）：{error}；请检查目录权限后重试",
            path.display()
        )
    })
}

fn json(preferences: &PresetPreferences) -> Result<String, String> {
    serde_json::to_string(preferences).map_err(|error| format!("序列化 Gemini 预设失败：{error}"))
}

fn legacy_row(text: &str, path: &Path) -> Result<Value, String> {
    let row_id = ANTIGRAVITY_NATIVE.row_id;
    if !text.contains(row_id) {
        return Ok(Value::Null);
    }
    let invalid = |reason: &dyn std::fmt::Display| {
        format!(
            "读取旧 Gemini 预设失败（{}）：{error}；请检查工作台配置后重试",
            path.display(),
            error = reason
        )
    };
    let patches: Vec<Value> = serde_yaml::from_str(text).map_err(|error| invalid(&error))?;
    let mut rows = patches
        .iter()
        .filter_map(|patch| patch["insert"].as_sequence())
        .flatten()
        .filter(|row| row["id"].as_str() == Some(row_id));
    let row = rows.next().cloned().unwrap_or(Value::Null);
    if rows.next().is_some() {
        return Err(invalid(&"发现重复的 Gemini 插件行"));
    }
    if !row["config"].is_null() && !row["config"].is_mapping() {
        return Err(invalid(&"Gemini 插件行的 config 不是映射"));
    }
    wiring::remove_row(text, row_id).map_err(|error| invalid(&error))?;
    Ok(row)
}

fn from_legacy(row: &Value) -> PresetPreferences {
    let config = &row["config"];
    PresetPreferences {
        role: config["role"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_owned(),
        recall_memory: config["recallMemory"].as_bool() == Some(true),
        goal_tool: config["goalTool"].as_bool() == Some(true),
        workspace_read: config["workspaceRead"].as_bool() == Some(true),
        workspace_search: config["workspaceSearch"].as_bool() == Some(true),
    }
}

fn saved_or_migrate(
    home: &Path,
    profile: &str,
    legacy: &PresetPreferences,
) -> Result<Option<PresetPreferences>, String> {
    if let Some(saved) = load(home, profile)? {
        return Ok(Some(saved));
    }
    if *legacy != PresetPreferences::default() {
        save(home, profile, legacy)?;
    }
    Ok(None)
}

/// Runs under PATCH_MUTATION with the caller's atomic patch write.
pub(super) fn wire(
    text: &str,
    home: &Path,
    profile: &str,
    entry: &str,
) -> Result<Option<String>, String> {
    let row = legacy_row(text, &patch_path(home, profile))?;
    let legacy = from_legacy(&row);
    let saved = match saved_or_migrate(home, profile, &legacy) {
        Ok(saved) => saved,
        Err(error) => {
            crate::shell::shell_events::record("gemini-preset", &error);
            None
        }
    };
    let desired = saved.as_ref().unwrap_or(&legacy);
    if row["name"].as_str() == Some(entry) && &legacy == desired {
        return Ok(None);
    }
    let id = ANTIGRAVITY_NATIVE.row_id;
    let removed = wiring::remove_row(text, id)?;
    let text = removed.as_deref().unwrap_or(text);
    let Some(mut next) = wiring::ensure_row(text, id, entry)? else {
        return Err("无法定位 Gemini 接线；请检查 cordis.patch.yml 中是否有重复的插件行".into());
    };
    let mut extra = row.as_mapping().cloned().unwrap_or_default();
    extra.remove("id");
    extra.remove("name");
    let mut config = extra
        .remove("config")
        .and_then(|value| value.as_mapping().cloned())
        .unwrap_or_default();
    for key in [
        "role",
        "recallMemory",
        "goalTool",
        "workspaceRead",
        "workspaceSearch",
    ] {
        config.remove(key);
    }
    if *desired != PresetPreferences::default() {
        let known: Mapping =
            serde_yaml::from_str(&json(desired)?).map_err(|error| error.to_string())?;
        config.extend(known);
    }
    if !config.is_empty() {
        extra.insert(Value::String("config".into()), Value::Mapping(config));
    }
    if !extra.is_empty() {
        for line in serde_yaml::to_string(&extra)
            .map_err(|error| error.to_string())?
            .lines()
        {
            next.push_str("      ");
            next.push_str(line);
            next.push('\n');
        }
    }
    Ok(Some(next))
}

/// Capture old values before the compatibility path removes the only copy.
pub(super) fn preserve_before_unwire(text: &str, home: &Path, profile: &str) -> Result<(), String> {
    let row = legacy_row(text, &patch_path(home, profile))?;
    let legacy = from_legacy(&row);
    if legacy != PresetPreferences::default() {
        saved_or_migrate(home, profile, &legacy)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::paths::ShellMode;

    #[test]
    fn legacy_survives_unwire_then_empty_role_restores_defaults_without_leaking() {
        let root = std::env::temp_dir().join(format!(
            "gemini-preset-{}-{}",
            std::process::id(),
            crate::shell::process::epoch_millis()
        ));
        let _scope = crate::tests::scoped_xlink_home(&root);
        let (family, _) = instance::resolve_default();
        let (_, home, profile) = default_target().unwrap();
        assert_eq!(
            get_default().unwrap().preferences,
            PresetPreferences::default()
        );
        assert!(!preferences_path(&home, &profile).exists());
        let id = ANTIGRAVITY_NATIVE.row_id;
        let other = "- insert:\r\n    - id: ordinary-preset\r\n      config: {role: leave me, recallMemory: true}\r\n";
        let legacy = format!(
            "{other}\r\n- insert:\r\n    - id: {id}\r\n      name: old.js\r\n      config: {{role: \"旧角色：#\\n第二行\", recallMemory: true}}\r\n"
        );
        let path = patch_path(&home, &profile);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &legacy).unwrap();
        let old = get_default().unwrap().preferences;
        assert_eq!(old.role, "旧角色：#\n第二行");
        assert!(old.recall_memory);
        super::super::ensure_unwired(&ANTIGRAVITY_NATIVE, &home, &profile).unwrap();
        let unwired = fs::read_to_string(&path).unwrap();
        assert_eq!(unwired, other);
        assert_eq!(get_default().unwrap().preferences, old);
        let reconnected = wire(&unwired, &home, &profile, "new.js").unwrap().unwrap();
        let row = legacy_row(&reconnected, &path).unwrap();
        assert_eq!(row["name"].as_str(), Some("new.js"));
        assert_eq!(from_legacy(&row), old);

        let reset = save_default(PresetPreferences {
            role: " \n\t ".into(),
            recall_memory: false,
            goal_tool: false,
            workspace_read: false,
            workspace_search: false,
        })
        .unwrap()
        .preferences;
        assert_eq!(reset, PresetPreferences::default());
        assert_eq!(get_default().unwrap().preferences, reset);
        let reconnected = wire(&reconnected, &home, &profile, "new.js")
            .unwrap()
            .unwrap();
        assert_eq!(
            from_legacy(&legacy_row(&reconnected, &path).unwrap()),
            reset
        );
        assert_eq!(load(&home, "other-profile").unwrap(), None);
        let other_instance = paths::instance_dsh_home(family, "another-instance");
        assert_eq!(load(&other_instance, &profile).unwrap(), None);
        let other_mode = match settings::current_mode() {
            ShellMode::Dev => ShellMode::Release,
            ShellMode::Release => ShellMode::Dev,
        };
        let other_home =
            paths::instance_dsh_home(family, instance::default_instance_id_for(other_mode));
        assert_eq!(load(&other_home, &profile).unwrap(), None);
        let isolated = PresetPreferences {
            role: "仅另一个实例".into(),
            workspace_read: true,
            ..PresetPreferences::default()
        };
        save(&other_instance, &profile, &isolated).unwrap();
        save(&other_home, &profile, &isolated).unwrap();
        save(&home, "other-profile", &isolated).unwrap();
        assert_eq!(
            load(&other_instance, &profile).unwrap().as_ref(),
            Some(&isolated)
        );
        assert_eq!(
            load(&other_home, &profile).unwrap().as_ref(),
            Some(&isolated)
        );
        assert_eq!(
            load(&home, "other-profile").unwrap().as_ref(),
            Some(&isolated)
        );
        assert_eq!(get_default().unwrap().preferences, reset);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn optional_values_fall_back_without_overwriting_corrupt_configuration() {
        let root = std::env::temp_dir().join(format!(
            "gemini-preset-repair-{:016x}",
            rand::random::<u64>()
        ));
        let _guard = crate::tests::scoped_xlink_home(&root);
        let (_, home, profile) = default_target().unwrap();
        let patch_path = patch_path(&home, &profile);
        let preferences = preferences_path(&home, &profile);
        fs::create_dir_all(patch_path.parent().unwrap()).unwrap();
        let row = "- insert:\n    - id: xlink-antigravity-native\n      name: previous.js\n      filter: true\n      config: {role: existing, goalTool: true, workspaceRead: true, future: [a, b]}\n";
        fs::write(&patch_path, row).unwrap();

        fs::write(&preferences, r#"{"role":"partial"}"#).unwrap();
        let partial = get_default().unwrap();
        assert_eq!(partial.preferences.role, "partial");
        assert!(!partial.preferences.recall_memory);
        assert!(partial.warning.is_none());
        let wired = wire(row, &home, &profile, "fresh.js").unwrap().unwrap();
        let actual = legacy_row(&wired, &patch_path).unwrap();
        assert_eq!(actual["filter"], Value::Bool(true));
        assert_eq!(actual["config"]["future"][0].as_str(), Some("a"));

        fs::write(&preferences, "{broken").unwrap();
        let fallback = get_default().unwrap();
        assert!(fallback.preferences.goal_tool);
        assert!(fallback.preferences.workspace_read);
        assert!(fallback
            .warning
            .unwrap()
            .contains("xlink-gemini-preset.json"));
        let refreshed = wire(row, &home, &profile, "fresh.js").unwrap().unwrap();
        assert!(from_legacy(&legacy_row(&refreshed, &patch_path).unwrap()).workspace_read);
        assert!(save_default(PresetPreferences::default()).is_err());
        assert_eq!(fs::read_to_string(&preferences).unwrap(), "{broken");

        for malformed in [
            format!("{row}{row}"),
            row.replace("    - id:", "  - id:")
                .replace("      ", "    "),
        ] {
            fs::write(&patch_path, &malformed).unwrap();
            assert!(get_default()
                .unwrap()
                .warning
                .unwrap()
                .contains("cordis.patch.yml"));
            assert!(save_default(PresetPreferences::default())
                .unwrap_err()
                .contains("cordis.patch.yml"));
            assert_eq!(fs::read_to_string(&patch_path).unwrap(), malformed);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_failed_legacy_write_keeps_booting_with_the_legacy_values() {
        let root = std::env::temp_dir().join(format!(
            "gemini-preset-locked-{:016x}",
            rand::random::<u64>()
        ));
        let _guard = crate::tests::scoped_xlink_home(&root);
        let (_, home, profile) = default_target().unwrap();
        let store = preferences_path(&home, &profile);
        let directory = store.parent().unwrap();
        fs::create_dir_all(directory).unwrap();
        let row = "- insert:\n    - id: xlink-antigravity-native\n      name: old.js\n      config: {role: preserved, workspaceRead: true}\n";
        let patch = patch_path(&home, &profile);
        fs::write(&patch, row).unwrap();
        let acl = |args: &[&str]| {
            crate::shell::process::command_with_path("icacls")
                .arg(directory)
                .args(args)
                .output()
                .unwrap()
        };
        assert!(acl(&["/deny", "*S-1-1-0:(WD)"]).status.success());
        assert!(load(&home, &profile).unwrap().is_none());
        assert!(saved_or_migrate(
            &home,
            &profile,
            &from_legacy(&legacy_row(row, &patch).unwrap())
        )
        .is_err());
        let next = wire(row, &home, &profile, "fresh.js").unwrap().unwrap();
        let prefs = from_legacy(&legacy_row(&next, &patch).unwrap());
        assert_eq!(prefs.role, "preserved");
        assert!(prefs.workspace_read);
        assert!(!store.exists());
        assert!(acl(&["/remove:d", "*S-1-1-0"]).status.success());
        fs::remove_dir_all(root).unwrap();
    }
}
