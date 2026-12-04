//! User preferences outlive the generated Gemini plugin row and its kernel fingerprint.
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_yaml::Value;

use super::{builtins::ANTIGRAVITY_NATIVE, patch_path, read_patch, wiring};
use crate::kernel::profile_manifest::PATCH_MUTATION;
use crate::shell::{instance, paths, settings};

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetPreferences {
    role: String,
    recall_memory: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    goal_tool: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    workspace_read: bool,
}

fn default_target() -> Result<(PathBuf, String), String> {
    let (family, id) = instance::resolve_default();
    let profile = settings::load_for_shell(settings::current_mode()).profile;
    paths::validate_id_component(&profile)
        .map_err(|error| format!("DSH profile 名称无效：{error}；请修正壳设置后重试"))?;
    Ok((paths::instance_dsh_home(family, id), profile))
}

pub(crate) fn get_default() -> Result<PresetPreferences, String> {
    let _guard = crate::lock(&PATCH_MUTATION);
    let (home, profile) = default_target()?;
    if let Some(saved) = load(&home, &profile)? {
        return Ok(saved);
    }
    let patch = read_patch(&home, &profile)?;
    Ok(from_legacy(&legacy_row(
        &patch,
        &patch_path(&home, &profile),
    )?))
}

pub(crate) fn save_default(
    mut preferences: PresetPreferences,
) -> Result<PresetPreferences, String> {
    let _guard = crate::lock(&PATCH_MUTATION);
    let (home, profile) = default_target()?;
    preferences.role = preferences.role.trim().to_owned();
    save(&home, &profile, &preferences)?;
    Ok(preferences)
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
    let patches: Vec<Value> = serde_yaml::from_str(text).map_err(|error| {
        format!(
            "读取旧 Gemini 预设失败（{}）：{error}；请检查工作台配置后重试",
            path.display()
        )
    })?;
    Ok(patches
        .iter()
        .rev()
        .filter_map(|patch| patch["insert"].as_sequence())
        .flat_map(|rows| rows.iter().rev())
        .find(|row| row["id"].as_str() == Some(row_id))
        .cloned()
        .unwrap_or(Value::Null))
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
    let saved = saved_or_migrate(home, profile, &legacy)?;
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
    if *desired != PresetPreferences::default() {
        next.push_str(&format!("      config: {}\n", json(desired)?));
    }
    Ok(Some(next))
}

/// Capture old values before the compatibility path removes the only copy.
pub(super) fn preserve_before_unwire(text: &str, home: &Path, profile: &str) -> Result<(), String> {
    let row = legacy_row(text, &patch_path(home, profile))?;
    if !row.is_null() {
        saved_or_migrate(home, profile, &from_legacy(&row))?;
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
        let (home, profile) = default_target().unwrap();
        assert_eq!(get_default().unwrap(), PresetPreferences::default());
        assert!(!preferences_path(&home, &profile).exists());
        let id = ANTIGRAVITY_NATIVE.row_id;
        let other = "- insert:\r\n    - id: ordinary-preset\r\n      config: {role: leave me, recallMemory: true}\r\n";
        let legacy = format!(
            "{other}\r\n- insert:\r\n    - id: {id}\r\n      name: old.js\r\n      config: {{role: \"旧角色：#\\n第二行\", recallMemory: true}}\r\n"
        );
        let path = patch_path(&home, &profile);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &legacy).unwrap();
        let old = get_default().unwrap();
        assert_eq!(old.role, "旧角色：#\n第二行");
        assert!(old.recall_memory);
        super::super::ensure_unwired(&ANTIGRAVITY_NATIVE, &home, &profile).unwrap();
        let unwired = fs::read_to_string(&path).unwrap();
        assert_eq!(unwired, other);
        assert_eq!(get_default().unwrap(), old);
        let reconnected = wire(&unwired, &home, &profile, "new.js").unwrap().unwrap();
        let row = legacy_row(&reconnected, &path).unwrap();
        assert_eq!(row["name"].as_str(), Some("new.js"));
        assert_eq!(from_legacy(&row), old);

        let reset = save_default(PresetPreferences {
            role: " \n\t ".into(),
            recall_memory: false,
            goal_tool: false,
            workspace_read: false,
        })
        .unwrap();
        assert_eq!(reset, PresetPreferences::default());
        assert_eq!(get_default().unwrap(), reset);
        let reconnected = wire(&reconnected, &home, &profile, "new.js")
            .unwrap()
            .unwrap();
        assert_eq!(
            from_legacy(&legacy_row(&reconnected, &path).unwrap()),
            reset
        );
        assert_eq!(load(&home, "other-profile").unwrap(), None);
        assert_eq!(
            load(
                &paths::instance_dsh_home(family, "another-instance"),
                &profile
            )
            .unwrap(),
            None
        );
        let other_mode = match settings::current_mode() {
            ShellMode::Dev => ShellMode::Release,
            ShellMode::Release => ShellMode::Dev,
        };
        let other_home =
            paths::instance_dsh_home(family, instance::default_instance_id_for(other_mode));
        assert_eq!(load(&other_home, &profile).unwrap(), None);
        fs::remove_dir_all(root).unwrap();
    }
}
