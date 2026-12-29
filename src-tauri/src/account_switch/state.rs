//! 账号自动切换的非敏感状态文件：`shell/<mode>/account-switch/state.json`。
//! 只保存开关、顺序、暂停、冷却、floor、OpenCode active、冲突与最近结果；
//! 任何令牌或 API Key 均不得进入本文件。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::broker::Provider;

pub(crate) const DEFAULT_COOLDOWN_MS: u64 = 5 * 60 * 60 * 1000;
pub(crate) const MAX_OWNED_KEY_HASHES: usize = 64;
pub(crate) const USAGE_GUARD_DEFAULT_PERCENT: u8 = 80;
pub(crate) const USAGE_GUARD_5H_MS: u64 = 5 * 60 * 60 * 1000;
pub(crate) const USAGE_GUARD_7D_MS: u64 = 7 * 24 * 60 * 60 * 1000;
pub(crate) const USAGE_GUARD_CACHE_TTL_MS: u64 = 60 * 1000;

fn default_usage_guard_percent() -> u8 {
    USAGE_GUARD_DEFAULT_PERCENT
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageGuard {
    #[serde(default)]
    pub(crate) enabled: bool,
    #[serde(default = "default_usage_guard_percent")]
    pub(crate) five_hour_percent: u8,
    #[serde(default = "default_usage_guard_percent")]
    pub(crate) seven_day_percent: u8,
}

impl Default for UsageGuard {
    fn default() -> Self {
        Self {
            enabled: false,
            five_hour_percent: USAGE_GUARD_DEFAULT_PERCENT,
            seven_day_percent: USAGE_GUARD_DEFAULT_PERCENT,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderLists {
    #[serde(default)]
    pub(crate) chatgpt: Vec<String>,
    #[serde(default)]
    pub(crate) opencode: Vec<String>,
    #[serde(default)]
    pub(crate) minimax_cn: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderCooldowns {
    #[serde(default)]
    pub(crate) chatgpt: HashMap<String, u64>,
    #[serde(default)]
    pub(crate) opencode: HashMap<String, u64>,
    #[serde(default)]
    pub(crate) minimax_cn: HashMap<String, u64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderTimestamps {
    #[serde(default)]
    pub(crate) chatgpt: Option<u64>,
    #[serde(default)]
    pub(crate) opencode: Option<u64>,
    #[serde(default)]
    pub(crate) minimax_cn: Option<u64>,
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

pub(crate) const MAX_SWITCH_HISTORY: usize = 20;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SwitchState {
    #[serde(default)]
    pub(crate) enabled: bool,
    /// OpenCode 专用用量阈值配置；MiniMax-CN 使用独立的 `minimax_cn_usage_guard`。
    #[serde(default)]
    pub(crate) usage_guard: UsageGuard,
    /// MiniMax 国内站独立的用量阈值配置，与 OpenCode 互不干扰。
    #[serde(default)]
    pub(crate) minimax_cn_usage_guard: UsageGuard,
    /// OpenCode 用量阈值换号后「用到用完再换」的账号 ID；MiniMax-CN 使用独立字段。
    #[serde(default)]
    pub(crate) opencode_usage_guard_hold: Option<String>,
    /// MiniMax 国内站「用到用完再换」的账号 ID。
    #[serde(default)]
    pub(crate) minimax_cn_usage_guard_hold: Option<String>,
    /// ChatGPT 账号自定义别名（sub -> 别名）；空别名不写入，恢复默认。
    #[serde(default)]
    pub(crate) chatgpt_aliases: HashMap<String, String>,
    #[serde(default)]
    pub(crate) order: ProviderLists,
    #[serde(default)]
    pub(crate) paused: ProviderLists,
    #[serde(default)]
    pub(crate) cooldowns: ProviderCooldowns,
    /// OpenCode 当前全局 active 账号 ID；ChatGPT active 以 `openai::vault::Accounts.active` 为唯一真相。
    #[serde(default)]
    pub(crate) opencode_active: Option<String>,
    /// 已从 vault 移除的 OpenCode Key 指纹（SHA-256(trim key)，最多 64 个），只用于识别并清理旧凭据。
    #[serde(default)]
    pub(crate) opencode_owned_key_hashes: Vec<String>,
    #[serde(default)]
    pub(crate) active_changed_at: ProviderTimestamps,
    #[serde(default)]
    pub(crate) floors: ProviderTimestamps,
    #[serde(default)]
    pub(crate) opencode_conflict: Option<String>,
    /// MiniMax 国内站当前全局 active 账号 ID。
    #[serde(default)]
    pub(crate) minimax_cn_active: Option<String>,
    /// 已从 vault 移除的 MiniMax-CN Key 指纹（最多 64 个）。
    #[serde(default)]
    pub(crate) minimax_cn_owned_key_hashes: Vec<String>,
    #[serde(default)]
    pub(crate) minimax_cn_conflict: Option<String>,
    #[serde(default)]
    pub(crate) revision: u64,
    #[serde(default)]
    pub(crate) last_result: Option<SwitchResult>,
    #[serde(default)]
    pub(crate) history: Vec<SwitchResult>,
}

impl SwitchState {
    pub(crate) fn push_history(&mut self, result: SwitchResult) {
        self.history.insert(0, result);
        if self.history.len() > MAX_SWITCH_HISTORY {
            self.history.truncate(MAX_SWITCH_HISTORY);
        }
    }

    pub(crate) fn record_result(&mut self, result: SwitchResult) {
        self.last_result = Some(result.clone());
        self.push_history(result);
    }
    pub(crate) fn order_for(&self, provider: Provider) -> &Vec<String> {
        match provider {
            Provider::Chatgpt => &self.order.chatgpt,
            Provider::Opencode => &self.order.opencode,
            Provider::MinimaxCn => &self.order.minimax_cn,
        }
    }

    pub(crate) fn order_for_mut(&mut self, provider: Provider) -> &mut Vec<String> {
        match provider {
            Provider::Chatgpt => &mut self.order.chatgpt,
            Provider::Opencode => &mut self.order.opencode,
            Provider::MinimaxCn => &mut self.order.minimax_cn,
        }
    }

    pub(crate) fn paused_for(&self, provider: Provider) -> &Vec<String> {
        match provider {
            Provider::Chatgpt => &self.paused.chatgpt,
            Provider::Opencode => &self.paused.opencode,
            Provider::MinimaxCn => &self.paused.minimax_cn,
        }
    }

    pub(crate) fn paused_for_mut(&mut self, provider: Provider) -> &mut Vec<String> {
        match provider {
            Provider::Chatgpt => &mut self.paused.chatgpt,
            Provider::Opencode => &mut self.paused.opencode,
            Provider::MinimaxCn => &mut self.paused.minimax_cn,
        }
    }

    pub(crate) fn cooldowns_for(&self, provider: Provider) -> &HashMap<String, u64> {
        match provider {
            Provider::Chatgpt => &self.cooldowns.chatgpt,
            Provider::Opencode => &self.cooldowns.opencode,
            Provider::MinimaxCn => &self.cooldowns.minimax_cn,
        }
    }

    pub(crate) fn cooldowns_for_mut(&mut self, provider: Provider) -> &mut HashMap<String, u64> {
        match provider {
            Provider::Chatgpt => &mut self.cooldowns.chatgpt,
            Provider::Opencode => &mut self.cooldowns.opencode,
            Provider::MinimaxCn => &mut self.cooldowns.minimax_cn,
        }
    }

    pub(crate) fn floor_for(&self, provider: Provider) -> Option<u64> {
        match provider {
            Provider::Chatgpt => self.floors.chatgpt,
            Provider::Opencode => self.floors.opencode,
            Provider::MinimaxCn => self.floors.minimax_cn,
        }
    }

    pub(crate) fn set_floor_for(&mut self, provider: Provider, value: Option<u64>) {
        match provider {
            Provider::Chatgpt => self.floors.chatgpt = value,
            Provider::Opencode => self.floors.opencode = value,
            Provider::MinimaxCn => self.floors.minimax_cn = value,
        }
    }

    pub(crate) fn active_changed_at_for(&self, provider: Provider) -> Option<u64> {
        match provider {
            Provider::Chatgpt => self.active_changed_at.chatgpt,
            Provider::Opencode => self.active_changed_at.opencode,
            Provider::MinimaxCn => self.active_changed_at.minimax_cn,
        }
    }

    pub(crate) fn set_active_changed_at_for(&mut self, provider: Provider, value: Option<u64>) {
        match provider {
            Provider::Chatgpt => self.active_changed_at.chatgpt = value,
            Provider::Opencode => self.active_changed_at.opencode = value,
            Provider::MinimaxCn => self.active_changed_at.minimax_cn = value,
        }
    }

    /// 仅 API Key 池（OpenCode / MiniMax-CN）有壳侧 active；ChatGPT 以 vault 为准。
    pub(crate) fn active_for(&self, provider: Provider) -> Option<&str> {
        match provider {
            Provider::Chatgpt => None,
            Provider::Opencode => self.opencode_active.as_deref(),
            Provider::MinimaxCn => self.minimax_cn_active.as_deref(),
        }
    }

    pub(crate) fn set_active_for(&mut self, provider: Provider, value: Option<String>) {
        match provider {
            Provider::Chatgpt => {}
            Provider::Opencode => self.opencode_active = value,
            Provider::MinimaxCn => self.minimax_cn_active = value,
        }
    }

    pub(crate) fn owned_key_hashes_for(&self, provider: Provider) -> &[String] {
        match provider {
            Provider::Chatgpt => &[],
            Provider::Opencode => &self.opencode_owned_key_hashes,
            Provider::MinimaxCn => &self.minimax_cn_owned_key_hashes,
        }
    }

    pub(crate) fn owned_key_hashes_for_mut(
        &mut self,
        provider: Provider,
    ) -> Option<&mut Vec<String>> {
        match provider {
            Provider::Chatgpt => None,
            Provider::Opencode => Some(&mut self.opencode_owned_key_hashes),
            Provider::MinimaxCn => Some(&mut self.minimax_cn_owned_key_hashes),
        }
    }

    pub(crate) fn conflict_for(&self, provider: Provider) -> Option<&str> {
        match provider {
            Provider::Chatgpt => None,
            Provider::Opencode => self.opencode_conflict.as_deref(),
            Provider::MinimaxCn => self.minimax_cn_conflict.as_deref(),
        }
    }

    pub(crate) fn set_conflict_for(&mut self, provider: Provider, value: Option<String>) {
        match provider {
            Provider::Chatgpt => {}
            Provider::Opencode => self.opencode_conflict = value,
            Provider::MinimaxCn => self.minimax_cn_conflict = value,
        }
    }

    pub(crate) fn usage_guard_for(&self, provider: Provider) -> &UsageGuard {
        match provider {
            Provider::Chatgpt | Provider::Opencode => &self.usage_guard,
            Provider::MinimaxCn => &self.minimax_cn_usage_guard,
        }
    }

    pub(crate) fn usage_guard_for_mut(&mut self, provider: Provider) -> &mut UsageGuard {
        match provider {
            Provider::Chatgpt | Provider::Opencode => &mut self.usage_guard,
            Provider::MinimaxCn => &mut self.minimax_cn_usage_guard,
        }
    }

    /// 用量阈值换号换过去的账号：一直用到额度用尽，不再按阈值提前换。
    pub(crate) fn usage_guard_hold_for(&self, provider: Provider) -> Option<&str> {
        match provider {
            Provider::Chatgpt => None,
            Provider::Opencode => self.opencode_usage_guard_hold.as_deref(),
            Provider::MinimaxCn => self.minimax_cn_usage_guard_hold.as_deref(),
        }
    }

    pub(crate) fn set_usage_guard_hold_for(&mut self, provider: Provider, value: Option<String>) {
        match provider {
            Provider::Chatgpt => {}
            Provider::Opencode => self.opencode_usage_guard_hold = value,
            Provider::MinimaxCn => self.minimax_cn_usage_guard_hold = value,
        }
    }
}

pub(crate) fn state_dir() -> PathBuf {
    let mode = crate::shell::settings::current_mode();
    crate::shell::paths::shell_dir(mode).join("account-switch")
}

pub(crate) fn state_file() -> PathBuf {
    state_dir().join("state.json")
}

/// 两个 provider 共用同一份 `state.json`；所有读改写都必须持有这把锁。
/// 调用方若同时持有 provider 锁，固定按 provider → state 的顺序获取。
pub(crate) fn state_lock() -> &'static std::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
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

/// SHA-256(trim(api_key)) 的小写十六进制；空 Key 没有指纹。
pub(crate) fn key_fingerprint(api_key: &str) -> Option<String> {
    let trimmed = api_key.trim();
    if trimmed.is_empty() {
        return None;
    }
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(trimmed.as_bytes());
    Some(crate::shell::digest::hex(&digest[..]))
}

/// 记录已纳管 Key 的指纹：按 provider 隔离，去重，超过 64 个时淘汰最旧的。
pub(crate) fn remember_owned_key_hash_for(
    state: &mut SwitchState,
    provider: Provider,
    api_key: &str,
) {
    let Some(hash) = key_fingerprint(api_key) else {
        return;
    };
    let Some(hashes) = state.owned_key_hashes_for_mut(provider) else {
        return;
    };
    if hashes.contains(&hash) {
        return;
    }
    hashes.push(hash);
    let overflow = hashes.len().saturating_sub(MAX_OWNED_KEY_HASHES);
    if overflow > 0 {
        hashes.drain(0..overflow);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::field_reassign_with_default)]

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

    #[test]
    fn owned_key_hashes_dedupe_and_cap_at_64() {
        let mut st = SwitchState::default();
        let first = key_fingerprint("sk-first").unwrap();
        remember_owned_key_hash_for(&mut st, Provider::Opencode, " sk-first ");
        remember_owned_key_hash_for(&mut st, Provider::Opencode, "sk-first");
        assert_eq!(st.opencode_owned_key_hashes, vec![first.clone()]);
        for i in 0..80 {
            remember_owned_key_hash_for(&mut st, Provider::Opencode, &format!("sk-{i}"));
        }
        assert_eq!(st.opencode_owned_key_hashes.len(), 64);
        assert!(!st.opencode_owned_key_hashes.contains(&first));
    }

    #[test]
    fn owned_key_hashes_use_camel_case_and_tolerate_old_state() {
        let mut st = SwitchState::default();
        remember_owned_key_hash_for(&mut st, Provider::Opencode, "sk-one");
        let json = serde_json::to_value(&st).unwrap();
        assert_eq!(
            json["opencodeOwnedKeyHashes"][0],
            serde_json::json!(key_fingerprint("sk-one").unwrap())
        );
        let old: SwitchState = serde_json::from_str("{}").unwrap();
        assert!(old.opencode_owned_key_hashes.is_empty());
    }

    #[test]
    fn state_lock_serializes_shared_read_modify_write() {
        use std::sync::{Arc, Barrier};

        let dir = std::env::temp_dir().join(format!(
            "xlink-state-lock-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let path = dir.join("state.json");
        let barrier = Arc::new(Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let path = path.clone();
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    for _ in 0..25 {
                        let _guard = state_lock().lock().unwrap_or_else(|p| p.into_inner());
                        let mut st = load_state(&path).unwrap();
                        st.revision += 1;
                        save_state(&path, &st).unwrap();
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(load_state(&path).unwrap().revision, 50);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn usage_guard_defaults_and_old_state_are_compatible() {
        let old: SwitchState = serde_json::from_str("{}").unwrap();
        assert!(!old.usage_guard.enabled);
        assert_eq!(old.usage_guard.five_hour_percent, 80);
        assert_eq!(old.usage_guard.seven_day_percent, 80);
        assert!(old.chatgpt_aliases.is_empty());

        let partial: SwitchState =
            serde_json::from_str(r#"{"usageGuard":{"enabled":true}}"#).unwrap();
        assert!(partial.usage_guard.enabled);
        assert_eq!(partial.usage_guard.five_hour_percent, 80);
        assert_eq!(partial.usage_guard.seven_day_percent, 80);

        let mut state = SwitchState::default();
        state.usage_guard.enabled = true;
        state.usage_guard.five_hour_percent = 70;
        state.usage_guard.seven_day_percent = 90;
        state.chatgpt_aliases.insert("sub-1".into(), "主号".into());
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(json["usageGuard"]["enabled"], true);
        assert_eq!(json["usageGuard"]["fiveHourPercent"], 70);
        assert_eq!(json["usageGuard"]["sevenDayPercent"], 90);
        assert_eq!(json["chatgptAliases"]["sub-1"], "主号");
        assert_eq!(serde_json::from_value::<SwitchState>(json).unwrap(), state);
    }

    #[test]
    fn minimax_cn_state_fields_default_and_serialize_camel_case() {
        let old: SwitchState = serde_json::from_str("{}").unwrap();
        assert!(old.minimax_cn_active.is_none());
        assert!(old.minimax_cn_owned_key_hashes.is_empty());
        assert!(old.minimax_cn_conflict.is_none());
        assert!(!old.minimax_cn_usage_guard.enabled);
        assert_eq!(old.minimax_cn_usage_guard.five_hour_percent, 80);
        assert_eq!(old.minimax_cn_usage_guard.seven_day_percent, 80);
        assert!(old.order.minimax_cn.is_empty());
        assert!(old.paused.minimax_cn.is_empty());
        assert!(old.cooldowns.minimax_cn.is_empty());
        assert!(old.floors.minimax_cn.is_none());
        assert!(old.active_changed_at.minimax_cn.is_none());

        let mut st = SwitchState::default();
        st.minimax_cn_active = Some("mmcn-1".into());
        st.minimax_cn_usage_guard.enabled = true;
        st.minimax_cn_usage_guard.five_hour_percent = 70;
        st.minimax_cn_usage_guard.seven_day_percent = 90;
        remember_owned_key_hash_for(&mut st, Provider::MinimaxCn, "sk-mm");
        assert!(st.opencode_owned_key_hashes.is_empty());
        assert_eq!(st.minimax_cn_owned_key_hashes.len(), 1);
        let json = serde_json::to_value(&st).unwrap();
        assert_eq!(json["minimaxCnActive"], "mmcn-1");
        assert_eq!(json["minimaxCnUsageGuard"]["enabled"], true);
        assert_eq!(json["minimaxCnUsageGuard"]["fiveHourPercent"], 70);
        assert_eq!(json["minimaxCnUsageGuard"]["sevenDayPercent"], 90);
        assert!(json["order"].get("minimaxCn").is_some());
        assert_eq!(serde_json::from_value::<SwitchState>(json).unwrap(), st);
    }

    #[test]
    fn provider_dispatch_keeps_opencode_and_minimax_cn_isolated() {
        let mut st = SwitchState::default();
        st.set_active_for(Provider::MinimaxCn, Some("mmcn-1".into()));
        st.set_floor_for(Provider::MinimaxCn, Some(10));
        st.set_conflict_for(Provider::MinimaxCn, Some("c".into()));
        st.order_for_mut(Provider::MinimaxCn).push("mmcn-1".into());
        st.usage_guard_for_mut(Provider::MinimaxCn).enabled = true;
        assert_eq!(st.active_for(Provider::Opencode), None);
        assert_eq!(st.floor_for(Provider::Opencode), None);
        assert_eq!(st.conflict_for(Provider::Opencode), None);
        assert!(st.order_for(Provider::Opencode).is_empty());
        assert!(!st.usage_guard_for(Provider::Opencode).enabled);
    }

    #[test]
    fn history_keeps_latest_first_bounded_and_preserves_last_result() {
        let mut st = SwitchState::default();
        let make = |at: u64, reason: &str| SwitchResult {
            at,
            provider: "minimax_cn".into(),
            instance: None,
            from: Some("a".into()),
            to: Some("b".into()),
            reason: reason.into(),
        };
        st.record_result(make(1, "quota-switched"));
        for i in 2..=(MAX_SWITCH_HISTORY as u64 + 5) {
            st.push_history(make(i, "manual-switched"));
        }
        assert_eq!(st.history.len(), MAX_SWITCH_HISTORY);
        assert_eq!(st.history[0].at, MAX_SWITCH_HISTORY as u64 + 5);
        assert_eq!(st.history.last().unwrap().at, 6);
        assert_eq!(st.last_result.as_ref().unwrap().at, 1);
        assert_eq!(st.last_result.as_ref().unwrap().reason, "quota-switched");
    }
}
