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
pub(crate) const DEFAULT_RELAY_ORDER: [&str; 4] =
    ["chatgpt", "opencode", "minimaxCn", "opendesign"];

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

fn default_relay_order() -> Vec<String> {
    DEFAULT_RELAY_ORDER
        .iter()
        .map(|key| (*key).to_string())
        .collect()
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RelayTarget {
    pub(crate) route: String,
    pub(crate) model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reasoning_effort: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RelayTargets {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) chatgpt: Option<RelayTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) opencode: Option<RelayTarget>,
    #[serde(default, alias = "minimax_cn", skip_serializing_if = "Option::is_none")]
    pub(crate) minimax_cn: Option<RelayTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) opendesign: Option<RelayTarget>,
}

impl RelayTargets {
    pub(crate) fn target_for(&self, provider: Provider) -> Option<&RelayTarget> {
        match provider {
            Provider::Chatgpt => self.chatgpt.as_ref(),
            Provider::Opencode => self.opencode.as_ref(),
            Provider::MinimaxCn => self.minimax_cn.as_ref(),
            Provider::Opendesign => self.opendesign.as_ref(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RelayConfig {
    #[serde(default)]
    pub(crate) enabled: bool,
    #[serde(default = "default_relay_order")]
    pub(crate) order: Vec<String>,
    #[serde(default)]
    pub(crate) targets: RelayTargets,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            order: default_relay_order(),
            targets: RelayTargets::default(),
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
    #[serde(default)]
    pub(crate) opendesign: Vec<String>,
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
    #[serde(default)]
    pub(crate) opendesign: HashMap<String, u64>,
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
    #[serde(default)]
    pub(crate) opendesign: Option<u64>,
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
    /// 当前壳是否手动切换过全局自动开关；旧状态缺省为 false，仅用于跨壳一次性迁移偏好。
    #[serde(default)]
    pub(crate) auto_switch_explicit: bool,
    /// OpenCode 专用用量阈值配置；MiniMax-CN 使用独立的 `minimax_cn_usage_guard`。
    #[serde(default)]
    pub(crate) usage_guard: UsageGuard,
    /// MiniMax 国内站独立的用量阈值配置，与 OpenCode 互不干扰。
    #[serde(default)]
    pub(crate) minimax_cn_usage_guard: UsageGuard,
    /// OpenDesign 独立的用量阈值配置。
    #[serde(default)]
    pub(crate) opendesign_usage_guard: UsageGuard,
    /// OpenCode 用量阈值换号后「用到用完再换」的账号 ID；MiniMax-CN 使用独立字段。
    #[serde(default)]
    pub(crate) opencode_usage_guard_hold: Option<String>,
    /// MiniMax 国内站「用到用完再换」的账号 ID。
    #[serde(default)]
    pub(crate) minimax_cn_usage_guard_hold: Option<String>,
    #[serde(default)]
    pub(crate) opendesign_usage_guard_hold: Option<String>,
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
    /// OpenDesign 当前全局 active 账号 ID。
    #[serde(default)]
    pub(crate) opendesign_active: Option<String>,
    /// 已从 OpenDesign vault 移除的 Key 指纹（最多 64 个）。
    #[serde(default)]
    pub(crate) opendesign_owned_key_hashes: Vec<String>,
    #[serde(default)]
    pub(crate) opendesign_conflict: Option<String>,
    #[serde(default)]
    pub(crate) revision: u64,
    #[serde(default)]
    pub(crate) last_result: Option<SwitchResult>,
    #[serde(default)]
    pub(crate) history: Vec<SwitchResult>,
    #[serde(default)]
    pub(crate) relay: RelayConfig,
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
            Provider::Opendesign => &self.order.opendesign,
        }
    }

    pub(crate) fn order_for_mut(&mut self, provider: Provider) -> &mut Vec<String> {
        match provider {
            Provider::Chatgpt => &mut self.order.chatgpt,
            Provider::Opencode => &mut self.order.opencode,
            Provider::MinimaxCn => &mut self.order.minimax_cn,
            Provider::Opendesign => &mut self.order.opendesign,
        }
    }

    pub(crate) fn paused_for(&self, provider: Provider) -> &Vec<String> {
        match provider {
            Provider::Chatgpt => &self.paused.chatgpt,
            Provider::Opencode => &self.paused.opencode,
            Provider::MinimaxCn => &self.paused.minimax_cn,
            Provider::Opendesign => &self.paused.opendesign,
        }
    }

    pub(crate) fn paused_for_mut(&mut self, provider: Provider) -> &mut Vec<String> {
        match provider {
            Provider::Chatgpt => &mut self.paused.chatgpt,
            Provider::Opencode => &mut self.paused.opencode,
            Provider::MinimaxCn => &mut self.paused.minimax_cn,
            Provider::Opendesign => &mut self.paused.opendesign,
        }
    }

    pub(crate) fn cooldowns_for(&self, provider: Provider) -> &HashMap<String, u64> {
        match provider {
            Provider::Chatgpt => &self.cooldowns.chatgpt,
            Provider::Opencode => &self.cooldowns.opencode,
            Provider::MinimaxCn => &self.cooldowns.minimax_cn,
            Provider::Opendesign => &self.cooldowns.opendesign,
        }
    }

    pub(crate) fn cooldowns_for_mut(&mut self, provider: Provider) -> &mut HashMap<String, u64> {
        match provider {
            Provider::Chatgpt => &mut self.cooldowns.chatgpt,
            Provider::Opencode => &mut self.cooldowns.opencode,
            Provider::MinimaxCn => &mut self.cooldowns.minimax_cn,
            Provider::Opendesign => &mut self.cooldowns.opendesign,
        }
    }

    pub(crate) fn floor_for(&self, provider: Provider) -> Option<u64> {
        match provider {
            Provider::Chatgpt => self.floors.chatgpt,
            Provider::Opencode => self.floors.opencode,
            Provider::MinimaxCn => self.floors.minimax_cn,
            Provider::Opendesign => self.floors.opendesign,
        }
    }

    pub(crate) fn set_floor_for(&mut self, provider: Provider, value: Option<u64>) {
        match provider {
            Provider::Chatgpt => self.floors.chatgpt = value,
            Provider::Opencode => self.floors.opencode = value,
            Provider::MinimaxCn => self.floors.minimax_cn = value,
            Provider::Opendesign => self.floors.opendesign = value,
        }
    }

    pub(crate) fn active_changed_at_for(&self, provider: Provider) -> Option<u64> {
        match provider {
            Provider::Chatgpt => self.active_changed_at.chatgpt,
            Provider::Opencode => self.active_changed_at.opencode,
            Provider::MinimaxCn => self.active_changed_at.minimax_cn,
            Provider::Opendesign => self.active_changed_at.opendesign,
        }
    }

    pub(crate) fn set_active_changed_at_for(&mut self, provider: Provider, value: Option<u64>) {
        match provider {
            Provider::Chatgpt => self.active_changed_at.chatgpt = value,
            Provider::Opencode => self.active_changed_at.opencode = value,
            Provider::MinimaxCn => self.active_changed_at.minimax_cn = value,
            Provider::Opendesign => self.active_changed_at.opendesign = value,
        }
    }

    /// 仅 API Key 池（OpenCode / MiniMax-CN）有壳侧 active；ChatGPT 以 vault 为准。
    pub(crate) fn active_for(&self, provider: Provider) -> Option<&str> {
        match provider {
            Provider::Chatgpt => None,
            Provider::Opencode => self.opencode_active.as_deref(),
            Provider::MinimaxCn => self.minimax_cn_active.as_deref(),
            Provider::Opendesign => self.opendesign_active.as_deref(),
        }
    }

    pub(crate) fn set_active_for(&mut self, provider: Provider, value: Option<String>) {
        match provider {
            Provider::Chatgpt => {}
            Provider::Opencode => self.opencode_active = value,
            Provider::MinimaxCn => self.minimax_cn_active = value,
            Provider::Opendesign => self.opendesign_active = value,
        }
    }

    pub(crate) fn owned_key_hashes_for(&self, provider: Provider) -> &[String] {
        match provider {
            Provider::Chatgpt => &[],
            Provider::Opencode => &self.opencode_owned_key_hashes,
            Provider::MinimaxCn => &self.minimax_cn_owned_key_hashes,
            Provider::Opendesign => &self.opendesign_owned_key_hashes,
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
            Provider::Opendesign => Some(&mut self.opendesign_owned_key_hashes),
        }
    }

    pub(crate) fn conflict_for(&self, provider: Provider) -> Option<&str> {
        match provider {
            Provider::Chatgpt => None,
            Provider::Opencode => self.opencode_conflict.as_deref(),
            Provider::MinimaxCn => self.minimax_cn_conflict.as_deref(),
            Provider::Opendesign => self.opendesign_conflict.as_deref(),
        }
    }

    pub(crate) fn set_conflict_for(&mut self, provider: Provider, value: Option<String>) {
        match provider {
            Provider::Chatgpt => {}
            Provider::Opencode => self.opencode_conflict = value,
            Provider::MinimaxCn => self.minimax_cn_conflict = value,
            Provider::Opendesign => self.opendesign_conflict = value,
        }
    }

    pub(crate) fn usage_guard_for(&self, provider: Provider) -> &UsageGuard {
        match provider {
            Provider::Chatgpt | Provider::Opencode => &self.usage_guard,
            Provider::MinimaxCn => &self.minimax_cn_usage_guard,
            Provider::Opendesign => &self.opendesign_usage_guard,
        }
    }

    pub(crate) fn usage_guard_for_mut(&mut self, provider: Provider) -> &mut UsageGuard {
        match provider {
            Provider::Chatgpt | Provider::Opencode => &mut self.usage_guard,
            Provider::MinimaxCn => &mut self.minimax_cn_usage_guard,
            Provider::Opendesign => &mut self.opendesign_usage_guard,
        }
    }

    /// 用量阈值换号换过去的账号：一直用到额度用尽，不再按阈值提前换。
    pub(crate) fn usage_guard_hold_for(&self, provider: Provider) -> Option<&str> {
        match provider {
            Provider::Chatgpt => None,
            Provider::Opencode => self.opencode_usage_guard_hold.as_deref(),
            Provider::MinimaxCn => self.minimax_cn_usage_guard_hold.as_deref(),
            Provider::Opendesign => self.opendesign_usage_guard_hold.as_deref(),
        }
    }

    pub(crate) fn set_usage_guard_hold_for(&mut self, provider: Provider, value: Option<String>) {
        match provider {
            Provider::Chatgpt => {}
            Provider::Opencode => self.opencode_usage_guard_hold = value,
            Provider::MinimaxCn => self.minimax_cn_usage_guard_hold = value,
            Provider::Opendesign => self.opendesign_usage_guard_hold = value,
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
    let mut state: SwitchState = serde_json::from_str(&text)
        .map_err(|error| format!("账号切换状态文件损坏（{}）：{error}", path.display()))?;
    // OpenCode 只对接 opencode-go 订阅：旧版本保存的 Zen 路线自动归一。
    if let Some(target) = state.relay.targets.opencode.as_mut() {
        if target.route == "opencode" {
            target.route = "opencode-go".to_string();
        }
    }
    Ok(state)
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

/// 旧版把全局自动开关存在 `shell/<mode>/account-switch/state.json`；dev / release 独立。
/// 当前壳从未手动切换过（旧状态无标记且没有「全局关闭」写出的统一 floor）时，
/// 一次性继承另一壳已开启的偏好，避免切换版本后又要手动重开。
pub(crate) fn migrate_legacy_auto_switch_enabled(
    current_path: &Path,
    other_path: &Path,
) -> Result<bool, String> {
    if !current_path.is_file() {
        return Ok(false);
    }
    let mut current = load_state(current_path)?;
    if current.auto_switch_explicit || current.enabled {
        return Ok(false);
    }
    // set_enabled(false) 会把三个 provider 的 floor 写成同一毫秒；尊重用户明确关闭。
    let globally_disabled = matches!(
        (
            current.floors.chatgpt,
            current.floors.opencode,
            current.floors.minimax_cn
        ),
        (Some(a), Some(b), Some(c)) if a == b && b == c
    );
    if globally_disabled || !other_path.is_file() {
        return Ok(false);
    }
    let other = load_state(other_path)?;
    if !other.enabled {
        return Ok(false);
    }
    current.enabled = true;
    current.auto_switch_explicit = true;
    save_state(current_path, &current)?;
    Ok(true)
}

pub(crate) fn migrate_legacy_auto_switch_enabled_from_other_mode() -> Result<bool, String> {
    use crate::shell::paths::ShellMode;
    let mode = crate::shell::settings::current_mode();
    let other = match mode {
        ShellMode::Release => ShellMode::Dev,
        ShellMode::Dev => ShellMode::Release,
    };
    let current_path = crate::shell::paths::shell_dir(mode)
        .join("account-switch")
        .join("state.json");
    let other_path = crate::shell::paths::shell_dir(other)
        .join("account-switch")
        .join("state.json");
    migrate_legacy_auto_switch_enabled(&current_path, &other_path)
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
    fn migrates_enabled_from_other_shell_mode_once_without_overriding_explicit_off() {
        let dir = std::env::temp_dir().join(format!("xlink-acct-migrate-{}", now_ms()));
        let current = dir.join("release-state.json");
        let other = dir.join("dev-state.json");
        std::fs::create_dir_all(&dir).unwrap();

        let mut other_state = SwitchState::default();
        other_state.enabled = true;
        save_state(&other, &other_state).unwrap();

        assert!(
            !migrate_legacy_auto_switch_enabled(&current, &other).unwrap(),
            "当前壳还没有 state.json 时不能仅凭另一壳开启就创建"
        );

        let mut current_state = SwitchState::default();
        current_state.floors.minimax_cn = Some(100);
        save_state(&current, &current_state).unwrap();
        assert!(migrate_legacy_auto_switch_enabled(&current, &other).unwrap());
        let migrated = load_state(&current).unwrap();
        assert!(migrated.enabled && migrated.auto_switch_explicit);
        assert!(
            !migrate_legacy_auto_switch_enabled(&current, &other).unwrap(),
            "迁移一次后标记为已明确设置，不重复迁移"
        );

        let mut off_state = SwitchState::default();
        off_state.floors.chatgpt = Some(42);
        off_state.floors.opencode = Some(42);
        off_state.floors.minimax_cn = Some(42);
        save_state(&current, &off_state).unwrap();
        assert!(
            !migrate_legacy_auto_switch_enabled(&current, &other).unwrap(),
            "旧版全局关闭写出的统一 floor 必须保持关闭"
        );
        assert!(!load_state(&current).unwrap().enabled);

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

    #[test]
    fn legacy_opencode_zen_relay_target_migrates_to_go() {
        let dir = std::env::temp_dir().join(format!(
            "xlink-acct-relay-migrate-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let path = dir.join("state.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &path,
            r#"{"relay":{"enabled":true,"targets":{"opencode":{"route":"opencode","model":"kimi-k2"}}}}"#,
        )
        .unwrap();
        let loaded = load_state(&path).unwrap();
        assert_eq!(
            loaded.relay.targets.opencode.as_ref().unwrap().route,
            "opencode-go"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn relay_defaults_parse_old_state_and_serialize_camel_case() {
        let old: SwitchState = serde_json::from_str(r#"{"enabled":true}"#).unwrap();
        assert!(old.enabled);
        assert!(!old.relay.enabled);
        assert_eq!(
            old.relay.order,
            vec!["chatgpt", "opencode", "minimaxCn", "opendesign"]
        );
        assert_eq!(old.relay.targets, RelayTargets::default());

        let mut st = SwitchState::default();
        st.relay.enabled = true;
        st.relay.targets.minimax_cn = Some(RelayTarget {
            route: "minimax-cn".into(),
            model: "mm-model".into(),
            reasoning_effort: None,
        });
        st.relay.targets.chatgpt = Some(RelayTarget {
            route: "xlink-openai-chatgpt".into(),
            model: "gpt-model".into(),
            reasoning_effort: Some("high".into()),
        });
        let json = serde_json::to_value(&st).unwrap();
        assert_eq!(json["relay"]["enabled"], true);
        assert_eq!(
            json["relay"]["order"],
            serde_json::json!(["chatgpt", "opencode", "minimaxCn", "opendesign"])
        );
        assert_eq!(json["relay"]["targets"]["minimaxCn"]["route"], "minimax-cn");
        assert!(json["relay"]["targets"]["minimaxCn"]
            .get("reasoningEffort")
            .is_none());
        assert_eq!(
            json["relay"]["targets"]["chatgpt"]["reasoningEffort"],
            "high"
        );
        assert!(json["relay"]["targets"].get("opencode").is_none());
        assert_eq!(serde_json::from_value::<SwitchState>(json).unwrap(), st);

        let alias: SwitchState = serde_json::from_str(
            r#"{"relay":{"enabled":true,"order":["minimaxCn"],"targets":{"minimax_cn":{"route":"minimax-cn","model":"mm-model","reasoningEffort":"  "}}}}"#,
        )
        .unwrap();
        assert_eq!(
            alias.relay.targets.minimax_cn.as_ref().unwrap().model,
            "mm-model"
        );
        assert_eq!(
            serde_json::to_value(&alias).unwrap()["relay"]["targets"]["minimaxCn"]
                ["reasoningEffort"],
            "  "
        );
    }
}
