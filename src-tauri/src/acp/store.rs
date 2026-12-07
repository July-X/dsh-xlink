//! ACP 会话与开关的本地缓存。
//!
//! 边界（设计稿 §4）：只存 `schemaVersion`、本地会话 ID、ACP session ID、项目根、
//! 已确认的配置显示值与可见历史，**不存原始日志帧、工具完整输出或隐藏推理**。
//! 服务端仍是原始会话的事实来源；停用不清缓存，删除本地记录也不删官方会话。

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::broker::is_native;
use crate::shell::paths::ShellMode;

pub(crate) const SCHEMA_VERSION: u32 = 1;
const MAX_SESSIONS: usize = 50;
const MAX_TRANSCRIPT: usize = 400;
const MAX_TEXT_CHARS: usize = 20_000;
const NATIVE_BINDINGS_FILE: &str = "native-bindings.json";
const NATIVE_RECOVERY_FILE: &str = "native-bindings-recovery.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct Config {
    pub(crate) schema_version: u32,
    pub(crate) enabled: bool,
    pub(crate) cli_path: Option<String>,
    pub(crate) cli_version: Option<String>,
    /// 用户在项目确认框里明确选择“记住”的项目；只用于免去重复确认。
    pub(crate) approved_projects: Vec<String>,
    /// 最近一次 Gemini 会话失败；只存分类、时间与本地绑定，不存 CLI 原文。
    pub(crate) last_failure: Option<FailureRecord>,
    /// 最近一次连接验证的登录结论（`signed_in` / `needs_login`）。
    /// XLink 不接管 OAuth，这里只记录官方 CLI 返回的结果；只对保存时的
    /// CLI 路径与版本有效，二者变化时必须清空。
    #[serde(default)]
    pub(crate) login_state: Option<String>,
    /// 上述结论的 Unix 时间戳（秒）；与 `login_state` 同存同清。
    #[serde(default)]
    pub(crate) login_verified_at: Option<u64>,
}

/// 设置页诊断卡只展示分类与时间。分类是固定枚举，避免把 CLI 原文落盘。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FailureRecord {
    pub(crate) kind: String,
    /// Unix 时间戳（秒），前端按本地时区展示。
    pub(crate) at: u64,
    /// 记录失败的本地绑定；用于在切换到其他会话时清掉陈旧提示。
    #[serde(default)]
    pub(crate) binding: Option<String>,
}

/// 重启后最多保留一天的最近失败；更早的提示视为过期。
const FAILURE_TTL_SECS: u64 = 24 * 60 * 60;

impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            enabled: false,
            cli_path: None,
            cli_version: None,
            approved_projects: Vec::new(),
            last_failure: None,
            login_state: None,
            login_verified_at: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct SessionRecord {
    pub(crate) id: String,
    pub(crate) acp_session_id: Option<String>,
    pub(crate) full_access: bool,
    pub(crate) project: String,
    pub(crate) title: String,
    pub(crate) updated_at: u64,
    pub(crate) config_values: BTreeMap<String, String>,
    pub(crate) transcript: Vec<Entry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct Entry {
    pub(crate) id: String,
    /// `user` / `agent` / `tool` / `note`。
    pub(crate) role: String,
    pub(crate) text: String,
    pub(crate) tool: Option<ToolEntry>,
    pub(crate) at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct ToolEntry {
    pub(crate) title: String,
    pub(crate) status: String,
}

#[derive(Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct SessionsFile {
    schema_version: u32,
    sessions: Vec<SessionRecord>,
}

fn config_file() -> std::path::PathBuf {
    crate::shell::paths::acp_dir(ShellMode::current()).join("config.json")
}

fn sessions_file() -> std::path::PathBuf {
    crate::shell::paths::acp_dir(ShellMode::current()).join("sessions.json")
}

// 按内核鉴权 scope 分文件，避免切换实例时展示上一个实例的目录。
fn model_catalog_file(scope: &str) -> std::path::PathBuf {
    use sha2::{Digest, Sha256};
    let key = crate::shell::digest::hex(Sha256::digest(scope.as_bytes()));
    crate::shell::paths::acp_dir(ShellMode::current())
        .join("model-catalogs")
        .join(format!("{key}.json"))
}

pub(super) fn load_model_catalog(
    scope: &str,
    identity: &(String, Option<String>),
) -> Option<serde_json::Value> {
    let raw = std::fs::read(model_catalog_file(scope)).ok()?;
    let stored: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    (stored["identity"] == serde_json::json!(identity))
        .then(|| stored.get("catalog").cloned())
        .flatten()
}

pub(super) fn save_model_catalog(
    scope: &str,
    identity: &(String, Option<String>),
    catalog: serde_json::Value,
) -> Result<(), String> {
    let path = model_catalog_file(scope);
    ensure_parent(&path)?;
    let bytes = serde_json::to_vec(&serde_json::json!({"identity": identity, "catalog": catalog}))
        .map_err(|error| format!("序列化 Gemini 模型目录失败：{error}"))?;
    crate::shell::process::atomic_write(&path, &bytes)
        .map_err(|error| format!("保存 Gemini 模型目录失败：{error}"))
}

/// 读到损坏文件时改名留档再返回默认值：直接覆盖会静默丢掉用户的可见历史，
/// 而把解析错误当致命会让面板永远打不开。
fn quarantine_corrupt(path: &Path, reason: &str) {
    let note = format!(
        "ACP 缓存无法解析，已改名留档：{}（{reason}）",
        path.display()
    );
    crate::shell::shell_events::record("acp-cache", &note);
    let backup = path.with_extension("corrupt.json");
    let _ = std::fs::rename(path, backup);
}

pub(crate) fn load_config() -> Config {
    let path = config_file();
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                crate::shell::shell_events::record(
                    "acp-cache",
                    &format!("读取 ACP 配置失败：{error}；按默认（关闭）处理"),
                );
            }
            return Config::default();
        }
    };
    match serde_json::from_str::<Config>(&raw) {
        Ok(mut config) => {
            config.schema_version = SCHEMA_VERSION;
            let now = crate::shell::process::epoch_secs();
            config.last_failure = config.last_failure.filter(|failure| {
                failure.at > 0 && now.saturating_sub(failure.at) <= FAILURE_TTL_SECS
            });
            config
        }
        Err(error) => {
            quarantine_corrupt(&path, &error.to_string());
            Config::default()
        }
    }
}

pub(crate) fn save_config(config: &Config) -> Result<(), String> {
    let path = config_file();
    ensure_parent(&path)?;
    let mut value = config.clone();
    value.schema_version = SCHEMA_VERSION;
    let bytes = serde_json::to_vec_pretty(&value)
        .map_err(|error| format!("序列化 ACP 配置失败：{error}"))?;
    crate::shell::process::atomic_write(&path, &bytes)
        .map_err(|error| format!("写入 ACP 配置失败（{}）：{error}", path.display()))
}

pub(crate) fn load_sessions() -> Vec<SessionRecord> {
    let path = sessions_file();
    let mut records = load_records(&path);
    let mut native = load_records(&path.with_file_name(NATIVE_BINDINGS_FILE));
    let mut ids: HashSet<_> = native.iter().map(|record| record.id.clone()).collect();
    let mut sessions: HashSet<_> = native
        .iter()
        .filter_map(|record| record.acp_session_id.clone())
        .collect();
    for mut record in load_records(&path.with_file_name(NATIVE_RECOVERY_FILE)) {
        if !is_native(&record.id) || !ids.insert(record.id.clone()) {
            continue;
        }
        if record
            .acp_session_id
            .as_ref()
            .is_some_and(|id| !sessions.insert(id.clone()))
        {
            continue;
        }
        // The recovery file restores session ownership, not full-access consent.
        record.full_access = false;
        native.push(record);
    }
    records.extend(native);
    records
}

fn load_records(path: &Path) -> Vec<SessionRecord> {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(_) => return Vec::new(),
    };
    match serde_json::from_str::<SessionsFile>(&raw) {
        Ok(file) => file.sessions,
        Err(error) => {
            quarantine_corrupt(path, &error.to_string());
            Vec::new()
        }
    }
}

pub(crate) fn save_sessions(records: &[SessionRecord]) -> Result<(), String> {
    let path = sessions_file();
    save_records(
        &path,
        records
            .iter()
            .filter(|record| !is_native(&record.id))
            .cloned()
            .collect(),
    )?;
    let mut native: Vec<_> = records
        .iter()
        .filter(|record| is_native(&record.id))
        .cloned()
        .collect();
    let bindings = path.with_file_name(NATIVE_BINDINGS_FILE);
    let recovery = path.with_file_name(NATIVE_RECOVERY_FILE);
    if native.is_empty() && !bindings.exists() && !recovery.exists() {
        return Ok(());
    }
    // Invalidate the old snapshot before committing a rebind, deletion, or promotion.
    // An interrupted save may leave no recovery file, but cannot restore a superseded ID.
    match std::fs::remove_file(&recovery) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("无法更新 Gemini 会话恢复副本：{error}")),
    }
    save_records(&bindings, native.clone())?;
    for record in &mut native {
        record.full_access = false;
        record.transcript.clear();
    }
    if let Err(error) = save_records(&recovery, native) {
        crate::shell::shell_events::record("acp-cache", &error);
    }
    Ok(())
}

fn save_records(path: &Path, mut trimmed: Vec<SessionRecord>) -> Result<(), String> {
    ensure_parent(path)?;
    trimmed.sort_by_key(|record| std::cmp::Reverse(record.updated_at));
    // 面板只有缓存，原生绑定则是恢复原会话的唯一索引，不能按缓存上限驱逐。
    if path == sessions_file() {
        trimmed.truncate(MAX_SESSIONS);
    }
    for record in &mut trimmed {
        trim_transcript(&mut record.transcript);
    }
    let file = SessionsFile {
        schema_version: SCHEMA_VERSION,
        sessions: trimmed,
    };
    let bytes = serde_json::to_vec_pretty(&file)
        .map_err(|error| format!("序列化 ACP 会话失败：{error}"))?;
    crate::shell::process::atomic_write(path, &bytes)
        .map_err(|error| format!("写入 ACP 会话失败（{}）：{error}", path.display()))
}

pub(crate) fn trim_transcript(transcript: &mut Vec<Entry>) {
    let overflow = transcript.len().saturating_sub(MAX_TRANSCRIPT);
    if overflow > 0 {
        transcript.drain(..overflow);
    }
    for entry in transcript.iter_mut() {
        if entry.text.chars().count() > MAX_TEXT_CHARS {
            entry.text = entry.text.chars().take(MAX_TEXT_CHARS).collect();
        }
    }
}

fn ensure_parent(path: &Path) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Err(format!("ACP 缓存路径没有父目录：{}", path.display()));
    };
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("创建 ACP 缓存目录失败（{}）：{error}", parent.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_home(tag: &str) -> std::path::PathBuf {
        let home = std::env::temp_dir().join(format!(
            "dsh-xlink-acp-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("temp home");
        home
    }

    #[test]
    fn model_catalog_is_scoped_to_instance_and_cli_identity() {
        let home =
            std::env::temp_dir().join(format!("xlink-acp-catalog-{:016x}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        let current = ("/fixture/agy".to_owned(), Some("1.5.21".to_owned()));
        let updated = (current.0.clone(), Some("1.5.22".to_owned()));
        let catalog = serde_json::json!({"models":[{"id":"gemini-fixture"}]});
        save_model_catalog("dsh:fixture-a", &current, catalog.clone()).unwrap();
        assert_eq!(load_model_catalog("dsh:fixture-a", &current), Some(catalog));
        assert!(load_model_catalog("dsh:fixture-b", &current).is_none());
        assert!(load_model_catalog("dsh:fixture-a", &updated).is_none());
    }

    #[test]
    fn config_round_trips_under_the_scoped_home() {
        let home = temp_home("config");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let at = crate::shell::process::epoch_secs();
        let config = Config {
            enabled: true,
            cli_path: Some("/opt/agy".to_string()),
            last_failure: Some(FailureRecord {
                kind: "connection".to_string(),
                at,
                binding: Some("native-test".to_string()),
            }),
            login_state: Some("signed_in".to_string()),
            login_verified_at: Some(at),
            ..Config::default()
        };
        save_config(&config).expect("save config");
        let loaded = load_config();
        assert!(loaded.enabled);
        assert_eq!(loaded.cli_path.as_deref(), Some("/opt/agy"));
        assert_eq!(loaded.login_state.as_deref(), Some("signed_in"));
        assert_eq!(loaded.login_verified_at, Some(at));
        assert_eq!(
            loaded.last_failure,
            Some(FailureRecord {
                kind: "connection".to_string(),
                at,
                binding: Some("native-test".to_string()),
            })
        );
        assert_eq!(loaded.schema_version, SCHEMA_VERSION);

        save_config(&Config {
            last_failure: Some(FailureRecord {
                kind: "quota".to_string(),
                at: at.saturating_sub(FAILURE_TTL_SECS + 1),
                binding: None,
            }),
            ..Config::default()
        })
        .expect("save stale config");
        assert_eq!(
            load_config().last_failure,
            None,
            "启动时丢弃超过保留期的最近失败"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn config_without_login_fields_still_loads() {
        let home = temp_home("legacy-config");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let path = config_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{
  "schemaVersion": 1,
  "enabled": true,
  "cliPath": "/opt/agy",
  "cliVersion": "1.5.21",
  "approvedProjects": []
}"#,
        )
        .unwrap();
        let loaded = load_config();
        assert!(loaded.enabled);
        assert_eq!(loaded.login_state, None);
        assert_eq!(loaded.login_verified_at, None);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn native_recovery_only_fills_missing_bindings_and_cannot_restore_deleted_ids() {
        let home = temp_home("binding-recovery");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let mut record = SessionRecord {
            id: "native-original".into(),
            acp_session_id: Some("remote-original".into()),
            project: home.to_string_lossy().into_owned(),
            full_access: true,
            ..SessionRecord::default()
        };
        save_sessions(&[record.clone()]).unwrap();
        let primary = sessions_file().with_file_name(NATIVE_BINDINGS_FILE);
        assert!(load_sessions()[0].full_access);

        std::fs::write(&primary, b"corrupt").unwrap();
        let recovered = load_sessions().pop().unwrap();
        assert_eq!(recovered.acp_session_id, record.acp_session_id);
        assert!(!recovered.full_access);

        record.id = "native-promoted".into();
        save_records(&primary, vec![record.clone()]).unwrap();
        let loaded = load_sessions();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, record.id);

        record.acp_session_id = Some("remote-fresh".into());
        save_sessions(&[record.clone()]).unwrap();
        std::fs::remove_file(&primary).unwrap();
        let loaded = load_sessions();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].acp_session_id, record.acp_session_id);

        save_sessions(&[]).unwrap();
        std::fs::remove_file(&primary).unwrap();
        assert!(load_sessions().is_empty());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn sessions_are_trimmed_on_save() {
        let home = temp_home("sessions");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let record = SessionRecord {
            id: "s1".to_string(),
            project: "/tmp/demo".to_string(),
            title: "demo".to_string(),
            transcript: (0..MAX_TRANSCRIPT + 5)
                .map(|index| Entry {
                    id: format!("e{index}"),
                    role: "agent".to_string(),
                    text: "x".repeat(10),
                    tool: None,
                    at: 0,
                })
                .collect(),
            ..SessionRecord::default()
        };
        save_sessions(&[record]).expect("save sessions");
        let loaded = load_sessions();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].transcript.len(), MAX_TRANSCRIPT);
        let _ = std::fs::remove_dir_all(&home);
    }
}
