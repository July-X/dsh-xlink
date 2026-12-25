//! AI 账号自动切换的 Tauri 命令层。

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use super::broker::{self, InstanceCapability, Provider, EVENT_CHANGED};
use super::opencode_vault;
use super::state::{self, effective_order, now_ms, SwitchResult, SwitchState};
use crate::openai::cmd::mask_email;
use crate::openai::flow::{self, ProductionTransport};
use crate::openai::vault;
use crate::shell::settings;
use crate::usage::credentials;

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ChatgptAccountRow {
    pub id: String,
    pub email: Option<String>,
    pub active: bool,
    pub paused: bool,
    pub cooldown_until: Option<u64>,
    pub reauth_required: bool,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OpencodeAccountRow {
    pub id: String,
    pub label: String,
    pub masked_key: String,
    pub active: bool,
    pub paused: bool,
    pub cooldown_until: Option<u64>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ChatgptSection {
    pub active_id: Option<String>,
    pub accounts: Vec<ChatgptAccountRow>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OpencodeSection {
    pub active_id: Option<String>,
    pub conflict: Option<String>,
    pub unmanaged_key_present: bool,
    pub accounts: Vec<OpencodeAccountRow>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AccountSwitchDashboard {
    pub enabled: bool,
    pub instances: Vec<InstanceCapability>,
    pub last_result: Option<SwitchResult>,
    pub chatgpt: ChatgptSection,
    pub opencode: OpencodeSection,
}

fn current_dsh_opencode_key() -> Option<String> {
    let dsh_home = credentials::default_dsh_home();
    let profile = credentials::default_profile();
    let profile_dir = dsh_home.join("profiles").join(profile);
    let bindings = credentials::profile_bindings(&profile_dir);
    let resolved =
        credentials::resolve_provider(credentials::PROVIDER_OPENCODE, &bindings, &dsh_home)?;
    let val = resolved.value?;
    (!val.trim().is_empty()).then_some(val)
}

fn build_dashboard(app: &AppHandle) -> Result<AccountSwitchDashboard, String> {
    let st = state::load_state(&state::state_file())?;
    let now = now_ms();
    let mode = settings::current_mode().as_str().to_string();
    let xlink_home = crate::shell::paths::xlink_home();

    // ChatGPT
    let paths = flow::shell_flow_paths();
    let transport = ProductionTransport { open_browser: None };
    let _ = app;
    let cg_snap =
        flow::list_accounts(&paths, &transport, &mode).unwrap_or(flow::AccountsSnapshot {
            active: None,
            accounts: Vec::new(),
        });
    let cg_ids: Vec<String> = cg_snap.accounts.iter().map(|a| a.sub.clone()).collect();
    let cg_order = effective_order(&st.order.chatgpt, &cg_ids);
    let chatgpt_accounts: Vec<ChatgptAccountRow> = cg_order
        .into_iter()
        .filter_map(|id| {
            let view = cg_snap.accounts.iter().find(|a| a.sub == id)?;
            let cooldown_until = st
                .cooldowns
                .chatgpt
                .get(&id)
                .copied()
                .filter(|until| *until > now);
            Some(ChatgptAccountRow {
                active: cg_snap.active.as_deref() == Some(id.as_str()),
                paused: st.paused.chatgpt.iter().any(|p| p == &id),
                cooldown_until,
                reauth_required: view.reauth_required,
                email: view.email.as_deref().map(mask_email),
                id,
            })
        })
        .collect();

    // OpenCode
    let oc_accounts = opencode_vault::load_accounts_with(
        &opencode_vault::vault_file(),
        &mode,
        &xlink_home,
        vault::keyring_get,
    )
    .unwrap_or_default();
    let oc_ids: Vec<String> = oc_accounts.entries.keys().cloned().collect();
    let oc_order = effective_order(&st.order.opencode, &oc_ids);
    let current_oc_key = current_dsh_opencode_key();
    let unmanaged_key_present = current_oc_key
        .as_deref()
        .is_some_and(|k| !oc_accounts.entries.values().any(|e| e.api_key == k));
    let opencode_accounts: Vec<OpencodeAccountRow> = oc_order
        .into_iter()
        .filter_map(|id| {
            let entry = oc_accounts.entries.get(&id)?;
            let cooldown_until = st
                .cooldowns
                .opencode
                .get(&id)
                .copied()
                .filter(|until| *until > now);
            Some(OpencodeAccountRow {
                active: st.opencode_active.as_deref() == Some(id.as_str()),
                paused: st.paused.opencode.iter().any(|p| p == &id),
                cooldown_until,
                label: entry.label.clone(),
                masked_key: opencode_vault::mask_api_key(&entry.api_key),
                id,
            })
        })
        .collect();

    Ok(AccountSwitchDashboard {
        enabled: st.enabled,
        instances: broker::capabilities_snapshot(),
        last_result: st.last_result,
        chatgpt: ChatgptSection {
            active_id: cg_snap.active,
            accounts: chatgpt_accounts,
        },
        opencode: OpencodeSection {
            active_id: st.opencode_active,
            conflict: st.opencode_conflict,
            unmanaged_key_present,
            accounts: opencode_accounts,
        },
    })
}

fn emit_dashboard_changed(app: &AppHandle) {
    let _ = app.emit(EVENT_CHANGED, ());
}

fn mutate_state(
    app: &AppHandle,
    f: impl FnOnce(&mut SwitchState),
) -> Result<AccountSwitchDashboard, String> {
    let path = state::state_file();
    let mut st = state::load_state(&path)?;
    f(&mut st);
    state::save_state(&path, &st)?;
    emit_dashboard_changed(app);
    build_dashboard(app)
}

#[tauri::command]
pub async fn account_switch_state_get(app: AppHandle) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || build_dashboard(&app)).await
}

#[tauri::command]
pub async fn account_switch_set_enabled(
    app: AppHandle,
    enabled: bool,
) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || {
        mutate_state(&app, |st| {
            st.enabled = enabled;
            if !enabled {
                let now = now_ms();
                st.floors.chatgpt = Some(now);
                st.floors.opencode = Some(now);
            }
        })
    })
    .await
}

#[tauri::command]
pub async fn account_switch_set_order(
    app: AppHandle,
    provider: String,
    ids: Vec<String>,
) -> Result<AccountSwitchDashboard, String> {
    let p = Provider::from_route(&provider).ok_or_else(|| "不支持的 provider".to_string())?;
    crate::commands::blocking(move || {
        mutate_state(&app, |st| match p {
            Provider::Chatgpt => st.order.chatgpt = ids,
            Provider::Opencode => st.order.opencode = ids,
        })
    })
    .await
}

#[tauri::command]
pub async fn account_switch_set_paused(
    app: AppHandle,
    provider: String,
    id: String,
    paused: bool,
) -> Result<AccountSwitchDashboard, String> {
    let p = Provider::from_route(&provider).ok_or_else(|| "不支持的 provider".to_string())?;
    crate::commands::blocking(move || {
        mutate_state(&app, |st| {
            let list = match p {
                Provider::Chatgpt => &mut st.paused.chatgpt,
                Provider::Opencode => &mut st.paused.opencode,
            };
            list.retain(|x| x != &id);
            if paused {
                list.push(id);
            }
        })
    })
    .await
}

#[tauri::command]
pub async fn account_switch_clear_cooldown(
    app: AppHandle,
    provider: String,
    id: String,
) -> Result<AccountSwitchDashboard, String> {
    let p = Provider::from_route(&provider).ok_or_else(|| "不支持的 provider".to_string())?;
    crate::commands::blocking(move || {
        mutate_state(&app, |st| {
            let map = match p {
                Provider::Chatgpt => &mut st.cooldowns.chatgpt,
                Provider::Opencode => &mut st.cooldowns.opencode,
            };
            map.remove(&id);
        })
    })
    .await
}

#[tauri::command]
pub async fn account_switch_clear_conflict(
    app: AppHandle,
) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || {
        mutate_state(&app, |st| {
            st.opencode_conflict = None;
            st.revision = st.revision.wrapping_add(1);
        })
    })
    .await
}

#[tauri::command]
pub async fn opencode_account_add(
    app: AppHandle,
    label: String,
    api_key: String,
) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || {
        let mode = settings::current_mode().as_str().to_string();
        let xlink_home = crate::shell::paths::xlink_home();
        let entry = opencode_vault::add_account_with(
            &opencode_vault::vault_file(),
            &mode,
            &xlink_home,
            &label,
            &api_key,
            vault::keyring_get,
            vault::keyring_put,
        )?;
        mutate_state(&app, |st| {
            if st.opencode_active.is_none() {
                st.opencode_active = Some(entry.id.clone());
                st.active_changed_at.opencode = Some(now_ms());
                st.revision = st.revision.wrapping_add(1);
            }
            if !st.order.opencode.contains(&entry.id) {
                st.order.opencode.push(entry.id);
            }
        })
    })
    .await
}

#[tauri::command]
pub async fn opencode_account_switch(
    app: AppHandle,
    id: String,
) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || {
        let mode = settings::current_mode().as_str().to_string();
        let xlink_home = crate::shell::paths::xlink_home();
        let accounts = opencode_vault::load_accounts_with(
            &opencode_vault::vault_file(),
            &mode,
            &xlink_home,
            vault::keyring_get,
        )?;
        if !accounts.entries.contains_key(&id) {
            return Err("目标 OpenCode 账号不存在或已被移除".into());
        }
        mutate_state(&app, |st| {
            let now = now_ms();
            st.opencode_active = Some(id);
            st.floors.opencode = Some(now);
            st.active_changed_at.opencode = Some(now);
            st.revision = st.revision.wrapping_add(1);
        })
    })
    .await
}

#[tauri::command]
pub async fn opencode_account_remove(
    app: AppHandle,
    id: String,
) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || {
        let mode = settings::current_mode().as_str().to_string();
        let xlink_home = crate::shell::paths::xlink_home();
        opencode_vault::remove_account_with(
            &opencode_vault::vault_file(),
            &mode,
            &xlink_home,
            &id,
            vault::keyring_get,
        )?;
        let remaining = opencode_vault::load_accounts_with(
            &opencode_vault::vault_file(),
            &mode,
            &xlink_home,
            vault::keyring_get,
        )
        .unwrap_or_default();
        mutate_state(&app, |st| {
            st.order.opencode.retain(|x| x != &id);
            st.paused.opencode.retain(|x| x != &id);
            st.cooldowns.opencode.remove(&id);
            if st.opencode_active.as_deref() == Some(id.as_str()) {
                let ids: Vec<String> = remaining.entries.keys().cloned().collect();
                let next = effective_order(&st.order.opencode, &ids).into_iter().next();
                st.opencode_active = next;
                let now = now_ms();
                st.floors.opencode = Some(now);
                st.active_changed_at.opencode = Some(now);
                st.revision = st.revision.wrapping_add(1);
            }
        })
    })
    .await
}

#[tauri::command]
pub async fn opencode_account_import_current(
    app: AppHandle,
) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || {
        let key = current_dsh_opencode_key()
            .ok_or_else(|| "未检测到当前工作台的 OpenCode API Key".to_string())?;
        let mode = settings::current_mode().as_str().to_string();
        let xlink_home = crate::shell::paths::xlink_home();
        let entry = opencode_vault::add_account_with(
            &opencode_vault::vault_file(),
            &mode,
            &xlink_home,
            "当前工作台 Key",
            &key,
            vault::keyring_get,
            vault::keyring_put,
        )?;
        mutate_state(&app, |st| {
            if st.opencode_active.is_none() {
                st.opencode_active = Some(entry.id.clone());
                st.active_changed_at.opencode = Some(now_ms());
                st.revision = st.revision.wrapping_add(1);
            }
            if !st.order.opencode.contains(&entry.id) {
                st.order.opencode.insert(0, entry.id);
            }
            st.opencode_conflict = None;
        })
    })
    .await
}
