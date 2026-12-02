//! ACP 会话与开关的本地缓存。
//!
//! 边界（设计稿 §4）：只存 `schemaVersion`、本地会话 ID、ACP session ID、项目根、
//! 已确认的配置显示值与可见历史，**不存原始日志帧、工具完整输出或隐藏推理**。
//! 服务端仍是原始会话的事实来源；停用不清缓存，删除本地记录也不删官方会话。

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::broker::is_native;
use crate::shell::paths::ShellMode;

pub(crate) const SCHEMA_VERSION: u32 = 1;
const MAX_SESSIONS: usize = 50;
const MAX_TRANSCRIPT: usize = 400;
const MAX_TEXT_CHARS: usize = 20_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct Config {
    pub(crate) schema_version: u32,
    pub(crate) enabled: bool,
    pub(crate) cli_path: Option<String>,
    pub(crate) cli_version: Option<String>,
    /// 用户在项目确认框里明确选择“记住”的项目；只用于免去重复确认。
    pub(crate) approved_projects: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            enabled: false,
            cli_path: None,
            cli_version: None,
            approved_projects: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct SessionRecord {
    pub(crate) id: String,
    pub(crate) acp_session_id: Option<String>,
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

fn native_usage_file() -> std::path::PathBuf {
    crate::shell::paths::acp_dir(ShellMode::current()).join("native-usage.json")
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

/// 原生会话的上下文占用快照（`usage_update` 的 used/size，不是账单 token）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct NativeUsage {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) project: String,
    pub(crate) used: u64,
    pub(crate) size: u64,
    pub(crate) updated_at: u64,
}

pub(crate) fn load_native_usage() -> Vec<NativeUsage> {
    std::fs::read_to_string(native_usage_file())
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<NativeUsage>>(&raw).ok())
        .unwrap_or_default()
}

pub(super) fn upsert_native_usage(entry: NativeUsage) -> Result<(), String> {
    static WRITE: Mutex<()> = Mutex::new(());
    let _guard = crate::lock(&WRITE);
    let path = native_usage_file();
    let mut entries = load_native_usage();
    entries.retain(|item| item.id != entry.id);
    entries.push(entry);
    entries.sort_by_key(|item| std::cmp::Reverse(item.updated_at));
    entries.truncate(50);
    ensure_parent(&path)?;
    let bytes = serde_json::to_vec_pretty(&entries)
        .map_err(|error| format!("序列化上下文用量失败：{error}"))?;
    crate::shell::process::atomic_write(&path, &bytes)
        .map_err(|error| format!("写入上下文用量失败：{error}"))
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
    let mut records = load_records(&sessions_file());
    records.extend(load_records(
        &sessions_file().with_file_name("native-bindings.json"),
    ));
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
    if records.iter().any(|record| is_native(&record.id)) {
        save_records(
            &path.with_file_name("native-bindings.json"),
            records
                .iter()
                .filter(|record| is_native(&record.id))
                .cloned()
                .collect(),
        )?;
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
        let config = Config {
            enabled: true,
            cli_path: Some("/opt/agy".to_string()),
            ..Config::default()
        };
        save_config(&config).expect("save config");
        let loaded = load_config();
        assert!(loaded.enabled);
        assert_eq!(loaded.cli_path.as_deref(), Some("/opt/agy"));
        assert_eq!(loaded.schema_version, SCHEMA_VERSION);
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

    #[test]
    fn native_usage_round_trips_under_the_scoped_home() {
        let home = temp_home("native-usage");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let entry = NativeUsage {
            id: "native-1".to_string(),
            title: "demo".to_string(),
            project: "/tmp/demo".to_string(),
            used: 10,
            size: 20,
            updated_at: 1,
        };
        upsert_native_usage(entry).expect("save usage");
        let loaded = load_native_usage();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].used, 10);
        assert_eq!(loaded[0].size, 20);
        let _ = std::fs::remove_dir_all(&home);
    }
}
