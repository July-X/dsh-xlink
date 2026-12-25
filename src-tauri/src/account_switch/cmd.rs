//! AI 账号自动切换的 Tauri 命令层。

use std::path::Path;
use std::sync::MutexGuard;

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use super::broker::{self, InstanceCapability, Provider, EVENT_CHANGED};
use super::opencode_vault;
use super::state::{self, effective_order, now_ms, SwitchResult, SwitchState, UsageGuard};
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
    pub alias: Option<String>,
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
    pub read_error: Option<String>,
    pub active_id: Option<String>,
    pub accounts: Vec<ChatgptAccountRow>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OpencodeSection {
    pub read_error: Option<String>,
    pub active_id: Option<String>,
    pub conflict: Option<String>,
    pub unmanaged_key_present: bool,
    pub accounts: Vec<OpencodeAccountRow>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AccountSwitchDashboard {
    pub enabled: bool,
    pub usage_guard: UsageGuard,
    pub instances: Vec<InstanceCapability>,
    pub last_result: Option<SwitchResult>,
    pub chatgpt: ChatgptSection,
    pub opencode: OpencodeSection,
}

fn opencode_key_for_instance(family: &str, id: &str, profile: &str) -> Option<String> {
    let dsh_home = crate::shell::paths::instance_dsh_home(family, id);
    let profile = if profile.trim().is_empty() {
        "web"
    } else {
        profile
    };
    let bindings = credentials::profile_bindings(&dsh_home.join("profiles").join(profile));
    let resolved =
        credentials::resolve_provider(credentials::PROVIDER_OPENCODE, &bindings, &dsh_home)?;
    let value = resolved.value?;
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// 当前模式注册表里各实例当前生效的 OpenCode Key（默认实例排最前）。
fn opencode_key_sources() -> Vec<(String, String)> {
    let mut sources = Vec::new();
    let (family, id) = crate::shell::instance::resolve_default();
    if let Some(key) = opencode_key_for_instance(family, id, &credentials::default_profile()) {
        sources.push((id.to_string(), key));
    }
    let mut seen = vec![id.to_string()];
    if let Ok(registry) = crate::shell::instance::load_registry() {
        for record in registry.instances {
            if seen.iter().any(|seen_id| seen_id == &record.id) {
                continue;
            }
            seen.push(record.id.clone());
            if let Some(key) =
                opencode_key_for_instance(&record.kernel_family, &record.id, &record.profile)
            {
                sources.push((record.id, key));
            }
        }
    }
    sources
}

fn build_dashboard() -> Result<AccountSwitchDashboard, String> {
    let st = state::load_state(&state::state_file())?;
    let mode = settings::current_mode().as_str().to_string();
    let xlink_home = crate::shell::paths::xlink_home();

    // ChatGPT
    let paths = flow::shell_flow_paths();
    let transport = ProductionTransport { open_browser: None };
    let chatgpt = flow::list_accounts(&paths, &transport, &mode);
    let opencode = opencode_vault::load_accounts_with(
        &opencode_vault::vault_file(),
        &mode,
        &xlink_home,
        vault::keyring_get,
    );
    Ok(dashboard_from_vaults(st, chatgpt, opencode))
}

fn dashboard_from_vaults(
    st: SwitchState,
    chatgpt: Result<flow::AccountsSnapshot, String>,
    opencode: Result<opencode_vault::OpencodeAccounts, String>,
) -> AccountSwitchDashboard {
    let now = now_ms();
    let (cg_snap, cg_error) = match chatgpt {
        Ok(snapshot) => (snapshot, None),
        Err(error) => (
            flow::AccountsSnapshot {
                active: None,
                accounts: Vec::new(),
            },
            Some(error),
        ),
    };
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
                alias: st.chatgpt_aliases.get(&id).cloned(),
                id,
            })
        })
        .collect();

    // OpenCode
    let (oc_accounts, oc_error) = match opencode {
        Ok(accounts) => (accounts, None),
        Err(error) => (opencode_vault::OpencodeAccounts::default(), Some(error)),
    };
    let oc_ids: Vec<String> = oc_accounts.entries.keys().cloned().collect();
    let oc_order = effective_order(&st.order.opencode, &oc_ids);
    let unmanaged_key_present = oc_error.is_none()
        && opencode_key_sources().iter().any(|(_, key)| {
            !oc_accounts
                .entries
                .values()
                .any(|entry| entry.api_key.trim() == key.trim())
        });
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

    AccountSwitchDashboard {
        enabled: st.enabled,
        usage_guard: st.usage_guard.clone(),
        instances: broker::capabilities_snapshot(),
        last_result: st.last_result,
        chatgpt: ChatgptSection {
            read_error: cg_error,
            active_id: cg_snap.active,
            accounts: chatgpt_accounts,
        },
        opencode: OpencodeSection {
            read_error: oc_error,
            active_id: st.opencode_active,
            conflict: st.opencode_conflict,
            unmanaged_key_present,
            accounts: opencode_accounts,
        },
    }
}

fn emit_dashboard_changed(app: &AppHandle) {
    let _ = app.emit(EVENT_CHANGED, ());
}

fn lock_providers(providers: &[Provider]) -> Vec<MutexGuard<'static, ()>> {
    // 固定先 ChatGPT 后 OpenCode，涉及两个 provider 的命令不会互相死锁。
    [Provider::Chatgpt, Provider::Opencode]
        .into_iter()
        .filter(|provider| providers.contains(provider))
        .map(|provider| {
            broker::provider_lock(provider)
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        })
        .collect()
}

fn mutate_state_unlocked(app: &AppHandle, f: impl FnOnce(&mut SwitchState)) -> Result<(), String> {
    let _state = state::state_lock()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let path = state::state_file();
    let mut st = state::load_state(&path)?;
    f(&mut st);
    state::save_state(&path, &st)?;
    emit_dashboard_changed(app);
    Ok(())
}

fn mutate_state(
    app: &AppHandle,
    providers: &[Provider],
    f: impl FnOnce(&mut SwitchState),
) -> Result<AccountSwitchDashboard, String> {
    {
        let _guards = lock_providers(providers);
        mutate_state_unlocked(app, f)?;
    }
    build_dashboard()
}

fn rollback_added_accounts(
    vault_path: &Path,
    mode: &str,
    xlink_home: &Path,
    entries: &[opencode_vault::OpencodeAccount],
) -> Option<String> {
    let mut errors = Vec::new();
    for entry in entries.iter().rev() {
        if let Err(error) = opencode_vault::remove_account_with(
            vault_path,
            mode,
            xlink_home,
            &entry.id,
            vault::keyring_get,
        ) {
            errors.push(error);
        }
    }
    (!errors.is_empty()).then(|| errors.join("；"))
}

const MAX_ACCOUNT_ALIAS_CHARS: usize = 40;

pub(crate) fn normalized_alias(alias: &str) -> Result<String, String> {
    let trimmed = alias.trim();
    if trimmed.chars().count() > MAX_ACCOUNT_ALIAS_CHARS {
        return Err(format!("账号别名最多 {MAX_ACCOUNT_ALIAS_CHARS} 个字符"));
    }
    Ok(trimmed.to_string())
}

#[tauri::command]
pub async fn account_switch_state_get() -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(build_dashboard).await
}

#[tauri::command]
pub async fn account_switch_set_enabled(
    app: AppHandle,
    enabled: bool,
) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || {
        mutate_state(&app, &[Provider::Chatgpt, Provider::Opencode], |st| {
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
pub async fn account_switch_set_alias(
    app: AppHandle,
    provider: String,
    id: String,
    alias: String,
) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || {
        let p = Provider::from_route(&provider).ok_or_else(|| "不支持的 provider".to_string())?;
        let alias = normalized_alias(&alias)?;
        match p {
            Provider::Chatgpt => {
                let _guards = lock_providers(&[Provider::Chatgpt]);
                let mode = settings::current_mode().as_str().to_string();
                let paths = flow::shell_flow_paths();
                let transport = ProductionTransport { open_browser: None };
                let snapshot = flow::list_accounts(&paths, &transport, &mode)?;
                if !snapshot.accounts.iter().any(|account| account.sub == id) {
                    return Err("目标 ChatGPT 账号不存在或已被移除".into());
                }
                mutate_state_unlocked(&app, |st| {
                    if alias.is_empty() {
                        st.chatgpt_aliases.remove(&id);
                    } else {
                        st.chatgpt_aliases.insert(id.clone(), alias);
                    }
                })?;
                drop(_guards);
                build_dashboard()
            }
            Provider::Opencode => {
                let _guards = lock_providers(&[Provider::Opencode]);
                let mode = settings::current_mode().as_str().to_string();
                let xlink_home = crate::shell::paths::xlink_home();
                opencode_vault::set_label_with(
                    &opencode_vault::vault_file(),
                    &mode,
                    &xlink_home,
                    &id,
                    &alias,
                    vault::keyring_get,
                )?;
                drop(_guards);
                emit_dashboard_changed(&app);
                build_dashboard()
            }
        }
    })
    .await
}

#[tauri::command]
pub async fn account_switch_set_usage_guard(
    app: AppHandle,
    enabled: bool,
    five_hour_percent: u8,
    seven_day_percent: u8,
) -> Result<AccountSwitchDashboard, String> {
    if !(1..=100).contains(&five_hour_percent) || !(1..=100).contains(&seven_day_percent) {
        return Err("用量阈值必须在 1 到 100 之间".into());
    }
    crate::commands::blocking(move || {
        mutate_state(&app, &[Provider::Opencode], |st| {
            st.usage_guard = UsageGuard {
                enabled,
                five_hour_percent,
                seven_day_percent,
            };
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
        mutate_state(&app, &[p], |st| match p {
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
        mutate_state(&app, &[p], |st| {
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
        mutate_state(&app, &[p], |st| {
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
        mutate_state(&app, &[Provider::Opencode], |st| {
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
        let _guards = lock_providers(&[Provider::Opencode]);
        let mode = settings::current_mode().as_str().to_string();
        let xlink_home = crate::shell::paths::xlink_home();
        let vault_path = opencode_vault::vault_file();
        let current_keys: Vec<String> = opencode_key_sources()
            .into_iter()
            .map(|(_, key)| key)
            .collect();
        let new_key = api_key.trim().to_string();
        let may_activate = !current_keys
            .iter()
            .any(|key| key.trim() != new_key.as_str());
        let entry = opencode_vault::add_account_with(
            &vault_path,
            &mode,
            &xlink_home,
            &label,
            &api_key,
            vault::keyring_get,
            vault::keyring_put,
        )?;
        let saved = mutate_state_unlocked(&app, |st| {
            if st.opencode_active.is_none() && may_activate {
                st.opencode_active = Some(entry.id.clone());
                st.active_changed_at.opencode = Some(now_ms());
                st.revision = st.revision.wrapping_add(1);
            }
            if !st.order.opencode.contains(&entry.id) {
                st.order.opencode.push(entry.id.clone());
            }
        });
        if let Err(error) = saved {
            let message = match rollback_added_accounts(&vault_path, &mode, &xlink_home, &[entry]) {
                Some(rollback_error) => {
                    format!("{error}；恢复 OpenCode 凭据库失败：{rollback_error}")
                }
                None => error,
            };
            return Err(message);
        }
        drop(_guards);
        build_dashboard()
    })
    .await
}

#[tauri::command]
pub async fn opencode_account_switch(
    app: AppHandle,
    id: String,
) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || {
        let _guards = lock_providers(&[Provider::Opencode]);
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
        mutate_state_unlocked(&app, |st| {
            let now = now_ms();
            st.opencode_active = Some(id);
            st.floors.opencode = Some(now);
            st.active_changed_at.opencode = Some(now);
            st.revision = st.revision.wrapping_add(1);
        })?;
        drop(_guards);
        build_dashboard()
    })
    .await
}

#[tauri::command]
pub async fn opencode_account_remove(
    app: AppHandle,
    id: String,
) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || {
        let _guards = lock_providers(&[Provider::Opencode]);
        let mode = settings::current_mode().as_str().to_string();
        let xlink_home = crate::shell::paths::xlink_home();
        let vault_path = opencode_vault::vault_file();
        let (removed, remaining) = opencode_vault::remove_account_with(
            &vault_path,
            &mode,
            &xlink_home,
            &id,
            vault::keyring_get,
        )?;
        let saved = mutate_state_unlocked(&app, |st| {
            st.order.opencode.retain(|x| x != &id);
            st.paused.opencode.retain(|x| x != &id);
            st.cooldowns.opencode.remove(&id);
            state::remember_owned_key_hash(st, &removed.api_key);
            if st.opencode_active.as_deref() == Some(id.as_str()) {
                let ids: Vec<String> = remaining.entries.keys().cloned().collect();
                let next = effective_order(&st.order.opencode, &ids).into_iter().next();
                st.opencode_active = next;
                let now = now_ms();
                st.floors.opencode = Some(now);
                st.active_changed_at.opencode = Some(now);
                st.revision = st.revision.wrapping_add(1);
            }
        });
        if let Err(error) = saved {
            let message = match opencode_vault::restore_account_with(
                &vault_path,
                &mode,
                &xlink_home,
                &removed,
                vault::keyring_get,
            ) {
                Ok(()) => error,
                Err(restore_error) => {
                    format!("{error}；恢复 OpenCode 账号失败：{restore_error}")
                }
            };
            return Err(message);
        }
        drop(_guards);
        build_dashboard()
    })
    .await
}

#[tauri::command]
pub async fn opencode_account_import_current(
    app: AppHandle,
) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || {
        let _guards = lock_providers(&[Provider::Opencode]);
        let mode = settings::current_mode().as_str().to_string();
        let xlink_home = crate::shell::paths::xlink_home();
        let vault_path = opencode_vault::vault_file();
        let sources = opencode_key_sources();
        let current = opencode_vault::load_accounts_with(
            &vault_path,
            &mode,
            &xlink_home,
            vault::keyring_get,
        )?;
        let mut added: Vec<opencode_vault::OpencodeAccount> = Vec::new();
        for (instance, key) in &sources {
            let trimmed = key.trim();
            if trimmed.is_empty() {
                continue;
            }
            let already_in_vault = current
                .entries
                .values()
                .any(|entry| entry.api_key.trim() == trimmed)
                || added.iter().any(|entry| entry.api_key == trimmed);
            if already_in_vault {
                continue;
            }
            let label = format!("当前工作台 Key（{instance}）");
            match opencode_vault::add_account_with(
                &vault_path,
                &mode,
                &xlink_home,
                &label,
                trimmed,
                vault::keyring_get,
                vault::keyring_put,
            ) {
                Ok(entry) => added.push(entry),
                Err(error) => {
                    let message =
                        match rollback_added_accounts(&vault_path, &mode, &xlink_home, &added) {
                            Some(rollback_error) => {
                                format!("{error}；恢复 OpenCode 凭据库失败：{rollback_error}")
                            }
                            None => error,
                        };
                    return Err(message);
                }
            }
        }
        if added.is_empty() {
            return Err("未检测到当前工作台的 OpenCode API Key".to_string());
        }
        let saved = mutate_state_unlocked(&app, |st| {
            if st.opencode_active.is_none() {
                st.opencode_active = Some(added[0].id.clone());
                st.active_changed_at.opencode = Some(now_ms());
                st.revision = st.revision.wrapping_add(1);
            }
            for entry in added.iter().rev() {
                if !st.order.opencode.contains(&entry.id) {
                    st.order.opencode.insert(0, entry.id.clone());
                }
            }
            st.opencode_conflict = None;
        });
        if let Err(error) = saved {
            let message = match rollback_added_accounts(&vault_path, &mode, &xlink_home, &added) {
                Some(rollback_error) => {
                    format!("{error}；恢复 OpenCode 凭据库失败：{rollback_error}")
                }
                None => error,
            };
            return Err(message);
        }
        drop(_guards);
        build_dashboard()
    })
    .await
}

#[cfg(test)]
mod dashboard_tests {
    use super::*;

    #[test]
    fn vault_errors_are_distinct_from_empty_accounts() {
        let dashboard = dashboard_from_vaults(
            SwitchState::default(),
            Ok(flow::AccountsSnapshot {
                active: None,
                accounts: vec![],
            }),
            Err("钥匙串不可用".into()),
        );
        assert!(dashboard.chatgpt.read_error.is_none());
        assert_eq!(
            dashboard.opencode.read_error.as_deref(),
            Some("钥匙串不可用")
        );
        assert!(!dashboard.opencode.unmanaged_key_present);
        let both = dashboard_from_vaults(
            SwitchState::default(),
            Err("读取失败".into()),
            Err("解密失败".into()),
        );
        let json = serde_json::to_value(both).unwrap();
        assert_eq!(json["chatgpt"]["readError"], "读取失败");
        assert_eq!(json["opencode"]["readError"], "解密失败");
    }

    #[test]
    fn alias_trims_and_rejects_more_than_40_unicode_chars_without_truncating() {
        assert_eq!(normalized_alias("  主号  ").unwrap(), "主号");
        assert_eq!(normalized_alias("   ").unwrap(), "");
        let forty = "界".repeat(40);
        assert_eq!(normalized_alias(&forty).unwrap(), forty);
        let forty_one = "界".repeat(41);
        assert!(normalized_alias(&forty_one).is_err());
    }

    #[test]
    fn dashboard_exposes_chatgpt_alias_and_usage_guard() {
        let mut st = SwitchState::default();
        st.chatgpt_aliases.insert("sub-1".into(), "主号".into());
        st.usage_guard.enabled = true;
        st.usage_guard.five_hour_percent = 70;
        st.usage_guard.seven_day_percent = 90;
        let dashboard = dashboard_from_vaults(
            st,
            Ok(flow::AccountsSnapshot {
                active: Some("sub-1".into()),
                accounts: vec![flow::AccountView {
                    sub: "sub-1".into(),
                    email: Some("someone@example.com".into()),
                    reauth_required: false,
                }],
            }),
            Ok(opencode_vault::OpencodeAccounts::default()),
        );
        let json = serde_json::to_value(dashboard).unwrap();
        assert_eq!(json["chatgpt"]["accounts"][0]["alias"], "主号");
        assert_eq!(json["usageGuard"]["enabled"], true);
        assert_eq!(json["usageGuard"]["fiveHourPercent"], 70);
        assert_eq!(json["usageGuard"]["sevenDayPercent"], 90);
    }
}
