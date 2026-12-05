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
    recall_memory: bool,
    goal_tool: bool,
    workspace_read: bool,
    workspace_search: bool,
    /// 用户是否在工作台模型菜单里启用 Gemini。旧版本没有这个字段，读取时按
    /// 「已经保存过角色或工具偏好」迁移为开启；新装默认关闭。
    enabled: bool,
}

/// 卡片显示的角色跟随状态。`source` 当前恒为 `dsh`：角色不再是 Gemini
/// 预设的独立配置，而是每轮从 DSH 当前 Agent 预设的 persona 读取。
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoleFollowView {
    source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    preset_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preset_name: Option<String>,
    persona_configured: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    persona_summary: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetView {
    #[serde(flatten)]
    preferences: PresetPreferences,
    follow: RoleFollowView,
    /// 旧版本写入 `xlink-gemini-preset.json` 的手填角色。文件保留、值不再发送；
    /// 卡片必须主动告诉用户它已停用，并允许一次性移除。
    #[serde(skip_serializing_if = "Option::is_none")]
    legacy_role: Option<String>,
    apply_state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    warning: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    recoverable: bool,
}

type PreferenceFields = JsonMap<String, Json>;
/// 预设文件里由当前版本维护的键（含 `enabled`）。旧 `role` 不在其中：它只作为
/// 历史数据保留，保存时不做任何改写。
const PREFERENCE_KEYS: [&str; 5] = [
    "recallMemory",
    "goalTool",
    "workspaceRead",
    "workspaceSearch",
    "enabled",
];
/// 接线行里需要摘掉的旧键：`role` 只在这里出现，不会再写回。`enabled` 只决定
/// 接线与否，不是内核侧配置。
const ROW_CONFIG_KEYS: [&str; 6] = [
    "role",
    "recallMemory",
    "goalTool",
    "workspaceRead",
    "workspaceSearch",
    "enabled",
];
const LEGACY_ROLE_KEY: &str = "role";
const LEGACY_ROLE_RETIRED_KEY: &str = "legacyRoleRetired";

#[derive(Debug)]
struct SavedPreferences {
    fields: PreferenceFields,
    effective: PresetPreferences,
    legacy_role: Option<String>,
    legacy_role_retired: bool,
}

/// 旧接线行或旧偏好里读出的角色。`preferences` 不含角色，`role` 只用于识别
/// 历史自定义值并提示迁移。
#[derive(Debug, Default)]
struct LegacyPreferences {
    preferences: PresetPreferences,
    role: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct FollowedPersona {
    preset_id: Option<String>,
    preset_name: Option<String>,
    persona: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PresetDefinition {
    name: Option<String>,
    plugins: Value,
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
        // 角色跟随 DSH 后不再进入预设指纹；显式版本串让旧主机算出的
        // 「角色 + 工具」摘要必然落到待重启，提醒用户重启工作台加载新主机。
        digest.update(b"dsh-role-follow-v1");
        // 四项固定开启；旧接线里的 false 不能让应用状态永远停在「待重启」。
        digest.update([1u8; 4]);
        crate::shell::digest::hex(digest.finalize())
    }

    /// 旧版本没有 `enabled` 字段：只要用户保存过角色、记忆或任一工具，就视为
    /// 他们此前确实在使用 Gemini，迁移为开启。空行（旧版本无条件写入的接线）
    /// 迁移为关闭，由 `wire` 摘除。
    fn has_config(&self, legacy_role: &str) -> bool {
        !legacy_role.trim().is_empty()
            || self.recall_memory
            || self.goal_tool
            || self.workspace_read
            || self.workspace_search
    }

    /// 接线行只携带工具配置；`enabled` 由接线本身表达，角色不再写入。
    fn row_config_matches(&self, other: &Self) -> bool {
        self.recall_memory == other.recall_memory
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
    let fallback = legacy
        .as_ref()
        .map(|legacy| legacy.preferences.clone())
        .unwrap_or_default();
    let fallback_role = legacy
        .as_ref()
        .map(|legacy| legacy.role.as_str())
        .unwrap_or_default();
    let saved = load(&home, &profile, &fallback, fallback_role);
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
    let saved = saved.as_ref().ok().and_then(|saved| saved.as_ref());
    let preferences = saved
        .map(|saved| saved.effective.clone())
        .unwrap_or_else(|| {
            legacy
                .as_ref()
                .map(|legacy| legacy.preferences.clone())
                .unwrap_or_default()
        })
        .fixed_tools();
    let legacy_role = match saved {
        Some(saved) if saved.legacy_role_retired => None,
        Some(saved) => saved.legacy_role.clone(),
        None => legacy
            .as_ref()
            .ok()
            .map(|legacy| legacy.role.clone())
            .filter(|role| !role.is_empty()),
    };
    let follow = followed_persona_default(&home, &profile);
    Ok(view(
        &scope,
        &profile,
        preferences,
        legacy_role,
        follow,
        (!warning.is_empty()).then_some(warning),
        recoverable,
    ))
}

pub(crate) fn save_default(
    mut preferences: PresetPreferences,
    recover: bool,
    retire_legacy_role: bool,
) -> Result<PresetView, String> {
    let _guard = crate::lock(&PATCH_MUTATION);
    let (scope, home, profile) = default_target()?;
    let patch = read_patch(&home, &profile)?;
    let legacy = from_legacy(&preference_row(&patch, &home, &profile)?);
    let (mut fields, warning, enabled, retired_before) =
        match load(&home, &profile, &legacy.preferences, &legacy.role) {
            Ok(_) if recover => return Err("预设文件已变化，请重新读取后保存".into()),
            Ok(saved) => {
                let enabled = saved
                    .as_ref()
                    .map(|saved| saved.effective.enabled)
                    .unwrap_or(legacy.preferences.enabled);
                let retired = saved
                    .as_ref()
                    .is_some_and(|saved| saved.legacy_role_retired);
                (
                    saved.map(|saved| saved.fields).unwrap_or_default(),
                    None,
                    enabled,
                    retired,
                )
            }
            Err(ReadFailure {
                invalid_bytes: Some(bytes),
                ..
            }) if recover => {
                let path = preferences_path(&home, &profile);
                let backup =
                    path.with_extension(format!("json.corrupt-{:032x}", rand::random::<u128>()));
                crate::shell::atomic_write::atomic_write_private(&backup, &bytes).map_err(
                    |error| {
                        format!(
                            "保留损坏的 Gemini 预设失败（{}）：{error}；原文件未替换",
                            backup.display()
                        )
                    },
                )?;
                (
                    PreferenceFields::new(),
                    Some(format!("损坏的原预设已保留在 {}", backup.display())),
                    legacy.preferences.enabled,
                    false,
                )
            }
            Err(failure) => return Err(failure.message),
        };
    // 启用开关有独立命令；保存草稿不能顺带改写它。这样即使面板里拿着旧的
    // 草稿对象保存，也不会把用户刚拨的开关拨回去。
    preferences.enabled = enabled;
    preferences = preferences.fixed_tools();
    let retired = retire_legacy_role || retired_before;
    if retired {
        fields.remove(LEGACY_ROLE_KEY);
        fields.insert(LEGACY_ROLE_RETIRED_KEY.into(), Json::Bool(true));
    } else {
        carry_legacy_role(&mut fields, &legacy.role);
    }
    let legacy_role = (!retired)
        .then(|| {
            fields
                .get(LEGACY_ROLE_KEY)
                .and_then(Json::as_str)
                .map(str::trim)
                .filter(|role| !role.is_empty())
                .map(str::to_owned)
        })
        .flatten();
    let follow = followed_persona_default(&home, &profile);
    save(&home, &profile, fields, &preferences)?;
    Ok(view(
        &scope,
        &profile,
        preferences,
        legacy_role,
        follow,
        warning,
        false,
    ))
}

/// 只改写启用位。历史角色与固定工具配置原样保留，不进入这条命令。
pub(crate) fn set_enabled_default(enabled: bool) -> Result<PresetView, String> {
    let _guard = crate::lock(&PATCH_MUTATION);
    let (scope, home, profile) = default_target()?;
    let patch = read_patch(&home, &profile)?;
    let legacy = from_legacy(&preference_row(&patch, &home, &profile)?);
    let (mut fields, mut preferences, retired) =
        match load(&home, &profile, &legacy.preferences, &legacy.role) {
            Ok(saved) => {
                let fields = saved
                    .as_ref()
                    .map(|saved| saved.fields.clone())
                    .unwrap_or_default();
                let retired = saved
                    .as_ref()
                    .is_some_and(|saved| saved.legacy_role_retired);
                (
                    fields,
                    saved
                        .map(|saved| saved.effective)
                        .unwrap_or_else(|| legacy.preferences.clone()),
                    retired,
                )
            }
            Err(failure) => return Err(failure.message),
        };
    preferences.enabled = enabled;
    preferences = preferences.fixed_tools();
    if !retired {
        carry_legacy_role(&mut fields, &legacy.role);
    }
    let legacy_role = (!retired)
        .then(|| {
            fields
                .get(LEGACY_ROLE_KEY)
                .and_then(Json::as_str)
                .map(str::trim)
                .filter(|role| !role.is_empty())
                .map(str::to_owned)
        })
        .flatten();
    let follow = followed_persona_default(&home, &profile);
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
    Ok(view(
        &scope,
        &profile,
        preferences,
        legacy_role,
        follow,
        None,
        false,
    ))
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
    legacy_role: Option<String>,
    follow: FollowedPersona,
    warning: Option<String>,
    recoverable: bool,
) -> PresetView {
    let preferences = preferences.fixed_tools();
    let apply_state = match super::bridge::applied_preset(scope, profile) {
        Some(applied) if applied == preferences.fingerprint() => "applied",
        Some(_) => "pendingRestart",
        None => "awaitingWorkbench",
    };
    let persona = follow.persona.trim();
    PresetView {
        preferences,
        follow: RoleFollowView {
            source: "dsh",
            preset_id: follow.preset_id,
            preset_name: follow.preset_name,
            persona_configured: !persona.is_empty(),
            persona_summary: (!persona.is_empty()).then(|| persona_summary(persona)),
        },
        legacy_role,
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
    legacy_role: &str,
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
        let file_role = fields
            .get(LEGACY_ROLE_KEY)
            .and_then(Json::as_str)
            .map(str::trim)
            .filter(|role| !role.is_empty())
            .map(str::to_owned);
        let role = if fields.contains_key(LEGACY_ROLE_KEY) {
            file_role
        } else {
            (!legacy_role.trim().is_empty()).then(|| legacy_role.trim().to_owned())
        };
        let retired = fields.get(LEGACY_ROLE_RETIRED_KEY).and_then(Json::as_bool) == Some(true);
        // 旧版本没有这个键。旧文件的迁移规则（2026-12）：已经有角色、记忆或
        // 任一工具偏好 → 开启；其余（含旧版本无条件写入的空行）→ 关闭。
        if !fields.contains_key("enabled") {
            effective.enabled = effective.has_config(role.as_deref().unwrap_or_default());
        }
        // 固定开启必须在启用位迁移之后执行：has_config() 读的是旧文件里的原值，
        // 不能被强制开启后的 true 反向影响「新装默认关闭」。
        effective = effective.fixed_tools();
        Ok(SavedPreferences {
            fields,
            effective,
            legacy_role: role,
            legacy_role_retired: retired,
        })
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

/// 旧接线行里的角色只搬进偏好文件一次，供卡片提示与用户显式移除；它不会
/// 被任何发送路径读取，也不算 Gemini 预设的角色真值。
fn carry_legacy_role(fields: &mut PreferenceFields, legacy_role: &str) {
    let role = legacy_role.trim();
    if role.is_empty()
        || fields.contains_key(LEGACY_ROLE_KEY)
        || fields.get(LEGACY_ROLE_RETIRED_KEY).and_then(Json::as_bool) == Some(true)
    {
        return;
    }
    fields.insert(LEGACY_ROLE_KEY.into(), Json::String(role.to_owned()));
}

fn followed_persona_default(home: &Path, profile: &str) -> FollowedPersona {
    // DSH 的组合顺序是 bundle → profile → home → CLI overlay；卡片只读得到前
    // 两层里的 profile 与 home，后者可能覆盖 selectedDefault / preset-*。
    let mut patches = Vec::new();
    for path in [patch_path(home, profile), home.join("cordis.patch.yml")] {
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return FollowedPersona::default(),
        };
        let Ok(value) = serde_yaml::from_str::<Value>(&text) else {
            return FollowedPersona::default();
        };
        // unwire 摘空后的文件、纯注释文件和空文件都解析成 Null；它们是合法的
        // 空层，要继续看下一层或回落 standard，而不是当作「没有跟随信息」。
        let mut parsed = match value {
            Value::Null => Vec::new(),
            Value::Sequence(rows) => rows,
            _ => return FollowedPersona::default(),
        };
        patches.append(&mut parsed);
    }
    let preset_dir = default_kernel_root()
        .map(|root| root.join("node_modules/@deepseek-ai/dsh-web-app/presets"));
    resolve_followed_persona(&patches, preset_dir.as_deref())
}

/// 当前实例实际使用的内核安装根。读不到时退化为「无跟随信息」，不阻断预设
/// 保存或启用；工作台卡片会显示未配置人设而不是报错。
fn default_kernel_root() -> Option<PathBuf> {
    let (family, id) = instance::resolve_default();
    let record = crate::shell::instance::load_record_from_disk(family, id)?;
    let legacy = crate::kernel::lifecycle::data_dir(&record.kernel_family);
    crate::kernel::kernel_adapter::resolve_install_root(&record, &legacy).ok()
}

fn resolve_followed_persona(patches: &[Value], preset_dir: Option<&Path>) -> FollowedPersona {
    let Some(preset_id) = selected_preset_id(patches) else {
        return FollowedPersona::default();
    };
    let definition =
        preset_override(patches, &preset_id).or_else(|| builtin_preset(preset_dir, &preset_id));
    let Some(definition) = definition else {
        return FollowedPersona {
            preset_id: Some(preset_id.clone()),
            preset_name: Some(preset_id),
            persona: String::new(),
        };
    };
    let name = definition.name.clone().unwrap_or_else(|| preset_id.clone());
    FollowedPersona {
        preset_id: Some(preset_id),
        preset_name: Some(name),
        persona: find_persona_prefix(&definition.plugins).unwrap_or_default(),
    }
}

/// DSH 的 `agent-preset-registry`：`selectedDefault` 优先，否则落到 `default`。
fn selected_preset_id(patches: &[Value]) -> Option<String> {
    let mut default = Some("standard".to_owned());
    let mut selected: Option<String> = None;
    for patch in patches {
        for row in patch_rows(patch) {
            if row["id"].as_str() != Some("agent-preset-registry") {
                continue;
            }
            let Some(config) = row["config"].as_mapping() else {
                continue;
            };
            if config.contains_key("default") {
                default = config
                    .get("default")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
            }
            if config.contains_key("selectedDefault") {
                selected = config
                    .get("selectedDefault")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
            }
        }
    }
    selected
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty())
        .or_else(|| {
            default
                .map(|id| id.trim().to_owned())
                .filter(|id| !id.is_empty())
        })
}

/// 一行 patch 自己的 id，或它 `insert` 的子行。
fn patch_rows(patch: &Value) -> Vec<&Value> {
    let mut rows = Vec::new();
    if let Some(inserted) = patch["insert"].as_sequence() {
        rows.extend(inserted.iter());
    }
    if patch["id"].as_str().is_some() {
        rows.push(patch);
    }
    rows
}

fn is_preset_row(row: &Value, preset_id: &str) -> bool {
    let target = format!("preset-{preset_id}");
    row["id"].as_str() == Some(target.as_str())
        || row
            .get("config")
            .and_then(|config| config.get("id"))
            .and_then(Value::as_str)
            == Some(preset_id)
}

fn preset_from_config(config: &Mapping) -> PresetDefinition {
    PresetDefinition {
        name: config
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned),
        plugins: config
            .get("plugins")
            .cloned()
            .unwrap_or(Value::Sequence(Vec::new())),
    }
}

/// profile patch 可以用同 id 的 `preset-*` 行整体覆盖预设配置；后写者赢。
fn preset_override(patches: &[Value], preset_id: &str) -> Option<PresetDefinition> {
    let mut found = None;
    for patch in patches {
        for row in patch_rows(patch) {
            if !is_preset_row(row, preset_id) {
                continue;
            }
            let Some(config) = row["config"].as_mapping() else {
                continue;
            };
            found = Some(preset_from_config(config));
        }
    }
    found
}

/// 内核自带预设按 `presets/*.patch.yml` 声明；profile 没有覆盖时从这里读。
fn builtin_preset(preset_dir: Option<&Path>, preset_id: &str) -> Option<PresetDefinition> {
    let dir = preset_dir?;
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "yml"))
        .collect();
    files.sort();
    for path in files {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(patches) = serde_yaml::from_str::<Vec<Value>>(&text) else {
            continue;
        };
        for patch in &patches {
            for row in patch_rows(patch) {
                if !is_preset_row(row, preset_id) {
                    continue;
                }
                if let Some(config) = row["config"].as_mapping() {
                    return Some(preset_from_config(config));
                }
            }
        }
    }
    None
}

/// 在当前预设的插件树里找 `@deepseek-ai/dsh-persona` 的 `config.prefix`。
/// 组合可以嵌套在 group 的 `config` 列表里，所以按数组递归；后出现的覆盖前面。
fn find_persona_prefix(value: &Value) -> Option<String> {
    let mut found = None;
    if let Some(items) = value.as_sequence() {
        for item in items {
            if let Some(prefix) = find_persona_prefix(item) {
                found = Some(prefix);
            }
        }
        return found;
    }
    let row = value.as_mapping()?;
    let is_persona = row.get("id").and_then(Value::as_str) == Some("persona")
        || row.get("name").and_then(Value::as_str) == Some("@deepseek-ai/dsh-persona");
    if is_persona {
        if let Some(prefix) = row
            .get("config")
            .and_then(|config| config.get("prefix"))
            .and_then(Value::as_str)
        {
            let prefix = prefix.trim();
            if !prefix.is_empty() {
                found = Some(prefix.to_owned());
            }
        }
    }
    if let Some(nested) = row.get("config").and_then(Value::as_sequence) {
        if let Some(prefix) = find_persona_prefix(&Value::Sequence(nested.clone())) {
            found = Some(prefix);
        }
    }
    found
}

fn persona_summary(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut summary: String = collapsed.chars().take(160).collect();
    if collapsed.chars().count() > 160 {
        summary.push('…');
    }
    summary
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

fn from_legacy(row: &Value) -> LegacyPreferences {
    let config = &row["config"];
    let role = config["role"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_owned();
    let mut preferences = PresetPreferences {
        recall_memory: config["recallMemory"].as_bool() == Some(true),
        goal_tool: config["goalTool"].as_bool() == Some(true),
        workspace_read: config["workspaceRead"].as_bool() == Some(true),
        workspace_search: config["workspaceSearch"].as_bool() == Some(true),
        enabled: false,
    };
    preferences.enabled = preferences.has_config(&role);
    LegacyPreferences { preferences, role }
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
    let saved = match load(home, profile, &legacy.preferences, &legacy.role) {
        Ok(saved) => saved,
        Err(failure) => {
            crate::shell::shell_events::record("gemini-preset", &failure.message);
            // Fall back in memory and keep the preference file byte for byte.
            if !legacy.preferences.enabled {
                return unwire(text, home, profile);
            }
            // 偏好文件损坏时仍按旧接线的工具配置继续启动；角色不再从这里读取。
            return write_row(
                text,
                entry,
                &active,
                row,
                &legacy.preferences.clone().fixed_tools(),
            );
        }
    };
    let desired = saved
        .as_ref()
        .map_or(&legacy.preferences, |saved| &saved.effective)
        .clone()
        .fixed_tools();
    if saved.is_some() || legacy.preferences.has_config(&legacy.role) {
        let mut fields = saved
            .as_ref()
            .map(|saved| saved.fields.clone())
            .unwrap_or_default();
        let retired = saved
            .as_ref()
            .is_some_and(|saved| saved.legacy_role_retired);
        // 缺失键或旧文件里的 false 都重写一次；这样磁盘上的偏好也迁移为固定开启。
        // 旧接线里的角色只搬一次到偏好文件供提示，之后不再参与发送或接线。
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
            .any(|key| fields.get(key) != Some(&Json::Bool(true)))
            || (!retired && !fields.contains_key(LEGACY_ROLE_KEY) && !legacy.role.is_empty())
            || (retired && fields.contains_key(LEGACY_ROLE_KEY));
        if migrate {
            if retired {
                fields.remove(LEGACY_ROLE_KEY);
            } else {
                carry_legacy_role(&mut fields, &legacy.role);
            }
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
    let role_cleared = active["config"].get("role").is_none();
    if active["name"].as_str() == Some(entry)
        && role_cleared
        && from_legacy(active).preferences.row_config_matches(desired)
    {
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
    if desired.has_config("") {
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
        load(home, profile, &PresetPreferences::default(), "")
            .unwrap()
            .map(|data| data.effective)
    }

    fn preset_fixture(root: &Path, files: &[(&str, &str)]) -> PathBuf {
        let dir = root.join("presets");
        fs::create_dir_all(&dir).unwrap();
        for (name, text) in files {
            fs::write(dir.join(name), text).unwrap();
        }
        dir
    }

    fn personas(patch: &str, dir: &Path) -> FollowedPersona {
        let patches: Vec<Value> = serde_yaml::from_str(patch).unwrap();
        resolve_followed_persona(&patches, Some(dir))
    }

    /// 在当前临时 Xlink home 里摆一个活动内核与预设文件，返回实例 home 和 profile。
    fn active_kernel_fixture(presets: &[(&str, &str)]) -> (PathBuf, String) {
        let (family, id) = instance::resolve_default();
        let version = "9.9.9";
        let mut record = crate::shell::instance::InstanceRecord::new(id, family, 3090, 1);
        record.kernel_version = Some(version.into());
        crate::shell::instance::save_record_to_disk(&record).unwrap();
        let kernel = paths::kernel_version_dir(family, version);
        let bin = kernel.join("node_modules/@deepseek-ai/dsh/lib/bin.js");
        fs::create_dir_all(bin.parent().unwrap()).unwrap();
        fs::write(&bin, "").unwrap();
        let preset_dir = kernel.join("node_modules/@deepseek-ai/dsh-web-app/presets");
        fs::create_dir_all(&preset_dir).unwrap();
        for (name, text) in presets {
            fs::write(preset_dir.join(name), text).unwrap();
        }
        let (_, home, profile) = default_target().unwrap();
        (home, profile)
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
        let old_view = get_default().unwrap();
        let old = old_view.preferences.clone();
        assert_eq!(old_view.legacy_role.as_deref(), Some("旧角色：#\n第二行"));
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
        assert!(row["config"]["role"].is_null(), "接线行不再保存角色");
        let row_prefs = from_legacy(&row).preferences;
        assert!(row_prefs.recall_memory && row_prefs.goal_tool);
        assert!(row_prefs.workspace_read && row_prefs.workspace_search);
        // 旧角色只搬进偏好文件一次，供卡片提示；发送路径不再读它。
        let migrated: Json =
            serde_json::from_str(&fs::read_to_string(preferences_path(&home, &profile)).unwrap())
                .unwrap();
        assert_eq!(migrated["role"], Json::String("旧角色：#\n第二行".into()));

        let reset = save_default(
            PresetPreferences {
                recall_memory: false,
                goal_tool: false,
                workspace_read: false,
                workspace_search: false,
                // 保存草稿不能顺带关闭启用位；这里刻意传旧值验证被忽略。
                enabled: false,
            },
            false,
            false,
        )
        .unwrap()
        .preferences;
        assert!(reset.enabled);
        assert!(reset.recall_memory);
        assert!(reset.goal_tool);
        assert!(reset.workspace_read);
        assert!(reset.workspace_search);
        assert_eq!(get_default().unwrap().preferences, reset);
        assert_eq!(
            get_default().unwrap().legacy_role.as_deref(),
            Some("旧角色：#\n第二行"),
            "普通保存不能静默覆盖旧角色"
        );
        let retired = save_default(reset.clone(), false, true).unwrap();
        assert_eq!(retired.legacy_role, None, "用户显式停用后才移除旧角色");
        let retired_file: Json =
            serde_json::from_str(&fs::read_to_string(preferences_path(&home, &profile)).unwrap())
                .unwrap();
        assert!(retired_file.get("role").is_none());
        assert_eq!(retired_file["legacyRoleRetired"], Json::Bool(true));
        // 旧角色已停用；接线行本身没有角色，`wire` 可以判定无需重写。
        assert!(from_legacy(&legacy_row(&reconnected, &path).unwrap())
            .preferences
            .row_config_matches(&reset));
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
        assert_eq!(partial.legacy_role.as_deref(), Some("partial"));
        assert!(partial.preferences.recall_memory);
        assert!(partial.preferences.goal_tool);
        assert!(partial.preferences.workspace_read);
        assert!(partial.preferences.workspace_search);
        assert!(partial.warning.is_none());
        let wired = wire(row, &home, &profile, "fresh.js").unwrap().unwrap();
        let actual = legacy_row(&wired, &patch_path).unwrap();
        assert_eq!(actual["filter"], Value::Bool(true));
        assert_eq!(actual["config"]["future"][0].as_str(), Some("a"));
        let actual_prefs = from_legacy(&actual).preferences;
        assert!(actual_prefs.workspace_read);
        assert!(actual_prefs.goal_tool);
        assert!(actual["config"]["role"].is_null(), "接线行不再保存角色");
        let updated = load(&home, &profile, &PresetPreferences::default(), "")
            .unwrap()
            .unwrap();
        assert_eq!(updated.fields["future"]["keep"], true);
        assert_eq!(updated.fields["workspaceRead"], true);
        assert_eq!(updated.fields["workspaceSearch"], true);
        save_default(PresetPreferences::default(), false, false).unwrap();
        let updated = load(&home, &profile, &PresetPreferences::default(), "")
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
        let refreshed_row = from_legacy(&legacy_row(&refreshed, &patch_path).unwrap()).preferences;
        assert!(refreshed_row.workspace_read);
        assert!(
            refreshed_row.recall_memory
                && refreshed_row.goal_tool
                && refreshed_row.workspace_search
        );
        assert!(fallback.recoverable);
        assert!(save_default(PresetPreferences::default(), false, false).is_err());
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
        let recovered = save_default(get_default().unwrap().preferences, true, false).unwrap();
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
        assert!(save_default(PresetPreferences::default(), true, false).is_err());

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
            assert!(save_default(PresetPreferences::default(), false, false)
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
        let migrated = get_default().unwrap();
        assert!(migrated.preferences.enabled);
        assert_eq!(migrated.legacy_role.as_deref(), Some("旧角色"));
        assert!(migrated.preferences.workspace_read);

        let disabled = set_enabled_default(false).unwrap();
        assert!(!disabled.preferences.enabled);
        assert_eq!(
            disabled.legacy_role.as_deref(),
            Some("旧角色"),
            "关闭只改启用位，旧角色必须保留"
        );
        assert!(disabled.preferences.workspace_read);
        assert!(!fs::read_to_string(&path).unwrap().contains(id));
        let saved: Json =
            serde_json::from_str(&fs::read_to_string(preferences_path(&home, &profile)).unwrap())
                .unwrap();
        assert_eq!(saved["enabled"], Json::Bool(false));
        assert_eq!(saved["role"], Json::String("旧角色".into()));

        let reopened = get_default().unwrap();
        assert!(!reopened.preferences.enabled);
        assert_eq!(reopened.legacy_role.as_deref(), Some("旧角色"));
        assert!(reopened.preferences.workspace_read);

        let enabled = set_enabled_default(true).unwrap();
        assert!(enabled.preferences.enabled);
        assert_eq!(enabled.legacy_role.as_deref(), Some("旧角色"));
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
        assert!(row["config"]["role"].is_null(), "接线行不再保存角色");
        assert_eq!(row["config"]["workspaceRead"].as_bool(), Some(true));
        assert!(
            row["config"]["enabled"].is_null(),
            "enabled 不是内核侧配置，不能漏进接线行"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn same_entry_still_strips_the_legacy_role_from_the_wire_row() {
        let root = std::env::temp_dir().join(format!(
            "gemini-preset-same-entry-role-{:016x}",
            rand::random::<u64>()
        ));
        let _guard = crate::tests::scoped_xlink_home(&root);
        let (_, home, profile) = default_target().unwrap();
        let path = patch_path(&home, &profile);
        let row = "- insert:\n    - id: xlink-antigravity-native\n      name: old.js\n      config: {role: 旧角色, recallMemory: true, goalTool: true, workspaceRead: true, workspaceSearch: true}\n";
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, row).unwrap();

        // entry 与四项工具都已一致，但旧接线行还残留 role：必须重写这一行。
        let next = wire(row, &home, &profile, "old.js")
            .unwrap()
            .expect("role 残留不能被短路放过");
        let active = legacy_row(&next, &path).unwrap();
        assert_eq!(active["name"].as_str(), Some("old.js"));
        assert!(
            active["config"]["role"].is_null(),
            "旧 role 必须从接线行摘掉"
        );
        assert_eq!(active["config"]["workspaceSearch"].as_bool(), Some(true));

        // role 摘干净后，同 entry 且工具一致才允许短路。
        assert!(wire(&next, &home, &profile, "old.js").unwrap().is_none());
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
        let configured = get_default().unwrap();
        assert!(configured.preferences.enabled);
        assert_eq!(configured.legacy_role.as_deref(), Some("迁移角色"));
        assert!(configured.preferences.goal_tool);
        assert!(
            configured.preferences.recall_memory
                && configured.preferences.workspace_read
                && configured.preferences.workspace_search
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
        let explicit = get_default().unwrap();
        assert!(
            !explicit.preferences.enabled,
            "显式关闭优先于角色非空的迁移规则"
        );
        assert_eq!(explicit.legacy_role.as_deref(), Some("显式关闭"));
        assert!(
            explicit.preferences.recall_memory
                && explicit.preferences.goal_tool
                && explicit.preferences.workspace_read
                && explicit.preferences.workspace_search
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

        let loaded = get_default().unwrap();
        assert!(loaded.preferences.recall_memory && loaded.preferences.goal_tool);
        assert!(loaded.preferences.workspace_read && loaded.preferences.workspace_search);
        assert_eq!(loaded.legacy_role.as_deref(), Some("自定义角色"));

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
                recall_memory: false,
                goal_tool: false,
                workspace_read: false,
                workspace_search: false,
                enabled: false,
            },
            false,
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

    #[test]
    fn role_follows_the_selected_dsh_preset_and_switches_with_it() {
        let root = std::env::temp_dir().join(format!(
            "gemini-persona-switch-{:016x}",
            rand::random::<u64>()
        ));
        let dir = preset_fixture(
            &root,
            &[
                (
                    "standard.patch.yml",
                    "- insert:\n    - id: preset-standard\n      name: '@deepseek-ai/dsh-agent-preset'\n      config:\n        id: standard\n        name: STANDARD\n        plugins:\n          - id: persona\n            name: '@deepseek-ai/dsh-persona'\n            config: {prefix: STANDARD_PERSONA}\n",
                ),
                (
                    "ptc.patch.yml",
                    "- insert:\n    - id: preset-ptc\n      name: '@deepseek-ai/dsh-agent-preset'\n      config:\n        id: ptc\n        name: PTC\n        plugins:\n          - id: time-context\n          - id: persona\n            name: '@deepseek-ai/dsh-persona'\n            config:\n              prefix: >-\n                PTC_PERSONA\n                第二行\n",
                ),
            ],
        );
        let standard = "- id: agent-preset-registry\n  config:\n    default: standard\n    selectedDefault: standard\n";
        let followed = personas(standard, &dir);
        assert_eq!(followed.preset_id.as_deref(), Some("standard"));
        assert_eq!(followed.preset_name.as_deref(), Some("STANDARD"));
        assert_eq!(followed.persona, "STANDARD_PERSONA");

        let ptc = standard.replace("selectedDefault: standard", "selectedDefault: ptc");
        let followed = personas(&ptc, &dir);
        assert_eq!(followed.preset_id.as_deref(), Some("ptc"));
        assert_eq!(followed.preset_name.as_deref(), Some("PTC"));
        assert_eq!(followed.persona, "PTC_PERSONA 第二行");

        // home 层在 profile 之后应用：同一 id 的后写覆盖必须生效。
        let home_override =
            "- id: agent-preset-registry\n  config:\n    selectedDefault: standard\n";
        let followed = personas(&format!("{ptc}{home_override}"), &dir);
        assert_eq!(followed.preset_id.as_deref(), Some("standard"));
        assert_eq!(followed.persona, "STANDARD_PERSONA");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn follow_info_reads_the_active_kernel_and_profile_patch() {
        let root = std::env::temp_dir().join(format!(
            "gemini-persona-active-{:016x}",
            rand::random::<u64>()
        ));
        let _scope = crate::tests::scoped_xlink_home(&root);
        let (home, profile) = active_kernel_fixture(&[(
            "ptc.patch.yml",
            "- insert:\n    - id: preset-ptc\n      name: '@deepseek-ai/dsh-agent-preset'\n      config:\n        id: ptc\n        name: PTC\n        plugins:\n          - id: persona\n            name: '@deepseek-ai/dsh-persona'\n            config: {prefix: PERSONA_FROM_KERNEL}\n",
        )]);
        let patch = patch_path(&home, &profile);
        fs::create_dir_all(patch.parent().unwrap()).unwrap();
        fs::write(
            &patch,
            "- id: agent-preset-registry\n  config:\n    selectedDefault: ptc\n",
        )
        .unwrap();

        let view = get_default().unwrap();
        assert_eq!(view.follow.source, "dsh");
        assert_eq!(view.follow.preset_id.as_deref(), Some("ptc"));
        assert_eq!(view.follow.preset_name.as_deref(), Some("PTC"));
        assert!(view.follow.persona_configured);
        assert_eq!(
            view.follow.persona_summary.as_deref(),
            Some("PERSONA_FROM_KERNEL")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn empty_or_comment_patch_falls_back_to_standard_persona() {
        let root = std::env::temp_dir().join(format!(
            "gemini-persona-empty-layer-{:016x}",
            rand::random::<u64>()
        ));
        let _scope = crate::tests::scoped_xlink_home(&root);
        let (home, profile) = active_kernel_fixture(&[(
            "standard.patch.yml",
            "- insert:\n    - id: preset-standard\n      name: '@deepseek-ai/dsh-agent-preset'\n      config:\n        id: standard\n        name: STANDARD\n        plugins:\n          - id: persona\n            name: '@deepseek-ai/dsh-persona'\n            config: {prefix: STANDARD_PERSONA}\n",
        )]);
        let patch = patch_path(&home, &profile);
        fs::create_dir_all(patch.parent().unwrap()).unwrap();
        for text in ["", "# profile 暂时为空\n", "[]\n", "---\n# 仅注释\n"] {
            fs::write(&patch, text).unwrap();
            let view = get_default().unwrap();
            assert_eq!(
                view.follow.preset_id.as_deref(),
                Some("standard"),
                "{text:?}"
            );
            assert_eq!(view.follow.preset_name.as_deref(), Some("STANDARD"));
            assert!(view.follow.persona_configured, "{text:?}");
            assert_eq!(
                view.follow.persona_summary.as_deref(),
                Some("STANDARD_PERSONA"),
                "{text:?}"
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_persona_means_default_behavior_and_profile_override_wins() {
        let root = std::env::temp_dir().join(format!(
            "gemini-persona-empty-{:016x}",
            rand::random::<u64>()
        ));
        let dir = preset_fixture(
            &root,
            &[(
                "minimal.patch.yml",
                "- insert:\n    - id: preset-minimal\n      name: '@deepseek-ai/dsh-agent-preset'\n      config:\n        id: minimal\n        name: MINIMAL\n        plugins:\n          - id: time-context\n",
            )],
        );
        let patch = "- id: agent-preset-registry\n  config:\n    selectedDefault: minimal\n";
        let followed = personas(patch, &dir);
        assert_eq!(followed.preset_id.as_deref(), Some("minimal"));
        assert_eq!(followed.preset_name.as_deref(), Some("MINIMAL"));
        assert!(followed.persona.is_empty());

        // profile 用同 id 的 preset-* 行整体覆盖时，跟随覆盖后的人设。
        let overridden = format!(
            "{patch}- id: preset-minimal\n  config:\n    id: minimal\n    name: 覆盖后的预设\n    plugins:\n      - id: persona\n        name: '@deepseek-ai/dsh-persona'\n        config:\n          prefix: OVERRIDE_PERSONA\n"
        );
        let followed = personas(&overridden, &dir);
        assert_eq!(followed.preset_name.as_deref(), Some("覆盖后的预设"));
        assert_eq!(followed.persona, "OVERRIDE_PERSONA");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn persona_summary_is_single_line_and_bounded() {
        let summary = persona_summary(&format!("{}\n{}", "角".repeat(200), "色".repeat(20)));
        assert!(summary.starts_with('角'));
        assert!(summary.ends_with('…'));
        assert!(!summary.contains('\n'));
        assert_eq!(summary.chars().count(), 161);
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
            &from_legacy(&legacy_row(row, &patch).unwrap()).preferences
        )
        .is_err());
        let next = wire(row, &home, &profile, "fresh.js").unwrap().unwrap();
        let wired_row = legacy_row(&next, &patch).unwrap();
        assert!(wired_row["config"]["role"].is_null());
        let prefs = from_legacy(&wired_row).preferences;
        assert!(prefs.workspace_read);
        assert!(!store.exists());
        assert!(super::super::ensure_unwired(&ANTIGRAVITY_NATIVE, &home, &profile).is_err());
        assert_eq!(fs::read_to_string(&patch).unwrap(), row);
        assert!(acl(&["/remove:d", "*S-1-1-0"]).status.success());
        fs::create_dir(&store).unwrap();
        assert!(super::super::ensure_unwired(&ANTIGRAVITY_NATIVE, &home, &profile).unwrap());
        assert!(store.is_dir());
        let final_view = get_default().unwrap();
        assert_eq!(final_view.preferences, prefs);
        assert_eq!(
            final_view.legacy_role.as_deref(),
            Some("preserved"),
            "偏好文件不可读时仍提示旧角色已停用，不静默丢失"
        );
        fs::remove_dir_all(root).unwrap();
    }
}
