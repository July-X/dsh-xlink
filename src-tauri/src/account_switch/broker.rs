//! AI 账号自动切换 broker：能力登记、同步 OpenCode Key、处理真实 `QUOTA` 切换。

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use super::opencode_vault;
use super::state::{self, effective_order, now_ms, SwitchResult, SwitchState, DEFAULT_COOLDOWN_MS};

pub(crate) const EVENT_CHANGED: &str = "account-switch-changed";
const MAX_HANDLED: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Provider {
    Chatgpt,
    Opencode,
}

impl Provider {
    pub(crate) fn from_route(route: &str) -> Option<Self> {
        match route {
            "chatgpt" | "xlink-openai-chatgpt" => Some(Self::Chatgpt),
            "opencode" | "opencode-go" => Some(Self::Opencode),
            _ => None,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Chatgpt => "chatgpt",
            Self::Opencode => "opencode",
        }
    }
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstanceCapability {
    pub(crate) instance: String,
    pub(crate) kernel_version: Option<String>,
    pub(crate) kernel_request_finish: bool,
    pub(crate) plugin_handshake: bool,
    pub(crate) pre_step: bool,
    pub(crate) credentials_ready: bool,
    pub(crate) updated_at: u64,
}

#[derive(Default)]
struct RuntimeState {
    capabilities: HashMap<String, InstanceCapability>,
    /// 仅内存态防重入（含内核重启不碰撞）：键为 `{gen}:{instance}:{attemptId}`。
    handled: VecDeque<String>,
    generation: u64,
}

fn runtime() -> &'static Mutex<RuntimeState> {
    static STATE: OnceLock<Mutex<RuntimeState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(RuntimeState::default()))
}

fn provider_lock(provider: Provider) -> &'static Mutex<()> {
    static CHATGPT_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    static OPENCODE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    match provider {
        Provider::Chatgpt => CHATGPT_LOCK.get_or_init(|| Mutex::new(())),
        Provider::Opencode => OPENCODE_LOCK.get_or_init(|| Mutex::new(())),
    }
}

static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();

pub(crate) fn bind_app(app: &AppHandle) {
    let _ = APP_HANDLE.set(app.clone());
}

fn emit_changed(provider: Option<Provider>) {
    if let Some(app) = APP_HANDLE.get() {
        let _ = app.emit(EVENT_CHANGED, ());
        if provider == Some(Provider::Chatgpt) {
            let _ = app.emit(crate::openai::cmd::ACCOUNT_EVENT, ());
        }
    }
}

/// 在启动内核实例时探测不可变内核树是否包含 `agent/request-finish` hook。
pub(crate) fn record_kernel_capability(instance: &str, kernel_dir: &Path) {
    let agent_loop = kernel_dir
        .join("node_modules")
        .join("@deepseek-ai")
        .join("dsh-agent-loop");
    let kernel_version = std::fs::read_to_string(agent_loop.join("package.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|v| {
            v.get("version")
                .and_then(|x| x.as_str())
                .map(str::to_string)
        });
    let has_hook = ["lib/index.js", "src/agent.ts"].iter().any(|rel| {
        std::fs::read_to_string(agent_loop.join(rel))
            .map(|text| text.contains("agent/request-finish"))
            .unwrap_or(false)
    });
    let mut rt = runtime().lock().unwrap_or_else(|p| p.into_inner());
    rt.generation = rt.generation.wrapping_add(1);
    rt.handled.clear();
    let entry = rt
        .capabilities
        .entry(instance.to_string())
        .or_insert_with(|| InstanceCapability {
            instance: instance.to_string(),
            kernel_version: None,
            kernel_request_finish: false,
            plugin_handshake: false,
            pre_step: false,
            credentials_ready: false,
            updated_at: 0,
        });
    entry.kernel_version = kernel_version;
    entry.kernel_request_finish = has_hook;
    entry.plugin_handshake = false;
    entry.updated_at = now_ms();
}

pub(crate) fn capabilities_snapshot() -> Vec<InstanceCapability> {
    let rt = runtime().lock().unwrap_or_else(|p| p.into_inner());
    let mut list: Vec<InstanceCapability> = rt.capabilities.values().cloned().collect();
    list.sort_by(|a, b| a.instance.cmp(&b.instance));
    list
}

/// 手动切换 / 删除 / 登录 / 退出后推进 floor 与 `active_changed_at`，阻止旧事件抢回选择。
pub(crate) fn note_manual_change(provider: Provider) {
    let _serial = provider_lock(provider)
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let path = state::state_file();
    let Ok(mut st) = state::load_state(&path) else {
        return;
    };
    let now = now_ms();
    match provider {
        Provider::Chatgpt => {
            st.floors.chatgpt = Some(now);
            st.active_changed_at.chatgpt = Some(now);
        }
        Provider::Opencode => {
            st.floors.opencode = Some(now);
            st.active_changed_at.opencode = Some(now);
            st.revision = st.revision.wrapping_add(1);
        }
    }
    let _ = state::save_state(&path, &st);
    emit_changed(Some(provider));
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HandshakeRequest {
    instance: String,
    #[serde(default)]
    hooks: Option<HandshakeHooks>,
    #[serde(default)]
    credentials: Option<HandshakeCredentials>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct HandshakeHooks {
    #[serde(default)]
    pre_step: bool,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct HandshakeCredentials {
    #[serde(default)]
    describe: bool,
    #[serde(default)]
    set: bool,
    #[serde(default)]
    resolve: bool,
}

pub(crate) fn handle_handshake(body: &[u8]) -> serde_json::Value {
    let Ok(req) = serde_json::from_slice::<HandshakeRequest>(body) else {
        return serde_json::json!({ "ok": false, "error": "invalid_request" });
    };
    if req.instance.trim().is_empty() {
        return serde_json::json!({ "ok": false, "error": "missing_instance" });
    }
    let creds = req.credentials.unwrap_or_default();
    let hooks = req.hooks.unwrap_or_default();
    let mut rt = runtime().lock().unwrap_or_else(|p| p.into_inner());
    let entry = rt
        .capabilities
        .entry(req.instance.clone())
        .or_insert_with(|| InstanceCapability {
            instance: req.instance,
            kernel_version: None,
            kernel_request_finish: false,
            plugin_handshake: false,
            pre_step: false,
            credentials_ready: false,
            updated_at: 0,
        });
    entry.plugin_handshake = true;
    entry.pre_step = hooks.pre_step;
    entry.credentials_ready = creds.describe && creds.set && creds.resolve;
    entry.updated_at = now_ms();
    serde_json::json!({ "ok": true, "protocol": 1 })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncRequest {
    provider: String,
    #[serde(default)]
    #[allow(dead_code)]
    instance: Option<String>,
    #[serde(default)]
    applied_revision: Option<u64>,
    #[serde(default)]
    refs: Vec<String>,
    #[serde(default)]
    conflict: Option<SyncConflict>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncConflict {
    code: String,
    #[serde(default)]
    detail: Option<String>,
}

pub(crate) fn handle_sync(body: &[u8]) -> serde_json::Value {
    let Ok(req) = serde_json::from_slice::<SyncRequest>(body) else {
        return serde_json::json!({ "ok": false, "error": "invalid_request" });
    };
    let Some(provider) = Provider::from_route(&req.provider) else {
        return serde_json::json!({ "ok": true, "managed": false });
    };
    if provider != Provider::Opencode {
        return serde_json::json!({ "ok": true, "managed": true, "revision": 0 });
    }
    let _serial = provider_lock(Provider::Opencode)
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let state_path = state::state_file();
    let Ok(mut st) = state::load_state(&state_path) else {
        return serde_json::json!({ "ok": false, "error": "state_unavailable" });
    };
    if let Some(conflict) = req.conflict {
        let msg = conflict
            .detail
            .filter(|d| !d.trim().is_empty())
            .unwrap_or_else(|| conflict.code.clone());
        st.opencode_conflict = Some(msg);
        st.floors.opencode = Some(now_ms());
        let _ = state::save_state(&state_path, &st);
        emit_changed(Some(Provider::Opencode));
        return serde_json::json!({ "ok": true, "revision": st.revision, "conflict": true });
    }
    let mode = crate::shell::settings::current_mode().as_str().to_string();
    let xlink_home = crate::shell::paths::xlink_home();
    let vault_path = opencode_vault::vault_file();
    let Ok(accounts) = opencode_vault::load_accounts_with(
        &vault_path,
        &mode,
        &xlink_home,
        crate::openai::vault::keyring_get,
    ) else {
        return serde_json::json!({ "ok": false, "error": "vault_unavailable" });
    };
    let account_count = accounts.entries.len();
    if st.opencode_conflict.is_some() || req.applied_revision == Some(st.revision) {
        return serde_json::json!({
            "ok": true,
            "revision": st.revision,
            "accountCount": account_count,
        });
    }
    let Some(active_id) = st.opencode_active.as_deref() else {
        return serde_json::json!({
            "ok": true,
            "revision": st.revision,
            "accountCount": account_count,
        });
    };
    let Some(entry) = accounts.entries.get(active_id) else {
        return serde_json::json!({
            "ok": true,
            "revision": st.revision,
            "accountCount": account_count,
        });
    };
    let refs: Vec<String> = if req.refs.is_empty() {
        vec!["OPENCODE_API_KEY".to_string()]
    } else {
        req.refs
            .into_iter()
            .filter(|r| !r.trim().is_empty())
            .collect()
    };
    let writes: Vec<serde_json::Value> = refs
        .into_iter()
        .map(|r| serde_json::json!({ "ref": r, "key": entry.api_key }))
        .collect();
    serde_json::json!({
        "ok": true,
        "revision": st.revision,
        "accountCount": account_count,
        "writes": writes,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CandidateInfo {
    pub(crate) id: String,
    pub(crate) available: bool,
    pub(crate) reauth_required: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Decision {
    pub(crate) retry: bool,
    pub(crate) next_active: Option<String>,
    pub(crate) reason: &'static str,
    pub(crate) cooled_account: Option<(String, u64)>,
}

/// 纯决策逻辑：给定状态、当前 active 与候选集，决定是否重试以及切换到哪个账号。
pub(crate) fn decide_quota_hit(
    state: &SwitchState,
    provider: Provider,
    current_active: Option<&str>,
    candidates: &[CandidateInfo],
    attempt_already_handled: bool,
    start_time_ms: u64,
    reset_at_ms: Option<u64>,
    now: u64,
) -> Decision {
    if !state.enabled {
        return Decision {
            retry: false,
            next_active: None,
            reason: "disabled",
            cooled_account: None,
        };
    }
    if provider == Provider::Opencode && state.opencode_conflict.is_some() {
        return Decision {
            retry: false,
            next_active: None,
            reason: "credential-conflict",
            cooled_account: None,
        };
    }
    let floor = match provider {
        Provider::Chatgpt => state.floors.chatgpt,
        Provider::Opencode => state.floors.opencode,
    };
    if let Some(floor_ms) = floor {
        if start_time_ms > 0 && start_time_ms < floor_ms {
            return Decision {
                retry: false,
                next_active: None,
                reason: "before-manual-floor",
                cooled_account: None,
            };
        }
    }
    if attempt_already_handled {
        return Decision {
            retry: false,
            next_active: None,
            reason: "already-handled",
            cooled_account: None,
        };
    }
    let changed_at = match provider {
        Provider::Chatgpt => state.active_changed_at.chatgpt,
        Provider::Opencode => state.active_changed_at.opencode,
    };
    if let Some(changed) = changed_at {
        if start_time_ms > 0 && start_time_ms < changed {
            return Decision {
                retry: true,
                next_active: current_active.map(str::to_string),
                reason: "already-switched",
                cooled_account: None,
            };
        }
    }
    let Some(active) = current_active else {
        return Decision {
            retry: false,
            next_active: None,
            reason: "not-signed-in",
            cooled_account: None,
        };
    };

    let cooldown_until = reset_at_ms
        .filter(|ts| *ts > now)
        .unwrap_or_else(|| now.saturating_add(DEFAULT_COOLDOWN_MS));
    let cooled_account = Some((active.to_string(), cooldown_until));

    let ids: Vec<String> = candidates.iter().map(|c| c.id.clone()).collect();
    let saved_order = match provider {
        Provider::Chatgpt => &state.order.chatgpt,
        Provider::Opencode => &state.order.opencode,
    };
    let ordered = effective_order(saved_order, &ids);
    if ordered.len() <= 1 {
        return Decision {
            retry: false,
            next_active: None,
            reason: "no-other-account",
            cooled_account,
        };
    }
    let paused = match provider {
        Provider::Chatgpt => &state.paused.chatgpt,
        Provider::Opencode => &state.paused.opencode,
    };
    let cooldowns = match provider {
        Provider::Chatgpt => &state.cooldowns.chatgpt,
        Provider::Opencode => &state.cooldowns.opencode,
    };
    let start_idx = ordered.iter().position(|id| id == active).unwrap_or(0);

    let mut saw_paused = false;
    let mut saw_cooling = false;
    let mut saw_reauth = false;
    for offset in 1..ordered.len() {
        let candidate_id = &ordered[(start_idx + offset) % ordered.len()];
        let Some(info) = candidates.iter().find(|c| &c.id == candidate_id) else {
            continue;
        };
        if !info.available {
            continue;
        }
        if info.reauth_required {
            saw_reauth = true;
            continue;
        }
        if paused.iter().any(|p| p == candidate_id) {
            saw_paused = true;
            continue;
        }
        if cooldowns
            .get(candidate_id)
            .is_some_and(|until| *until > now)
        {
            saw_cooling = true;
            continue;
        }
        return Decision {
            retry: true,
            next_active: Some(candidate_id.clone()),
            reason: "switched",
            cooled_account,
        };
    }
    let reason = if saw_cooling {
        "all-cooling-down"
    } else if saw_paused {
        "all-paused"
    } else if saw_reauth {
        "all-reauth-required"
    } else {
        "no-other-account"
    };
    Decision {
        retry: false,
        next_active: None,
        reason,
        cooled_account,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QuotaHitRequest {
    provider: String,
    #[serde(default)]
    instance: String,
    attempt_id: String,
    #[serde(default)]
    start_time: u64,
    #[serde(default)]
    reset_at_ms: Option<u64>,
}

fn mark_handled(key: String) {
    let mut rt = runtime().lock().unwrap_or_else(|p| p.into_inner());
    if rt.handled.contains(&key) {
        return;
    }
    if rt.handled.len() >= MAX_HANDLED {
        rt.handled.pop_front();
    }
    rt.handled.push_back(key);
}

fn attempt_key(instance: &str, attempt_id: &str) -> (String, bool) {
    let rt = runtime().lock().unwrap_or_else(|p| p.into_inner());
    let key = format!("{}:{instance}:{attempt_id}", rt.generation);
    let exists = rt.handled.contains(&key);
    (key, exists)
}

pub(crate) fn handle_quota_hit(body: &[u8]) -> serde_json::Value {
    let Ok(req) = serde_json::from_slice::<QuotaHitRequest>(body) else {
        return serde_json::json!({ "retry": false, "reason": "invalid-request" });
    };
    let Some(provider) = Provider::from_route(&req.provider) else {
        return serde_json::json!({ "retry": false, "reason": "unmanaged-provider" });
    };
    let _serial = provider_lock(provider)
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let state_path = state::state_file();
    let Ok(mut st) = state::load_state(&state_path) else {
        return serde_json::json!({ "retry": false, "reason": "state-unavailable" });
    };

    let (key, already_handled) = attempt_key(&req.instance, &req.attempt_id);
    let mode = crate::shell::settings::current_mode().as_str().to_string();
    let now = now_ms();

    let (current_active, candidates): (Option<String>, Vec<CandidateInfo>) = match provider {
        Provider::Chatgpt => {
            let paths = crate::openai::flow::shell_flow_paths();
            let transport = crate::openai::flow::ProductionTransport { open_browser: None };
            let Ok(snap) = crate::openai::flow::list_accounts(&paths, &transport, &mode) else {
                return serde_json::json!({ "retry": false, "reason": "vault-unavailable" });
            };
            let list = snap
                .accounts
                .into_iter()
                .map(|a| CandidateInfo {
                    id: a.sub,
                    available: true,
                    reauth_required: a.reauth_required,
                })
                .collect();
            (snap.active, list)
        }
        Provider::Opencode => {
            let xlink_home = crate::shell::paths::xlink_home();
            let vault_path = opencode_vault::vault_file();
            let Ok(accounts) = opencode_vault::load_accounts_with(
                &vault_path,
                &mode,
                &xlink_home,
                crate::openai::vault::keyring_get,
            ) else {
                return serde_json::json!({ "retry": false, "reason": "vault-unavailable" });
            };
            let list = accounts
                .entries
                .values()
                .map(|a| CandidateInfo {
                    id: a.id.clone(),
                    available: !a.api_key.is_empty(),
                    reauth_required: false,
                })
                .collect();
            (st.opencode_active.clone(), list)
        }
    };

    let account_count = candidates.len();
    let decision = decide_quota_hit(
        &st,
        provider,
        current_active.as_deref(),
        &candidates,
        already_handled,
        req.start_time,
        req.reset_at_ms,
        now,
    );

    if !already_handled
        && !matches!(
            decision.reason,
            "disabled" | "before-manual-floor" | "credential-conflict"
        )
    {
        mark_handled(key);
    }

    if let Some((cooled_id, until)) = decision.cooled_account {
        let map = match provider {
            Provider::Chatgpt => &mut st.cooldowns.chatgpt,
            Provider::Opencode => &mut st.cooldowns.opencode,
        };
        map.insert(cooled_id, until);
    }

    let mut active_out = current_active.clone();
    if decision.retry && decision.reason == "switched" {
        if let Some(target_id) = decision.next_active {
            let applied = match provider {
                Provider::Chatgpt => {
                    let paths = crate::openai::flow::shell_flow_paths();
                    let transport = crate::openai::flow::ProductionTransport { open_browser: None };
                    crate::openai::flow::switch_active(&paths, &transport, &mode, &target_id)
                        .is_ok()
                }
                Provider::Opencode => {
                    st.opencode_active = Some(target_id.clone());
                    st.revision = st.revision.wrapping_add(1);
                    true
                }
            };
            if applied {
                match provider {
                    Provider::Chatgpt => st.active_changed_at.chatgpt = Some(now),
                    Provider::Opencode => st.active_changed_at.opencode = Some(now),
                }
                st.last_result = Some(SwitchResult {
                    at: now,
                    provider: provider.as_str().to_string(),
                    instance: (!req.instance.is_empty()).then_some(req.instance.clone()),
                    from: current_active,
                    to: Some(target_id.clone()),
                    reason: "quota-switched".to_string(),
                });
                active_out = Some(target_id);
                let _ = state::save_state(&state_path, &st);
                crate::shell::shell_events::record(
                    "account-switch",
                    &format!("{} 自动切换账号成功", provider.as_str()),
                );
                emit_changed(Some(provider));
                return serde_json::json!({
                    "retry": true,
                    "activeAccountId": active_out,
                    "revision": st.revision,
                    "accountCount": account_count,
                    "reason": "switched",
                });
            }
        }
    }

    if !decision.retry
        && !matches!(
            decision.reason,
            "disabled" | "already-handled" | "before-manual-floor"
        )
    {
        st.last_result = Some(SwitchResult {
            at: now,
            provider: provider.as_str().to_string(),
            instance: (!req.instance.is_empty()).then_some(req.instance.clone()),
            from: current_active,
            to: None,
            reason: decision.reason.to_string(),
        });
        let _ = state::save_state(&state_path, &st);
        emit_changed(Some(provider));
    }

    serde_json::json!({
        "retry": decision.retry,
        "activeAccountId": active_out,
        "revision": st.revision,
        "accountCount": account_count,
        "reason": decision.reason,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(id: &str, reauth: bool) -> CandidateInfo {
        CandidateInfo {
            id: id.into(),
            available: true,
            reauth_required: reauth,
        }
    }

    #[test]
    fn normal_switch_cycles_in_order_and_cools_failed_active() {
        let mut st = SwitchState::default();
        st.enabled = true;
        st.order.chatgpt = vec!["a".into(), "b".into(), "c".into()];
        let d = decide_quota_hit(
            &st,
            Provider::Chatgpt,
            Some("b"),
            &[c("a", false), c("b", false), c("c", false)],
            false,
            1000,
            None,
            2000,
        );
        assert!(d.retry);
        assert_eq!(d.next_active.as_deref(), Some("c"));
        assert_eq!(
            d.cooled_account,
            Some(("b".into(), 2000 + DEFAULT_COOLDOWN_MS))
        );
    }

    #[test]
    fn concurrent_failure_before_active_changed_at_retries_without_cooling() {
        let mut st = SwitchState::default();
        st.enabled = true;
        st.active_changed_at.chatgpt = Some(5000);
        let d = decide_quota_hit(
            &st,
            Provider::Chatgpt,
            Some("b"),
            &[c("a", false), c("b", false)],
            false,
            4000,
            None,
            6000,
        );
        assert!(d.retry);
        assert_eq!(d.reason, "already-switched");
        assert!(d.cooled_account.is_none());
    }

    #[test]
    fn manual_floor_blocks_older_attempt() {
        let mut st = SwitchState::default();
        st.enabled = true;
        st.floors.chatgpt = Some(5000);
        let d = decide_quota_hit(
            &st,
            Provider::Chatgpt,
            Some("a"),
            &[c("a", false), c("b", false)],
            false,
            4000,
            None,
            6000,
        );
        assert!(!d.retry);
        assert_eq!(d.reason, "before-manual-floor");
    }

    #[test]
    fn skips_paused_cooling_and_reauth_accounts() {
        let mut st = SwitchState::default();
        st.enabled = true;
        st.order.chatgpt = vec!["a".into(), "b".into(), "c".into(), "d".into(), "e".into()];
        st.paused.chatgpt = vec!["b".into()];
        st.cooldowns.chatgpt.insert("c".into(), 9999);
        let d = decide_quota_hit(
            &st,
            Provider::Chatgpt,
            Some("a"),
            &[
                c("a", false),
                c("b", false),
                c("c", false),
                c("d", true),
                c("e", false),
            ],
            false,
            1000,
            None,
            2000,
        );
        assert!(d.retry);
        assert_eq!(d.next_active.as_deref(), Some("e"));
    }

    #[test]
    fn all_cooling_or_handled_returns_no_retry() {
        let mut st = SwitchState::default();
        st.enabled = true;
        st.cooldowns.chatgpt.insert("b".into(), 9999);
        let d = decide_quota_hit(
            &st,
            Provider::Chatgpt,
            Some("a"),
            &[c("a", false), c("b", false)],
            false,
            1000,
            None,
            2000,
        );
        assert!(!d.retry);
        assert_eq!(d.reason, "all-cooling-down");

        let dup = decide_quota_hit(
            &st,
            Provider::Chatgpt,
            Some("a"),
            &[c("a", false), c("b", false)],
            true,
            1000,
            None,
            2000,
        );
        assert!(!dup.retry);
        assert_eq!(dup.reason, "already-handled");
    }

    #[test]
    fn opencode_conflict_blocks_retry() {
        let mut st = SwitchState::default();
        st.enabled = true;
        st.opencode_conflict = Some("env override".into());
        let d = decide_quota_hit(
            &st,
            Provider::Opencode,
            Some("oc-1"),
            &[c("oc-1", false), c("oc-2", false)],
            false,
            1000,
            None,
            2000,
        );
        assert!(!d.retry);
        assert_eq!(d.reason, "credential-conflict");
    }
}
