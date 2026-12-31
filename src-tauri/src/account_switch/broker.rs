//! AI 账号自动切换 broker：能力登记、同步 OpenCode Key、处理真实 `QUOTA` 切换。

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use super::opencode_vault;
use super::state::{
    self, effective_order, now_ms, RelayTarget, SwitchResult, SwitchState, UsageGuard,
    DEFAULT_COOLDOWN_MS, USAGE_GUARD_5H_MS, USAGE_GUARD_7D_MS, USAGE_GUARD_CACHE_TTL_MS,
};
use crate::openai::{flow, refresh};
use crate::usage::subscription::{FetchOutcome, ProviderData};

pub(crate) const EVENT_CHANGED: &str = "account-switch-changed";
const MAX_HANDLED: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Provider {
    Chatgpt,
    Opencode,
    MinimaxCn,
    Opendesign,
}

impl Provider {
    pub(crate) fn from_route(route: &str) -> Option<Self> {
        match route {
            "chatgpt" | "xlink-openai-chatgpt" => Some(Self::Chatgpt),
            "opencode" | "opencode-go" => Some(Self::Opencode),
            // 仅严格匹配国内站路由；`minimax` / `minimax-en` / `minimax-2api` 等绝不纳入。
            "minimax-cn" | "minimax_cn" => Some(Self::MinimaxCn),
            "xlink-opendesign" | "opendesign" => Some(Self::Opendesign),
            _ => None,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Chatgpt => "chatgpt",
            Self::Opencode => "opencode",
            Self::MinimaxCn => "minimax_cn",
            Self::Opendesign => "opendesign",
        }
    }

    pub(crate) fn config_key(self) -> &'static str {
        match self {
            Self::Chatgpt => "chatgpt",
            Self::Opencode => "opencode",
            Self::MinimaxCn => "minimaxCn",
            Self::Opendesign => "opendesign",
        }
    }

    fn from_relay_token(token: &str) -> Option<Self> {
        match token {
            "minimaxCn" => Some(Self::MinimaxCn),
            _ => Self::from_route(token),
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Chatgpt => "ChatGPT",
            Self::Opencode => "OpenCode",
            Self::MinimaxCn => "MiniMax-CN",
            Self::Opendesign => "OpenDesign",
        }
    }

    pub(crate) fn is_key_pool(self) -> bool {
        matches!(self, Self::Opencode | Self::MinimaxCn | Self::Opendesign)
    }

    pub(crate) fn vault_kind(self) -> Option<opencode_vault::VaultKind> {
        match self {
            Self::Chatgpt => None,
            Self::Opencode => Some(opencode_vault::OPENCODE_VAULT),
            Self::MinimaxCn => Some(opencode_vault::MINIMAX_CN_VAULT),
            Self::Opendesign => Some(opencode_vault::OPENDESIGN_VAULT),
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
    pub(crate) relay: bool,
    #[serde(skip)]
    pub(crate) kernel_agent_status: bool,
    pub(crate) updated_at: u64,
}

impl InstanceCapability {
    fn ready(&self, provider: Provider) -> bool {
        self.kernel_request_finish
            && self.plugin_handshake
            && (provider == Provider::Chatgpt || (self.pre_step && self.credentials_ready))
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RelayCatalogEffort {
    pub(crate) id: String,
    pub(crate) name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RelayCatalogModel {
    pub(crate) id: String,
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) efforts: Vec<RelayCatalogEffort>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) default_effort: Option<String>,
}

#[derive(Default)]
struct RuntimeState {
    capabilities: HashMap<String, InstanceCapability>,
    handled: VecDeque<(String, u64, String)>,
    generations: HashMap<String, u64>,
    // 仅在状态写入与凭据回滚都失败时兜住本进程的在途请求。
    chatgpt_unsaved_change: Option<u64>,
    catalogs: HashMap<String, Vec<RelayCatalogModel>>,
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
    static MINIMAX_CN_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    static OPENDESIGN_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    match provider {
        Provider::Chatgpt => CHATGPT_LOCK.get_or_init(|| Mutex::new(())),
        Provider::Opencode => OPENCODE_LOCK.get_or_init(|| Mutex::new(())),
        Provider::MinimaxCn => MINIMAX_CN_LOCK.get_or_init(|| Mutex::new(())),
        Provider::Opendesign => OPENDESIGN_LOCK.get_or_init(|| Mutex::new(())),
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
    let has_agent_status = ["lib/index.js", "src/agent.ts"].iter().any(|rel| {
        std::fs::read_to_string(agent_loop.join(rel))
            .map(|text| text.contains("agent/status"))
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
            relay: false,
            kernel_agent_status: false,
            updated_at: 0,
        });
    entry.kernel_version = kernel_version;
    entry.kernel_request_finish = has_hook;
    entry.plugin_handshake = false;
    entry.relay = false;
    entry.kernel_agent_status = has_agent_status;
    entry.updated_at = now_ms();
}

pub(crate) fn capabilities_snapshot() -> Vec<InstanceCapability> {
    let rt = runtime().lock().unwrap_or_else(|p| p.into_inner());
    let mut list: Vec<InstanceCapability> = rt.capabilities.values().cloned().collect();
    list.sort_by(|a, b| a.instance.cmp(&b.instance));
    list
}

pub(crate) fn catalogs_snapshot() -> HashMap<String, Vec<RelayCatalogModel>> {
    let rt = runtime().lock().unwrap_or_else(|p| p.into_inner());
    rt.catalogs.clone()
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
    note_manual_change_with_locked(provider, None)
}

/// 账号移除 / 全部退出时顺带清理 ChatGPT 别名、暂停、冷却与顺序；空切片表示清空全部。
pub(crate) fn note_manual_change_forgetting_locked(
    provider: Provider,
    forget_chatgpt_accounts: &[String],
) -> Result<(), String> {
    note_manual_change_with_locked(provider, Some(forget_chatgpt_accounts))
}

fn apply_manual_change(
    st: &mut SwitchState,
    provider: Provider,
    forget_chatgpt_accounts: Option<&[String]>,
    now: u64,
) {
    match provider {
        Provider::Chatgpt => {
            st.floors.chatgpt = Some(now);
            st.active_changed_at.chatgpt = Some(now);
        }
        Provider::Opencode | Provider::MinimaxCn | Provider::Opendesign => {
            st.set_floor_for(provider, Some(now));
            st.set_active_changed_at_for(provider, Some(now));
            st.revision = st.revision.wrapping_add(1);
        }
    }
    if let Some(ids) = forget_chatgpt_accounts {
        if ids.is_empty() {
            st.order.chatgpt.clear();
            st.paused.chatgpt.clear();
            st.cooldowns.chatgpt.clear();
            st.chatgpt_aliases.clear();
        } else {
            for id in ids {
                st.order.chatgpt.retain(|entry| entry != id);
                st.paused.chatgpt.retain(|entry| entry != id);
                st.cooldowns.chatgpt.remove(id);
                st.chatgpt_aliases.remove(id);
            }
        }
    }
}

fn note_manual_change_with_locked(
    provider: Provider,
    forget_chatgpt_accounts: Option<&[String]>,
) -> Result<(), String> {
    let _state = state::state_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let path = state::state_file();
    let mut st = state::load_state(&path)?;
    apply_manual_change(&mut st, provider, forget_chatgpt_accounts, now_ms());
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
    #[serde(default)]
    catalogs: HashMap<String, Vec<RelayCatalogModel>>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct HandshakeHooks {
    #[serde(default)]
    pre_step: bool,
    #[serde(default)]
    relay: bool,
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
    let catalogs = req.catalogs;
    let mut rt = runtime().lock().unwrap_or_else(|p| p.into_inner());
    let Some(entry) = rt.capabilities.get_mut(scope) else {
        return serde_json::json!({ "ok": false, "error": "unknown_instance" });
    };
    entry.plugin_handshake = true;
    entry.pre_step = hooks.pre_step;
    entry.relay = hooks.relay && entry.kernel_agent_status;
    entry.credentials_ready = creds.describe && creds.set && creds.resolve && creds.unset;
    entry.updated_at = now_ms();
    let response = serde_json::json!({ "ok": true, "protocol": 1,
        "chatgpt": entry.ready(Provider::Chatgpt),
        "opencode": entry.ready(Provider::Opencode),
        "minimaxCn": entry.ready(Provider::MinimaxCn),
        "opendesign": entry.ready(Provider::Opendesign),
        "relay": entry.relay && entry.plugin_handshake });
    if !catalogs.is_empty() {
        rt.catalogs = catalogs;
    }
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
    if !provider.is_key_pool() {
        return serde_json::json!({ "ok": true, "managed": true, "revision": 0 });
    }
    let _serial = provider_lock(provider)
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let _state = state::state_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let state_path = state::state_file();
    handle_sync_for(
        provider,
        body,
        &state_path,
        || {
            let mode = crate::shell::settings::current_mode().as_str().to_string();
            let xlink_home = crate::shell::paths::xlink_home();
            let kind = provider.vault_kind().expect("API Key 池必须有 vault");
            let vault_path = opencode_vault::vault_file_for(kind);
            opencode_vault::load_accounts_with_kind(
                kind,
                &vault_path,
                &mode,
                &xlink_home,
                crate::openai::vault::keyring_get,
            )
        },
        || emit_changed(Some(provider)),
    )
}

struct SyncPlan {
    response: serde_json::Value,
    save_state: bool,
    emit: bool,
}

/// 计算 API Key 池（OpenCode / MiniMax-CN）同步结果（不读写磁盘）；冲突时更新 `st`
/// 由调用方负责落盘并检查错误。两个池的 active / 冲突 / 已管理指纹 / 路由完全隔离。
fn plan_key_pool_sync(
    provider: Provider,
    st: &mut SwitchState,
    accounts: &opencode_vault::OpencodeAccounts,
    refs: &[String],
    fingerprints: &HashMap<String, String>,
    applied_revision: Option<u64>,
    now: u64,
) -> SyncPlan {
    let label = provider.label();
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
    if st.conflict_for(provider).is_some() {
        return reply(st);
    }
    let vault_hashes: HashSet<String> = accounts
        .entries
        .values()
        .filter_map(|entry| state::key_fingerprint(&entry.api_key))
        .collect();
    let owned_hashes: HashSet<String> = st.owned_key_hashes_for(provider).iter().cloned().collect();
    let clean_refs: Vec<&String> = refs.iter().filter(|r| !r.trim().is_empty()).collect();

    let Some(active_id) = st.active_for(provider).map(str::to_string) else {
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
            "{label} 凭据 {} 不属于当前账号池，已暂停自动切换",
            bad_refs.join("、")
        ))
    } else if distinct.len() > 1 {
        let names: Vec<&str> = non_empty.iter().map(|(r, _)| r.as_str()).collect();
        Some(format!(
            "{label} 多个凭据引用的当前值不一致（{}），已暂停自动切换",
            names.join("、")
        ))
    } else {
        None
    };
    if let Some(detail) = conflict_detail {
        st.set_conflict_for(provider, Some(detail.clone()));
        st.set_floor_for(provider, Some(now));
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

#[cfg(test)]
fn plan_opencode_sync(
    st: &mut SwitchState,
    accounts: &opencode_vault::OpencodeAccounts,
    refs: &[String],
    fingerprints: &HashMap<String, String>,
    applied_revision: Option<u64>,
    now: u64,
) -> SyncPlan {
    plan_key_pool_sync(
        Provider::Opencode,
        st,
        accounts,
        refs,
        fingerprints,
        applied_revision,
        now,
    )
}

fn handle_sync_for(
    provider: Provider,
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
        st.set_conflict_for(provider, Some(msg));
        st.set_floor_for(provider, Some(now_ms()));
        if state::save_state(state_path, &st).is_err() {
            return serde_json::json!({ "ok": false, "error": "state-save-failed" });
        }
        on_emit();
        return serde_json::json!({ "ok": true, "revision": st.revision, "conflict": true });
    }
    let Ok(accounts) = load_vault() else {
        return serde_json::json!({ "ok": false, "error": "vault_unavailable" });
    };
    let plan = plan_key_pool_sync(
        provider,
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

#[cfg(test)]
fn handle_sync_at(
    body: &[u8],
    state_path: &Path,
    load_vault: impl FnOnce() -> Result<opencode_vault::OpencodeAccounts, String>,
    on_emit: impl FnOnce(),
) -> serde_json::Value {
    handle_sync_for(Provider::Opencode, body, state_path, load_vault, on_emit)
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
    if provider.is_key_pool() && state.conflict_for(provider).is_some() {
        return Decision {
            retry: false,
            next_active: None,
            reason: "credential-conflict",
            cooled_account: None,
        };
    }
    if let Some(floor_ms) = state.floor_for(provider) {
        if start_time_ms < floor_ms {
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
    if let Some(changed) = state.active_changed_at_for(provider) {
        if start_time_ms <= changed {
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

    match next_switch_candidate(state, provider, active, candidates, now) {
        Ok(next_active) => Decision {
            retry: true,
            next_active: Some(next_active),
            reason: "switched",
            cooled_account,
        },
        Err(reason) => Decision {
            retry: false,
            next_active: None,
            reason,
            cooled_account,
        },
    }
}

/// 按保存顺序从 active 之后找下一个可用且未暂停 / 未冷却 / 无需重登的账号。
fn next_switch_candidate(
    state: &SwitchState,
    provider: Provider,
    active: &str,
    candidates: &[CandidateInfo],
    now: u64,
) -> Result<String, &'static str> {
    let ids: Vec<String> = candidates.iter().map(|c| c.id.clone()).collect();
    let ordered = effective_order(state.order_for(provider), &ids);
    let paused = state.paused_for(provider);
    let cooldowns = state.cooldowns_for(provider);
    // active 不在候选集时不跳过首项，从索引 0 开始遍历全部候选。
    let (start_idx, first_offset) = match ordered.iter().position(|id| id == active) {
        Some(idx) => (idx, 1),
        None => (0, 0),
    };

    let mut saw_paused = false;
    let mut saw_cooling = false;
    let mut saw_reauth = false;
    for offset in first_offset..ordered.len() {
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
        return Ok(candidate_id.clone());
    }
    Err(if saw_cooling {
        "all-cooling-down"
    } else if saw_paused {
        "all-paused"
    } else if saw_reauth {
        "all-reauth-required"
    } else {
        "no-other-account"
    })
}

fn candidate_usable(
    state: &SwitchState,
    provider: Provider,
    candidate: &CandidateInfo,
    now: u64,
) -> bool {
    candidate.available
        && !candidate.reauth_required
        && !state
            .paused_for(provider)
            .iter()
            .any(|id| id == &candidate.id)
        && !state
            .cooldowns_for(provider)
            .get(&candidate.id)
            .is_some_and(|until| *until > now)
}

pub(crate) fn usable_account_count(
    state: &SwitchState,
    provider: Provider,
    candidates: &[CandidateInfo],
    now: u64,
) -> usize {
    candidates
        .iter()
        .filter(|candidate| candidate_usable(state, provider, candidate, now))
        .count()
}

fn has_usable_account(
    state: &SwitchState,
    provider: Provider,
    candidates: &[CandidateInfo],
    now: u64,
) -> bool {
    usable_account_count(state, provider, candidates, now) > 0
}

fn relay_order(state: &SwitchState) -> Vec<Provider> {
    let mut order = Vec::new();
    for token in &state.relay.order {
        if let Some(provider) = Provider::from_relay_token(token) {
            if !order.contains(&provider) {
                order.push(provider);
            }
        }
    }
    // 旧状态文件里的 order 不含后来新增的厂商；追加到末尾，避免升级后永远不参与接力。
    for provider in [
        Provider::Chatgpt,
        Provider::Opencode,
        Provider::MinimaxCn,
        Provider::Opendesign,
    ] {
        if !order.contains(&provider) {
            order.push(provider);
        }
    }
    order
}

fn relay_preflight(state: &SwitchState, current: Provider) -> Result<(), &'static str> {
    if !state.relay.enabled {
        return Err("relay-disabled");
    }
    if state.conflict_for(current).is_some() {
        return Err("state-untrusted");
    }
    Ok(())
}

fn scan_relay_targets(
    state: &SwitchState,
    sequence: &[Provider],
    visited: &[Provider],
    usable: &dyn Fn(Provider) -> bool,
) -> (Result<(Provider, RelayTarget), &'static str>, Vec<Provider>) {
    let mut saw_unconfigured = false;
    let mut saw_configured_unusable = false;
    let mut skipped_unconfigured = Vec::new();
    for &provider in sequence {
        if visited.contains(&provider) {
            continue;
        }
        let Some(target) = state.relay.targets.target_for(provider) else {
            saw_unconfigured = true;
            skipped_unconfigured.push(provider);
            continue;
        };
        if !usable(provider) {
            saw_configured_unusable = true;
            continue;
        }
        return (Ok((provider, target.clone())), skipped_unconfigured);
    }
    let reason = if saw_configured_unusable {
        "no-usable-account"
    } else if saw_unconfigured {
        "no-target"
    } else {
        "all-visited"
    };
    (Err(reason), skipped_unconfigured)
}

/// 任务结束回到环首：忽略 current 之后的游标，仍先检查开关与状态可信度。
fn first_relay_scan(
    state: &SwitchState,
    current: Provider,
    visited: &[Provider],
    usable: &dyn Fn(Provider) -> bool,
) -> (Result<(Provider, RelayTarget), &'static str>, Vec<Provider>) {
    if let Err(reason) = relay_preflight(state, current) {
        return (Err(reason), Vec::new());
    }
    let order = relay_order(state);
    scan_relay_targets(state, &order, visited, usable)
}

#[allow(dead_code, reason = "接力纯判定，供单测直接验证环与 visited 语义")]
pub(crate) fn first_relay_target(
    state: &SwitchState,
    current: Provider,
    visited: &[Provider],
    usable: &dyn Fn(Provider) -> bool,
) -> Result<(Provider, RelayTarget), &'static str> {
    first_relay_scan(state, current, visited, usable).0
}

/// 接力纯判定：当前厂商可用则不动，否则只向后找，不回绕。
fn next_relay_scan(
    state: &SwitchState,
    current: Provider,
    visited: &[Provider],
    usable: &dyn Fn(Provider) -> bool,
) -> (Result<(Provider, RelayTarget), &'static str>, Vec<Provider>) {
    if let Err(reason) = relay_preflight(state, current) {
        return (Err(reason), Vec::new());
    }
    if usable(current) {
        return (Err("current-usable"), Vec::new());
    }
    let order = relay_order(state);
    let start = order
        .iter()
        .position(|provider| *provider == current)
        .map_or(order.len(), |index| index + 1);
    scan_relay_targets(state, &order[start..], visited, usable)
}

#[allow(dead_code, reason = "接力纯判定，供单测直接验证环与 visited 语义")]
pub(crate) fn next_relay_target(
    state: &SwitchState,
    current: Provider,
    visited: &[Provider],
    usable: &dyn Fn(Provider) -> bool,
) -> Result<(Provider, RelayTarget), &'static str> {
    next_relay_scan(state, current, visited, usable).0
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelayRequest {
    #[serde(default)]
    instance: String,
    current: String,
    #[serde(default)]
    visited: Vec<String>,
    #[serde(default)]
    reset: bool,
    #[serde(default)]
    current_exhausted: bool,
}

fn relay_next_json(provider: Provider, target: &RelayTarget) -> serde_json::Value {
    let mut next = serde_json::json!({
        "provider": provider.config_key(),
        "route": &target.route,
        "model": &target.model,
    });
    if let Some(effort) = &target.reasoning_effort {
        next["reasoningEffort"] = serde_json::json!(effort);
    }
    next
}

fn relay_reply(reason: &str, skipped: &[Provider]) -> serde_json::Value {
    let mut response = serde_json::json!({ "reason": reason });
    if !skipped.is_empty() {
        response["skipped"] = serde_json::json!(skipped
            .iter()
            .map(|provider| provider.config_key())
            .collect::<Vec<_>>());
    }
    response
}

fn relay_at(
    scope: &str,
    body: &[u8],
    state_path: &Path,
    usable: &dyn Fn(&SwitchState, Provider) -> bool,
    now: u64,
    save: &dyn Fn(&Path, &SwitchState) -> Result<(), String>,
) -> (serde_json::Value, Option<Provider>) {
    let Ok(req) = serde_json::from_slice::<RelayRequest>(body) else {
        return (serde_json::json!({ "reason": "invalid-request" }), None);
    };
    if req.instance != scope {
        return (serde_json::json!({ "reason": "instance-mismatch" }), None);
    }
    let Some(current) = Provider::from_relay_token(&req.current) else {
        return (serde_json::json!({ "reason": "unmanaged-provider" }), None);
    };
    let Some(visited) = req
        .visited
        .iter()
        .map(|token| Provider::from_relay_token(token))
        .collect::<Option<Vec<Provider>>>()
    else {
        return (serde_json::json!({ "reason": "unmanaged-provider" }), None);
    };
    let _state = state::state_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let Ok(mut st) = state::load_state(state_path) else {
        return (serde_json::json!({ "reason": "state-untrusted" }), None);
    };
    let selection = {
        let current_exhausted = req.current_exhausted && !req.reset;
        let usable_provider = |provider: Provider| {
            !(current_exhausted && provider == current) && usable(&st, provider)
        };
        if req.reset {
            first_relay_scan(&st, current, &visited, &usable_provider)
        } else {
            next_relay_scan(&st, current, &visited, &usable_provider)
        }
    };
    let (selection, skipped) = selection;
    let (next_provider, target) = match selection {
        Ok(next) => next,
        Err(reason) => return (relay_reply(reason, &skipped), None),
    };
    if req.reset {
        // 任务结束复位只选目标，不写切换历史：它不是额度用尽触发的接力。
        if next_provider == current {
            return (relay_reply("current-usable", &skipped), None);
        }
        let next = relay_next_json(next_provider, &target);
        let mut response = relay_reply("ok", &skipped);
        response["next"] = next;
        return (response, Some(next_provider));
    }
    let next = relay_next_json(next_provider, &target);
    st.record_result(SwitchResult {
        at: now,
        provider: current.as_str().to_string(),
        instance: Some(scope.to_string()),
        from: Some(current.as_str().to_string()),
        to: Some(next_provider.as_str().to_string()),
        reason: "relay-switched".to_string(),
    });
    if save(state_path, &st).is_err() {
        return (relay_reply("state-untrusted", &skipped), None);
    }
    let mut response = relay_reply("ok", &skipped);
    response["next"] = next;
    (response, Some(next_provider))
}

fn relay_candidates(provider: Provider, mode: &str) -> Vec<CandidateInfo> {
    match provider {
        Provider::Chatgpt => flow::SwitchVault::load(
            &flow::shell_flow_paths(),
            mode,
            crate::openai::vault::keyring_get,
        )
        .ok()
        .flatten()
        .map(|vault| chatgpt_candidates(&vault.snapshot()))
        .unwrap_or_default(),
        Provider::Opencode | Provider::MinimaxCn | Provider::Opendesign => {
            let kind = provider.vault_kind().expect("API Key 池必须有 vault");
            opencode_vault::load_accounts_with_kind(
                kind,
                &opencode_vault::vault_file_for(kind),
                mode,
                &crate::shell::paths::xlink_home(),
                crate::openai::vault::keyring_get,
            )
            .map(|accounts| vault_candidates(&accounts))
            .unwrap_or_default()
        }
    }
}

pub(crate) fn handle_relay(scope: &str, body: &[u8]) -> serde_json::Value {
    let (response, next) = {
        // 固定 provider → state 的全局锁序，避免与命令层/其他 broker 路由互锁。
        let _guards: Vec<_> = [
            Provider::Chatgpt,
            Provider::Opencode,
            Provider::MinimaxCn,
            Provider::Opendesign,
        ]
        .into_iter()
        .map(|provider| {
            provider_lock(provider)
                .lock()
                .unwrap_or_else(|p| p.into_inner())
        })
        .collect();
        let mode = crate::shell::settings::current_mode().as_str().to_string();
        let now = now_ms();
        let cache = RefCell::new(HashMap::<Provider, Vec<CandidateInfo>>::new());
        let usable = |st: &SwitchState, provider: Provider| {
            let mut cache = cache.borrow_mut();
            let candidates = cache
                .entry(provider)
                .or_insert_with(|| relay_candidates(provider, &mode));
            has_usable_account(st, provider, candidates, now)
        };
        relay_at(
            scope,
            body,
            &state::state_file(),
            &usable,
            now,
            &state::save_state,
        )
    };
    if let Some(provider) = next {
        emit_changed(Some(provider));
    }
    response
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
    /// `RATE_LIMIT`（429）上报：多数是临时限流，先用用量读数确认额度用尽才换号。
    #[serde(default)]
    rate_limited: bool,
    /// 429 正文已写明额度用尽（如 MiniMax 的「Token Plan 用量上限」）：读数只定冷却时间，不再当门槛。
    #[serde(default)]
    quota_exhausted: bool,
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
    let mut req = req;
    if req.rate_limited {
        let mode = crate::shell::settings::current_mode().as_str().to_string();
        let xlink_home = crate::shell::paths::xlink_home();
        let confirmed = || {
            rate_limit_exhausted_reset_at(
                provider,
                &state::state_file(),
                &|| {
                    let kind = provider.vault_kind().expect("API Key 池必须有 vault");
                    opencode_vault::load_accounts_with_kind(
                        kind,
                        &opencode_vault::vault_file_for(kind),
                        &mode,
                        &xlink_home,
                        crate::openai::vault::keyring_get,
                    )
                },
                &|key| fetch_key_usage(provider, key),
                &now_ms,
            )
        };
        match rate_limit_reset_at(req.quota_exhausted, confirmed) {
            Ok(until) => req.reset_at_ms = until,
            Err(reason) => return serde_json::json!({ "retry": false, "reason": reason }),
        }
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
            Provider::Opencode | Provider::MinimaxCn | Provider::Opendesign => {
                let kind = provider.vault_kind().expect("API Key 池必须有 vault");
                opencode_vault::load_accounts_with_kind(
                    kind,
                    &opencode_vault::vault_file_for(kind),
                    &mode,
                    &crate::shell::paths::xlink_home(),
                    crate::openai::vault::keyring_get,
                )
                .map(|accounts| QuotaPool::KeyPool(provider, accounts))
            }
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
            state::save_state,
        )
    };
    if response["reason"] == "switched" {
        crate::shell::shell_events::record(
            "account-switch",
            &format!("{} 自动切换账号成功", provider.as_str()),
        );
    }
    if response["rollbackError"].is_string() {
        crate::shell::shell_events::record(
            "account-switch",
            "ChatGPT 自动切换状态写入失败，凭据回滚也失败，请检查当前账号",
        );
    }
    if changed {
        emit_changed(Some(provider));
    }
    response
}

enum QuotaPool {
    Chatgpt(Option<flow::SwitchVault>),
    KeyPool(Provider, opencode_vault::OpencodeAccounts),
}

fn reconcile_chatgpt_active(
    rt: &mut RuntimeState,
    vault: &flow::SwitchVault,
    current_active: &Option<String>,
    response: &mut serde_json::Value,
    changed: &mut bool,
) -> (Option<String>, bool) {
    let mut read_ok = true;
    let actual = vault.read_active().unwrap_or_else(|_| {
        read_ok = false;
        response["readError"] = serde_json::json!("vault-unavailable");
        None
    });
    if actual != *current_active {
        rt.chatgpt_unsaved_change = Some(now_ms());
        *changed = true;
    }
    response["activeAccountId"] = serde_json::json!(actual);
    (actual, read_ok)
}

fn commit_quota_hit(
    runtime: &Mutex<RuntimeState>,
    state_path: &Path,
    attempt: QuotaAttempt,
    req: QuotaHitRequest,
    mut pool: QuotaPool,
    changed: &mut bool,
    save: impl FnOnce(&Path, &SwitchState) -> Result<(), String>,
) -> serde_json::Value {
    let (provider, active, candidates): (_, _, Vec<CandidateInfo>) = match &pool {
        QuotaPool::Chatgpt(Some(vault)) => {
            let snap = vault.snapshot();
            let list = chatgpt_candidates(&snap);
            (Provider::Chatgpt, snap.active, list)
        }
        QuotaPool::Chatgpt(None) => (Provider::Chatgpt, None, Vec::new()),
        QuotaPool::KeyPool(key_provider, accounts) => {
            (*key_provider, None, vault_candidates(accounts))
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
        Provider::Opencode | Provider::MinimaxCn | Provider::Opendesign => {
            st.active_for(provider).map(str::to_string)
        }
    };
    let now = now_ms();
    let account_count = candidates.len();
    if provider == Provider::Chatgpt {
        st.active_changed_at.chatgpt = st.active_changed_at.chatgpt.max(rt.chatgpt_unsaved_change);
    }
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
        st.cooldowns_for_mut(provider).insert(cooled_id, until);
    }

    let previous_revision = st.revision;
    let mut active_out = current_active.clone();
    let instance = (!req.instance.is_empty()).then_some(req.instance.clone());
    if decision.retry && decision.reason == "switched" {
        if let Some(target_id) = decision.next_active.clone() {
            let switch_failed = match &mut pool {
                QuotaPool::Chatgpt(Some(vault)) => vault.switch_to(&target_id).is_err(),
                QuotaPool::Chatgpt(None) => true,
                QuotaPool::KeyPool(key_provider, _) => {
                    st.set_active_for(*key_provider, Some(target_id.clone()));
                    st.set_usage_guard_hold_for(*key_provider, Some(target_id.clone()));
                    st.revision = st.revision.wrapping_add(1);
                    false
                }
            };
            if switch_failed {
                let mut response = serde_json::json!({
                    "retry": false,
                    "activeAccountId": current_active,
                    "revision": st.revision,
                    "accountCount": account_count,
                    "reason": "switch-failed",
                });
                let mut to = None;
                if let QuotaPool::Chatgpt(Some(vault)) = &pool {
                    let (actual, read_ok) = reconcile_chatgpt_active(
                        &mut rt,
                        vault,
                        &current_active,
                        &mut response,
                        changed,
                    );
                    if read_ok && actual != current_active {
                        st.set_active_changed_at_for(provider, Some(now));
                        to = actual;
                    }
                }
                st.record_result(SwitchResult {
                    at: now,
                    provider: provider.as_str().to_string(),
                    instance,
                    from: current_active.clone(),
                    to,
                    reason: "switch-failed".to_string(),
                });
                if state::save_state(state_path, &st).is_err() {
                    response["error"] = serde_json::json!("state-save-failed");
                } else {
                    *changed = true;
                }
                return response;
            }
            st.set_active_changed_at_for(provider, Some(now));
            st.record_result(SwitchResult {
                at: now,
                provider: provider.as_str().to_string(),
                instance,
                from: current_active.clone(),
                to: Some(target_id.clone()),
                reason: "quota-switched".to_string(),
            });
            active_out = Some(target_id.clone());
            if save(state_path, &st).is_err() {
                let mut response = serde_json::json!({
                    "retry": false,
                    "activeAccountId": current_active,
                    "revision": previous_revision,
                    "accountCount": account_count,
                    "reason": "state-save-failed",
                    "error": "state-save-failed",
                });
                // 目录同步可能在原子替换之后报错，此时两边已一致，不能再撤回凭据。
                if state::load_state(state_path).as_ref() == Ok(&st) {
                    *changed = true;
                    response["activeAccountId"] = serde_json::json!(target_id);
                    response["revision"] = serde_json::json!(st.revision);
                } else if let (QuotaPool::Chatgpt(Some(vault)), Some(previous)) =
                    (&mut pool, current_active.as_deref())
                {
                    // 仍持有 provider 和 refresh 锁，沿用原密钥。
                    if vault.switch_to(previous).is_err() {
                        response["rollbackError"] = serde_json::json!("vault-rollback-failed");
                        reconcile_chatgpt_active(
                            &mut rt,
                            vault,
                            &current_active,
                            &mut response,
                            changed,
                        );
                    }
                }
                return response;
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
        st.record_result(SwitchResult {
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

pub(crate) fn chatgpt_candidates(snapshot: &flow::AccountsSnapshot) -> Vec<CandidateInfo> {
    snapshot
        .accounts
        .iter()
        .map(|account| CandidateInfo {
            id: account.sub.clone(),
            available: true,
            reauth_required: account.reauth_required,
        })
        .collect()
}

pub(crate) fn vault_candidates(accounts: &opencode_vault::OpencodeAccounts) -> Vec<CandidateInfo> {
    accounts
        .entries
        .values()
        .map(|account| CandidateInfo {
            id: account.id.clone(),
            available: state::key_fingerprint(&account.api_key).is_some(),
            reauth_required: false,
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageGuardRequest {
    provider: String,
    #[serde(default)]
    instance: String,
}

fn usage_guard_reply(switched: bool, reason: &str) -> serde_json::Value {
    serde_json::json!({ "switched": switched, "reason": reason })
}

#[derive(Clone, Debug, PartialEq)]
struct WindowReading {
    used_percent: f64,
    resets_at_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct UsageReading {
    five_hour: Option<WindowReading>,
    seven_day: Option<WindowReading>,
}

fn usage_reading_from_outcome(outcome: FetchOutcome) -> Option<UsageReading> {
    let tiers = match outcome {
        FetchOutcome::Success(ProviderData::Plan { tiers }) => tiers,
        FetchOutcome::Success(ProviderData::PlanWithBalance { tiers, .. }) => tiers,
        _ => return None,
    };
    let mut reading = UsageReading::default();
    let mut reliable = false;
    for tier in tiers {
        if tier.unlimited || !tier.remaining_percent.is_finite() {
            continue;
        }
        let window = WindowReading {
            used_percent: 100.0 - tier.remaining_percent,
            resets_at_ms: tier.resets_at_ms,
        };
        match tier.name.as_str() {
            "5h" => {
                reading.five_hour = Some(window);
                reliable = true;
            }
            "7d" | "weekly" => {
                reading.seven_day = Some(window);
                reliable = true;
            }
            _ => {}
        }
    }
    reliable.then_some(reading)
}

/// 命中任一已启用窗口时返回旧账号应冷却到的时刻（重置时间优先，两个都命中取较晚）。
fn usage_guard_reset_at(reading: &UsageReading, guard: &UsageGuard, now: u64) -> Option<u64> {
    let hit_until = |window: &Option<WindowReading>, threshold: u8, fallback_ms: u64| {
        let window = window.as_ref()?;
        if window.used_percent < threshold as f64 {
            return None;
        }
        Some(
            window
                .resets_at_ms
                .filter(|reset| *reset > now)
                .unwrap_or_else(|| now.saturating_add(fallback_ms)),
        )
    };
    let five = hit_until(
        &reading.five_hour,
        guard.five_hour_percent,
        USAGE_GUARD_5H_MS,
    );
    let seven = hit_until(
        &reading.seven_day,
        guard.seven_day_percent,
        USAGE_GUARD_7D_MS,
    );
    match (five, seven) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

#[derive(Clone)]
struct CachedUsageReading {
    fetched_at_ms: u64,
    reading: UsageReading,
}

fn usage_guard_cache() -> &'static Mutex<HashMap<String, CachedUsageReading>> {
    static CACHE: OnceLock<Mutex<HashMap<String, CachedUsageReading>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn usage_guard_failures() -> &'static Mutex<HashMap<String, u64>> {
    static FAILURES: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    FAILURES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn usage_guard_failure_cached(fingerprint: &str, now: u64) -> bool {
    usage_guard_failures()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(fingerprint)
        .is_some_and(|failed_at| now.saturating_sub(*failed_at) < USAGE_GUARD_CACHE_TTL_MS)
}

fn store_usage_guard_failure(fingerprint: &str, now: u64) {
    let mut failures = usage_guard_failures()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    failures.retain(|_, failed_at| now.saturating_sub(*failed_at) < USAGE_GUARD_CACHE_TTL_MS);
    failures.insert(fingerprint.to_string(), now);
}

fn clear_usage_guard_failure(fingerprint: &str) {
    usage_guard_failures()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(fingerprint);
}

fn cached_usage_reading(fingerprint: &str, now: u64) -> Option<UsageReading> {
    let cache = usage_guard_cache()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    cache
        .get(fingerprint)
        .filter(|cached| now.saturating_sub(cached.fetched_at_ms) < USAGE_GUARD_CACHE_TTL_MS)
        .map(|cached| cached.reading.clone())
}

fn store_usage_reading(fingerprint: &str, now: u64, reading: UsageReading) {
    let mut cache = usage_guard_cache()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    cache.retain(|_, cached| now.saturating_sub(cached.fetched_at_ms) < USAGE_GUARD_CACHE_TTL_MS);
    cache.insert(
        fingerprint.to_string(),
        CachedUsageReading {
            fetched_at_ms: now,
            reading,
        },
    );
}

/// 缓存按 Key 指纹（不含明文）绑定 60 秒；过期后必须重新查询，失败时不退回旧读数。
fn load_usage_reading(
    fingerprint: &str,
    api_key: &str,
    now: &dyn Fn() -> u64,
    fetch: &dyn Fn(&str) -> FetchOutcome,
) -> Option<UsageReading> {
    let checked_at = now();
    if let Some(reading) = cached_usage_reading(fingerprint, checked_at) {
        return Some(reading);
    }
    if usage_guard_failure_cached(fingerprint, checked_at) {
        return None;
    }
    let Some(reading) = usage_reading_from_outcome(fetch(api_key)) else {
        store_usage_guard_failure(fingerprint, now());
        return None;
    };
    clear_usage_guard_failure(fingerprint);
    store_usage_reading(fingerprint, now(), reading.clone());
    Some(reading)
}

fn fetch_key_usage(provider: Provider, key: &str) -> FetchOutcome {
    match provider {
        Provider::Opencode => crate::usage::subscription_opencode::fetch(key),
        Provider::MinimaxCn => crate::usage::subscription::fetch_minimax(
            crate::usage::subscription::PROVIDER_MINIMAX_CN,
            key,
        ),
        Provider::Opendesign => crate::usage::subscription_opendesign::fetch_plan(key),
        Provider::Chatgpt => unreachable!("ChatGPT 不使用 API Key 用量"),
    }
}

/// 限流（429）按额度用尽处理的门槛：任一窗口已用 ≥98%（剩余 ≤2%，界面四舍五入后显示 1% 或 0%）。
const USAGE_EXHAUSTED_PERCENT: u8 = 98;

/// 限流放行门槛：`quota_exhausted`（目前只有 MiniMax 国内站按正文措辞上报）时，读数只用来定
/// 冷却到期时间，读不到或未达门槛也放行（冷却用默认 5 小时）；其余 429 仍要读数确认，避免临时限流误冷却账号。
fn rate_limit_reset_at(
    quota_exhausted: bool,
    confirm: impl FnOnce() -> Result<u64, &'static str>,
) -> Result<Option<u64>, &'static str> {
    match confirm() {
        Ok(until) => Ok(Some(until)),
        Err(_) if quota_exhausted => Ok(None),
        Err(reason) => Err(reason),
    }
}

/// 限流是否其实是额度用尽：读当前号用量，命中门槛才放行换号，并返回应冷却到的重置时刻。
/// 不满足时返回原因，调用方直接透传原错误，避免临时限流误冷却账号。
fn rate_limit_exhausted_reset_at(
    provider: Provider,
    state_path: &Path,
    load_vault: &dyn Fn() -> Result<opencode_vault::OpencodeAccounts, String>,
    fetch: &dyn Fn(&str) -> FetchOutcome,
    now: &dyn Fn() -> u64,
) -> Result<u64, &'static str> {
    if !provider.is_key_pool() {
        return Err("rate-limit-unverified");
    }
    let (quota_key, fingerprint) = {
        let _state = state::state_lock()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let st = state::load_state(state_path).map_err(|_| "state-unavailable")?;
        if !st.enabled {
            return Err("disabled");
        }
        let active_id = st.active_for(provider).ok_or("not-signed-in")?;
        let accounts = load_vault().map_err(|_| "vault-unavailable")?;
        let quota_key = accounts
            .entries
            .get(active_id)
            .and_then(|account| account.quota_key(provider))
            .ok_or("active-key-unavailable")?;
        let fingerprint = state::key_fingerprint(&quota_key).ok_or("active-key-unavailable")?;
        (quota_key, fingerprint)
    };
    let reading =
        load_usage_reading(&fingerprint, &quota_key, now, fetch).ok_or("usage-unavailable")?;
    let exhausted = UsageGuard {
        enabled: true,
        five_hour_percent: USAGE_EXHAUSTED_PERCENT,
        seven_day_percent: USAGE_EXHAUSTED_PERCENT,
    };
    usage_guard_reset_at(&reading, &exhausted, now()).ok_or("rate-limit-not-exhausted")
}

#[derive(Clone)]
struct UsageGuardSnapshot {
    active_id: String,
    api_key: String,
    fingerprint: String,
    revision: u64,
    guard: UsageGuard,
    /// 未暂停、未冷却且有指纹的候选账号（ID, Key），供命中阈值后比较剩余额度。
    candidates: Vec<(String, String)>,
}

/// 阈值换号的候选：按保存顺序列出未暂停、未冷却且有指纹的账号（不含 active）。
fn usage_guard_candidates(
    state: &SwitchState,
    provider: Provider,
    active: &str,
    accounts: &opencode_vault::OpencodeAccounts,
    now: u64,
) -> Vec<(String, String)> {
    let ids: Vec<String> = accounts.entries.keys().cloned().collect();
    let paused = state.paused_for(provider);
    let cooldowns = state.cooldowns_for(provider);
    effective_order(state.order_for(provider), &ids)
        .into_iter()
        .filter(|id| id != active)
        .filter(|id| !paused.iter().any(|p| p == id))
        .filter(|id| !cooldowns.get(id).is_some_and(|until| *until > now))
        .filter_map(|id| {
            let key = accounts.entries.get(&id)?.quota_key(provider)?;
            state::key_fingerprint(&key).map(|_| (id, key))
        })
        .collect()
}

/// 最紧窗口的剩余百分比；没有可靠读数时没有值。
fn bottleneck_remaining(reading: &UsageReading) -> Option<f64> {
    [reading.five_hour.as_ref(), reading.seven_day.as_ref()]
        .into_iter()
        .flatten()
        .map(|window| 100.0 - window.used_percent)
        .reduce(f64::min)
}

fn usage_guard_snapshot(
    provider: Provider,
    st: &SwitchState,
    accounts: &opencode_vault::OpencodeAccounts,
    now: u64,
) -> Result<UsageGuardSnapshot, &'static str> {
    if !st.enabled {
        return Err("disabled");
    }
    if !st.usage_guard_for(provider).enabled {
        return Err("usage-guard-disabled");
    }
    if st.conflict_for(provider).is_some() {
        return Err("credential-conflict");
    }
    let Some(active_id) = st.active_for(provider).map(str::to_string) else {
        return Err("not-signed-in");
    };
    let Some(entry) = accounts.entries.get(&active_id) else {
        return Err("active-key-unavailable");
    };
    let Some(api_key) = entry.quota_key(provider) else {
        return Err("active-key-unavailable");
    };
    let Some(fingerprint) = state::key_fingerprint(&api_key) else {
        return Err("active-key-unavailable");
    };
    if st.usage_guard_hold_for(provider) == Some(active_id.as_str()) {
        return Err("held");
    }
    let candidates = usage_guard_candidates(st, provider, &active_id, accounts, now);
    if candidates.is_empty() {
        return Err("no-other-account");
    }
    Ok(UsageGuardSnapshot {
        active_id,
        api_key,
        fingerprint,
        revision: st.revision,
        guard: st.usage_guard_for(provider).clone(),
        candidates,
    })
}

#[allow(clippy::too_many_arguments)]
fn handle_usage_guard_for(
    provider: Provider,
    scope: &str,
    body: &[u8],
    state_path: &Path,
    load_vault: &dyn Fn() -> Result<opencode_vault::OpencodeAccounts, String>,
    fetch: &dyn Fn(&str) -> FetchOutcome,
    now: &dyn Fn() -> u64,
    save_state: &dyn Fn(&Path, &SwitchState) -> Result<(), String>,
    on_emit: &dyn Fn(),
) -> serde_json::Value {
    let Ok(req) = serde_json::from_slice::<UsageGuardRequest>(body) else {
        return usage_guard_reply(false, "invalid-request");
    };
    if req.instance != scope {
        return usage_guard_reply(false, "instance-mismatch");
    }
    if !provider.is_key_pool() || Provider::from_route(&req.provider) != Some(provider) {
        return usage_guard_reply(false, "unsupported-provider");
    }

    let snapshot = {
        let _serial = provider_lock(provider)
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let _state = state::state_lock()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let Ok(st) = state::load_state(state_path) else {
            return usage_guard_reply(false, "state-unavailable");
        };
        if !st.enabled || !st.usage_guard_for(provider).enabled {
            return usage_guard_reply(false, "disabled");
        }
        let Ok(accounts) = load_vault() else {
            return usage_guard_reply(false, "vault-unavailable");
        };
        match usage_guard_snapshot(provider, &st, &accounts, now()) {
            Ok(snapshot) => snapshot,
            Err(reason) => return usage_guard_reply(false, reason),
        }
    };

    let Some(reading) = load_usage_reading(&snapshot.fingerprint, &snapshot.api_key, now, fetch)
    else {
        return usage_guard_reply(false, "usage-unavailable");
    };
    let Some(until) = usage_guard_reset_at(&reading, &snapshot.guard, now()) else {
        return usage_guard_reply(false, "below-threshold");
    };
    // 按量选号：只换到剩余额度比当前号多的候选里剩余最多的那个，没有就保持当前号。
    let current_left = bottleneck_remaining(&reading).unwrap_or(0.0);
    let mut best: Option<(f64, String)> = None;
    for (id, key) in &snapshot.candidates {
        let Some(fingerprint) = state::key_fingerprint(key) else {
            continue;
        };
        let Some(left) = load_usage_reading(&fingerprint, key, now, fetch)
            .as_ref()
            .and_then(bottleneck_remaining)
        else {
            continue;
        };
        if left > current_left && best.as_ref().is_none_or(|(top, _)| left > *top) {
            best = Some((left, id.clone()));
        }
    }
    let Some((_, best_id)) = best else {
        return usage_guard_reply(false, "no-better-account");
    };

    let _serial = provider_lock(provider)
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let _state = state::state_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let Ok(mut st) = state::load_state(state_path) else {
        return usage_guard_reply(false, "state-unavailable");
    };
    if !st.enabled || !st.usage_guard_for(provider).enabled {
        return usage_guard_reply(false, "disabled");
    }
    let Ok(accounts) = load_vault() else {
        return usage_guard_reply(false, "vault-unavailable");
    };
    if st.usage_guard_for(provider) != &snapshot.guard
        || st.revision != snapshot.revision
        || st.active_for(provider) != Some(snapshot.active_id.as_str())
    {
        return usage_guard_reply(false, "state-changed");
    }
    let Some(entry) = accounts.entries.get(&snapshot.active_id) else {
        return usage_guard_reply(false, "state-changed");
    };
    if entry
        .quota_key(provider)
        .as_deref()
        .and_then(state::key_fingerprint)
        .as_deref()
        != Some(snapshot.fingerprint.as_str())
    {
        return usage_guard_reply(false, "state-changed");
    }

    let now = now();
    let decision = decide_quota_hit(
        &st,
        provider,
        Some(&snapshot.active_id),
        &[CandidateInfo {
            id: best_id,
            available: true,
            reauth_required: false,
        }],
        false,
        now,
        Some(until),
        now,
    );
    if !decision.retry || decision.reason != "switched" {
        return usage_guard_reply(false, decision.reason);
    }
    let Some(next_active) = decision.next_active else {
        return usage_guard_reply(false, "no-other-account");
    };
    if next_active == snapshot.active_id {
        return usage_guard_reply(false, "no-other-account");
    }

    let previous_revision = st.revision;
    st.set_active_for(provider, Some(next_active.clone()));
    st.revision = st.revision.wrapping_add(1);
    st.set_active_changed_at_for(provider, Some(now));
    st.set_usage_guard_hold_for(provider, Some(next_active.clone()));
    st.cooldowns_for_mut(provider)
        .insert(snapshot.active_id.clone(), until);
    st.record_result(SwitchResult {
        at: now,
        provider: provider.as_str().to_string(),
        instance: (!req.instance.is_empty()).then(|| req.instance.clone()),
        from: Some(snapshot.active_id.clone()),
        to: Some(next_active.clone()),
        reason: "usage-threshold-switched".to_string(),
    });
    if save_state(state_path, &st).is_err() {
        return serde_json::json!({
            "switched": false,
            "activeAccountId": snapshot.active_id,
            "revision": previous_revision,
            "reason": "state-save-failed",
            "error": "state-save-failed",
        });
    }
    on_emit();
    serde_json::json!({
        "switched": true,
        "activeAccountId": next_active,
        "revision": st.revision,
        "reason": "usage-threshold-switched",
    })
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn handle_usage_guard_at(
    scope: &str,
    body: &[u8],
    state_path: &Path,
    load_vault: &dyn Fn() -> Result<opencode_vault::OpencodeAccounts, String>,
    fetch: &dyn Fn(&str) -> FetchOutcome,
    now: &dyn Fn() -> u64,
    save_state: &dyn Fn(&Path, &SwitchState) -> Result<(), String>,
    on_emit: &dyn Fn(),
) -> serde_json::Value {
    handle_usage_guard_for(
        Provider::Opencode,
        scope,
        body,
        state_path,
        load_vault,
        fetch,
        now,
        save_state,
        on_emit,
    )
}

pub(crate) fn handle_usage_guard(scope: &str, body: &[u8]) -> serde_json::Value {
    let Ok(req) = serde_json::from_slice::<UsageGuardRequest>(body) else {
        return usage_guard_reply(false, "invalid-request");
    };
    if req.instance != scope {
        return usage_guard_reply(false, "instance-mismatch");
    }
    let Some(provider) = Provider::from_route(&req.provider) else {
        return usage_guard_reply(false, "unsupported-provider");
    };
    if !provider.is_key_pool() {
        return usage_guard_reply(false, "unsupported-provider");
    }
    let mode = crate::shell::settings::current_mode().as_str().to_string();
    let xlink_home = crate::shell::paths::xlink_home();
    let kind = provider.vault_kind().expect("API Key 池必须有 vault");
    let vault_path = opencode_vault::vault_file_for(kind);
    let state_path = state::state_file();
    handle_usage_guard_for(
        provider,
        scope,
        body,
        &state_path,
        &|| {
            opencode_vault::load_accounts_with_kind(
                kind,
                &vault_path,
                &mode,
                &xlink_home,
                crate::openai::vault::keyring_get,
            )
        },
        &|key| fetch_key_usage(provider, key),
        &|| now_ms(),
        &|path, st| state::save_state(path, st),
        &|| emit_changed(Some(provider)),
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::field_reassign_with_default)]

    use super::*;
    use crate::usage::subscription::CacheTier;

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
            relay: true,
            kernel_agent_status: true,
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
    fn quota_commit_matches_disk_and_rejects_duplicate_attempts() {
        use crate::openai::vault;
        #[derive(Clone, Copy, PartialEq)]
        enum Write {
            Success,
            Failed,
            RollbackFailed,
            RollbackReadFailed,
            DirectorySyncFailed,
        }
        use Write::*;
        for (provider, write) in [
            (Provider::Chatgpt, Failed),
            (Provider::Chatgpt, RollbackFailed),
            (Provider::Chatgpt, RollbackReadFailed),
            (Provider::Chatgpt, DirectorySyncFailed),
            (Provider::Chatgpt, Success),
            (Provider::Opencode, Failed),
            (Provider::Opencode, DirectorySyncFailed),
            (Provider::MinimaxCn, Failed),
            (Provider::MinimaxCn, DirectorySyncFailed),
            (Provider::Opencode, Success),
            (Provider::MinimaxCn, Success),
        ] {
            let dir = crate::shell::paths::test_helpers::temp_dir("quota-commit");
            let paths = flow::FlowPaths {
                mode_dir: dir.to_path_buf(),
                vault_file: dir.join("accounts.bin"),
                xlink_home: dir.to_path_buf(),
                issuer_base: String::new(),
                models_base: String::new(),
            };
            let state_path = dir.join("state.json");
            let mut initial = SwitchState {
                enabled: true,
                revision: 7,
                ..Default::default()
            };
            if provider.is_key_pool() {
                initial.set_active_for(provider, Some("a".into()));
            } else {
                let mut accounts = vault::Accounts {
                    active: Some("a".into()),
                    ..Default::default()
                };
                for id in ["a", "b"] {
                    // 旧 active 引用已失效的条目，能切到 b，但真实的 switch_to("a") 会拒绝恢复。
                    if matches!(write, RollbackFailed | RollbackReadFailed) && id == "a" {
                        continue;
                    }
                    accounts.entries.insert(id.into(), serde_json::from_value(serde_json::json!({
                        "sub": id, "clientId": "test", "accessToken": "", "refreshToken": "", "accessExpiresAt": 0
                    })).unwrap());
                }
                vault::save_accounts(&paths.vault_file, &[1; 32], &accounts).unwrap();
            }
            state::save_state(&state_path, &initial).unwrap();
            let scope = "dsh:commit";
            let rt = Mutex::new(ready_runtime(scope));
            let run = |id: &str| {
                let attempt =
                    QuotaAttempt::begin(&rt.lock().unwrap(), scope, id, provider).unwrap();
                let req = QuotaHitRequest {
                    provider: provider.as_str().into(),
                    instance: scope.into(),
                    attempt_id: id.into(),
                    start_time: 1,
                    reset_at_ms: None,
                    rate_limited: false,
                    quota_exhausted: false,
                };
                let pool = if provider.is_key_pool() {
                    QuotaPool::KeyPool(provider, oc_pool(&[("a", "key-a"), ("b", "key-b")]))
                } else {
                    QuotaPool::Chatgpt(
                        flow::SwitchVault::load(&paths, "release", |_, _| {
                            Ok(Some("01".repeat(32)))
                        })
                        .unwrap(),
                    )
                };
                let mut changed = false;
                let result = commit_quota_hit(
                    &rt,
                    &state_path,
                    attempt,
                    req,
                    pool,
                    &mut changed,
                    |path, st| {
                        if matches!(write, Success | DirectorySyncFailed) {
                            state::save_state(path, st)?;
                        }
                        if write == RollbackReadFailed {
                            std::fs::write(&paths.vault_file, b"broken").unwrap();
                        }
                        if write == Success {
                            Ok(())
                        } else {
                            Err("模拟写入失败".into())
                        }
                    },
                );
                (result, changed)
            };
            let (result, changed) = run("first");
            let saved = state::load_state(&state_path).unwrap();
            if write == RollbackReadFailed {
                assert!(vault::load_accounts(&paths.vault_file, &[1; 32]).is_err());
                assert_eq!(result["activeAccountId"], serde_json::Value::Null);
                assert_eq!(result["retry"], false);
                assert_eq!(result["reason"], "state-save-failed");
                assert_eq!(result["error"], "state-save-failed");
                assert_eq!(result["rollbackError"], "vault-rollback-failed");
                assert_eq!(result["readError"], "vault-unavailable");
                assert_eq!(result["revision"], saved.revision);
                assert_eq!(saved, initial);
                assert!(changed);
                assert!(rt.lock().unwrap().chatgpt_unsaved_change.is_some());
                let mut recovered = vault::Accounts {
                    active: Some("b".into()),
                    ..Default::default()
                };
                recovered.entries.insert(
                    "b".into(),
                    serde_json::from_value(serde_json::json!({
                        "sub": "b", "clientId": "test", "accessToken": "", "refreshToken": "", "accessExpiresAt": 0
                    }))
                    .unwrap(),
                );
                vault::save_accounts(&paths.vault_file, &[1; 32], &recovered).unwrap();
                let (duplicate, emitted) = run("first");
                assert_eq!(duplicate["reason"], "already-handled");
                assert_eq!(duplicate["retry"], false);
                assert!(!emitted);
                let (late, emitted) = run("late");
                assert_eq!(late["reason"], "already-switched");
                assert_eq!(late["activeAccountId"], "b");
                assert_eq!(late["retry"], true);
                assert!(!emitted);
                continue;
            }
            let actual = if provider.is_key_pool() {
                saved.active_for(provider).unwrap().to_owned()
            } else {
                vault::load_accounts(&paths.vault_file, &[1; 32])
                    .unwrap()
                    .active
                    .unwrap()
            };
            assert_eq!(actual, if write == Failed { "a" } else { "b" });
            assert_eq!(result["activeAccountId"], actual);
            assert_eq!(result["retry"], write == Success);
            assert_eq!(changed, actual == "b");
            assert_eq!(result["revision"], saved.revision);
            if write == Success {
                assert_eq!(result["reason"], "switched");
            } else {
                assert_eq!(result["reason"], "state-save-failed");
                assert_eq!(result["error"], "state-save-failed");
                assert_eq!(result["rollbackError"].is_string(), write == RollbackFailed);
            }
            if matches!(write, Failed | RollbackFailed) {
                assert_eq!(saved, initial);
            } else {
                assert_eq!(saved.revision, 7 + u64::from(provider.is_key_pool()));
                assert!(saved.cooldowns_for(provider).contains_key("a"));
                assert_eq!(
                    saved.active_changed_at_for(provider),
                    Some(saved.last_result.as_ref().unwrap().at)
                );
            }
            let (duplicate, emitted) = run("first");
            assert_eq!(duplicate["reason"], "already-handled");
            assert_eq!(duplicate["retry"], false);
            assert!(!emitted);
            if actual == "b" {
                let (late, emitted) = run("late");
                assert_eq!(late["reason"], "already-switched");
                assert_eq!(late["activeAccountId"], "b");
                assert_eq!(late["retry"], true);
                assert!(!emitted);
            }
            assert_eq!(state::load_state(&state_path).unwrap(), saved);
        }
    }

    #[test]
    fn reconcile_chatgpt_active_reports_disk_change_and_read_error() {
        use crate::openai::vault;
        let dir = crate::shell::paths::test_helpers::temp_dir("reconcile-chatgpt");
        let paths = flow::FlowPaths {
            mode_dir: dir.to_path_buf(),
            vault_file: dir.join("accounts.bin"),
            xlink_home: dir.to_path_buf(),
            issuer_base: String::new(),
            models_base: String::new(),
        };
        let mut accounts = vault::Accounts {
            active: Some("b".into()),
            ..Default::default()
        };
        accounts.entries.insert(
            "b".into(),
            serde_json::from_value(serde_json::json!({
                "sub": "b", "clientId": "test", "accessToken": "", "refreshToken": "", "accessExpiresAt": 0
            }))
            .unwrap(),
        );
        vault::save_accounts(&paths.vault_file, &[1; 32], &accounts).unwrap();
        let loaded = flow::SwitchVault::load(&paths, "release", |_, _| Ok(Some("01".repeat(32))))
            .unwrap()
            .unwrap();
        let mut rt = RuntimeState::default();
        let mut response = serde_json::json!({ "activeAccountId": "a" });
        let mut changed = false;
        let (actual, read_ok) = reconcile_chatgpt_active(
            &mut rt,
            &loaded,
            &Some("a".into()),
            &mut response,
            &mut changed,
        );
        assert!(read_ok);
        assert_eq!(actual.as_deref(), Some("b"));
        assert_eq!(response["activeAccountId"], "b");
        assert!(response.get("readError").is_none());
        assert!(changed);
        assert!(rt.chatgpt_unsaved_change.is_some());

        std::fs::write(&paths.vault_file, b"broken").unwrap();
        let mut rt = RuntimeState::default();
        let mut response = serde_json::json!({ "activeAccountId": "a" });
        let mut changed = false;
        let (actual, read_ok) = reconcile_chatgpt_active(
            &mut rt,
            &loaded,
            &Some("a".into()),
            &mut response,
            &mut changed,
        );
        assert!(!read_ok);
        assert!(actual.is_none());
        assert_eq!(response["activeAccountId"], serde_json::Value::Null);
        assert_eq!(response["readError"], "vault-unavailable");
        assert!(changed);
        assert!(rt.chatgpt_unsaved_change.is_some());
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
                rate_limited: false,
                quota_exhausted: false,
            };
            let mut changed = false;
            let result = commit_quota_hit(
                &rt,
                &state_path,
                attempt,
                req,
                QuotaPool::Chatgpt(loaded),
                &mut changed,
                state::save_state,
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
            relay: false,
            kernel_agent_status: true,
            updated_at: 0,
        };
        assert!(cap.ready(Provider::Chatgpt));
        assert!(!cap.ready(Provider::Opencode));
        assert!(!cap.ready(Provider::MinimaxCn));
        cap.credentials_ready = true;
        assert!(cap.ready(Provider::Opencode));
        assert!(cap.ready(Provider::MinimaxCn));
        cap.pre_step = false;
        assert!(!cap.ready(Provider::Opencode));
        assert!(!cap.ready(Provider::MinimaxCn));
        cap.kernel_request_finish = false;
        assert!(!cap.ready(Provider::Chatgpt));
        let body = br#"{"instance":"dsh:a","provider":"opencode-go","attemptId":"a"}"#;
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

    #[test]
    fn removing_chatgpt_account_clears_alias_pause_cooldown_and_order_only_for_target() {
        let mut st = SwitchState::default();
        st.enabled = true;
        st.order.chatgpt = vec!["sub-a".into(), "sub-b".into()];
        st.paused.chatgpt = vec!["sub-a".into(), "sub-b".into()];
        st.cooldowns.chatgpt.insert("sub-a".into(), 99_999);
        st.cooldowns.chatgpt.insert("sub-b".into(), 88_888);
        st.chatgpt_aliases.insert("sub-a".into(), "主号".into());
        st.chatgpt_aliases.insert("sub-b".into(), "备用".into());

        apply_manual_change(&mut st, Provider::Chatgpt, Some(&["sub-a".into()]), 5000);

        assert_eq!(st.floors.chatgpt, Some(5000));
        assert_eq!(st.active_changed_at.chatgpt, Some(5000));
        assert_eq!(st.order.chatgpt, vec!["sub-b"]);
        assert_eq!(st.paused.chatgpt, vec!["sub-b"]);
        assert_eq!(st.cooldowns.chatgpt.get("sub-a"), None);
        assert_eq!(st.cooldowns.chatgpt.get("sub-b"), Some(&88_888));
        assert_eq!(st.chatgpt_aliases.get("sub-a"), None);
        assert_eq!(
            st.chatgpt_aliases.get("sub-b").map(String::as_str),
            Some("备用")
        );

        // 同一 sub 重新登录：旧的暂停、冷却、顺序和别名都不能被继承。
        let relogged = st.clone();
        let decision = decide_quota_hit(
            &relogged,
            Provider::Chatgpt,
            Some("sub-b"),
            &[c("sub-b", false), c("sub-a", false)],
            false,
            10_000,
            None,
            10_000,
        );
        assert!(decision.retry);
        assert_eq!(decision.next_active.as_deref(), Some("sub-a"));
    }

    #[test]
    fn logout_all_clears_all_chatgpt_account_metadata() {
        let mut st = SwitchState::default();
        st.order.chatgpt = vec!["sub-a".into(), "sub-b".into()];
        st.paused.chatgpt = vec!["sub-a".into()];
        st.cooldowns.chatgpt.insert("sub-b".into(), 77_777);
        st.chatgpt_aliases.insert("sub-b".into(), "备用".into());

        apply_manual_change(&mut st, Provider::Chatgpt, Some(&[]), 7000);

        assert_eq!(st.floors.chatgpt, Some(7000));
        assert_eq!(st.active_changed_at.chatgpt, Some(7000));
        assert!(st.order.chatgpt.is_empty());
        assert!(st.paused.chatgpt.is_empty());
        assert!(st.cooldowns.chatgpt.is_empty());
        assert!(st.chatgpt_aliases.is_empty());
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
    fn zero_start_time_cannot_bypass_manual_floor() {
        let mut st = SwitchState::default();
        st.enabled = true;
        st.floors.chatgpt = Some(5000);
        let d = decide_quota_hit(
            &st,
            Provider::Chatgpt,
            Some("a"),
            &[c("a", false), c("b", false)],
            false,
            0,
            None,
            6000,
        );
        assert!(!d.retry);
        assert_eq!(d.reason, "before-manual-floor");
        assert!(d.cooled_account.is_none());
    }

    #[test]
    fn same_millisecond_as_active_changed_at_retries_without_cooling_new_active() {
        let mut st = SwitchState::default();
        st.enabled = true;
        st.active_changed_at.chatgpt = Some(5000);
        for start_time in [5000, 0] {
            let d = decide_quota_hit(
                &st,
                Provider::Chatgpt,
                Some("b"),
                &[c("a", false), c("b", false)],
                false,
                start_time,
                None,
                6000,
            );
            assert!(d.retry, "start_time={start_time}");
            assert_eq!(d.reason, "already-switched");
            assert_eq!(d.next_active.as_deref(), Some("b"));
            assert!(d.cooled_account.is_none());
        }
    }

    #[test]
    fn active_missing_from_candidates_starts_with_first_ordered_candidate() {
        let mut st = SwitchState::default();
        st.enabled = true;
        st.order.chatgpt = vec!["a".into(), "b".into(), "c".into()];
        let d = decide_quota_hit(
            &st,
            Provider::Chatgpt,
            Some("removed-active"),
            &[c("a", false), c("b", false), c("c", false)],
            false,
            1000,
            None,
            2000,
        );
        assert!(d.retry);
        assert_eq!(d.next_active.as_deref(), Some("a"));

        st.paused.chatgpt = vec!["a".into()];
        let next = decide_quota_hit(
            &st,
            Provider::Chatgpt,
            Some("removed-active"),
            &[c("a", false), c("b", false), c("c", false)],
            false,
            1000,
            None,
            2000,
        );
        assert_eq!(next.next_active.as_deref(), Some("b"));

        let solo = decide_quota_hit(
            &SwitchState {
                enabled: true,
                ..Default::default()
            },
            Provider::Chatgpt,
            Some("removed-active"),
            &[c("only", false)],
            false,
            1000,
            None,
            2000,
        );
        assert!(solo.retry);
        assert_eq!(solo.next_active.as_deref(), Some("only"));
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
            control_key: None,
            workspace_id: None,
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
            "provider": "opencode-go",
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

    fn usage_tier(name: &str, remaining_percent: f64, resets_at_ms: Option<u64>) -> CacheTier {
        CacheTier {
            name: name.to_string(),
            remaining_percent,
            resets_at_ms,
            unlimited: false,
        }
    }

    fn plan_outcome(tiers: Vec<CacheTier>) -> FetchOutcome {
        FetchOutcome::Success(ProviderData::Plan { tiers })
    }

    fn usage_guard_state(active: &str, ids: &[&str]) -> SwitchState {
        let mut st = SwitchState::default();
        st.enabled = true;
        st.usage_guard.enabled = true;
        st.opencode_active = Some(active.to_string());
        st.order.opencode = ids.iter().map(|id| id.to_string()).collect();
        st
    }

    fn usage_test_state_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir()
            .join(format!(
                "xlink-usage-guard-{name}-{}-{}",
                std::process::id(),
                now_ms()
            ))
            .join("state.json")
    }

    fn unique_usage_key(label: &str) -> String {
        format!("sk-usage-{label}-{}-{}", std::process::id(), now_ms())
    }

    fn run_usage_guard(
        state_path: &Path,
        st: &SwitchState,
        accounts: &opencode_vault::OpencodeAccounts,
        fetch: &dyn Fn(&str) -> FetchOutcome,
        now: u64,
        save_fails: bool,
    ) -> (serde_json::Value, SwitchState, usize) {
        state::save_state(state_path, st).unwrap();
        let emitted = std::cell::Cell::new(0usize);
        let scope = "dsh:usage-test";
        let body = serde_json::json!({ "provider": "opencode-go", "instance": scope }).to_string();
        let response = handle_usage_guard_at(
            scope,
            body.as_bytes(),
            state_path,
            &|| Ok(accounts.clone()),
            fetch,
            &|| now,
            &|path, state| {
                if save_fails {
                    Err("disk full".into())
                } else {
                    state::save_state(path, state)
                }
            },
            &|| emitted.set(emitted.get() + 1),
        );
        let saved = state::load_state(state_path).unwrap();
        let _ = std::fs::remove_dir_all(state_path.parent().unwrap());
        (response, saved, emitted.get())
    }

    #[test]
    fn usage_guard_threshold_boundaries_and_window_fallbacks() {
        let now = 1_000_000u64;
        let guard = UsageGuard {
            enabled: true,
            five_hour_percent: 80,
            seven_day_percent: 80,
        };
        let reading = |five: Option<WindowReading>, seven: Option<WindowReading>| UsageReading {
            five_hour: five,
            seven_day: seven,
        };
        let w = |used: f64, reset: Option<u64>| {
            Some(WindowReading {
                used_percent: used,
                resets_at_ms: reset,
            })
        };
        assert_eq!(
            usage_guard_reset_at(&reading(w(79.0, Some(now + 10)), None), &guard, now),
            None
        );
        assert_eq!(
            usage_guard_reset_at(&reading(w(80.0, Some(now + 10)), None), &guard, now),
            Some(now + 10)
        );
        let mut at_100 = guard.clone();
        at_100.five_hour_percent = 100;
        assert_eq!(
            usage_guard_reset_at(&reading(w(99.0, Some(now + 10)), None), &at_100, now),
            None
        );
        assert_eq!(
            usage_guard_reset_at(&reading(w(100.0, Some(now + 10)), None), &at_100, now),
            Some(now + 10)
        );
        assert_eq!(
            usage_guard_reset_at(&reading(None, w(79.0, Some(now + 20))), &guard, now),
            None
        );
        assert_eq!(
            usage_guard_reset_at(&reading(None, w(80.0, Some(now + 20))), &guard, now),
            Some(now + 20)
        );
        assert_eq!(
            usage_guard_reset_at(
                &reading(w(90.0, Some(now + 5_000)), w(90.0, Some(now + 7_000))),
                &guard,
                now
            ),
            Some(now + 7_000)
        );
        assert_eq!(
            usage_guard_reset_at(
                &reading(w(90.0, Some(now + 9_000)), w(90.0, Some(now + 7_000))),
                &guard,
                now
            ),
            Some(now + 9_000)
        );
        assert_eq!(
            usage_guard_reset_at(&reading(w(90.0, None), None), &guard, now),
            Some(now + USAGE_GUARD_5H_MS)
        );
        assert_eq!(
            usage_guard_reset_at(&reading(w(90.0, Some(now)), None), &guard, now),
            Some(now + USAGE_GUARD_5H_MS)
        );
        assert_eq!(
            usage_guard_reset_at(&reading(None, w(90.0, None)), &guard, now),
            Some(now + USAGE_GUARD_7D_MS)
        );
        assert_eq!(
            usage_guard_reset_at(&reading(None, w(90.0, Some(now - 1))), &guard, now),
            Some(now + USAGE_GUARD_7D_MS)
        );
        assert_eq!(
            usage_guard_reset_at(
                &reading(w(90.0, None), w(90.0, Some(now + 1_000))),
                &guard,
                now
            ),
            Some(now + USAGE_GUARD_5H_MS)
        );
        let default = UsageGuard::default();
        assert!(!default.enabled);
        assert_eq!(default.five_hour_percent, 80);
        assert_eq!(default.seven_day_percent, 80);
    }

    #[test]
    fn usage_reading_ignores_monthly_unlimited_and_unreliable_results() {
        let reading = usage_reading_from_outcome(plan_outcome(vec![
            usage_tier("1mo", 0.0, Some(100)),
            usage_tier("5h", 0.0, Some(100)),
            CacheTier {
                unlimited: true,
                ..usage_tier("7d", 0.0, None)
            },
        ]))
        .unwrap();
        assert_eq!(reading.five_hour.unwrap().used_percent, 100.0);
        assert!(reading.seven_day.is_none());
        assert!(
            usage_reading_from_outcome(plan_outcome(vec![usage_tier("1mo", 0.0, None)])).is_none()
        );
        assert!(usage_reading_from_outcome(plan_outcome(vec![])).is_none());
        assert!(usage_reading_from_outcome(FetchOutcome::Transient("offline".into())).is_none());
        assert!(
            usage_reading_from_outcome(FetchOutcome::Deterministic("bad".into(), false)).is_none()
        );
    }

    #[test]
    fn usage_guard_cache_reuses_fresh_success_and_refetches_after_expiry() {
        let fingerprint = format!("test-usage-cache-{}-{}", std::process::id(), now_ms());
        let calls = std::cell::Cell::new(0usize);
        let ok = |_: &str| {
            calls.set(calls.get() + 1);
            plan_outcome(vec![usage_tier("5h", 20.0, Some(123))])
        };
        let at = 1_000u64;
        let first = load_usage_reading(&fingerprint, "sk-cache-value", &|| at, &ok).unwrap();
        assert_eq!(calls.get(), 1);
        let second = load_usage_reading(
            &fingerprint,
            "sk-cache-value",
            &|| at + USAGE_GUARD_CACHE_TTL_MS - 1,
            &ok,
        )
        .unwrap();
        assert_eq!(second, first);
        assert_eq!(calls.get(), 1);
        {
            let cache = usage_guard_cache().lock().unwrap();
            assert!(!cache.contains_key("sk-cache-value"));
        }
        let expired = |_: &str| {
            calls.set(calls.get() + 1);
            FetchOutcome::Transient("offline".into())
        };
        assert!(load_usage_reading(
            &fingerprint,
            "sk-cache-value",
            &|| at + USAGE_GUARD_CACHE_TTL_MS,
            &expired
        )
        .is_none());
        assert_eq!(calls.get(), 2);

        let no_tier_fp = format!("{fingerprint}-no-tier");
        let no_tier_calls = std::cell::Cell::new(0usize);
        let no_tier = |_: &str| {
            no_tier_calls.set(no_tier_calls.get() + 1);
            plan_outcome(vec![usage_tier("1mo", 50.0, None)])
        };
        assert!(load_usage_reading(&no_tier_fp, "sk-no-tier", &|| at, &no_tier).is_none());
        assert!(load_usage_reading(
            &no_tier_fp,
            "sk-no-tier",
            &|| at + USAGE_GUARD_CACHE_TTL_MS - 1,
            &no_tier
        )
        .is_none());
        assert_eq!(no_tier_calls.get(), 1, "无可靠读数在 TTL 内不重复查询");
        assert!(load_usage_reading(
            &no_tier_fp,
            "sk-no-tier",
            &|| at + USAGE_GUARD_CACHE_TTL_MS,
            &no_tier
        )
        .is_none());
        assert_eq!(no_tier_calls.get(), 2);
    }

    #[test]
    fn usage_guard_switches_to_next_eligible_account_and_records_state() {
        let now = 50_000u64;
        let key_a = unique_usage_key("success-a");
        let key_b = unique_usage_key("success-b");
        let mut st = usage_guard_state("oc-a", &["oc-a", "oc-b", "oc-c", "oc-d"]);
        st.revision = 3;
        st.paused.opencode = vec!["oc-b".into()];
        st.cooldowns.opencode.insert("oc-c".into(), now + 1_000);
        let accounts = oc_pool(&[
            ("oc-a", key_a.as_str()),
            ("oc-b", "sk-paused"),
            ("oc-c", "sk-cooling"),
            ("oc-d", key_b.as_str()),
        ]);
        let fetched = std::cell::Cell::new(0usize);
        let fetch = |key: &str| {
            fetched.set(fetched.get() + 1);
            if key == key_a.trim() {
                plan_outcome(vec![
                    usage_tier("5h", 20.0, Some(now + 7_000)),
                    usage_tier("7d", 20.0, Some(now + 70_000)),
                ])
            } else {
                assert_eq!(key, key_b.trim());
                plan_outcome(vec![usage_tier("5h", 90.0, Some(now + 9_000))])
            }
        };
        let state_path = usage_test_state_path("success");
        let (response, saved, emitted) =
            run_usage_guard(&state_path, &st, &accounts, &fetch, now, false);
        assert_eq!(fetched.get(), 2);
        assert_eq!(response["switched"], true);
        assert_eq!(response["activeAccountId"], "oc-d");
        assert_eq!(response["revision"], 4);
        assert_eq!(saved.opencode_active.as_deref(), Some("oc-d"));
        assert_eq!(saved.revision, 4);
        assert_eq!(saved.active_changed_at.opencode, Some(now));
        assert_eq!(saved.cooldowns.opencode.get("oc-a"), Some(&(now + 70_000)));
        assert!(!saved.cooldowns.opencode.contains_key("oc-d"));
        assert_eq!(saved.opencode_usage_guard_hold.as_deref(), Some("oc-d"));
        let result = saved.last_result.expect("last result");
        assert_eq!(result.at, now);
        assert_eq!(result.provider, "opencode");
        assert_eq!(result.instance.as_deref(), Some("dsh:usage-test"));
        assert_eq!(result.from.as_deref(), Some("oc-a"));
        assert_eq!(result.to.as_deref(), Some("oc-d"));
        assert_eq!(result.reason, "usage-threshold-switched");
        assert_eq!(emitted, 1);
    }

    #[test]
    fn rate_limit_switches_only_when_usage_confirms_exhaustion() {
        let now = 130_000u64;
        let key_a = unique_usage_key("rate-limit");
        let accounts = oc_pool(&[("oc-a", key_a.as_str()), ("oc-b", "sk-rl-other")]);
        let mut st = SwitchState::default();
        st.enabled = true;
        st.opencode_active = Some("oc-a".into());
        let state_path = usage_test_state_path("rate-limit");
        state::save_state(&state_path, &st).unwrap();
        let load = || Ok(accounts.clone());
        let weekly = |remaining: f64| {
            move |_: &str| plan_outcome(vec![usage_tier("7d", remaining, Some(now + 90_000))])
        };
        // 剩余 2%（界面四舍五入显示 1%）即视为用尽，冷却到该窗口重置。
        let until = rate_limit_exhausted_reset_at(
            Provider::Opencode,
            &state_path,
            &load,
            &weekly(2.0),
            &|| now,
        )
        .unwrap();
        assert_eq!(until, now + 90_000);
        // 同一读数下 2.1% 剩余不算用尽；ChatGPT 没有用量读数，无法核实。
        assert_eq!(
            rate_limit_exhausted_reset_at(
                Provider::Opencode,
                &state_path,
                &load,
                &weekly(2.1),
                &|| now + USAGE_GUARD_CACHE_TTL_MS,
            )
            .unwrap_err(),
            "rate-limit-not-exhausted"
        );
        assert_eq!(
            rate_limit_exhausted_reset_at(
                Provider::Chatgpt,
                &state_path,
                &load,
                &weekly(0.0),
                &|| now
            )
            .unwrap_err(),
            "rate-limit-unverified"
        );
        let mut off = st.clone();
        off.enabled = false;
        state::save_state(&state_path, &off).unwrap();
        let never = |_: &str| -> FetchOutcome { panic!("全局关闭时不应查用量") };
        assert_eq!(
            rate_limit_exhausted_reset_at(Provider::Opencode, &state_path, &load, &never, &|| now)
                .unwrap_err(),
            "disabled"
        );
        let _ = std::fs::remove_dir_all(state_path.parent().unwrap());
    }

    #[test]
    fn explicit_quota_message_switches_without_usage_confirmation() {
        // 正文写明用尽：读数只定冷却时间，说没用尽或读不到都放行。
        assert_eq!(rate_limit_reset_at(true, || Ok(7)), Ok(Some(7)));
        assert_eq!(
            rate_limit_reset_at(true, || Err("rate-limit-not-exhausted")),
            Ok(None)
        );
        assert_eq!(
            rate_limit_reset_at(true, || Err("usage-unavailable")),
            Ok(None)
        );
        // 没有明确措辞：仍按读数确认，临时限流不换号。
        assert_eq!(
            rate_limit_reset_at(false, || Err("usage-unavailable")),
            Err("usage-unavailable")
        );
    }

    #[test]
    fn usage_guard_picks_candidate_with_most_remaining() {
        let now = 55_000u64;
        let key_a = unique_usage_key("most-a");
        let key_b = unique_usage_key("most-b");
        let key_c = unique_usage_key("most-c");
        let mut st = usage_guard_state("oc-a", &["oc-a", "oc-b", "oc-c"]);
        st.revision = 1;
        let accounts = oc_pool(&[
            ("oc-a", key_a.as_str()),
            ("oc-b", key_b.as_str()),
            ("oc-c", key_c.as_str()),
        ]);
        let fetch = |key: &str| {
            let tiers = if key == key_a.as_str() {
                vec![
                    usage_tier("5h", 15.0, Some(now + 5_000)),
                    usage_tier("7d", 15.0, Some(now + 50_000)),
                ]
            } else if key == key_b.as_str() {
                // 顺序上的下一个、5h 最宽裕，但最紧窗口（周 25%）不如 oc-c。
                vec![
                    usage_tier("5h", 90.0, Some(now + 5_000)),
                    usage_tier("7d", 25.0, Some(now + 50_000)),
                ]
            } else {
                vec![
                    usage_tier("5h", 50.0, Some(now + 5_000)),
                    usage_tier("7d", 40.0, Some(now + 50_000)),
                ]
            };
            plan_outcome(tiers)
        };
        let state_path = usage_test_state_path("most");
        let (response, saved, _) = run_usage_guard(&state_path, &st, &accounts, &fetch, now, false);
        assert_eq!(response["switched"], true);
        assert_eq!(
            response["activeAccountId"], "oc-c",
            "应换到最紧窗口剩余最多的号，而不是顺序上的下一个"
        );
        assert_eq!(saved.opencode_usage_guard_hold.as_deref(), Some("oc-c"));
        assert_eq!(saved.cooldowns.opencode.get("oc-a"), Some(&(now + 50_000)));
    }

    #[test]
    fn usage_guard_keeps_current_when_no_candidate_has_more_remaining() {
        let now = 56_000u64;
        let key_a = unique_usage_key("worse-a");
        let key_b = unique_usage_key("worse-b");
        let mut st = usage_guard_state("oc-a", &["oc-a", "oc-b"]);
        st.revision = 2;
        let accounts = oc_pool(&[("oc-a", key_a.as_str()), ("oc-b", key_b.as_str())]);
        let fetched = std::cell::Cell::new(0usize);
        let fetch = |key: &str| {
            fetched.set(fetched.get() + 1);
            let remaining = if key == key_a.as_str() { 20.0 } else { 5.0 };
            plan_outcome(vec![usage_tier("5h", remaining, Some(now + 5_000))])
        };
        let state_path = usage_test_state_path("worse");
        let (response, saved, emitted) =
            run_usage_guard(&state_path, &st, &accounts, &fetch, now, false);
        assert_eq!(fetched.get(), 2);
        assert_eq!(response["switched"], false);
        assert_eq!(response["reason"], "no-better-account");
        assert_eq!(saved, st);
        assert_eq!(emitted, 0);
    }

    #[test]
    fn usage_guard_never_switches_away_from_held_account() {
        let now = 57_000u64;
        let key_a = unique_usage_key("held-a");
        let key_b = unique_usage_key("held-b");
        let mut st = usage_guard_state("oc-b", &["oc-a", "oc-b"]);
        st.revision = 2;
        st.opencode_usage_guard_hold = Some("oc-b".into());
        let accounts = oc_pool(&[("oc-a", key_a.as_str()), ("oc-b", key_b.as_str())]);
        let fetch = |_: &str| -> FetchOutcome { panic!("持有账号不应再查用量") };
        let state_path = usage_test_state_path("held");
        let (response, saved, emitted) =
            run_usage_guard(&state_path, &st, &accounts, &fetch, now, false);
        assert_eq!(response["switched"], false);
        assert_eq!(response["reason"], "held");
        assert_eq!(saved, st);
        assert_eq!(emitted, 0);
    }

    #[test]
    fn quota_switch_marks_target_as_usage_guard_hold() {
        let dir = crate::shell::paths::test_helpers::temp_dir("quota-hold");
        let state_path = dir.to_path_buf().join("state.json");
        let mut initial = SwitchState {
            enabled: true,
            revision: 1,
            ..Default::default()
        };
        initial.set_active_for(Provider::Opencode, Some("a".into()));
        initial.usage_guard.enabled = true;
        state::save_state(&state_path, &initial).unwrap();
        let scope = "dsh:hold";
        let rt = Mutex::new(ready_runtime(scope));
        let attempt =
            QuotaAttempt::begin(&rt.lock().unwrap(), scope, "first", Provider::Opencode).unwrap();
        let mut changed = false;
        let result = commit_quota_hit(
            &rt,
            &state_path,
            attempt,
            QuotaHitRequest {
                provider: "opencode".into(),
                instance: scope.into(),
                attempt_id: "first".into(),
                start_time: 1,
                reset_at_ms: None,
                rate_limited: false,
                quota_exhausted: false,
            },
            QuotaPool::KeyPool(
                Provider::Opencode,
                oc_pool(&[("a", "key-a"), ("b", "key-b")]),
            ),
            &mut changed,
            state::save_state,
        );
        assert_eq!(result["reason"], "switched");
        let saved = state::load_state(&state_path).unwrap();
        assert_eq!(saved.opencode_active.as_deref(), Some("b"));
        assert_eq!(saved.opencode_usage_guard_hold.as_deref(), Some("b"));
        assert!(saved.minimax_cn_usage_guard_hold.is_none());
    }

    #[test]
    fn usage_guard_no_other_account_does_not_fetch_or_cool_down() {
        let now = 60_000u64;
        let key = unique_usage_key("solo");
        let mut st = usage_guard_state("oc-a", &["oc-a"]);
        st.revision = 2;
        let accounts = oc_pool(&[("oc-a", key.as_str())]);
        let fetched = std::cell::Cell::new(0usize);
        let fetch = |_: &str| {
            fetched.set(fetched.get() + 1);
            plan_outcome(vec![usage_tier("5h", 0.0, Some(now + 1_000))])
        };
        let state_path = usage_test_state_path("solo");
        let (response, saved, emitted) =
            run_usage_guard(&state_path, &st, &accounts, &fetch, now, false);
        assert_eq!(response["switched"], false);
        assert_eq!(response["reason"], "no-other-account");
        assert_eq!(fetched.get(), 0);
        assert_eq!(saved, st);
        assert!(!saved.cooldowns.opencode.contains_key("oc-a"));
        assert_eq!(emitted, 0);
    }

    #[test]
    fn usage_guard_below_threshold_or_disabled_is_noop() {
        let now = 70_000u64;
        let key = unique_usage_key("below");
        let accounts = oc_pool(&[("oc-a", key.as_str()), ("oc-b", "sk-other-below")]);
        let mut st = usage_guard_state("oc-a", &["oc-a", "oc-b"]);
        st.revision = 2;
        let fetched = std::cell::Cell::new(0usize);
        let below = |_: &str| {
            fetched.set(fetched.get() + 1);
            plan_outcome(vec![
                usage_tier("5h", 21.0, Some(now + 1_000)),
                usage_tier("7d", 21.0, Some(now + 2_000)),
            ])
        };
        let state_path = usage_test_state_path("below");
        let (response, saved, emitted) =
            run_usage_guard(&state_path, &st, &accounts, &below, now, false);
        assert_eq!(response["switched"], false);
        assert_eq!(response["reason"], "below-threshold");
        assert_eq!(fetched.get(), 1);
        assert_eq!(saved, st);
        assert_eq!(emitted, 0);

        let mut global_off = st.clone();
        global_off.enabled = false;
        let mut guard_off = st.clone();
        guard_off.usage_guard.enabled = false;
        let never = |_: &str| -> FetchOutcome { panic!("disabled guard must not fetch") };
        let state_path = usage_test_state_path("global-off");
        let (response, saved, emitted) =
            run_usage_guard(&state_path, &global_off, &accounts, &never, now, false);
        assert_eq!(response["switched"], false);
        assert_eq!(saved, global_off);
        assert_eq!(emitted, 0);
        let state_path = usage_test_state_path("guard-off");
        let (response, saved, emitted) =
            run_usage_guard(&state_path, &guard_off, &accounts, &never, now, false);
        assert_eq!(response["switched"], false);
        assert_eq!(saved, guard_off);
        assert_eq!(emitted, 0);
    }

    #[test]
    fn usage_guard_query_failure_keeps_state_and_ignores_expired_cache() {
        let now = 80_000u64;
        let key = unique_usage_key("failure");
        let accounts = oc_pool(&[("oc-a", key.as_str()), ("oc-b", "sk-other-failure")]);
        let mut st = usage_guard_state("oc-a", &["oc-a", "oc-b"]);
        st.revision = 5;
        let fingerprint = state::key_fingerprint(&key).unwrap();
        store_usage_reading(
            &fingerprint,
            now - USAGE_GUARD_CACHE_TTL_MS,
            UsageReading {
                five_hour: Some(WindowReading {
                    used_percent: 100.0,
                    resets_at_ms: Some(now + 1_000),
                }),
                seven_day: None,
            },
        );
        let fetched = std::cell::Cell::new(0usize);
        let fail = |_: &str| {
            fetched.set(fetched.get() + 1);
            FetchOutcome::Transient("offline".into())
        };
        let state_path = usage_test_state_path("failure");
        let (response, saved, emitted) = run_usage_guard(
            &state_path,
            &st,
            &accounts,
            &fail,
            now + USAGE_GUARD_CACHE_TTL_MS,
            false,
        );
        assert_eq!(fetched.get(), 1, "过期的旧读数必须重新查询");
        assert_eq!(response["switched"], false);
        assert_eq!(response["reason"], "usage-unavailable");
        assert_eq!(saved, st);
        assert_eq!(emitted, 0);
    }

    #[test]
    fn usage_guard_query_failure_is_cached_then_retried_after_ttl() {
        let now = 85_000u64;
        let key = unique_usage_key("failure-backoff");
        let accounts = oc_pool(&[("oc-a", key.as_str()), ("oc-b", "sk-other-backoff")]);
        let st = usage_guard_state("oc-a", &["oc-a", "oc-b"]);
        let state_path = usage_test_state_path("failure-backoff");
        let fetched = std::cell::Cell::new(0usize);
        let fail = |_: &str| {
            fetched.set(fetched.get() + 1);
            FetchOutcome::Transient("offline".into())
        };

        let (response, _, _) = run_usage_guard(&state_path, &st, &accounts, &fail, now, false);
        assert_eq!(response["reason"], "usage-unavailable");
        assert_eq!(fetched.get(), 1);

        let (response, _, _) = run_usage_guard(
            &state_path,
            &st,
            &accounts,
            &fail,
            now + USAGE_GUARD_CACHE_TTL_MS - 1,
            false,
        );
        assert_eq!(response["reason"], "usage-unavailable");
        assert_eq!(fetched.get(), 1, "失败在 TTL 内不应每个模型步骤重试");

        let (response, _, _) = run_usage_guard(
            &state_path,
            &st,
            &accounts,
            &fail,
            now + USAGE_GUARD_CACHE_TTL_MS,
            false,
        );
        assert_eq!(response["reason"], "usage-unavailable");
        assert_eq!(fetched.get(), 2, "失败缓存过期后应重新查询");
    }

    #[test]
    fn usage_guard_save_failure_reports_false_without_emitting() {
        let now = 90_000u64;
        let key = unique_usage_key("save-fail");
        let accounts = oc_pool(&[("oc-a", key.as_str()), ("oc-b", "sk-other-save-fail")]);
        let mut st = usage_guard_state("oc-a", &["oc-a", "oc-b"]);
        st.revision = 7;
        let fetch = |api_key: &str| {
            let remaining = if api_key == key.as_str() { 0.0 } else { 60.0 };
            plan_outcome(vec![usage_tier("5h", remaining, Some(now + 5_000))])
        };
        let state_path = usage_test_state_path("save-fail");
        let (response, saved, emitted) =
            run_usage_guard(&state_path, &st, &accounts, &fetch, now, true);
        assert_eq!(response["switched"], false);
        assert_eq!(response["error"], "state-save-failed");
        assert_eq!(response["reason"], "state-save-failed");
        assert_eq!(saved, st);
        assert_eq!(emitted, 0);
    }

    #[test]
    fn usage_guard_state_change_during_fetch_aborts_switch() {
        let now = 95_000u64;
        let key = unique_usage_key("state-change");
        let accounts = oc_pool(&[("oc-a", key.as_str()), ("oc-b", "sk-other-state-change")]);
        let mut st = usage_guard_state("oc-a", &["oc-a", "oc-b"]);
        st.revision = 2;
        let mut changed = st.clone();
        changed.revision = 3;
        let state_path = usage_test_state_path("state-change");
        let changed_path = state_path.clone();
        let fetch_key = key.clone();
        let fetch = move |api_key: &str| {
            state::save_state(&changed_path, &changed).unwrap();
            let remaining = if api_key == fetch_key.as_str() {
                0.0
            } else {
                60.0
            };
            plan_outcome(vec![usage_tier("5h", remaining, Some(now + 5_000))])
        };
        let (response, saved, emitted) =
            run_usage_guard(&state_path, &st, &accounts, &fetch, now, false);
        assert_eq!(response["switched"], false);
        assert_eq!(response["reason"], "state-changed");
        assert_eq!(saved.revision, 3);
        assert_eq!(saved.opencode_active.as_deref(), Some("oc-a"));
        assert_eq!(emitted, 0);
    }

    #[test]
    fn provider_routes_match_minimax_cn_strictly() {
        assert_eq!(
            Provider::from_route("minimax-cn"),
            Some(Provider::MinimaxCn)
        );
        assert_eq!(
            Provider::from_route("minimax_cn"),
            Some(Provider::MinimaxCn)
        );
        for route in [
            "minimax",
            "minimax-en",
            "minimax-intl",
            "minimax-2api",
            "minimax_cn_2api",
            "minimax-cn-2api",
            "openai",
        ] {
            assert_eq!(Provider::from_route(route), None, "route={route}");
        }
        assert_eq!(Provider::MinimaxCn.as_str(), "minimax_cn");
        assert!(Provider::MinimaxCn.is_key_pool());
        assert!(!Provider::Chatgpt.is_key_pool());
    }

    #[test]
    fn minimax_cn_sync_plan_uses_its_own_vault_state_and_conflict_floor() {
        let accounts = oc_pool(&[("mmcn-1", "sk-mm-managed")]);
        let mut st = SwitchState::default();
        st.minimax_cn_active = Some("mmcn-1".into());
        st.revision = 2;
        let refs = vec!["MINIMAX_CN_API_KEY".to_string()];
        let fingerprints = HashMap::from([(refs[0].clone(), fingerprint("sk-mm-managed"))]);
        let plan = plan_key_pool_sync(
            Provider::MinimaxCn,
            &mut st,
            &accounts,
            &refs,
            &fingerprints,
            Some(1),
            10,
        );
        assert_eq!(plan.response["writes"][0]["key"], "sk-mm-managed");
        assert!(st.minimax_cn_conflict.is_none());
        assert!(st.opencode_conflict.is_none());

        let foreign = HashMap::from([(refs[0].clone(), fingerprint("sk-foreign"))]);
        let conflict = plan_key_pool_sync(
            Provider::MinimaxCn,
            &mut st,
            &accounts,
            &refs,
            &foreign,
            Some(2),
            20,
        );
        assert_eq!(conflict.response["conflict"], true);
        assert!(conflict.save_state && conflict.emit);
        let detail = conflict.response["conflictDetail"].as_str().unwrap();
        assert!(detail.contains("MINIMAX_CN_API_KEY"), "{detail}");
        assert!(detail.contains("MiniMax-CN"), "{detail}");
        assert!(!conflict.response.to_string().contains("sk-mm-managed"));
        assert!(!conflict.response.to_string().contains("sk-foreign"));
        assert!(st.minimax_cn_conflict.is_some());
        assert_eq!(st.floors.minimax_cn, Some(20));
        assert!(st.opencode_conflict.is_none());
        assert_eq!(st.floors.opencode, None);
    }

    #[test]
    fn usage_reading_recognizes_minimax_weekly_window_and_skips_unlimited() {
        let reading = usage_reading_from_outcome(plan_outcome(vec![
            usage_tier("5h", 30.0, Some(100)),
            usage_tier("weekly", 10.0, Some(200)),
        ]))
        .unwrap();
        assert_eq!(reading.five_hour.unwrap().used_percent, 70.0);
        let weekly = reading.seven_day.unwrap();
        assert_eq!(weekly.used_percent, 90.0);
        assert_eq!(weekly.resets_at_ms, Some(200));

        let unlimited_weekly = usage_reading_from_outcome(plan_outcome(vec![
            usage_tier("5h", 30.0, Some(100)),
            CacheTier {
                unlimited: true,
                ..usage_tier("weekly", 0.0, None)
            },
        ]))
        .unwrap();
        assert!(unlimited_weekly.seven_day.is_none());
        assert!(usage_reading_from_outcome(plan_outcome(vec![CacheTier {
            unlimited: true,
            ..usage_tier("weekly", 0.0, None)
        }]))
        .is_none());
    }

    #[test]
    fn minimax_cn_usage_guard_uses_independent_threshold_and_switch_fields() {
        let now = 120_000u64;
        let key_a = unique_usage_key("mm-a");
        let key_b = unique_usage_key("mm-b");
        let accounts = oc_pool(&[("mmcn-a", key_a.as_str()), ("mmcn-b", key_b.as_str())]);
        let mut st = SwitchState::default();
        st.enabled = true;
        st.minimax_cn_usage_guard.enabled = true;
        st.minimax_cn_usage_guard.five_hour_percent = 80;
        st.minimax_cn_usage_guard.seven_day_percent = 80;
        st.minimax_cn_active = Some("mmcn-a".into());
        st.order.minimax_cn = vec!["mmcn-a".into(), "mmcn-b".into()];
        st.opencode_active = Some("oc-untouched".into());
        st.order.opencode = vec!["oc-untouched".into()];
        st.revision = 1;
        let state_path = usage_test_state_path("minimax-guard");
        state::save_state(&state_path, &st).unwrap();
        let scope = "dsh:usage-test";
        let body = serde_json::json!({ "provider": "minimax-cn", "instance": scope }).to_string();
        let fetch = |key: &str| {
            let remaining = if key == key_a.trim() { 10.0 } else { 70.0 };
            plan_outcome(vec![usage_tier("5h", remaining, Some(now + 1_000))])
        };
        let emitted = std::cell::Cell::new(0usize);
        let response = handle_usage_guard_for(
            Provider::MinimaxCn,
            scope,
            body.as_bytes(),
            &state_path,
            &|| Ok(accounts.clone()),
            &fetch,
            &|| now,
            &|path, state| state::save_state(path, state),
            &|| emitted.set(emitted.get() + 1),
        );
        assert_eq!(response["switched"], true);
        assert_eq!(response["activeAccountId"], "mmcn-b");
        assert_eq!(response["reason"], "usage-threshold-switched");
        assert_eq!(emitted.get(), 1);
        let saved = state::load_state(&state_path).unwrap();
        assert_eq!(saved.minimax_cn_active.as_deref(), Some("mmcn-b"));
        assert_eq!(saved.opencode_active.as_deref(), Some("oc-untouched"));
        assert_eq!(saved.active_changed_at.minimax_cn, Some(now));
        assert_eq!(saved.active_changed_at.opencode, None);
        assert_eq!(
            saved.cooldowns.minimax_cn.get("mmcn-a"),
            Some(&(now + 1_000))
        );
        assert!(saved.cooldowns.opencode.is_empty());
        assert_eq!(saved.order.minimax_cn, vec!["mmcn-a", "mmcn-b"]);
        assert_eq!(saved.order.opencode, vec!["oc-untouched"]);
        assert_eq!(saved.revision, 2);
        assert_eq!(saved.last_result.as_ref().unwrap().provider, "minimax_cn");
        assert_eq!(
            saved.last_result.as_ref().unwrap().reason,
            "usage-threshold-switched"
        );
        assert!(!saved.usage_guard.enabled);
        assert!(saved.minimax_cn_usage_guard.enabled);
        assert_eq!(saved.minimax_cn_usage_guard_hold.as_deref(), Some("mmcn-b"));
        assert!(saved.opencode_usage_guard_hold.is_none());

        let mut opencode_only = SwitchState::default();
        opencode_only.enabled = true;
        opencode_only.usage_guard.enabled = true;
        opencode_only.minimax_cn_usage_guard.enabled = false;
        opencode_only.minimax_cn_active = Some("mmcn-a".into());
        let state_path_disabled = usage_test_state_path("minimax-guard-disabled");
        state::save_state(&state_path_disabled, &opencode_only).unwrap();
        let never = |_: &str| -> FetchOutcome { panic!("minimax guard disabled must not fetch") };
        let disabled = handle_usage_guard_for(
            Provider::MinimaxCn,
            scope,
            body.as_bytes(),
            &state_path_disabled,
            &|| Ok(accounts.clone()),
            &never,
            &|| now,
            &|path, state| state::save_state(path, state),
            &|| {},
        );
        assert_eq!(disabled["switched"], false);
        assert_eq!(disabled["reason"], "disabled");
        let _ = std::fs::remove_dir_all(state_path.parent().unwrap());
        let _ = std::fs::remove_dir_all(state_path_disabled.parent().unwrap());
    }

    #[test]
    fn minimax_cn_conflict_blocks_retry_without_affecting_opencode() {
        let mut st = SwitchState::default();
        st.enabled = true;
        st.minimax_cn_conflict = Some("MMCN 冲突".into());
        let blocked = decide_quota_hit(
            &st,
            Provider::MinimaxCn,
            Some("mmcn-1"),
            &[c("mmcn-1", false), c("mmcn-2", false)],
            false,
            1_000,
            None,
            2_000,
        );
        assert!(!blocked.retry);
        assert_eq!(blocked.reason, "credential-conflict");
        let opencode = decide_quota_hit(
            &st,
            Provider::Opencode,
            Some("oc-1"),
            &[c("oc-1", false), c("oc-2", false)],
            false,
            1_000,
            None,
            2_000,
        );
        assert!(opencode.retry);
        assert_eq!(opencode.reason, "switched");
        assert_eq!(opencode.next_active.as_deref(), Some("oc-2"));
    }

    fn relay_target(route: &str, model: &str) -> RelayTarget {
        RelayTarget {
            route: route.into(),
            model: model.into(),
            reasoning_effort: None,
        }
    }

    fn full_relay_state() -> SwitchState {
        let mut st = SwitchState::default();
        st.relay.enabled = true;
        st.relay.targets = crate::account_switch::state::RelayTargets {
            chatgpt: Some(relay_target("xlink-openai-chatgpt", "gpt")),
            opencode: Some(relay_target("opencode-go", "oc-model")),
            minimax_cn: Some(relay_target("minimax-cn", "mm-model")),
            opendesign: None,
        };
        st
    }

    #[test]
    fn relay_ring_moves_from_minimax_to_opendesign_and_stops_at_tail() {
        let mut st = full_relay_state();
        st.relay.targets.opendesign = Some(relay_target("xlink-opendesign", "od-model"));
        let (next, target) = next_relay_target(&st, Provider::MinimaxCn, &[], &|p| {
            p == Provider::Opendesign
        })
        .unwrap();
        assert_eq!(next, Provider::Opendesign);
        assert_eq!(next.config_key(), "opendesign");
        assert_eq!(target.route, "xlink-opendesign");
        assert_eq!(target.model, "od-model");
        assert_eq!(
            next_relay_target(&st, Provider::Opendesign, &[], &|_| false).unwrap_err(),
            "all-visited"
        );
        let (first, _) =
            first_relay_target(&st, Provider::Opendesign, &[], &|p| p == Provider::Chatgpt)
                .unwrap();
        assert_eq!(first, Provider::Chatgpt);
    }

    #[test]
    fn relay_ring_moves_forward_without_wrapping_and_reports_reasons() {
        let mut st = full_relay_state();
        st.relay.enabled = false;
        assert_eq!(
            next_relay_target(&st, Provider::Chatgpt, &[], &|_| true).unwrap_err(),
            "relay-disabled"
        );
        assert_eq!(
            first_relay_target(&st, Provider::Chatgpt, &[], &|_| true).unwrap_err(),
            "relay-disabled"
        );

        let st = full_relay_state();
        assert_eq!(
            next_relay_target(&st, Provider::Chatgpt, &[], &|p| p == Provider::Chatgpt)
                .unwrap_err(),
            "current-usable"
        );
        let (next, target) =
            next_relay_target(&st, Provider::Chatgpt, &[], &|p| p == Provider::Opencode).unwrap();
        assert_eq!(next, Provider::Opencode);
        assert_eq!(target.route, "opencode-go");
        assert_eq!(target.model, "oc-model");

        let (next, target) =
            next_relay_target(&st, Provider::Opencode, &[], &|p| p == Provider::MinimaxCn).unwrap();
        assert_eq!(next, Provider::MinimaxCn);
        assert_eq!(next.config_key(), "minimaxCn");
        assert_eq!(target.route, "minimax-cn");
        assert_eq!(
            next_relay_target(&st, Provider::MinimaxCn, &[], &|_| false).unwrap_err(),
            "no-target",
            "尾部的 OpenDesign 未配置 target，跳过它后按未配置目标分类"
        );
        assert_eq!(
            next_relay_target(
                &st,
                Provider::Chatgpt,
                &[Provider::Opencode, Provider::MinimaxCn],
                &|_| false,
            )
            .unwrap_err(),
            "no-target"
        );

        let mut partial = full_relay_state();
        partial.relay.targets.opencode = None;
        partial.relay.targets.minimax_cn = None;
        assert_eq!(
            next_relay_target(&partial, Provider::Chatgpt, &[], &|p| p
                != Provider::Chatgpt)
            .unwrap_err(),
            "no-target"
        );
        partial.relay.targets.minimax_cn = Some(relay_target("minimax-cn", "mm-model"));
        let (next, _) = next_relay_target(&partial, Provider::Chatgpt, &[], &|p| {
            p == Provider::MinimaxCn
        })
        .unwrap();
        assert_eq!(
            next,
            Provider::MinimaxCn,
            "未配置 target 的 OpenCode 应跳过"
        );
        assert_eq!(
            next_relay_target(&st, Provider::Chatgpt, &[], &|_| false).unwrap_err(),
            "no-usable-account"
        );
    }

    #[test]
    fn relay_refuses_untrusted_state_and_reset_restarts_at_head() {
        let mut st = full_relay_state();
        st.opencode_conflict = Some("conflict".into());
        assert_eq!(
            next_relay_target(&st, Provider::Opencode, &[], &|_| true).unwrap_err(),
            "state-untrusted"
        );
        let reset = full_relay_state();
        let (next, _) = first_relay_target(&reset, Provider::MinimaxCn, &[], &|_| true).unwrap();
        assert_eq!(next, Provider::Chatgpt);
        assert_eq!(
            first_relay_target(&reset, Provider::MinimaxCn, &[Provider::Chatgpt], &|_| true)
                .unwrap()
                .0,
            Provider::Opencode
        );
        let mut disabled = reset.clone();
        disabled.relay.enabled = false;
        assert_eq!(
            first_relay_target(&disabled, Provider::MinimaxCn, &[], &|_| true).unwrap_err(),
            "relay-disabled"
        );
        assert_eq!(
            first_relay_target(&reset, Provider::Chatgpt, &[], &|_| true)
                .map(|(p, _)| p)
                .unwrap(),
            Provider::Chatgpt,
            "reset 忽略 current-usable，直接回到环首"
        );
    }

    #[test]
    fn relay_at_writes_history_and_save_failure_returns_state_untrusted() {
        let dir = crate::shell::paths::test_helpers::temp_dir("relay-at");
        let path = dir.join("state.json");
        let mut st = full_relay_state();
        st.relay.targets.chatgpt.as_mut().unwrap().reasoning_effort = Some("high".into());
        state::save_state(&path, &st).unwrap();
        let scope = "dsh:relay";
        let body = serde_json::json!({
            "instance": scope,
            "current": "chatgpt",
            "visited": []
        })
        .to_string();
        let now = 4242u64;
        let usable = |_: &SwitchState, provider: Provider| provider == Provider::Opencode;
        let (response, next) = relay_at(
            scope,
            body.as_bytes(),
            &path,
            &usable,
            now,
            &state::save_state,
        );
        assert_eq!(response["reason"], "ok");
        assert_eq!(response["next"]["provider"], "opencode");
        assert_eq!(response["next"]["route"], "opencode-go");
        assert_eq!(response["next"]["model"], "oc-model");
        assert!(response["next"].get("reasoningEffort").is_none());
        assert_eq!(next, Some(Provider::Opencode));
        let saved = state::load_state(&path).unwrap();
        let record = saved.last_result.clone().unwrap();
        assert_eq!(record.at, now);
        assert_eq!(record.provider, "chatgpt");
        assert_eq!(record.instance.as_deref(), Some(scope));
        assert_eq!(record.from.as_deref(), Some("chatgpt"));
        assert_eq!(record.to.as_deref(), Some("opencode"));
        assert_eq!(record.reason, "relay-switched");
        assert_eq!(saved.history[0], record);

        let before = std::fs::read(&path).unwrap();
        let (failed, emitted) = relay_at(scope, body.as_bytes(), &path, &usable, 5000, &|_, _| {
            Err("disk full".into())
        });
        assert_eq!(failed["reason"], "state-untrusted");
        assert!(failed.get("next").is_none());
        assert_eq!(emitted, None);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn relay_at_reset_and_input_boundaries() {
        let dir = crate::shell::paths::test_helpers::temp_dir("relay-reset");
        let path = dir.join("state.json");
        state::save_state(&path, &full_relay_state()).unwrap();
        let before_reset = state::load_state(&path).unwrap();
        let scope = "dsh:relay-reset";
        let body = serde_json::json!({
            "instance": scope,
            "current": "minimaxCn",
            "visited": ["xlink-openai-chatgpt"],
            "reset": true
        })
        .to_string();
        let (response, next) = relay_at(
            scope,
            body.as_bytes(),
            &path,
            &|_, _| true,
            77,
            &state::save_state,
        );
        assert_eq!(response["reason"], "ok");
        assert_eq!(response["next"]["provider"], "opencode");
        assert_eq!(next, Some(Provider::Opencode));
        let saved = state::load_state(&path).unwrap();
        assert_eq!(saved.last_result, before_reset.last_result);
        assert_eq!(saved.history, before_reset.history);
        let history_after_reset = saved.history.len();

        // 环首（chatgpt）已可用且当前就在环首时，reset 不应写 from == to 的历史。
        let same_head = serde_json::json!({
            "instance": scope,
            "current": "chatgpt",
            "reset": true
        })
        .to_string();
        let (response, next) = relay_at(
            scope,
            same_head.as_bytes(),
            &path,
            &|_, _| true,
            78,
            &state::save_state,
        );
        assert_eq!(response["reason"], "current-usable");
        assert!(response.get("next").is_none());
        assert_eq!(next, None);
        assert_eq!(
            state::load_state(&path).unwrap().history.len(),
            history_after_reset
        );

        for (body, reason) in [
            (
                serde_json::json!({"instance":"other","current":"chatgpt"}),
                "instance-mismatch",
            ),
            (
                serde_json::json!({"instance":scope,"current":"unknown"}),
                "unmanaged-provider",
            ),
            (
                serde_json::json!({"instance":scope,"current":"chatgpt","visited":["unknown"]}),
                "unmanaged-provider",
            ),
            (serde_json::json!({"instance":scope}), "invalid-request"),
        ] {
            let (response, next) = relay_at(
                scope,
                body.to_string().as_bytes(),
                &path,
                &|_, _| true,
                1,
                &state::save_state,
            );
            assert_eq!(response["reason"], reason);
            assert_eq!(next, None);
        }
        let broken = dir.join("broken.json");
        std::fs::write(&broken, "{broken").unwrap();
        let body = serde_json::json!({"instance":scope,"current":"chatgpt"}).to_string();
        let (response, next) = relay_at(
            scope,
            body.as_bytes(),
            &broken,
            &|_, _| true,
            1,
            &state::save_state,
        );
        assert_eq!(response["reason"], "state-untrusted");
        assert_eq!(next, None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn relay_at_treats_exhausted_current_and_reports_unconfigured_skips() {
        let dir = crate::shell::paths::test_helpers::temp_dir("relay-exhausted");
        let path = dir.join("state.json");
        let mut st = full_relay_state();
        st.relay.targets.opencode = None;
        state::save_state(&path, &st).unwrap();
        let scope = "dsh:relay-exhausted";
        let usable = |_: &SwitchState, provider: Provider| {
            matches!(provider, Provider::Chatgpt | Provider::MinimaxCn)
        };
        let body = serde_json::json!({
            "instance": scope,
            "current": "chatgpt",
            "currentExhausted": true
        })
        .to_string();
        let (response, next) = relay_at(
            scope,
            body.as_bytes(),
            &path,
            &usable,
            9,
            &state::save_state,
        );
        assert_eq!(response["reason"], "ok");
        assert_eq!(response["next"]["provider"], "minimaxCn");
        assert_eq!(response["skipped"], serde_json::json!(["opencode"]));
        assert_eq!(next, Some(Provider::MinimaxCn));

        let mut st = full_relay_state();
        st.relay.targets.opencode = None;
        state::save_state(&path, &st).unwrap();
        let body = serde_json::json!({ "instance": scope, "current": "chatgpt" }).to_string();
        let unusable = |_: &SwitchState, _: Provider| false;
        let (response, next) = relay_at(
            scope,
            body.as_bytes(),
            &path,
            &unusable,
            10,
            &state::save_state,
        );
        assert_eq!(response["reason"], "no-usable-account");
        assert_eq!(
            response["skipped"],
            serde_json::json!(["opencode", "opendesign"])
        );
        assert_eq!(next, None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn usable_account_count_applies_pause_cooldown_reauth_and_availability() {
        let mut st = SwitchState::default();
        st.paused.chatgpt = vec!["paused".into()];
        st.cooldowns.chatgpt.insert("cooling".into(), 101);
        let candidates = vec![
            CandidateInfo {
                id: "ok".into(),
                available: true,
                reauth_required: false,
            },
            CandidateInfo {
                id: "paused".into(),
                available: true,
                reauth_required: false,
            },
            CandidateInfo {
                id: "reauth".into(),
                available: true,
                reauth_required: true,
            },
            CandidateInfo {
                id: "cooling".into(),
                available: true,
                reauth_required: false,
            },
            CandidateInfo {
                id: "missing".into(),
                available: false,
                reauth_required: false,
            },
        ];
        assert_eq!(
            usable_account_count(&st, Provider::Chatgpt, &candidates, 100),
            1
        );
        assert_eq!(
            usable_account_count(&st, Provider::Chatgpt, &candidates, 101),
            2
        );
    }

    #[test]
    fn handshake_stores_catalogs_and_relay_capability_without_empty_overwrite() {
        let scope = "dsh:relay-handshake";
        let dir = crate::shell::paths::test_helpers::temp_dir("relay-handshake");
        let agent_loop = dir
            .join("node_modules")
            .join("@deepseek-ai")
            .join("dsh-agent-loop");
        std::fs::create_dir_all(agent_loop.join("lib")).unwrap();
        std::fs::write(agent_loop.join("package.json"), r#"{"version":"test"}"#).unwrap();
        std::fs::write(
            agent_loop.join("lib/index.js"),
            "agent/request-finish agent/status",
        )
        .unwrap();
        record_kernel_capability(scope, &dir);
        let body = serde_json::json!({
            "instance": scope,
            "hooks": { "preStep": true, "relay": true },
            "credentials": { "describe": true, "set": true, "resolve": true, "unset": true },
            "catalogs": {
                "opencode-go": [{
                    "id": "oc-model",
                    "name": "OpenCode Model",
                    "efforts": [{ "id": "high", "name": "High" }],
                    "defaultEffort": "high"
                }]
            }
        })
        .to_string();
        let response = handle_handshake(scope, body.as_bytes());
        assert_eq!(response["ok"], true);
        assert_eq!(response["relay"], true);
        let cap = capabilities_snapshot()
            .into_iter()
            .find(|cap| cap.instance == scope)
            .unwrap();
        assert!(cap.relay);
        let catalogs = catalogs_snapshot();
        let model = &catalogs["opencode-go"][0];
        assert_eq!(model.id, "oc-model");
        assert_eq!(model.default_effort.as_deref(), Some("high"));
        assert_eq!(model.efforts[0].id, "high");

        let body = serde_json::json!({
            "instance": scope,
            "hooks": { "relay": false },
            "catalogs": {}
        })
        .to_string();
        let response = handle_handshake(scope, body.as_bytes());
        assert_eq!(response["relay"], false);
        assert!(catalogs_snapshot().contains_key("opencode-go"));

        let old_scope = "dsh:relay-handshake-old";
        let old_dir = crate::shell::paths::test_helpers::temp_dir("relay-handshake-old");
        let old_agent_loop = old_dir
            .join("node_modules")
            .join("@deepseek-ai")
            .join("dsh-agent-loop");
        std::fs::create_dir_all(old_agent_loop.join("lib")).unwrap();
        std::fs::write(old_agent_loop.join("package.json"), r#"{"version":"old"}"#).unwrap();
        std::fs::write(old_agent_loop.join("lib/index.js"), "agent/request-finish").unwrap();
        record_kernel_capability(old_scope, &old_dir);
        let old_body = serde_json::json!({
            "instance": old_scope,
            "hooks": { "relay": true }
        })
        .to_string();
        let old_response = handle_handshake(old_scope, old_body.as_bytes());
        assert_eq!(old_response["ok"], true);
        assert_eq!(old_response["relay"], false);
        let _ = std::fs::remove_dir_all(old_dir);
        let _ = std::fs::remove_dir_all(dir);
    }
}
