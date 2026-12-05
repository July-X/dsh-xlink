//! User preferences outlive the generated Gemini plugin row and its kernel fingerprint.
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map as JsonMap, Value as Json};
use serde_yaml::{Mapping, Value};
use sha2::{Digest, Sha256};

use super::{builtins::ANTIGRAVITY_NATIVE, patch_path, read_patch, wiring};
use crate::kernel::profile_manifest::PATCH_MUTATION;
use crate::shell::{instance, paths, settings};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PresetPreferences {
    role: String,
    recall_memory: bool,
    goal_tool: bool,
    workspace_read: bool,
    workspace_search: bool,
    /// 用户是否在工作台模型菜单里启用 Gemini。旧版本没有这个字段，读取时按
    /// 「已经保存过角色或工具偏好」迁移为开启；新装默认关闭。
    enabled: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetView {
    #[serde(flatten)]
    preferences: PresetPreferences,
    apply_state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    warning: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    recoverable: bool,
}

type PreferenceFields = JsonMap<String, Json>;
/// 预设文件里的键（含 `enabled`）。
const PREFERENCE_KEYS: [&str; 6] = [
    "role",
    "recallMemory",
    "goalTool",
    "workspaceRead",
    "workspaceSearch",
    "enabled",
];
/// 写进插件行 `config` 的键：`enabled` 只决定接线与否，不是内核侧配置。
const ROW_CONFIG_KEYS: [&str; 5] = [
    "role",
    "recallMemory",
    "goalTool",
    "workspaceRead",
    "workspaceSearch",
];

#[derive(Debug)]
struct SavedPreferences {
    fields: PreferenceFields,
    effective: PresetPreferences,
}

#[derive(Debug)]
struct ReadFailure {
    message: String,
    invalid_bytes: Option<Vec<u8>>,
}

impl PresetPreferences {
    /// 记忆与三个只读工具是 Gemini 预设的固定能力：界面上不可关闭，读取旧配置和
    /// 保存草稿时都强制为开启。固定值只影响工具能力，不影响角色或启用位。
    fn fixed_tools(mut self) -> Self {
        self.recall_memory = true;
        self.goal_tool = true;
        self.workspace_read = true;
        self.workspace_search = true;
        self
    }

    fn fingerprint(&self) -> String {
        let mut digest = Sha256::new();
        let role = self.role.trim_matches(|ch: char| {
            // Match the DSH host's JavaScript String.trim() when comparing applied values.
            ch == '\u{feff}' || (ch.is_whitespace() && ch != '\u{85}')
        });
        digest.update(role.as_bytes());
        // 四项固定开启；旧接线里的 false 不能让应用状态永远停在「待重启」。
        digest.update([1u8; 4]);
        crate::shell::digest::hex(digest.finalize())
    }

    /// 旧版本没有 `enabled` 字段：只要用户保存过角色、记忆或任一工具，就视为
    /// 他们此前确实在使用 Gemini，迁移为开启。空行（旧版本无条件写入的接线）
    /// 迁移为关闭，由 `wire` 摘除。
    fn has_config(&self) -> bool {
        !self.role.trim().is_empty()
            || self.recall_memory
            || self.goal_tool
            || self.workspace_read
            || self.workspace_search
    }

    /// 接线行只携带角色与工具配置；`enabled` 由接线本身表达。
    fn row_config_matches(&self, other: &Self) -> bool {
        self.role == other.role
            && self.recall_memory == other.recall_memory
            && self.goal_tool == other.goal_tool
            && self.workspace_read == other.workspace_read
            && self.workspace_search == other.workspace_search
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
        .and_then(|patch| preference_row(&patch, &home, &profile))
        .map(|row| from_legacy(&row));
    let saved = load(
        &home,
        &profile,
        legacy.as_ref().unwrap_or(&PresetPreferences::default()),
    );
    let recoverable = legacy.is_ok()
        && saved
            .as_ref()
            .is_err_and(|failure| failure.invalid_bytes.is_some());
    let warning = [
        saved.as_ref().err().map(|failure| &failure.message),
        legacy.as_ref().err(),
    ]
    .into_iter()
    .flatten()
    .cloned()
    .collect::<Vec<_>>()
    .join("\n");
    let preferences = saved
        .ok()
        .flatten()
        .map(|saved| saved.effective)
        .unwrap_or_else(|| legacy.unwrap_or_default())
        .fixed_tools();
    Ok(view(
        &scope,
        &profile,
        preferences,
        (!warning.is_empty()).then_some(warning),
        recoverable,
    ))
}

pub(crate) fn save_default(
    mut preferences: PresetPreferences,
    recover: bool,
) -> Result<PresetView, String> {
    let _guard = crate::lock(&PATCH_MUTATION);
    let (scope, home, profile) = default_target()?;
    let patch = read_patch(&home, &profile)?;
    let legacy = from_legacy(&preference_row(&patch, &home, &profile)?);
    let (fields, warning, enabled) = match load(&home, &profile, &legacy) {
        Ok(_) if recover => return Err("预设文件已变化，请重新读取后保存".into()),
        Ok(saved) => {
            let enabled = saved
                .as_ref()
                .map(|saved| saved.effective.enabled)
                .unwrap_or(legacy.enabled);
            (
                saved.map(|saved| saved.fields).unwrap_or_default(),
                None,
                enabled,
            )
        }
        Err(ReadFailure {
            invalid_bytes: Some(bytes),
            ..
        }) if recover => {
            let path = preferences_path(&home, &profile);
            let backup =
                path.with_extension(format!("json.corrupt-{:032x}", rand::random::<u128>()));
            crate::shell::atomic_write::atomic_write_private(&backup, &bytes).map_err(|error| {
                format!(
                    "保留损坏的 Gemini 预设失败（{}）：{error}；原文件未替换",
                    backup.display()
                )
            })?;
            (
                PreferenceFields::new(),
                Some(format!("损坏的原预设已保留在 {}", backup.display())),
                legacy.enabled,
            )
        }
        Err(failure) => return Err(failure.message),
    };
    // 启用开关有独立命令；保存草稿不能顺带改写它。这样即使面板里拿着旧的
    // 草稿对象保存，也不会把用户刚拨的开关拨回去。
    preferences.enabled = enabled;
    preferences.role = preferences.role.trim().to_owned();
    preferences = preferences.fixed_tools();
    save(&home, &profile, fields, &preferences)?;
    Ok(view(&scope, &profile, preferences, warning, false))
}

/// 只改写启用位。未提交的角色与工具草稿留在面板里，不进入这条命令。
pub(crate) fn set_enabled_default(enabled: bool) -> Result<PresetView, String> {
    let _guard = crate::lock(&PATCH_MUTATION);
    let (scope, home, profile) = default_target()?;
    let patch = read_patch(&home, &profile)?;
    let legacy = from_legacy(&preference_row(&patch, &home, &profile)?);
    let (fields, mut preferences) = match load(&home, &profile, &legacy) {
        Ok(saved) => {
            let fields = saved
                .as_ref()
                .map(|saved| saved.fields.clone())
                .unwrap_or_default();
            (fields, saved.map(|saved| saved.effective).unwrap_or(legacy))
        }
        Err(failure) => return Err(failure.message),
    };
    preferences.enabled = enabled;
    preferences = preferences.fixed_tools();
    // 关闭必须立刻摘掉接线（旧版本写入的行也一样）；开启只落偏好，等下一次
    // 工作台启动由 `wire` 按内核兼容性决定是否接线。
    // 先摘接线再落偏好：接线写失败时磁盘上还不会有 enabled=false；若偏好
    // 落盘失败，再把原接线写回去，让磁盘与 UI 都停在开启。
    let removed = if enabled {
        None
    } else {
        unwire(&patch, &home, &profile)?
    };
    if let Some(next) = removed.as_deref() {
        write_patch(&home, &profile, next)?;
    }
    if let Err(error) = save(&home, &profile, fields, &preferences) {
        if removed.is_some() {
            if let Err(restore) = write_patch(&home, &profile, &patch) {
                return Err(format!("{error}；同时恢复原 Gemini 接线失败：{restore}"));
            }
        }
        return Err(error);
    }
    Ok(view(&scope, &profile, preferences, None, false))
}

fn write_patch(home: &Path, profile: &str, next: &str) -> Result<(), String> {
    let path = patch_path(home, profile);
    crate::shell::atomic_write::atomic_write_preserving_permissions(&path, next.as_bytes()).map_err(
        |error| {
            format!(
                "写入插件配置文件失败（{}）：{error}；当前设置未生效，可安全重试",
                path.display()
            )
        },
    )
}

fn view(
    scope: &str,
    profile: &str,
    preferences: PresetPreferences,
    warning: Option<String>,
    recoverable: bool,
) -> PresetView {
    let preferences = preferences.fixed_tools();
    let apply_state = match super::bridge::applied_preset(scope, profile) {
        Some(applied) if applied == preferences.fingerprint() => "applied",
        Some(_) => "pendingRestart",
        None => "awaitingWorkbench",
    };
    PresetView {
        preferences,
        apply_state,
        warning,
        recoverable,
    }
}

fn preferences_path(home: &Path, profile: &str) -> PathBuf {
    patch_path(home, profile).with_file_name("xlink-gemini-preset.json")
}

fn load(
    home: &Path,
    profile: &str,
    legacy: &PresetPreferences,
) -> Result<Option<SavedPreferences>, ReadFailure> {
    let path = preferences_path(home, profile);
    let error = |reason: &dyn std::fmt::Display| {
        format!(
            "读取 Gemini 预设失败（{}）：{reason}；请检查文件后重试",
            path.display()
        )
    };
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(ReadFailure {
                message: error(&err),
                invalid_bytes: None,
            })
        }
    };
    let decoded = serde_json::from_slice::<PreferenceFields>(&bytes).and_then(|fields| {
        let mut effective = PreferenceFields::new();
        effective.extend(serde_json::to_value(legacy)?.as_object().unwrap().clone());
        effective.extend(fields.clone());
        let mut effective = serde_json::from_value::<PresetPreferences>(Json::Object(effective))?;
        // 旧版本没有这个键。旧文件的迁移规则（2026-12）：已经有角色、记忆或
        // 任一工具偏好 → 开启；其余（含旧版本无条件写入的空行）→ 关闭。
        if !fields.contains_key("enabled") {
            effective.enabled = effective.has_config();
        }
        // 固定开启必须在启用位迁移之后执行：has_config() 读的是旧文件里的原值，
        // 不能被强制开启后的 true 反向影响「新装默认关闭」。
        effective = effective.fixed_tools();
        Ok(SavedPreferences { fields, effective })
    });
    decoded.map(Some).map_err(|err| ReadFailure {
        message: error(&err),
        invalid_bytes: Some(bytes),
    })
}

fn save(
    home: &Path,
    profile: &str,
    mut fields: PreferenceFields,
    preferences: &PresetPreferences,
) -> Result<(), String> {
    let path = preferences_path(home, profile);
    // 无论调用方传什么（旧草稿、缺省字段、直接 IPC），落盘的四项永远是 true。
    let fixed = preferences.clone().fixed_tools();
    fields.extend(
        serde_json::from_str::<PreferenceFields>(&json(&fixed)?)
            .map_err(|error| error.to_string())?,
    );
    let bytes = format!("{}\n", Json::Object(fields));
    use crate::shell::atomic_write::{atomic_write_preserving_permissions, atomic_write_private};
    let written = match fs::symlink_metadata(&path) {
        Ok(_) => atomic_write_preserving_permissions(&path, bytes.as_bytes()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            atomic_write_private(&path, bytes.as_bytes())
        }
        Err(error) => Err(error),
    };
    written.map_err(|error| {
        format!(
            "保存 Gemini 预设失败（{}）：{error}；请检查目录权限后重试",
            path.display()
        )
    })
}

fn json(preferences: &PresetPreferences) -> Result<String, String> {
    serde_json::to_string(preferences).map_err(|error| format!("序列化 Gemini 预设失败：{error}"))
}

fn detached_path(home: &Path, profile: &str) -> PathBuf {
    patch_path(home, profile).with_file_name("xlink-gemini-preset-detached.yml")
}

fn preference_row(text: &str, home: &Path, profile: &str) -> Result<Value, String> {
    let active = legacy_row(text, &patch_path(home, profile))?;
    if !active.is_null() {
        return Ok(active);
    }
    let path = detached_path(home, profile);
    let invalid = |reason: &dyn std::fmt::Display| {
        format!("读取摘除的 Gemini 接线失败（{}）：{reason}", path.display())
    };
    match fs::read_to_string(&path) {
        Ok(saved) => {
            let row: Value = serde_yaml::from_str(&saved).map_err(|error| invalid(&error))?;
            if row["id"].as_str() != Some(ANTIGRAVITY_NATIVE.row_id)
                || (!row["config"].is_null() && !row["config"].is_mapping())
            {
                return Err(invalid(&"无法识别 Gemini 插件行"));
            }
            Ok(row)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Value::Null),
        Err(error) => Err(invalid(&error)),
    }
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
    let mut patches: Vec<Value> = serde_yaml::from_str(text).map_err(|error| invalid(&error))?;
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
    if row.is_null() && crate::kernel::patch_file::looks_like_patch_list(text) {
        // DSH writes this provider reference when the user selects a default model.
        // Inspect a copy of the YAML so wiring still operates on the original bytes.
        let mut default_model_reference = false;
        for patch in &mut patches {
            if patch["id"].as_str() == Some("agent-default-model")
                && patch["config"]["provider"].as_str() == Some(row_id)
            {
                patch["config"]["provider"] = Value::Null;
                default_model_reference = true;
            }
        }
        if default_model_reference
            && !serde_yaml::to_string(&patches)
                .map_err(|error| invalid(&error))?
                .contains(row_id)
        {
            return Ok(Value::Null);
        }
    }
    wiring::remove_row(text, row_id).map_err(|error| invalid(&error))?;
    Ok(row)
}

fn from_legacy(row: &Value) -> PresetPreferences {
    let config = &row["config"];
    let mut preferences = PresetPreferences {
        role: config["role"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_owned(),
        recall_memory: config["recallMemory"].as_bool() == Some(true),
        goal_tool: config["goalTool"].as_bool() == Some(true),
        workspace_read: config["workspaceRead"].as_bool() == Some(true),
        workspace_search: config["workspaceSearch"].as_bool() == Some(true),
        enabled: false,
    };
    preferences.enabled = preferences.has_config();
    preferences
}

/// Runs under PATCH_MUTATION with the caller's atomic patch write.
pub(super) fn wire(
    text: &str,
    home: &Path,
    profile: &str,
    entry: &str,
) -> Result<Option<String>, String> {
    let active = legacy_row(text, &patch_path(home, profile))?;
    let row = if active.is_null() {
        preference_row(text, home, profile)?
    } else {
        active.clone()
    };
    let legacy = from_legacy(&row);
    let saved = match load(home, profile, &legacy) {
        Ok(saved) => saved,
        Err(failure) => {
            crate::shell::shell_events::record("gemini-preset", &failure.message);
            // Fall back in memory and keep the preference file byte for byte.
            if !legacy.enabled {
                return unwire(text, home, profile);
            }
            // 偏好文件损坏时仍按旧接线的角色继续启动；四项能力照样固定开启。
            return write_row(text, entry, &active, row, &legacy.clone().fixed_tools());
        }
    };
    let desired = saved
        .as_ref()
        .map_or(&legacy, |saved| &saved.effective)
        .clone()
        .fixed_tools();
    if saved.is_some() || legacy.has_config() {
        let fields = saved
            .as_ref()
            .map(|saved| saved.fields.clone())
            .unwrap_or_default();
        // 缺失键或旧文件里的 false 都重写一次；这样磁盘上的偏好也迁移为固定开启。
        let migrate = PREFERENCE_KEYS
            .into_iter()
            .any(|key| !fields.contains_key(key))
            || [
                "recallMemory",
                "goalTool",
                "workspaceRead",
                "workspaceSearch",
            ]
            .into_iter()
            .any(|key| fields.get(key) != Some(&Json::Bool(true)));
        if migrate {
            if let Err(error) = save(home, profile, fields, &desired) {
                crate::shell::shell_events::record("gemini-preset", &error);
            }
        }
    }
    if !desired.enabled {
        return unwire(text, home, profile);
    }
    write_row(text, entry, &active, row, &desired)
}

fn write_row(
    text: &str,
    entry: &str,
    active: &Value,
    row: Value,
    desired: &PresetPreferences,
) -> Result<Option<String>, String> {
    if active["name"].as_str() == Some(entry) && from_legacy(active).row_config_matches(desired) {
        return Ok(None);
    }
    let id = ANTIGRAVITY_NATIVE.row_id;
    let removed = if active.is_null() {
        None
    } else {
        wiring::remove_row(text, id)?
    };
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
    for key in ROW_CONFIG_KEYS {
        config.remove(key);
    }
    if desired.has_config() {
        let mut known: Mapping =
            serde_yaml::from_str(&json(desired)?).map_err(|error| error.to_string())?;
        known.remove("enabled");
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

/// Capture old values before returning the patch with the Gemini row removed.
pub(super) fn unwire(text: &str, home: &Path, profile: &str) -> Result<Option<String>, String> {
    let row = legacy_row(text, &patch_path(home, profile))?;
    if row.is_null() {
        return Ok(None);
    }
    let next = wiring::remove_row(text, ANTIGRAVITY_NATIVE.row_id)?;
    let path = detached_path(home, profile);
    if row.as_mapping().is_some_and(|fields| {
        path.exists()
            || fields
                .keys()
                .any(|key| !matches!(key.as_str(), Some("id" | "name")))
    }) {
        let saved = serde_yaml::to_string(&row).map_err(|error| error.to_string())?;
        crate::shell::atomic_write::atomic_write_private(&path, saved.as_bytes()).map_err(
            |error| {
                format!(
                    "无法保留待摘除的 Gemini 配置（{}）：{error}；请修复权限后重试",
                    path.display()
                )
            },
        )?;
    }
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::paths::ShellMode;

    fn saved(home: &Path, profile: &str) -> Option<PresetPreferences> {
        load(home, profile, &PresetPreferences::default())
            .unwrap()
            .map(|data| data.effective)
    }

    #[test]
    fn model_reference_does_not_hide_unsafe_gemini_rows() {
        let model = "- id: agent-default-model\n  config: {provider: xlink-antigravity-native}\n";
        let id = ANTIGRAVITY_NATIVE.row_id;
        let path = Path::new("cordis.patch.yml");
        assert!(legacy_row(&model.replace(id, "deepseek-official"), path)
            .unwrap()
            .is_null());
        let canonical = format!("- insert:\n    - id: {id}\n      name: old.js\n");
        for suffix in [
            format!("- id: {id}\n  name: old.js\n"),
            format!("- insert: [{{id: '{id}', name: old.js}}]\n"),
            format!("{canonical}{canonical}"),
            format!("---\n{canonical}"),
            "- insert: [\n".into(),
        ] {
            let text = format!("{model}{suffix}");
            assert!(legacy_row(&text, path).is_err(), "{text}");
        }
    }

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
        let initial = get_default().unwrap().preferences;
        assert!(!initial.enabled, "新装默认关闭");
        assert!(initial.recall_memory && initial.goal_tool);
        assert!(initial.workspace_read && initial.workspace_search);
        assert!(!preferences_path(&home, &profile).exists());
        let id = ANTIGRAVITY_NATIVE.row_id;
        let other = concat!(
            "# 用户模型和预设\r\n",
            "- id: agent-default-model\r\n",
            "  name: \"@deepseek-ai/dsh-agent-default-model\"\r\n",
            "  config:\r\n",
            "    provider: xlink-antigravity-native # 用户选择\r\n",
            "    model: fixture-model\r\n",
            "- insert:\r\n    - id: ordinary-preset\r\n      config: {role: leave me, recallMemory: true}\r\n",
        );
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
        assert!(legacy_row(&unwired, &path).unwrap().is_null());
        assert!(!super::super::ensure_unwired(&ANTIGRAVITY_NATIVE, &home, &profile).unwrap());
        assert_eq!(get_default().unwrap().preferences, old);
        let reconnected = wire(&unwired, &home, &profile, "new.js").unwrap().unwrap();
        assert!(reconnected.starts_with(other));
        let row = legacy_row(&reconnected, &path).unwrap();
        assert_eq!(row["name"].as_str(), Some("new.js"));
        let row_prefs = from_legacy(&row);
        assert_eq!(row_prefs.role, old.role);
        assert!(row_prefs.recall_memory && row_prefs.goal_tool);
        assert!(row_prefs.workspace_read && row_prefs.workspace_search);

        let reset = save_default(
            PresetPreferences {
                role: " \n\t ".into(),
                recall_memory: false,
                goal_tool: false,
                workspace_read: false,
                workspace_search: false,
                // 保存草稿不能顺带关闭启用位；这里刻意传旧值验证被忽略。
                enabled: false,
            },
            false,
        )
        .unwrap()
        .preferences;
        assert!(reset.enabled);
        assert_eq!(reset.role, "");
        assert!(reset.recall_memory);
        assert!(reset.goal_tool);
        assert!(reset.workspace_read);
        assert!(reset.workspace_search);
        assert_eq!(get_default().unwrap().preferences, reset);
        let reconnected = wire(&reconnected, &home, &profile, "new.js")
            .unwrap()
            .unwrap();
        assert!(from_legacy(&legacy_row(&reconnected, &path).unwrap()).row_config_matches(&reset));
        assert_eq!(saved(&home, "other-profile"), None);
        let other_instance = paths::instance_dsh_home(family, "another-instance");
        assert_eq!(saved(&other_instance, &profile), None);
        let other_mode = match settings::current_mode() {
            ShellMode::Dev => ShellMode::Release,
            ShellMode::Release => ShellMode::Dev,
        };
        let other_home =
            paths::instance_dsh_home(family, instance::default_instance_id_for(other_mode));
        assert_eq!(saved(&other_home, &profile), None);
        let isolated = PresetPreferences {
            role: "仅另一个实例".into(),
            workspace_read: true,
            recall_memory: true,
            goal_tool: true,
            workspace_search: true,
            ..PresetPreferences::default()
        };
        save(
            &other_instance,
            &profile,
            PreferenceFields::new(),
            &isolated,
        )
        .unwrap();
        save(&other_home, &profile, PreferenceFields::new(), &isolated).unwrap();
        save(&home, "other-profile", PreferenceFields::new(), &isolated).unwrap();
        assert_eq!(saved(&other_instance, &profile).as_ref(), Some(&isolated));
        assert_eq!(saved(&other_home, &profile).as_ref(), Some(&isolated));
        assert_eq!(saved(&home, "other-profile").as_ref(), Some(&isolated));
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

        fs::write(
            &preferences,
            r#"{"role":"partial","goalTool":false,"future":{"keep":true}}"#,
        )
        .unwrap();
        let partial = get_default().unwrap();
        assert_eq!(partial.preferences.role, "partial");
        assert!(partial.preferences.recall_memory);
        assert!(partial.preferences.goal_tool);
        assert!(partial.preferences.workspace_read);
        assert!(partial.preferences.workspace_search);
        assert!(partial.warning.is_none());
        let wired = wire(row, &home, &profile, "fresh.js").unwrap().unwrap();
        let actual = legacy_row(&wired, &patch_path).unwrap();
        assert_eq!(actual["filter"], Value::Bool(true));
        assert_eq!(actual["config"]["future"][0].as_str(), Some("a"));
        assert!(from_legacy(&actual).workspace_read);
        assert!(from_legacy(&actual).goal_tool);
        let updated = load(&home, &profile, &PresetPreferences::default())
            .unwrap()
            .unwrap();
        assert_eq!(updated.fields["future"]["keep"], true);
        assert_eq!(updated.fields["workspaceRead"], true);
        assert_eq!(updated.fields["workspaceSearch"], true);
        save_default(PresetPreferences::default(), false).unwrap();
        let updated = load(&home, &profile, &PresetPreferences::default())
            .unwrap()
            .unwrap();
        assert_eq!(updated.fields["future"]["keep"], true);
        assert_eq!(updated.fields["workspaceRead"], true);

        let corrupt = b"{broken\x00\xff";
        fs::write(&preferences, corrupt).unwrap();
        let fallback = get_default().unwrap();
        assert!(fallback.preferences.goal_tool);
        assert!(fallback.preferences.workspace_read);
        assert!(fallback
            .warning
            .unwrap()
            .contains("xlink-gemini-preset.json"));
        let refreshed = wire(row, &home, &profile, "fresh.js").unwrap().unwrap();
        let refreshed_row = from_legacy(&legacy_row(&refreshed, &patch_path).unwrap());
        assert!(refreshed_row.workspace_read);
        assert!(
            refreshed_row.recall_memory
                && refreshed_row.goal_tool
                && refreshed_row.workspace_search
        );
        assert!(fallback.recoverable);
        assert!(save_default(PresetPreferences::default(), false).is_err());
        assert_eq!(fs::read(&preferences).unwrap(), corrupt);
        assert!(super::super::ensure_unwired(&ANTIGRAVITY_NATIVE, &home, &profile).unwrap());
        assert!(!fs::read_to_string(&patch_path)
            .unwrap()
            .contains(ANTIGRAVITY_NATIVE.row_id));
        let restored = wire("", &home, &profile, "restored.js").unwrap().unwrap();
        let active = legacy_row(&restored, &patch_path).unwrap();
        assert_eq!(active["config"]["future"][0].as_str(), Some("a"));
        assert_eq!(active["filter"], Value::Bool(true));
        assert_eq!(fs::read(&preferences).unwrap(), corrupt);
        let recovered = save_default(get_default().unwrap().preferences, true).unwrap();
        assert!(!recovered.recoverable);
        assert!(recovered.preferences.goal_tool);
        let backups: Vec<_> = fs::read_dir(preferences.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("xlink-gemini-preset.json.corrupt-")
            })
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read(backups[0].path()).unwrap(), corrupt);
        assert!(save_default(PresetPreferences::default(), true).is_err());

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
            assert!(save_default(PresetPreferences::default(), false)
                .unwrap_err()
                .contains("cordis.patch.yml"));
            assert_eq!(fs::read_to_string(&patch_path).unwrap(), malformed);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn disabled_by_default_does_not_wire_and_removes_rows_left_by_older_versions() {
        let root = std::env::temp_dir().join(format!(
            "gemini-preset-disabled-{:016x}",
            rand::random::<u64>()
        ));
        let _guard = crate::tests::scoped_xlink_home(&root);
        let (_, home, profile) = default_target().unwrap();
        let path = patch_path(&home, &profile);
        let id = ANTIGRAVITY_NATIVE.row_id;

        assert!(!get_default().unwrap().preferences.enabled);
        assert!(wire("", &home, &profile, "new.js").unwrap().is_none());
        assert!(!path.exists(), "新装且未启用时不应创建接线文件");

        let old_row = format!("- insert:\n    - id: {id}\n      name: old.js\n");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &old_row).unwrap();
        assert!(!get_default().unwrap().preferences.enabled);
        let removed = wire(&old_row, &home, &profile, "new.js")
            .unwrap()
            .expect("旧版本留下的空行必须能摘除");
        assert!(!removed.contains(id));
        fs::write(&path, &removed).unwrap();
        assert!(!wire(&removed, &home, &profile, "new.js").unwrap().is_some());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn enabled_toggle_preserves_saved_configuration_and_only_the_row_decides_wiring() {
        let root = std::env::temp_dir().join(format!(
            "gemini-preset-toggle-{:016x}",
            rand::random::<u64>()
        ));
        let _guard = crate::tests::scoped_xlink_home(&root);
        let (_, home, profile) = default_target().unwrap();
        let path = patch_path(&home, &profile);
        let id = ANTIGRAVITY_NATIVE.row_id;
        let legacy = format!(
            "- insert:\n    - id: {id}\n      name: old.js\n      config: {{role: 旧角色, workspaceRead: true}}\n"
        );
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &legacy).unwrap();

        // 旧版本写了配置但还没有 enabled 字段：迁移为开启。
        let migrated = get_default().unwrap().preferences;
        assert!(migrated.enabled);
        assert_eq!(migrated.role, "旧角色");
        assert!(migrated.workspace_read);

        let disabled = set_enabled_default(false).unwrap().preferences;
        assert!(!disabled.enabled);
        assert_eq!(disabled.role, "旧角色", "关闭只改启用位，角色必须保留");
        assert!(disabled.workspace_read);
        assert!(!fs::read_to_string(&path).unwrap().contains(id));
        let saved: Json =
            serde_json::from_str(&fs::read_to_string(preferences_path(&home, &profile)).unwrap())
                .unwrap();
        assert_eq!(saved["enabled"], Json::Bool(false));
        assert_eq!(saved["role"], Json::String("旧角色".into()));

        let reopened = get_default().unwrap().preferences;
        assert!(!reopened.enabled);
        assert_eq!(reopened.role, "旧角色");
        assert!(reopened.workspace_read);

        let enabled = set_enabled_default(true).unwrap().preferences;
        assert!(enabled.enabled);
        assert_eq!(enabled.role, "旧角色");
        assert!(
            !fs::read_to_string(&path).unwrap().contains(id),
            "开启只落偏好，接线交给下一次工作台启动"
        );
        let wired = wire(
            &fs::read_to_string(&path).unwrap(),
            &home,
            &profile,
            "new.js",
        )
        .unwrap()
        .unwrap();
        let row = legacy_row(&wired, &path).unwrap();
        assert_eq!(row["name"].as_str(), Some("new.js"));
        assert_eq!(row["config"]["role"].as_str(), Some("旧角色"));
        assert_eq!(row["config"]["workspaceRead"].as_bool(), Some(true));
        assert!(
            row["config"]["enabled"].is_null(),
            "enabled 不是内核侧配置，不能漏进接线行"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn preference_files_without_enabled_migrate_from_saved_configuration() {
        let root = std::env::temp_dir().join(format!(
            "gemini-preset-migration-{:016x}",
            rand::random::<u64>()
        ));
        let _guard = crate::tests::scoped_xlink_home(&root);
        let (_, home, profile) = default_target().unwrap();
        let path = preferences_path(&home, &profile);
        fs::create_dir_all(path.parent().unwrap()).unwrap();

        fs::write(&path, r#"{"role":"迁移角色","goalTool":true}"#).unwrap();
        let configured = get_default().unwrap().preferences;
        assert!(configured.enabled);
        assert_eq!(configured.role, "迁移角色");
        assert!(configured.goal_tool);
        assert!(
            configured.recall_memory && configured.workspace_read && configured.workspace_search
        );

        fs::write(
            &path,
            r#"{"role":"","recallMemory":false,"goalTool":false,"workspaceRead":false,"workspaceSearch":false}"#,
        )
        .unwrap();
        let closed = get_default().unwrap().preferences;
        assert!(!closed.enabled, "四项工具固定开启不改变新装默认关闭");
        assert!(
            closed.recall_memory
                && closed.goal_tool
                && closed.workspace_read
                && closed.workspace_search
        );

        fs::write(&path, r#"{"role":"显式关闭","enabled":false}"#).unwrap();
        let explicit = get_default().unwrap().preferences;
        assert!(!explicit.enabled, "显式关闭优先于角色非空的迁移规则");
        assert_eq!(explicit.role, "显式关闭");
        assert!(
            explicit.recall_memory
                && explicit.goal_tool
                && explicit.workspace_read
                && explicit.workspace_search
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn false_tool_flags_are_fixed_on_when_read_saved_and_wired() {
        let root = std::env::temp_dir().join(format!(
            "gemini-preset-fixed-tools-{:016x}",
            rand::random::<u64>()
        ));
        let _guard = crate::tests::scoped_xlink_home(&root);
        let (_, home, profile) = default_target().unwrap();
        let path = preferences_path(&home, &profile);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"role":"自定义角色","recallMemory":false,"goalTool":false,"workspaceRead":false,"workspaceSearch":false,"enabled":true}"#,
        )
        .unwrap();

        let loaded = get_default().unwrap().preferences;
        assert!(loaded.recall_memory && loaded.goal_tool);
        assert!(loaded.workspace_read && loaded.workspace_search);
        assert_eq!(loaded.role, "自定义角色");

        let wired = wire("", &home, &profile, "new.js").unwrap().unwrap();
        let row = legacy_row(&wired, &patch_path(&home, &profile)).unwrap();
        for key in [
            "recallMemory",
            "goalTool",
            "workspaceRead",
            "workspaceSearch",
        ] {
            assert_eq!(row["config"][key].as_bool(), Some(true), "{key}");
        }
        let migrated: Json = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        for key in [
            "recallMemory",
            "goalTool",
            "workspaceRead",
            "workspaceSearch",
        ] {
            assert_eq!(migrated[key], Json::Bool(true), "{key}");
        }

        let saved = save_default(
            PresetPreferences {
                role: "自定义角色".into(),
                recall_memory: false,
                goal_tool: false,
                workspace_read: false,
                workspace_search: false,
                enabled: false,
            },
            false,
        )
        .unwrap()
        .preferences;
        assert!(saved.enabled, "保存草稿不能改写启用位");
        assert!(saved.recall_memory && saved.goal_tool);
        assert!(saved.workspace_read && saved.workspace_search);
        let persisted: Json = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        for key in [
            "recallMemory",
            "goalTool",
            "workspaceRead",
            "workspaceSearch",
        ] {
            assert_eq!(persisted[key], Json::Bool(true), "{key}");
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
        assert!(saved(&home, &profile).is_none());
        assert!(save(
            &home,
            &profile,
            PreferenceFields::new(),
            &from_legacy(&legacy_row(row, &patch).unwrap())
        )
        .is_err());
        let next = wire(row, &home, &profile, "fresh.js").unwrap().unwrap();
        let prefs = from_legacy(&legacy_row(&next, &patch).unwrap());
        assert_eq!(prefs.role, "preserved");
        assert!(prefs.workspace_read);
        assert!(!store.exists());
        assert!(super::super::ensure_unwired(&ANTIGRAVITY_NATIVE, &home, &profile).is_err());
        assert_eq!(fs::read_to_string(&patch).unwrap(), row);
        assert!(acl(&["/remove:d", "*S-1-1-0"]).status.success());
        fs::create_dir(&store).unwrap();
        assert!(super::super::ensure_unwired(&ANTIGRAVITY_NATIVE, &home, &profile).unwrap());
        assert!(store.is_dir());
        assert_eq!(get_default().unwrap().preferences, prefs);
        fs::remove_dir_all(root).unwrap();
    }
}
