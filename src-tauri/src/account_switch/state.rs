//! 账号自动切换的非敏感状态文件：`shell/<mode>/account-switch/state.json`。
//! 只保存开关、顺序、暂停、冷却、floor、OpenCode active、冲突与最近结果；
//! 任何令牌或 API Key 均不得进入本文件。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub(crate) const DEFAULT_COOLDOWN_MS: u64 = 5 * 60 * 60 * 1000;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderLists {
    #[serde(default)]
    pub(crate) chatgpt: Vec<String>,
    #[serde(default)]
    pub(crate) opencode: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderCooldowns {
    #[serde(default)]
    pub(crate) chatgpt: HashMap<String, u64>,
    #[serde(default)]
    pub(crate) opencode: HashMap<String, u64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderTimestamps {
    #[serde(default)]
    pub(crate) chatgpt: Option<u64>,
    #[serde(default)]
    pub(crate) opencode: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SwitchResult {
    pub(crate) at: u64,
    pub(crate) provider: String,
    #[serde(default)]
    pub(crate) instance: Option<String>,
    #[serde(default)]
    pub(crate) from: Option<String>,
    #[serde(default)]
    pub(crate) to: Option<String>,
    pub(crate) reason: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SwitchState {
    #[serde(default)]
    pub(crate) enabled: bool,
    #[serde(default)]
    pub(crate) order: ProviderLists,
    #[serde(default)]
    pub(crate) paused: ProviderLists,
    #[serde(default)]
    pub(crate) cooldowns: ProviderCooldowns,
    /// OpenCode 当前全局 active 账号 ID；ChatGPT active 以 `openai::vault::Accounts.active` 为唯一真相。
    #[serde(default)]
    pub(crate) opencode_active: Option<String>,
    #[serde(default)]
    pub(crate) active_changed_at: ProviderTimestamps,
    #[serde(default)]
    pub(crate) floors: ProviderTimestamps,
    #[serde(default)]
    pub(crate) opencode_conflict: Option<String>,
    #[serde(default)]
    pub(crate) revision: u64,
    #[serde(default)]
    pub(crate) last_result: Option<SwitchResult>,
}

pub(crate) fn state_dir() -> PathBuf {
    let mode = crate::shell::settings::current_mode();
    crate::shell::paths::shell_dir(mode).join("account-switch")
}

pub(crate) fn state_file() -> PathBuf {
    state_dir().join("state.json")
}

pub(crate) fn load_state(path: &Path) -> Result<SwitchState, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(SwitchState::default())
        }
        Err(error) => {
            return Err(format!(
                "读取账号切换状态失败（{}）：{error}",
                path.display()
            ))
        }
    };
    serde_json::from_str(&text)
        .map_err(|error| format!("账号切换状态文件损坏（{}）：{error}", path.display()))
}

pub(crate) fn save_state(path: &Path, state: &SwitchState) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(state)
        .map_err(|error| format!("序列化账号切换状态失败：{error}"))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("创建账号切换目录失败（{}）：{error}", parent.display()))?;
    }
    crate::shell::atomic_write::atomic_write_private(path, &bytes)
        .map_err(|error| format!("写入账号切换状态失败（{}）：{error}", path.display()))
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// 按用户保存顺序合并当前 vault 的所有账号 ID：保留仍存在的顺序项，
/// 未记录的新账号按字典序追加在末尾。
pub(crate) fn effective_order(saved: &[String], existing: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(existing.len());
    for id in saved {
        if existing.iter().any(|item| item == id) && !out.contains(id) {
            out.push(id.clone());
        }
    }
    let mut rest: Vec<String> = existing
        .iter()
        .filter(|id| !out.contains(id))
        .cloned()
        .collect();
    rest.sort();
    out.extend(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_state_returns_default_and_corrupt_state_errors() {
        let dir = std::env::temp_dir().join(format!("xlink-acct-state-{}", now_ms()));
        let path = dir.join("state.json");
        assert_eq!(load_state(&path).unwrap(), SwitchState::default());

        let mut st = SwitchState::default();
        st.enabled = true;
        st.revision = 3;
        save_state(&path, &st).unwrap();
        assert_eq!(load_state(&path).unwrap(), st);

        std::fs::write(&path, "{broken json").unwrap();
        assert!(load_state(&path).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn effective_order_preserves_saved_and_appends_new() {
        let saved = vec!["b".into(), "gone".into(), "a".into(), "b".into()];
        let existing = vec!["c".into(), "a".into(), "b".into()];
        assert_eq!(effective_order(&saved, &existing), vec!["b", "a", "c"]);
    }
}
