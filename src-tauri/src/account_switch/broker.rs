//! AI 账号自动切换 broker：能力登记、同步 OpenCode Key、处理真实 `QUOTA` 切换。

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use super::opencode_vault;
use super::state::{self, effective_order, now_ms, SwitchResult, SwitchState, DEFAULT_COOLDOWN_MS};
use crate::openai::{flow, refresh};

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

impl InstanceCapability {
    fn ready(&self, provider: Provider) -> bool {
        self.kernel_request_finish
            && self.plugin_handshake
            && (provider == Provider::Chatgpt || (self.pre_step && self.credentials_ready))
    }
}

#[derive(Default)]
struct RuntimeState {
    capabilities: HashMap<String, InstanceCapability>,
    handled: VecDeque<(String, u64, String)>,
    generations: HashMap<String, u64>,
}

impl RuntimeState {
    fn restart(&mut self, instance: &str) {
        let generation = self.generations.entry(instance.to_owned()).or_default();
        *generation = generation.wrapping_add(1);
        self.handled.retain(|(scope, _, _)| scope != instance);
    }

    fn attempt_key(&self, instance: &str, attempt_id: &str) -> (String, u64, String) {
        (
            instance.to_owned(),
            self.generations[instance],
            attempt_id.to_owned(),
        )
    }
}

fn runtime() -> &'static Mutex<RuntimeState> {
    static STATE: OnceLock<Mutex<RuntimeState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(RuntimeState::default()))
}

pub(crate) fn provider_lock(provider: Provider) -> &'static Mutex<()> {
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
    rt.restart(instance);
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
#[allow(dead_code, reason = "供未持有 provider 锁的调用方使用的持锁包装")]
pub(crate) fn note_manual_change(provider: Provider) -> Result<(), String> {
    let _serial = provider_lock(provider)
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    note_manual_change_locked(provider)
}

/// [`note_manual_change`] 的持锁版本：调用方必须已持有对应 provider 锁。
pub(crate) fn note_manual_change_locked(provider: Provider) -> Result<(), String> {
    let _state = state::state_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let path = state::state_file();
    let mut st = state::load_state(&path)?;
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
    state::save_state(&path, &st)?;
    emit_changed(Some(provider));
    Ok(())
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
    #[serde(default)]
    unset: bool,
}

pub(crate) fn handle_handshake(scope: &str, body: &[u8]) -> serde_json::Value {
    let Ok(req) = serde_json::from_slice::<HandshakeRequest>(body) else {
        return serde_json::json!({ "ok": false, "error": "invalid_request" });
    };
    if req.instance != scope {
        return serde_json::json!({ "ok": false, "error": "instance_mismatch" });
    }
    let creds = req.credentials.unwrap_or_default();
    let hooks = req.hooks.unwrap_or_default();
    let mut rt = runtime().lock().unwrap_or_else(|p| p.into_inner());
    let Some(entry) = rt.capabilities.get_mut(scope) else {
        return serde_json::json!({ "ok": false, "error": "unknown_instance" });
    };
    entry.plugin_handshake = true;
    entry.pre_step = hooks.pre_step;
    entry.credentials_ready = creds.describe && creds.set && creds.resolve && creds.unset;
    entry.updated_at = now_ms();
    let response = serde_json::json!({ "ok": true, "protocol": 1,
        "chatgpt": entry.ready(Provider::Chatgpt), "opencode": entry.ready(Provider::Opencode) });
    drop(rt);
    emit_changed(None);
    response
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncRequest {
    provider: String,
    #[serde(default)]
    instance: Option<String>,
    #[serde(default)]
    applied_revision: Option<u64>,
    #[serde(default)]
    refs: Vec<String>,
    /// ref -> 当前凭据值 trim 后的 SHA-256 小写 hex；空/未配置不出现。
    #[serde(default)]
    fingerprints: HashMap<String, String>,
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

pub(crate) fn handle_sync(scope: &str, body: &[u8]) -> serde_json::Value {
    let Ok(req) = serde_json::from_slice::<SyncRequest>(body) else {
        return serde_json::json!({ "ok": false, "error": "invalid_request" });
    };
    if req.instance.as_deref() != Some(scope) {
        return serde_json::json!({ "ok": false, "error": "instance_mismatch" });
    }
    let Some(provider) = Provider::from_route(&req.provider) else {
        return serde_json::json!({ "ok": true, "managed": false });
    };
    if provider != Provider::Opencode {
        return serde_json::json!({ "ok": true, "managed": true, "revision": 0 });
    }
    let _serial = provider_lock(Provider::Opencode)
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let _state = state::state_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let state_path = state::state_file();
    handle_sync_at(
        body,
        &state_path,
        || {
            let mode = crate::shell::settings::current_mode().as_str().to_string();
            let xlink_home = crate::shell::paths::xlink_home();
            let vault_path = opencode_vault::vault_file();
            opencode_vault::load_accounts_with(
                &vault_path,
                &mode,
                &xlink_home,
                crate::openai::vault::keyring_get,
            )
        },
        || emit_changed(Some(Provider::Opencode)),
    )
}

struct SyncPlan {
    response: serde_json::Value,
    save_state: bool,
    emit: bool,
}

/// 计算 OpenCode 同步结果（不读写磁盘）；冲突时更新 `st` 由调用方负责落盘并检查错误。
fn plan_opencode_sync(
    st: &mut SwitchState,
    accounts: &opencode_vault::OpencodeAccounts,
    refs: &[String],
    fingerprints: &HashMap<String, String>,
    applied_revision: Option<u64>,
    now: u64,
) -> SyncPlan {
    let account_count = accounts.entries.len();
    let reply = |st: &SwitchState| SyncPlan {
        response: serde_json::json!({
            "ok": true,
            "revision": st.revision,
            "accountCount": account_count,
        }),
        save_state: false,
        emit: false,
    };
    if st.opencode_conflict.is_some() {
        return reply(st);
    }
    let vault_hashes: HashSet<String> = accounts
        .entries
        .values()
        .filter_map(|entry| state::key_fingerprint(&entry.api_key))
        .collect();
    let owned_hashes: HashSet<String> = st.opencode_owned_key_hashes.iter().cloned().collect();
    let clean_refs: Vec<&String> = refs.iter().filter(|r| !r.trim().is_empty()).collect();

    let Some(active_id) = st.opencode_active.clone() else {
        let clears: Vec<String> = clean_refs
            .iter()
            .filter(|r| {
                let Some(fingerprint) = fingerprints
                    .get(r.as_str())
                    .map(|value| value.trim())
                    .filter(|value| !value.is_empty())
                else {
                    return false;
                };
                owned_hashes.contains(fingerprint) && !vault_hashes.contains(fingerprint)
            })
            .map(|r| (*r).clone())
            .collect();
        let mut plan = reply(st);
        if !clears.is_empty() {
            plan.response["clears"] = serde_json::json!(clears);
        }
        return plan;
    };

    let non_empty: Vec<(&String, &str)> = fingerprints
        .iter()
        .filter_map(|(r, value)| {
            let value = value.trim();
            (!value.is_empty()).then_some((r, value))
        })
        .collect();
    let bad_refs: Vec<&str> = non_empty
        .iter()
        .filter(|(_, value)| !vault_hashes.contains(*value) && !owned_hashes.contains(*value))
        .map(|(r, _)| r.as_str())
        .collect();
    let distinct: HashSet<&str> = non_empty.iter().map(|(_, value)| *value).collect();
    let conflict_detail = if !bad_refs.is_empty() {
        Some(format!(
            "OpenCode 凭据 {} 不属于当前账号池，已暂停自动切换",
            bad_refs.join("、")
        ))
    } else if distinct.len() > 1 {
        let names: Vec<&str> = non_empty.iter().map(|(r, _)| r.as_str()).collect();
        Some(format!(
            "OpenCode 多个凭据引用的当前值不一致（{}），已暂停自动切换",
            names.join("、")
        ))
    } else {
        None
    };
    if let Some(detail) = conflict_detail {
        st.opencode_conflict = Some(detail.clone());
        st.floors.opencode = Some(now);
        return SyncPlan {
            response: serde_json::json!({
                "ok": true,
                "revision": st.revision,
                "accountCount": account_count,
                "conflict": true,
                "conflictDetail": detail,
            }),
            save_state: true,
            emit: true,
        };
    }
    let Some(entry) = accounts.entries.get(&active_id) else {
        return reply(st);
    };
    if applied_revision == Some(st.revision) {
        if let Some(active_hash) = state::key_fingerprint(&entry.api_key) {
            if clean_refs
                .iter()
                .all(|r| fingerprints.get(r.as_str()) == Some(&active_hash))
            {
                return reply(st);
            }
        }
    }
    let writes: Vec<serde_json::Value> = clean_refs
        .iter()
        .map(|r| serde_json::json!({ "ref": r, "key": entry.api_key }))
        .collect();
    let mut plan = reply(st);
    if !writes.is_empty() {
        plan.response["writes"] = serde_json::json!(writes);
    }
    plan
}

fn handle_sync_at(
    body: &[u8],
    state_path: &Path,
    load_vault: impl FnOnce() -> Result<opencode_vault::OpencodeAccounts, String>,
    on_emit: impl FnOnce(),
) -> serde_json::Value {
    let Ok(req) = serde_json::from_slice::<SyncRequest>(body) else {
        return serde_json::json!({ "ok": false, "error": "invalid_request" });
    };
    let Ok(mut st) = state::load_state(state_path) else {
        return serde_json::json!({ "ok": false, "error": "state_unavailable" });
    };
    if let Some(conflict) = req.conflict {
        let msg = conflict
            .detail
            .filter(|d| !d.trim().is_empty())
            .unwrap_or_else(|| conflict.code.clone());
        st.opencode_conflict = Some(msg);
        st.floors.opencode = Some(now_ms());
        if state::save_state(state_path, &st).is_err() {
            return serde_json::json!({ "ok": false, "error": "state-save-failed" });
        }
        on_emit();
        return serde_json::json!({ "ok": true, "revision": st.revision, "conflict": true });
    }
    let Ok(accounts) = load_vault() else {
        return serde_json::json!({ "ok": false, "error": "vault_unavailable" });
    };
    let plan = plan_opencode_sync(
        &mut st,
        &accounts,
        &req.refs,
        &req.fingerprints,
        req.applied_revision,
        now_ms(),
    );
    if plan.save_state && state::save_state(state_path, &st).is_err() {
        return serde_json::json!({ "ok": false, "error": "state-save-failed" });
    }
    if plan.emit {
        on_emit();
    }
    plan.response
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
#[allow(clippy::too_many_arguments)]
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

fn mark_handled(rt: &mut RuntimeState, key: (String, u64, String)) {
    if rt.generations.get(&key.0) != Some(&key.1) || rt.handled.contains(&key) {
        return;
    }
    if rt.handled.len() >= MAX_HANDLED {
        rt.handled.pop_front();
    }
    rt.handled.push_back(key);
}

/// 一次配额事件的代次凭据：拿 provider 锁前捕获，拿锁后复验，防止旧代在途请求提交状态。
struct QuotaAttempt {
    key: (String, u64, String),
}

impl QuotaAttempt {
    fn begin(
        rt: &RuntimeState,
        scope: &str,
        attempt_id: &str,
        provider: Provider,
    ) -> Result<Self, &'static str> {
        if !rt
            .capabilities
            .get(scope)
            .is_some_and(|cap| cap.ready(provider))
        {
            return Err("missing-capability");
        }
        Ok(Self {
            key: rt.attempt_key(scope, attempt_id),
        })
    }

    /// 返回事件是否已处理；代次已变或能力不再就绪时不交给提交路径。
    fn resume(&self, rt: &RuntimeState, provider: Provider) -> Result<bool, &'static str> {
        if rt.generations.get(&self.key.0) != Some(&self.key.1) {
            return Err("stale-generation");
        }
        if !rt
            .capabilities
            .get(&self.key.0)
            .is_some_and(|cap| cap.ready(provider))
        {
            return Err("missing-capability");
        }
        Ok(rt.handled.contains(&self.key))
    }
}

pub(crate) fn handle_quota_hit(scope: &str, body: &[u8]) -> serde_json::Value {
    let Ok(req) = serde_json::from_slice::<QuotaHitRequest>(body) else {
        return serde_json::json!({ "retry": false, "reason": "invalid-request" });
    };
    let Some(provider) = Provider::from_route(&req.provider) else {
        return serde_json::json!({ "retry": false, "reason": "unmanaged-provider" });
    };
    if req.instance != scope {
        return serde_json::json!({ "retry": false, "reason": "instance-mismatch" });
    }
    let attempt = {
        let rt = runtime().lock().unwrap_or_else(|p| p.into_inner());
        match QuotaAttempt::begin(&rt, scope, &req.attempt_id, provider) {
            Ok(attempt) => attempt,
            Err(reason) => return serde_json::json!({ "retry": false, "reason": reason }),
        }
    };
    let mut changed = false;
    let response = {
        // provider →（仅 ChatGPT）refresh → runtime → state。
        // 等待刷新、读取钥匙串和解密时，不占用跨实例共享的 runtime 和 state。
        let _serial = provider_lock(provider)
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let _refresh = (provider == Provider::Chatgpt).then(|| {
            refresh::refresh_lock()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
        });
        let mode = crate::shell::settings::current_mode().as_str().to_string();
        let pool = match provider {
            Provider::Chatgpt => flow::SwitchVault::load(
                &flow::shell_flow_paths(),
                &mode,
                crate::openai::vault::keyring_get,
            )
            .map(QuotaPool::Chatgpt),
            Provider::Opencode => opencode_vault::load_accounts_with(
                &opencode_vault::vault_file(),
                &mode,
                &crate::shell::paths::xlink_home(),
                crate::openai::vault::keyring_get,
            )
            .map(QuotaPool::Opencode),
        };
        let Ok(pool) = pool else {
            return serde_json::json!({ "retry": false, "reason": "vault-unavailable" });
        };
        commit_quota_hit(
            runtime(),
            &state::state_file(),
            attempt,
            req,
            pool,
            &mut changed,
        )
    };
    if response["reason"] == "switched" {
        crate::shell::shell_events::record(
            "account-switch",
            &format!("{} 自动切换账号成功", provider.as_str()),
        );
    }
    if changed {
        emit_changed(Some(provider));
    }
    response
}

enum QuotaPool {
    Chatgpt(Option<flow::SwitchVault>),
    Opencode(opencode_vault::OpencodeAccounts),
}

fn commit_quota_hit(
    runtime: &Mutex<RuntimeState>,
    state_path: &Path,
    attempt: QuotaAttempt,
    req: QuotaHitRequest,
    mut pool: QuotaPool,
    changed: &mut bool,
) -> serde_json::Value {
    let (provider, active, candidates): (_, _, Vec<CandidateInfo>) = match &pool {
        QuotaPool::Chatgpt(Some(vault)) => {
            let snap = vault.snapshot();
            let list = snap
                .accounts
                .into_iter()
                .map(|a| CandidateInfo {
                    id: a.sub,
                    available: true,
                    reauth_required: a.reauth_required,
                })
                .collect();
            (Provider::Chatgpt, snap.active, list)
        }
        QuotaPool::Chatgpt(None) => (Provider::Chatgpt, None, Vec::new()),
        QuotaPool::Opencode(accounts) => {
            let list = accounts
                .entries
                .values()
                .map(|a| CandidateInfo {
                    id: a.id.clone(),
                    available: !a.api_key.is_empty(),
                    reauth_required: false,
                })
                .collect();
            (Provider::Opencode, None, list)
        }
    };
    // 复验到落盘始终持有 runtime，避免重启穿插在两者之间。
    let mut rt = runtime.lock().unwrap_or_else(|p| p.into_inner());
    let already_handled = match attempt.resume(&rt, provider) {
        Ok(already_handled) => already_handled,
        Err(reason) => return serde_json::json!({ "retry": false, "reason": reason }),
    };
    let _state = state::state_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let Ok(mut st) = state::load_state(state_path) else {
        return serde_json::json!({ "retry": false, "reason": "state-unavailable" });
    };
    let current_active = match provider {
        Provider::Chatgpt => active,
        Provider::Opencode => st.opencode_active.clone(),
    };
    let now = now_ms();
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
        mark_handled(&mut rt, attempt.key.clone());
    }

    if let Some((cooled_id, until)) = decision.cooled_account {
        let map = match provider {
            Provider::Chatgpt => &mut st.cooldowns.chatgpt,
            Provider::Opencode => &mut st.cooldowns.opencode,
        };
        map.insert(cooled_id, until);
    }

    let previous_revision = st.revision;
    let mut active_out = current_active.clone();
    let instance = (!req.instance.is_empty()).then_some(req.instance.clone());
    if decision.retry && decision.reason == "switched" {
        if let Some(target_id) = decision.next_active.clone() {
            let switch_failed = match &mut pool {
                QuotaPool::Chatgpt(Some(vault)) => vault.switch_to(&target_id).is_err(),
                QuotaPool::Chatgpt(None) => true,
                QuotaPool::Opencode(_) => {
                    st.opencode_active = Some(target_id.clone());
                    st.revision = st.revision.wrapping_add(1);
                    false
                }
            };
            if switch_failed {
                st.last_result = Some(SwitchResult {
                    at: now,
                    provider: provider.as_str().to_string(),
                    instance,
                    from: current_active.clone(),
                    to: None,
                    reason: "switch-failed".to_string(),
                });
                let mut response = serde_json::json!({
                    "retry": false,
                    "activeAccountId": current_active,
                    "revision": st.revision,
                    "accountCount": account_count,
                    "reason": "switch-failed",
                });
                if state::save_state(state_path, &st).is_err() {
                    response["error"] = serde_json::json!("state-save-failed");
                } else {
                    *changed = true;
                }
                return response;
            }
            match provider {
                Provider::Chatgpt => st.active_changed_at.chatgpt = Some(now),
                Provider::Opencode => st.active_changed_at.opencode = Some(now),
            }
            st.last_result = Some(SwitchResult {
                at: now,
                provider: provider.as_str().to_string(),
                instance,
                from: current_active.clone(),
                to: Some(target_id.clone()),
                reason: "quota-switched".to_string(),
            });
            active_out = Some(target_id.clone());
            if state::save_state(state_path, &st).is_err() {
                // ChatGPT 的 vault 已切到目标账号；OpenCode 的 active 仍以未落盘的旧状态为准。
                let actual_active = match provider {
                    Provider::Chatgpt => Some(target_id),
                    Provider::Opencode => current_active,
                };
                if provider == Provider::Chatgpt {
                    *changed = true;
                }
                return serde_json::json!({
                    "retry": false,
                    "activeAccountId": actual_active,
                    "revision": previous_revision,
                    "accountCount": account_count,
                    "reason": "state-save-failed",
                    "error": "state-save-failed",
                });
            }
            *changed = true;
            return serde_json::json!({
                "retry": true,
                "activeAccountId": active_out,
                "revision": st.revision,
                "accountCount": account_count,
                "reason": "switched",
            });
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
            instance,
            from: current_active,
            to: None,
            reason: decision.reason.to_string(),
        });
        if state::save_state(state_path, &st).is_err() {
            return serde_json::json!({
                "retry": false,
                "activeAccountId": active_out,
                "revision": st.revision,
                "accountCount": account_count,
                "reason": decision.reason,
                "error": "state-save-failed",
            });
        }
        *changed = true;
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

    #[test]
    fn restarting_one_instance_preserves_other_attempts() {
        let mut rt = RuntimeState::default();
        for scope in ["dsh:a", "dsh:b"] {
            rt.restart(scope);
            rt.handled.push_back(rt.attempt_key(scope, "turn:1"));
        }
        let old = rt.attempt_key("dsh:a", "turn:1");
        rt.restart("dsh:a");
        assert_ne!(old, rt.attempt_key("dsh:a", "turn:1"));
        assert!(!rt.handled.contains(&old));
        assert!(rt.handled.contains(&rt.attempt_key("dsh:b", "turn:1")));
    }

    fn ready_capability(scope: &str) -> InstanceCapability {
        InstanceCapability {
            instance: scope.into(),
            kernel_version: None,
            kernel_request_finish: true,
            plugin_handshake: true,
            pre_step: true,
            credentials_ready: true,
            updated_at: 0,
        }
    }

    fn ready_runtime(scope: &str) -> RuntimeState {
        let mut rt = RuntimeState::default();
        rt.restart(scope);
        rt.capabilities
            .insert(scope.to_string(), ready_capability(scope));
        rt
    }

    #[test]
    fn stale_quota_attempt_rejected_after_restart_while_waiting_for_provider_lock() {
        let scope = "dsh:quota-wait";
        let mut rt = ready_runtime(scope);
        let attempt = QuotaAttempt::begin(&rt, scope, "turn:1", Provider::Chatgpt).unwrap();
        // 等 provider 锁期间同一实例重启并重新握手。
        rt.restart(scope);
        rt.capabilities.get_mut(scope).unwrap().plugin_handshake = true;
        assert_eq!(
            attempt.resume(&rt, Provider::Chatgpt),
            Err("stale-generation")
        );
        assert!(rt.handled.is_empty(), "旧代事件不得改写已处理集合");
        // 重启后的同名 attemptId 是新代事件，不继承旧代的已处理状态。
        let fresh = QuotaAttempt::begin(&rt, scope, "turn:1", Provider::Chatgpt).unwrap();
        assert_ne!(attempt.key, fresh.key);
        assert_eq!(fresh.resume(&rt, Provider::Chatgpt), Ok(false));
    }

    #[test]
    fn restart_during_vault_load_prevents_quota_commit() {
        use crate::openai::vault;
        let dir = crate::shell::paths::test_helpers::temp_dir("quota-restart");
        let paths = flow::FlowPaths {
            mode_dir: dir.to_path_buf(),
            vault_file: dir.join("accounts.bin"),
            xlink_home: dir.to_path_buf(),
            issuer_base: String::new(),
            models_base: String::new(),
        };
        let state_path = dir.join("state.json");
        state::save_state(
            &state_path,
            &SwitchState {
                enabled: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mut accounts = vault::Accounts {
            active: Some("a".into()),
            ..Default::default()
        };
        for id in ["a", "b"] {
            accounts.entries.insert(id.into(), serde_json::from_value(serde_json::json!({
                "sub": id, "clientId": "test", "accessToken": "", "refreshToken": "", "accessExpiresAt": 0
            })).unwrap());
        }
        vault::save_accounts(&paths.vault_file, &[1; 32], &accounts).unwrap();
        let before = std::fs::read(&paths.vault_file).unwrap();
        let state_before = std::fs::read(&state_path).unwrap();
        let scope = "dsh:restart";
        let rt = Mutex::new(ready_runtime(scope));
        for restart in [true, false] {
            let attempt =
                QuotaAttempt::begin(&rt.lock().unwrap(), scope, "turn", Provider::Chatgpt).unwrap();
            let loaded = flow::SwitchVault::load(&paths, "release", |_, _| {
                if restart {
                    let mut runtime = rt.try_lock().unwrap();
                    runtime.restart(scope);
                    runtime
                        .capabilities
                        .insert(scope.into(), ready_capability(scope));
                }
                Ok(Some("01".repeat(32)))
            })
            .unwrap();
            let req = QuotaHitRequest {
                provider: "xlink-openai-chatgpt".into(),
                instance: scope.into(),
                attempt_id: "turn".into(),
                start_time: 0,
                reset_at_ms: None,
            };
            let mut changed = false;
            let result = commit_quota_hit(
                &rt,
                &state_path,
                attempt,
                req,
                QuotaPool::Chatgpt(loaded),
                &mut changed,
            );
            if restart {
                assert_eq!(result["reason"], "stale-generation");
                assert!(!changed);
                assert_eq!(std::fs::read(&paths.vault_file).unwrap(), before);
                assert_eq!(std::fs::read(&state_path).unwrap(), state_before);
            } else {
                assert_eq!(result["reason"], "switched");
                assert!(changed);
                assert_eq!(
                    vault::load_accounts(&paths.vault_file, &[1; 32])
                        .unwrap()
                        .active
                        .as_deref(),
                    Some("b")
                );
            }
        }
    }

    #[test]
    fn quota_attempt_requires_ready_capability_before_and_after_waiting() {
        let scope = "dsh:quota-cap";
        let mut rt = RuntimeState::default();
        rt.restart(scope);
        assert_eq!(
            QuotaAttempt::begin(&rt, scope, "turn:1", Provider::Opencode).err(),
            Some("missing-capability")
        );
        rt.capabilities
            .insert(scope.to_string(), ready_capability(scope));
        let attempt = QuotaAttempt::begin(&rt, scope, "turn:1", Provider::Opencode).unwrap();
        // 等待 provider 锁期间能力降级（代次不变）也必须拒绝提交。
        rt.capabilities.get_mut(scope).unwrap().pre_step = false;
        assert_eq!(
            attempt.resume(&rt, Provider::Opencode),
            Err("missing-capability")
        );
        assert!(rt.handled.is_empty());
    }

    #[test]
    fn stale_generation_cannot_mark_handled_after_restart() {
        let scope = "dsh:quota-commit";
        let mut rt = ready_runtime(scope);
        let old = rt.attempt_key(scope, "turn:1");
        mark_handled(&mut rt, old.clone());
        assert!(rt.handled.contains(&old));
        rt.restart(scope);
        mark_handled(&mut rt, old.clone());
        assert!(!rt.handled.contains(&old));
        assert!(rt.handled.is_empty());
        let fresh = rt.attempt_key(scope, "turn:1");
        assert!(!rt.handled.contains(&fresh));
        mark_handled(&mut rt, fresh.clone());
        assert!(rt.handled.contains(&fresh));
    }

    #[test]
    fn capability_is_provider_specific_and_bound_to_bridge() {
        let mut cap = InstanceCapability {
            instance: "dsh:a".into(),
            kernel_version: None,
            kernel_request_finish: true,
            plugin_handshake: true,
            pre_step: true,
            credentials_ready: false,
            updated_at: 0,
        };
        assert!(cap.ready(Provider::Chatgpt));
        assert!(!cap.ready(Provider::Opencode));
        cap.credentials_ready = true;
        assert!(cap.ready(Provider::Opencode));
        cap.pre_step = false;
        assert!(!cap.ready(Provider::Opencode));
        cap.kernel_request_finish = false;
        assert!(!cap.ready(Provider::Chatgpt));
        let body = br#"{"instance":"dsh:a","provider":"opencode","attemptId":"a"}"#;
        assert_eq!(
            handle_handshake("dsh:b", body)["error"],
            "instance_mismatch"
        );
        assert_eq!(handle_sync("dsh:b", body)["error"], "instance_mismatch");
        assert_eq!(
            handle_quota_hit("dsh:b", body)["reason"],
            "instance-mismatch"
        );
        assert_eq!(
            handle_quota_hit("dsh:a", body)["reason"],
            "missing-capability"
        );
    }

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

    fn oc_account(id: &str, key: &str) -> opencode_vault::OpencodeAccount {
        opencode_vault::OpencodeAccount {
            id: id.into(),
            label: id.into(),
            api_key: key.into(),
            added_at: 1,
        }
    }

    fn oc_pool(items: &[(&str, &str)]) -> opencode_vault::OpencodeAccounts {
        let mut accounts = opencode_vault::OpencodeAccounts::default();
        for (id, key) in items {
            let entry = oc_account(id, key);
            accounts.entries.insert((*id).to_string(), entry);
        }
        accounts
    }

    fn fingerprint(key: &str) -> String {
        state::key_fingerprint(key).unwrap()
    }

    #[test]
    fn sync_foreign_fingerprint_conflicts_even_at_current_revision() {
        let accounts = oc_pool(&[("oc-1", "sk-managed-secret")]);
        let mut st = SwitchState::default();
        st.opencode_active = Some("oc-1".into());
        st.revision = 7;
        let refs = vec!["OPENCODE_GO_API_KEY".to_string()];
        let mut fingerprints = HashMap::new();
        fingerprints.insert(
            "OPENCODE_GO_API_KEY".into(),
            fingerprint("sk-user-edited-secret"),
        );
        let plan = plan_opencode_sync(&mut st, &accounts, &refs, &fingerprints, Some(7), 1234);
        assert_eq!(plan.response["ok"], true);
        assert_eq!(plan.response["conflict"], true);
        let detail = plan.response["conflictDetail"].as_str().unwrap();
        assert!(detail.contains("OPENCODE_GO_API_KEY"), "{detail}");
        let text = plan.response.to_string();
        assert!(!text.contains("sk-managed-secret"));
        assert!(!text.contains("sk-user-edited-secret"));
        assert!(plan.response.get("writes").is_none());
        assert!(plan.save_state && plan.emit);
        assert!(st.opencode_conflict.is_some());
        assert_eq!(st.floors.opencode, Some(1234));
    }

    #[test]
    fn unchanged_revision_repairs_new_ref_or_another_pool_key() {
        let accounts = oc_pool(&[("oc-1", "active"), ("oc-2", "other")]);
        let mut st = SwitchState {
            opencode_active: Some("oc-1".into()),
            ..Default::default()
        };
        let refs = vec!["CUSTOM_KEY".to_string()];
        for hashes in [
            HashMap::new(),
            HashMap::from([(refs[0].clone(), fingerprint("other"))]),
        ] {
            let plan = plan_opencode_sync(&mut st, &accounts, &refs, &hashes, Some(0), 10);
            assert_eq!(plan.response["writes"][0]["key"], "active");
            assert!(st.opencode_conflict.is_none());
        }
    }

    #[test]
    fn sync_writes_all_refs_for_managed_or_owned_fingerprint() {
        let accounts = oc_pool(&[("oc-1", "sk-managed-secret")]);
        let mut st = SwitchState::default();
        st.opencode_active = Some("oc-1".into());
        st.revision = 3;
        let refs = vec![
            "OPENCODE_GO_API_KEY".to_string(),
            "OPENCODE_ZEN_API_KEY".to_string(),
        ];
        let mut fingerprints = HashMap::new();
        fingerprints.insert(
            "OPENCODE_GO_API_KEY".into(),
            fingerprint("sk-managed-secret"),
        );
        fingerprints.insert(
            "OPENCODE_ZEN_API_KEY".into(),
            fingerprint("sk-managed-secret"),
        );
        let plan = plan_opencode_sync(&mut st, &accounts, &refs, &fingerprints, Some(2), 10);
        let writes = plan.response["writes"].as_array().unwrap();
        assert_eq!(writes.len(), 2);
        assert_eq!(writes[0]["key"], "sk-managed-secret");
        assert_eq!(writes[1]["key"], "sk-managed-secret");

        let same = plan_opencode_sync(&mut st, &accounts, &refs, &fingerprints, Some(3), 10);
        assert!(same.response.get("writes").is_none());

        let mut owned = HashMap::new();
        owned.insert("OPENCODE_GO_API_KEY".into(), fingerprint("sk-old-removed"));
        st.opencode_owned_key_hashes = vec![fingerprint("sk-old-removed")];
        let plan = plan_opencode_sync(&mut st, &accounts, &refs[..1], &owned, Some(2), 10);
        assert_eq!(plan.response["writes"][0]["key"], "sk-managed-secret");
    }

    #[test]
    fn sync_different_fingerprints_across_refs_conflict() {
        let accounts = oc_pool(&[("oc-1", "sk-managed-secret")]);
        let mut st = SwitchState::default();
        st.opencode_active = Some("oc-1".into());
        st.opencode_owned_key_hashes = vec![fingerprint("sk-old-removed")];
        let refs = vec![
            "OPENCODE_GO_API_KEY".to_string(),
            "OPENCODE_ZEN_API_KEY".to_string(),
        ];
        let mut fingerprints = HashMap::new();
        fingerprints.insert(
            "OPENCODE_GO_API_KEY".into(),
            fingerprint("sk-managed-secret"),
        );
        fingerprints.insert("OPENCODE_ZEN_API_KEY".into(), fingerprint("sk-old-removed"));
        let plan = plan_opencode_sync(&mut st, &accounts, &refs, &fingerprints, None, 20);
        assert_eq!(plan.response["conflict"], true);
        let detail = plan.response["conflictDetail"].as_str().unwrap();
        assert!(detail.contains("OPENCODE_GO_API_KEY"), "{detail}");
        assert!(detail.contains("OPENCODE_ZEN_API_KEY"), "{detail}");
        let text = plan.response.to_string();
        assert!(!text.contains("sk-managed-secret"));
        assert!(!text.contains("sk-old-removed"));
        assert!(plan.response.get("writes").is_none());
    }

    #[test]
    fn sync_without_active_clears_only_owned_keys_missing_from_vault() {
        let accounts = oc_pool(&[("oc-2", "sk-still-in-vault")]);
        let mut st = SwitchState::default();
        st.opencode_owned_key_hashes =
            vec![fingerprint("sk-removed"), fingerprint("sk-still-in-vault")];
        let refs = vec![
            "OPENCODE_GO_API_KEY".to_string(),
            "OPENCODE_ZEN_API_KEY".to_string(),
            "OPENCODE_THIRD_KEY".to_string(),
        ];
        let mut fingerprints = HashMap::new();
        fingerprints.insert("OPENCODE_GO_API_KEY".into(), fingerprint("sk-removed"));
        fingerprints.insert(
            "OPENCODE_ZEN_API_KEY".into(),
            fingerprint("sk-still-in-vault"),
        );
        fingerprints.insert("OPENCODE_THIRD_KEY".into(), fingerprint("sk-user-unknown"));
        let plan = plan_opencode_sync(&mut st, &accounts, &refs, &fingerprints, None, 30);
        assert_eq!(
            plan.response["clears"],
            serde_json::json!(["OPENCODE_GO_API_KEY"])
        );
        assert!(plan.response.get("writes").is_none());
        assert!(!plan.save_state && !plan.emit);
    }

    #[test]
    fn sync_existing_conflict_short_circuits_and_persisted_conflict_blocks() {
        let accounts = oc_pool(&[("oc-1", "sk-managed-secret")]);
        let mut st = SwitchState::default();
        st.opencode_active = Some("oc-1".into());
        st.opencode_conflict = Some("已暂停".into());
        let refs = vec!["OPENCODE_GO_API_KEY".to_string()];
        let mut foreign = HashMap::new();
        foreign.insert("OPENCODE_GO_API_KEY".into(), fingerprint("sk-foreign"));
        let plan = plan_opencode_sync(&mut st, &accounts, &refs, &foreign, None, 40);
        assert!(plan.response.get("conflict").is_none());
        assert!(plan.response.get("writes").is_none());
        assert!(!plan.save_state);

        let dir = std::env::temp_dir().join(format!("xlink-acct-sync-{}", now_ms()));
        let path = dir.join("state.json");
        let mut initial = SwitchState::default();
        initial.opencode_active = Some("oc-1".into());
        initial.revision = 2;
        state::save_state(&path, &initial).unwrap();
        let body = serde_json::json!({
            "provider": "opencode",
            "appliedRevision": 2,
            "refs": ["OPENCODE_GO_API_KEY"],
            "fingerprints": { "OPENCODE_GO_API_KEY": fingerprint("sk-foreign") },
        })
        .to_string();
        let emitted = std::cell::Cell::new(false);
        let response = handle_sync_at(
            body.as_bytes(),
            &path,
            || Ok(accounts.clone()),
            || emitted.set(true),
        );
        assert_eq!(response["conflict"], true);
        assert!(emitted.get());
        let saved = state::load_state(&path).unwrap();
        assert!(saved.opencode_conflict.is_some());
        assert!(saved.floors.opencode.is_some());
        let _ = std::fs::remove_dir_all(dir);
    }
}
