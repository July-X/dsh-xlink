//! AI 账号自动切换的 Tauri 命令层。

use std::collections::HashMap;
use std::path::Path;
use std::sync::MutexGuard;

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use super::broker::{self, InstanceCapability, Provider, EVENT_CHANGED};
use super::opencode_vault;
use super::opendesign::{self, LoginOutcome};
use super::state::{
    self, effective_order, now_ms, RelayConfig, RelayTarget, RelayTargets, SwitchResult,
    SwitchState, UsageGuard,
};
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
pub struct RelayProviderStatus {
    pub catalog_ok: bool,
    pub catalog_reason: Option<&'static str>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RelayProvidersStatus {
    pub chatgpt: RelayProviderStatus,
    pub opencode: RelayProviderStatus,
    pub minimax_cn: RelayProviderStatus,
    pub opendesign: RelayProviderStatus,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RelayDashboard {
    pub enabled: bool,
    pub order: Vec<String>,
    pub targets: RelayTargets,
    pub providers: RelayProvidersStatus,
    pub catalogs: HashMap<String, Vec<broker::RelayCatalogModel>>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AccountSwitchDashboard {
    pub enabled: bool,
    pub usage_guard: UsageGuard,
    pub minimax_cn_usage_guard: UsageGuard,
    pub opendesign_usage_guard: UsageGuard,
    pub instances: Vec<InstanceCapability>,
    pub last_result: Option<SwitchResult>,
    pub history: Vec<SwitchResult>,
    pub chatgpt: ChatgptSection,
    pub opencode: OpencodeSection,
    pub minimax_cn: OpencodeSection,
    pub opendesign: OpencodeSection,
    pub relay: RelayDashboard,
}

fn key_pool_provider(provider: &str) -> Result<Provider, String> {
    let parsed = Provider::from_route(provider).ok_or_else(|| "不支持的 provider".to_string())?;
    if !parsed.is_key_pool() {
        return Err("仅支持 OpenCode、MiniMax-CN 与 OpenDesign 账号池".to_string());
    }
    Ok(parsed)
}

fn credential_provider_name(provider: Provider) -> Option<&'static str> {
    match provider {
        Provider::Chatgpt => None,
        Provider::Opencode => Some(credentials::PROVIDER_OPENCODE),
        Provider::MinimaxCn => Some(credentials::PROVIDER_MINIMAX_CN),
        // OpenDesign 的模型推理 Key 由 SDK 经 DSH 凭据同步写入；自动纳管需要 Control Key，
        // 不能从模型凭据链猜测，统一走 vela 登录创建账号。
        Provider::Opendesign => None,
    }
}

fn key_for_instance(family: &str, id: &str, profile: &str, provider: Provider) -> Option<String> {
    let credential_provider = credential_provider_name(provider)?;
    let dsh_home = crate::shell::paths::instance_dsh_home(family, id);
    let profile = if profile.trim().is_empty() {
        "web"
    } else {
        profile
    };
    let bindings = credentials::profile_bindings(&dsh_home.join("profiles").join(profile));
    let resolved = credentials::resolve_provider(credential_provider, &bindings, &dsh_home)?;
    let value = resolved.value?;
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// 当前模式注册表里各实例当前生效的指定 API Key 池 Key（默认实例排最前）。
fn key_sources_for(provider: Provider) -> Vec<(String, String)> {
    if !provider.is_key_pool() {
        return Vec::new();
    }
    let mut sources = Vec::new();
    let (family, id) = crate::shell::instance::resolve_default();
    if let Some(key) = key_for_instance(family, id, &credentials::default_profile(), provider) {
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
                key_for_instance(&record.kernel_family, &record.id, &record.profile, provider)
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
    let minimax_cn = opencode_vault::load_accounts_with_kind(
        opencode_vault::MINIMAX_CN_VAULT,
        &opencode_vault::vault_file_for(opencode_vault::MINIMAX_CN_VAULT),
        &mode,
        &xlink_home,
        vault::keyring_get,
    );
    let opendesign = opencode_vault::load_accounts_with_kind(
        opencode_vault::OPENDESIGN_VAULT,
        &opencode_vault::vault_file_for(opencode_vault::OPENDESIGN_VAULT),
        &mode,
        &xlink_home,
        vault::keyring_get,
    );
    Ok(dashboard_from_vaults(
        st, chatgpt, opencode, minimax_cn, opendesign,
    ))
}

fn key_pool_section(
    st: &SwitchState,
    provider: Provider,
    loaded: Result<opencode_vault::OpencodeAccounts, String>,
    now: u64,
) -> OpencodeSection {
    let (accounts, read_error) = match loaded {
        Ok(accounts) => (accounts, None),
        Err(error) => (opencode_vault::OpencodeAccounts::default(), Some(error)),
    };
    let ids: Vec<String> = accounts.entries.keys().cloned().collect();
    let order = effective_order(st.order_for(provider), &ids);
    let unmanaged_key_present = read_error.is_none()
        && key_sources_for(provider).iter().any(|(_, key)| {
            !accounts
                .entries
                .values()
                .any(|entry| entry.api_key.trim() == key.trim())
        });
    let rows = order
        .into_iter()
        .filter_map(|id| {
            let entry = accounts.entries.get(&id)?;
            let cooldown_until = st
                .cooldowns_for(provider)
                .get(&id)
                .copied()
                .filter(|until| *until > now);
            Some(OpencodeAccountRow {
                active: st.active_for(provider) == Some(id.as_str()),
                paused: st.paused_for(provider).iter().any(|p| p == &id),
                cooldown_until,
                label: entry.label.clone(),
                masked_key: opencode_vault::mask_api_key(&entry.api_key),
                id,
            })
        })
        .collect();
    OpencodeSection {
        read_error,
        active_id: st.active_for(provider).map(str::to_string),
        conflict: st.conflict_for(provider).map(str::to_string),
        unmanaged_key_present,
        accounts: rows,
    }
}

fn relay_catalog_status(
    target: Option<&RelayTarget>,
    catalogs: &HashMap<String, Vec<broker::RelayCatalogModel>>,
) -> (bool, Option<&'static str>) {
    let Some(target) = target else {
        return (true, None);
    };
    let Some(models) = catalogs.get(&target.route) else {
        return (false, Some("catalog-unavailable"));
    };
    let Some(model) = models.iter().find(|model| model.id == target.model) else {
        return (false, Some("model-not-in-catalog"));
    };
    match target.reasoning_effort.as_deref() {
        Some(effort) => {
            if !model.efforts.iter().any(|option| option.id == effort) {
                return (false, Some("effort-not-supported"));
            }
        }
        None if !model.efforts.is_empty() => return (false, Some("effort-required")),
        None => {}
    }
    (true, None)
}

fn relay_provider_status(
    target: Option<&RelayTarget>,
    catalogs: &HashMap<String, Vec<broker::RelayCatalogModel>>,
) -> RelayProviderStatus {
    let (catalog_ok, catalog_reason) = relay_catalog_status(target, catalogs);
    RelayProviderStatus {
        catalog_ok,
        catalog_reason,
    }
}

fn relay_dashboard(
    st: &SwitchState,
    chatgpt: &Result<flow::AccountsSnapshot, String>,
) -> RelayDashboard {
    let chatgpt_sub = chatgpt
        .as_ref()
        .ok()
        .and_then(|snapshot| snapshot.active.as_deref());
    let catalogs = super::catalogs::merged_catalogs(broker::catalogs_snapshot(), chatgpt_sub);
    let providers = RelayProvidersStatus {
        chatgpt: relay_provider_status(st.relay.targets.chatgpt.as_ref(), &catalogs),
        opencode: relay_provider_status(st.relay.targets.opencode.as_ref(), &catalogs),
        minimax_cn: relay_provider_status(st.relay.targets.minimax_cn.as_ref(), &catalogs),
        opendesign: relay_provider_status(st.relay.targets.opendesign.as_ref(), &catalogs),
    };
    RelayDashboard {
        enabled: st.relay.enabled,
        order: relay_display_order(&st.relay.order),
        targets: st.relay.targets.clone(),
        providers,
        catalogs,
    }
}

fn dashboard_from_vaults(
    st: SwitchState,
    chatgpt: Result<flow::AccountsSnapshot, String>,
    opencode: Result<opencode_vault::OpencodeAccounts, String>,
    minimax_cn: Result<opencode_vault::OpencodeAccounts, String>,
    opendesign: Result<opencode_vault::OpencodeAccounts, String>,
) -> AccountSwitchDashboard {
    let now = now_ms();
    let relay = relay_dashboard(&st, &chatgpt);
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
                .cooldowns_for(Provider::Chatgpt)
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

    let opencode_section = key_pool_section(&st, Provider::Opencode, opencode, now);
    let minimax_section = key_pool_section(&st, Provider::MinimaxCn, minimax_cn, now);
    let opendesign_section = key_pool_section(&st, Provider::Opendesign, opendesign, now);

    let history = if !st.history.is_empty() {
        st.history.clone()
    } else {
        st.last_result.clone().into_iter().collect()
    };

    AccountSwitchDashboard {
        enabled: st.enabled,
        usage_guard: st.usage_guard.clone(),
        minimax_cn_usage_guard: st.minimax_cn_usage_guard.clone(),
        opendesign_usage_guard: st.opendesign_usage_guard.clone(),
        instances: broker::capabilities_snapshot(),
        last_result: st.last_result,
        history,
        chatgpt: ChatgptSection {
            read_error: cg_error,
            active_id: cg_snap.active,
            accounts: chatgpt_accounts,
        },
        opencode: opencode_section,
        minimax_cn: minimax_section,
        opendesign: opendesign_section,
        relay,
    }
}

fn emit_dashboard_changed(app: &AppHandle) {
    let _ = app.emit(EVENT_CHANGED, ());
}

fn lock_providers(providers: &[Provider]) -> Vec<MutexGuard<'static, ()>> {
    // 固定全局锁序：ChatGPT → OpenCode → MiniMax-CN → OpenDesign，涉及多个 provider 的命令不会互相死锁。
    [
        Provider::Chatgpt,
        Provider::Opencode,
        Provider::MinimaxCn,
        Provider::Opendesign,
    ]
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
    kind: opencode_vault::VaultKind,
    vault_path: &Path,
    mode: &str,
    xlink_home: &Path,
    entries: &[opencode_vault::OpencodeAccount],
) -> Option<String> {
    let mut errors = Vec::new();
    for entry in entries.iter().rev() {
        if let Err(error) = opencode_vault::remove_account_with_kind(
            kind,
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

fn truncated_alias(alias: &str) -> String {
    alias.chars().take(MAX_ACCOUNT_ALIAS_CHARS).collect()
}

#[tauri::command]
pub async fn account_switch_state_get(app: AppHandle) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || {
        if let Err(error) = state::migrate_legacy_auto_switch_enabled_from_other_mode() {
            eprintln!("dsh-xlink: 迁移全局自动切换开关偏好失败（{error}）");
        }
        ensure_current_keys_adopted(&app);
        build_dashboard()
    })
    .await
}

#[tauri::command]
pub async fn account_switch_set_enabled(
    app: AppHandle,
    enabled: bool,
) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || {
        mutate_state(
            &app,
            &[
                Provider::Chatgpt,
                Provider::Opencode,
                Provider::MinimaxCn,
                Provider::Opendesign,
            ],
            |st| {
                st.enabled = enabled;
                st.auto_switch_explicit = true;
                st.set_usage_guard_hold_for(Provider::Opencode, None);
                st.set_usage_guard_hold_for(Provider::MinimaxCn, None);
                st.set_usage_guard_hold_for(Provider::Opendesign, None);
                if !enabled {
                    let now = now_ms();
                    st.set_floor_for(Provider::Chatgpt, Some(now));
                    st.set_floor_for(Provider::Opencode, Some(now));
                    st.set_floor_for(Provider::MinimaxCn, Some(now));
                    st.set_floor_for(Provider::Opendesign, Some(now));
                }
            },
        )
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
            Provider::Opencode | Provider::MinimaxCn | Provider::Opendesign => {
                let _guards = lock_providers(&[p]);
                let mode = settings::current_mode().as_str().to_string();
                let xlink_home = crate::shell::paths::xlink_home();
                let kind = p.vault_kind().expect("API Key 池必须有 vault");
                opencode_vault::set_label_with_kind(
                    kind,
                    &opencode_vault::vault_file_for(kind),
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
    provider: Option<String>,
) -> Result<AccountSwitchDashboard, String> {
    if !(1..=100).contains(&five_hour_percent) || !(1..=100).contains(&seven_day_percent) {
        return Err("用量阈值必须在 1 到 100 之间".into());
    }
    let p = key_pool_provider(provider.as_deref().unwrap_or("opencode"))?;
    crate::commands::blocking(move || {
        mutate_state(&app, &[p], |st| {
            let was_enabled = st.usage_guard_for(p).enabled;
            *st.usage_guard_for_mut(p) = UsageGuard {
                enabled,
                five_hour_percent,
                seven_day_percent,
            };
            if was_enabled != enabled {
                st.set_usage_guard_hold_for(p, None);
            }
        })
    })
    .await
}

fn relay_provider_for_token(token: &str) -> Option<Provider> {
    match token {
        "chatgpt" => Some(Provider::Chatgpt),
        "opencode" => Some(Provider::Opencode),
        "minimaxCn" | "minimax_cn" => Some(Provider::MinimaxCn),
        "opendesign" => Some(Provider::Opendesign),
        _ => None,
    }
}

fn relay_display_order(order: &[String]) -> Vec<String> {
    let mut providers = Vec::new();
    for token in order {
        let Some(provider) = relay_provider_for_token(token) else {
            continue;
        };
        if !providers.contains(&provider) {
            providers.push(provider);
        }
    }
    for provider in [
        Provider::Chatgpt,
        Provider::Opencode,
        Provider::MinimaxCn,
        Provider::Opendesign,
    ] {
        if !providers.contains(&provider) {
            providers.push(provider);
        }
    }
    providers
        .into_iter()
        .map(|provider| provider.config_key().to_string())
        .collect()
}

fn normalize_relay_target(
    provider: Provider,
    target: Option<RelayTarget>,
) -> Result<Option<RelayTarget>, String> {
    let Some(mut target) = target else {
        return Ok(None);
    };
    let (valid_route, allowed) = match provider {
        Provider::Chatgpt => (
            target.route == "xlink-openai-chatgpt",
            "xlink-openai-chatgpt",
        ),
        Provider::Opencode => (target.route == "opencode-go", "opencode-go"),
        Provider::MinimaxCn => (target.route == "minimax-cn", "minimax-cn"),
        Provider::Opendesign => (target.route == "xlink-opendesign", "xlink-opendesign"),
    };
    if !valid_route {
        return Err(format!(
            "{} 的接力路由无效：仅支持 {allowed}",
            provider.label()
        ));
    }
    let model = target.model.trim();
    if model.is_empty() {
        return Err(format!("{} 的接力模型不能为空", provider.label()));
    }
    target.model = model.to_string();
    target.reasoning_effort = target
        .reasoning_effort
        .as_deref()
        .map(str::trim)
        .filter(|effort| !effort.is_empty())
        .map(str::to_string);
    Ok(Some(target))
}

fn normalize_relay_order(order: Vec<String>) -> Result<Vec<String>, String> {
    let mut providers: Vec<Provider> = Vec::new();
    for token in order {
        let Some(provider) = relay_provider_for_token(&token) else {
            return Err(format!("接力顺序包含未知厂商：{token}"));
        };
        if providers.contains(&provider) {
            return Err(format!("接力顺序包含重复厂商：{}", provider.label()));
        }
        providers.push(provider);
    }
    for provider in [
        Provider::Chatgpt,
        Provider::Opencode,
        Provider::MinimaxCn,
        Provider::Opendesign,
    ] {
        if !providers.contains(&provider) {
            providers.push(provider);
        }
    }
    Ok(providers
        .into_iter()
        .map(|provider| provider.config_key().to_string())
        .collect())
}

fn normalize_relay_config(
    enabled: bool,
    order: Vec<String>,
    targets: RelayTargets,
) -> Result<RelayConfig, String> {
    Ok(RelayConfig {
        enabled,
        order: normalize_relay_order(order)?,
        targets: RelayTargets {
            chatgpt: normalize_relay_target(Provider::Chatgpt, targets.chatgpt)?,
            opencode: normalize_relay_target(Provider::Opencode, targets.opencode)?,
            minimax_cn: normalize_relay_target(Provider::MinimaxCn, targets.minimax_cn)?,
            opendesign: normalize_relay_target(Provider::Opendesign, targets.opendesign)?,
        },
    })
}

#[tauri::command]
pub async fn account_switch_set_relay(
    app: AppHandle,
    enabled: bool,
    order: Vec<String>,
    targets: RelayTargets,
) -> Result<AccountSwitchDashboard, String> {
    let relay = normalize_relay_config(enabled, order, targets)?;
    crate::commands::blocking(move || {
        mutate_state(
            &app,
            &[
                Provider::Chatgpt,
                Provider::Opencode,
                Provider::MinimaxCn,
                Provider::Opendesign,
            ],
            |st| {
                st.relay = relay;
                st.revision = st.revision.wrapping_add(1);
            },
        )
    })
    .await
}

/// 仅保存接力顺序的轻量命令：不重建完整 dashboard（不读各账号 vault / 钥匙串），
/// 供拖拽与连线交换快速落盘；前端先更新本地顺序再在后台调用。
#[tauri::command]
pub async fn account_switch_set_relay_order(order: Vec<String>) -> Result<Vec<String>, String> {
    let order = normalize_relay_order(order)?;
    crate::commands::blocking(move || {
        let _guards = lock_providers(&[
            Provider::Chatgpt,
            Provider::Opencode,
            Provider::MinimaxCn,
            Provider::Opendesign,
        ]);
        {
            let _state = state::state_lock()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let path = state::state_file();
            let mut st = state::load_state(&path)?;
            st.relay.order = order.clone();
            st.revision = st.revision.wrapping_add(1);
            state::save_state(&path, &st)?;
        }
        // 仅顺序变更不会影响账号/quota 面板；不广播 dashboard 事件，避免前端再触发
        // 一次昂贵的完整 dashboard 读取。另一个窗口可下次刷新时同步。
        Ok::<Vec<String>, String>(order)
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
        mutate_state(&app, &[p], |st| {
            *st.order_for_mut(p) = ids;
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
            let list = st.paused_for_mut(p);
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
            st.cooldowns_for_mut(p).remove(&id);
        })
    })
    .await
}

#[tauri::command]
pub async fn account_switch_clear_conflict(
    app: AppHandle,
    provider: Option<String>,
) -> Result<AccountSwitchDashboard, String> {
    let p = key_pool_provider(provider.as_deref().unwrap_or("opencode"))?;
    crate::commands::blocking(move || {
        mutate_state(&app, &[p], |st| {
            st.set_conflict_for(p, None);
            st.revision = st.revision.wrapping_add(1);
        })
    })
    .await
}

fn add_key_account_inner(
    app: &AppHandle,
    provider: &str,
    label: &str,
    api_key: &str,
) -> Result<AccountSwitchDashboard, String> {
    let p = key_pool_provider(provider)?;
    if p == Provider::Opendesign {
        return Err("OpenDesign 请通过「连接 OpenDesign」完成 vela 登录后添加账号".to_string());
    }
    let _guards = lock_providers(&[p]);
    let mode = settings::current_mode().as_str().to_string();
    let xlink_home = crate::shell::paths::xlink_home();
    let kind = p.vault_kind().expect("API Key 池必须有 vault");
    let vault_path = opencode_vault::vault_file_for(kind);
    let current_keys: Vec<String> = key_sources_for(p).into_iter().map(|(_, key)| key).collect();
    let new_key = api_key.trim().to_string();
    let may_activate = !current_keys
        .iter()
        .any(|key| key.trim() != new_key.as_str());
    let entry = opencode_vault::add_account_with_kind(
        kind,
        &vault_path,
        &mode,
        &xlink_home,
        label,
        api_key,
        vault::keyring_get,
        vault::keyring_put,
    )?;
    let saved = mutate_state_unlocked(app, |st| {
        if st.active_for(p).is_none() && may_activate {
            st.set_active_for(p, Some(entry.id.clone()));
            st.set_active_changed_at_for(p, Some(now_ms()));
            st.revision = st.revision.wrapping_add(1);
        }
        if !st.order_for(p).contains(&entry.id) {
            st.order_for_mut(p).push(entry.id.clone());
        }
    });
    if let Err(error) = saved {
        let message = match rollback_added_accounts(kind, &vault_path, &mode, &xlink_home, &[entry])
        {
            Some(rollback_error) => {
                format!("{error}；恢复 {} 凭据库失败：{rollback_error}", p.label())
            }
            None => error,
        };
        return Err(message);
    }
    drop(_guards);
    build_dashboard()
}

fn switch_key_account_inner(
    app: &AppHandle,
    provider: &str,
    id: &str,
) -> Result<AccountSwitchDashboard, String> {
    let p = key_pool_provider(provider)?;
    let _guards = lock_providers(&[p]);
    let mode = settings::current_mode().as_str().to_string();
    let xlink_home = crate::shell::paths::xlink_home();
    let kind = p.vault_kind().expect("API Key 池必须有 vault");
    let accounts = opencode_vault::load_accounts_with_kind(
        kind,
        &opencode_vault::vault_file_for(kind),
        &mode,
        &xlink_home,
        vault::keyring_get,
    )?;
    if !accounts.entries.contains_key(id) {
        return Err(format!("目标 {} 账号不存在或已被移除", p.label()));
    }
    mutate_state_unlocked(app, |st| {
        let now = now_ms();
        let prev = st.active_for(p).map(str::to_string);
        st.set_active_for(p, Some(id.to_string()));
        st.set_usage_guard_hold_for(p, None);
        st.set_floor_for(p, Some(now));
        st.set_active_changed_at_for(p, Some(now));
        st.revision = st.revision.wrapping_add(1);
        if prev.as_deref() != Some(id) {
            st.push_history(state::SwitchResult {
                at: now,
                provider: p.as_str().to_string(),
                instance: None,
                from: prev,
                to: Some(id.to_string()),
                reason: "manual-switched".to_string(),
            });
        }
    })?;
    drop(_guards);
    build_dashboard()
}

fn remove_key_account_inner(
    app: &AppHandle,
    provider: &str,
    id: &str,
) -> Result<AccountSwitchDashboard, String> {
    let p = key_pool_provider(provider)?;
    let _guards = lock_providers(&[p]);
    let mode = settings::current_mode().as_str().to_string();
    let xlink_home = crate::shell::paths::xlink_home();
    let kind = p.vault_kind().expect("API Key 池必须有 vault");
    let vault_path = opencode_vault::vault_file_for(kind);
    let (removed, remaining) = opencode_vault::remove_account_with_kind(
        kind,
        &vault_path,
        &mode,
        &xlink_home,
        id,
        vault::keyring_get,
    )?;
    let saved = mutate_state_unlocked(app, |st| {
        st.order_for_mut(p).retain(|x| x != id);
        st.paused_for_mut(p).retain(|x| x != id);
        st.cooldowns_for_mut(p).remove(id);
        state::remember_owned_key_hash_for(st, p, &removed.api_key);
        if st.active_for(p) == Some(id) {
            let ids: Vec<String> = remaining.entries.keys().cloned().collect();
            let next = effective_order(st.order_for(p), &ids).into_iter().next();
            st.set_active_for(p, next);
            let now = now_ms();
            st.set_floor_for(p, Some(now));
            st.set_active_changed_at_for(p, Some(now));
            st.revision = st.revision.wrapping_add(1);
        }
    });
    if let Err(error) = saved {
        let message = match opencode_vault::restore_account_with_kind(
            kind,
            &vault_path,
            &mode,
            &xlink_home,
            &removed,
            vault::keyring_get,
        ) {
            Ok(()) => error,
            Err(restore_error) => {
                format!("{error}；恢复 {} 账号失败：{restore_error}", p.label())
            }
        };
        return Err(message);
    }
    drop(_guards);
    build_dashboard()
}

/// 导入当前工作台 Key 到指定 key 池（调用方必须已持有该 provider 锁）。
fn import_key_account_locked(app: &AppHandle, p: Provider) -> Result<(), String> {
    if p == Provider::Opendesign {
        return Err("OpenDesign 请通过 vela 登录添加账号，不支持导入当前模型 Key".to_string());
    }
    let mode = settings::current_mode().as_str().to_string();
    let xlink_home = crate::shell::paths::xlink_home();
    let kind = p.vault_kind().expect("API Key 池必须有 vault");
    let vault_path = opencode_vault::vault_file_for(kind);
    let sources = key_sources_for(p);
    let current = opencode_vault::load_accounts_with_kind(
        kind,
        &vault_path,
        &mode,
        &xlink_home,
        vault::keyring_get,
    )?;
    let remaining = super::MAX_ACCOUNTS_PER_PROVIDER.saturating_sub(current.entries.len());
    if remaining == 0 {
        return Err(super::max_accounts_error(p.label()));
    }
    let mut added: Vec<opencode_vault::OpencodeAccount> = Vec::new();
    for (instance, key) in &sources {
        if added.len() >= remaining {
            break;
        }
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
        let label = truncated_alias(&format!("当前工作台 Key（{instance}）"));
        match opencode_vault::add_account_with_kind(
            kind,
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
                    match rollback_added_accounts(kind, &vault_path, &mode, &xlink_home, &added) {
                        Some(rollback_error) => {
                            format!("{error}；恢复 {} 凭据库失败：{rollback_error}", p.label())
                        }
                        None => error,
                    };
                return Err(message);
            }
        }
    }
    if added.is_empty() {
        return Err(format!("未检测到当前工作台的 {} API Key", p.label()));
    }
    let saved = mutate_state_unlocked(app, |st| {
        if st.active_for(p).is_none() {
            st.set_active_for(p, Some(added[0].id.clone()));
            st.set_active_changed_at_for(p, Some(now_ms()));
            st.revision = st.revision.wrapping_add(1);
        }
        for entry in added.iter().rev() {
            let order = st.order_for_mut(p);
            if !order.contains(&entry.id) {
                order.insert(0, entry.id.clone());
            }
        }
        st.set_conflict_for(p, None);
    });
    if let Err(error) = saved {
        let message = match rollback_added_accounts(kind, &vault_path, &mode, &xlink_home, &added) {
            Some(rollback_error) => {
                format!("{error}；恢复 {} 凭据库失败：{rollback_error}", p.label())
            }
            None => error,
        };
        return Err(message);
    }
    Ok(())
}

fn import_key_account_inner(
    app: &AppHandle,
    provider: &str,
) -> Result<AccountSwitchDashboard, String> {
    let p = key_pool_provider(provider)?;
    let _guards = lock_providers(&[p]);
    import_key_account_locked(app, p)?;
    drop(_guards);
    build_dashboard()
}

/// 账号池为空且当前工作台 Key 从未被用户移除时，才允许自动纳管。
fn should_auto_adopt_current_keys(
    accounts: &opencode_vault::OpencodeAccounts,
    sources: &[(String, String)],
    owned_hashes: &[String],
) -> bool {
    if !accounts.entries.is_empty() || sources.is_empty() {
        return false;
    }
    let mut has_key = false;
    for (_, key) in sources {
        let trimmed = key.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(hash) = state::key_fingerprint(trimmed) else {
            continue;
        };
        // 只要任一当前 Key 曾被用户主动移除，就不自动恢复；仍由面板提示手动导入。
        if owned_hashes.contains(&hash) {
            return false;
        }
        has_key = true;
    }
    has_key
}

/// 自动把当前工作台已有 Key 纳管进空账号池，避免升级后再次要求用户手动导入。
fn ensure_current_keys_adopted(app: &AppHandle) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        for p in [Provider::Opencode, Provider::MinimaxCn] {
            let guards = lock_providers(&[p]);
            let mode = settings::current_mode().as_str().to_string();
            let xlink_home = crate::shell::paths::xlink_home();
            let kind = p.vault_kind().expect("API Key 池必须有 vault");
            let vault_path = opencode_vault::vault_file_for(kind);
            let Ok(accounts) = opencode_vault::load_accounts_with_kind(
                kind,
                &vault_path,
                &mode,
                &xlink_home,
                vault::keyring_get,
            ) else {
                continue;
            };
            let Ok(st) = state::load_state(&state::state_file()) else {
                continue;
            };
            let sources = key_sources_for(p);
            if !should_auto_adopt_current_keys(&accounts, &sources, st.owned_key_hashes_for(p)) {
                continue;
            }
            if let Err(error) = import_key_account_locked(app, p) {
                eprintln!(
                    "dsh-xlink: 自动纳管 {} 工作台 Key 未完成（{error}）",
                    p.label()
                );
            }
            drop(guards);
        }
    });
}

#[tauri::command]
pub async fn key_account_add(
    app: AppHandle,
    provider: String,
    label: String,
    api_key: String,
) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || add_key_account_inner(&app, &provider, &label, &api_key))
        .await
}

#[tauri::command]
pub async fn key_account_switch(
    app: AppHandle,
    provider: String,
    id: String,
) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || switch_key_account_inner(&app, &provider, &id)).await
}

#[tauri::command]
pub async fn key_account_remove(
    app: AppHandle,
    provider: String,
    id: String,
) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || remove_key_account_inner(&app, &provider, &id)).await
}

#[tauri::command]
pub async fn key_account_import_current(
    app: AppHandle,
    provider: String,
) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || import_key_account_inner(&app, &provider)).await
}

#[tauri::command]
pub async fn opencode_account_add(
    app: AppHandle,
    label: String,
    api_key: String,
) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || add_key_account_inner(&app, "opencode", &label, &api_key))
        .await
}

#[tauri::command]
pub async fn opencode_account_switch(
    app: AppHandle,
    id: String,
) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || switch_key_account_inner(&app, "opencode", &id)).await
}

#[tauri::command]
pub async fn opencode_account_remove(
    app: AppHandle,
    id: String,
) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || remove_key_account_inner(&app, "opencode", &id)).await
}

#[tauri::command]
pub async fn opencode_account_import_current(
    app: AppHandle,
) -> Result<AccountSwitchDashboard, String> {
    crate::commands::blocking(move || import_key_account_inner(&app, "opencode")).await
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OpendesignLoginStartView {
    pub flow_id: String,
    pub user_code: String,
    pub activation_url: String,
    pub expires_at_ms: u64,
    pub poll_interval_ms: u64,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OpendesignLoginPollView {
    pub status: String,
}

fn store_opendesign_account(
    app: &AppHandle,
    control_key: &str,
    runtime_key: &str,
    workspace_id: &str,
) -> Result<(), String> {
    let p = Provider::Opendesign;
    let _guards = lock_providers(&[p]);
    let mode = settings::current_mode().as_str().to_string();
    let xlink_home = crate::shell::paths::xlink_home();
    let kind = opencode_vault::OPENDESIGN_VAULT;
    let vault_path = opencode_vault::vault_file_for(kind);
    let file_key =
        vault::load_file_key_with(&mode, &xlink_home, vault::keyring_get, vault::keyring_put)?;
    let mut accounts = opencode_vault::load_accounts_for(kind, &vault_path, &file_key)?;
    let previous = accounts.clone();
    let existing_id = accounts
        .entries
        .values()
        .find(|entry| entry.workspace_id.as_deref() == Some(workspace_id))
        .map(|entry| entry.id.clone());
    let entry = if let Some(id) = existing_id {
        let entry = accounts
            .entries
            .get_mut(&id)
            .ok_or_else(|| "OpenDesign 账号不存在或已被移除".to_string())?;
        entry.api_key = runtime_key.to_string();
        entry.control_key = Some(control_key.to_string());
        entry.workspace_id = Some(workspace_id.to_string());
        entry.clone()
    } else {
        if accounts.entries.len() >= super::MAX_ACCOUNTS_PER_PROVIDER {
            return Err(super::max_accounts_error("OpenDesign"));
        }
        let label = format!(
            "OpenDesign · {}",
            workspace_id.chars().take(8).collect::<String>()
        );
        let entry = opencode_vault::OpencodeAccount {
            id: opencode_vault::new_account_id_for(kind),
            label,
            api_key: runtime_key.to_string(),
            added_at: now_ms(),
            control_key: Some(control_key.to_string()),
            workspace_id: Some(workspace_id.to_string()),
        };
        accounts.entries.insert(entry.id.clone(), entry.clone());
        entry
    };
    opencode_vault::save_accounts_for(kind, &vault_path, &file_key, &accounts)?;
    let saved = mutate_state_unlocked(app, |st| {
        if st.active_for(p).is_none() {
            st.set_active_for(p, Some(entry.id.clone()));
            st.set_active_changed_at_for(p, Some(now_ms()));
            st.revision = st.revision.wrapping_add(1);
        }
        if !st.order_for(p).contains(&entry.id) {
            st.order_for_mut(p).push(entry.id.clone());
        }
        st.set_conflict_for(p, None);
    });
    if let Err(error) = saved {
        let message =
            match opencode_vault::save_accounts_for(kind, &vault_path, &file_key, &previous) {
                Ok(()) => error,
                Err(restore) => format!("{error}；恢复 OpenDesign 凭据库失败：{restore}"),
            };
        return Err(message);
    }
    Ok(())
}

fn finish_approved_opendesign_login(
    flow_id: &str,
    fetch_workspace: impl FnOnce() -> Result<String, String>,
    store: impl FnOnce(&str) -> Result<(), String>,
) -> Result<(), String> {
    if !opendesign::is_pending(flow_id) {
        return Err("OpenDesign 登录已过期或已取消，请重新发起".to_string());
    }
    let workspace = fetch_workspace()
        .map_err(|error| format!("OpenDesign 登录已通过，但读取当前工作区失败：{error}"))?;
    // 读取工作区期间用户可能点了取消：落盘前再确认一次，避免取消后仍写入账号。
    if !opendesign::is_pending(flow_id) {
        return Err("OpenDesign 登录已过期或已取消，请重新发起".to_string());
    }
    store(&workspace)?;
    opendesign::complete_login(flow_id);
    Ok(())
}

#[tauri::command]
pub async fn opendesign_login_start(app: AppHandle) -> Result<OpendesignLoginStartView, String> {
    crate::commands::blocking(move || -> Result<OpendesignLoginStartView, String> {
        let start = opendesign::start_login()?;
        {
            use tauri_plugin_opener::OpenerExt;
            let _ = app
                .opener()
                .open_url(start.activation_url.clone(), None::<&str>);
        }
        Ok(OpendesignLoginStartView {
            flow_id: start.flow_id,
            user_code: start.user_code,
            activation_url: start.activation_url,
            expires_at_ms: start.expires_at_ms,
            poll_interval_ms: start.poll_interval_ms,
        })
    })
    .await
}

#[tauri::command]
pub async fn opendesign_login_poll(
    app: AppHandle,
    flow_id: String,
) -> Result<OpendesignLoginPollView, String> {
    crate::commands::blocking(move || -> Result<OpendesignLoginPollView, String> {
        Ok(match opendesign::poll_login(&flow_id)? {
            LoginOutcome::Pending => OpendesignLoginPollView {
                status: "pending".to_string(),
            },
            LoginOutcome::Approved {
                control_key,
                runtime_key,
            } => {
                finish_approved_opendesign_login(
                    &flow_id,
                    || crate::usage::subscription_opendesign::fetch_workspace(&control_key),
                    |workspace| {
                        store_opendesign_account(&app, &control_key, &runtime_key, workspace)
                    },
                )?;
                emit_dashboard_changed(&app);
                OpendesignLoginPollView {
                    status: "success".to_string(),
                }
            }
        })
    })
    .await
}

#[tauri::command]
pub async fn opendesign_login_cancel(flow_id: String) -> Result<(), String> {
    crate::commands::blocking(move || -> Result<(), String> {
        opendesign::cancel_login(&flow_id);
        Ok(())
    })
    .await
}

#[cfg(test)]
mod dashboard_tests {
    use super::*;

    fn no_chatgpt() -> Result<flow::AccountsSnapshot, String> {
        Ok(flow::AccountsSnapshot {
            active: None,
            accounts: vec![],
        })
    }

    #[test]
    fn vault_errors_are_distinct_from_empty_accounts() {
        let dashboard = dashboard_from_vaults(
            SwitchState::default(),
            no_chatgpt(),
            Err("钥匙串不可用".into()),
            Ok(opencode_vault::OpencodeAccounts::default()),
            Ok(opencode_vault::OpencodeAccounts::default()),
        );
        assert!(dashboard.chatgpt.read_error.is_none());
        assert_eq!(
            dashboard.opencode.read_error.as_deref(),
            Some("钥匙串不可用")
        );
        assert!(dashboard.minimax_cn.read_error.is_none());
        assert!(!dashboard.opencode.unmanaged_key_present);
        let both = dashboard_from_vaults(
            SwitchState::default(),
            Err("读取失败".into()),
            Err("解密失败".into()),
            Err("国内站凭据库损坏".into()),
            Ok(opencode_vault::OpencodeAccounts::default()),
        );
        let json = serde_json::to_value(both).unwrap();
        assert_eq!(json["chatgpt"]["readError"], "读取失败");
        assert_eq!(json["opencode"]["readError"], "解密失败");
        assert_eq!(json["minimaxCn"]["readError"], "国内站凭据库损坏");

        let isolated = dashboard_from_vaults(
            SwitchState::default(),
            no_chatgpt(),
            Ok(opencode_vault::OpencodeAccounts::default()),
            Err("仅国内站失败".into()),
            Ok(opencode_vault::OpencodeAccounts::default()),
        );
        let json = serde_json::to_value(isolated).unwrap();
        assert!(json["opencode"]
            .get("readError")
            .is_none_or(|v| v.is_null()));
        assert_eq!(json["minimaxCn"]["readError"], "仅国内站失败");
    }

    #[test]
    fn alias_trims_and_rejects_more_than_40_unicode_chars_without_truncating() {
        assert_eq!(normalized_alias("  主号  ").unwrap(), "主号");
        assert_eq!(normalized_alias("   ").unwrap(), "");
        let forty = "界".repeat(40);
        assert_eq!(normalized_alias(&forty).unwrap(), forty);
        let forty_one = "界".repeat(41);
        assert!(normalized_alias(&forty_one).is_err());
        assert_eq!(truncated_alias(&forty_one), forty);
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
            Ok(opencode_vault::OpencodeAccounts::default()),
            Ok(opencode_vault::OpencodeAccounts::default()),
        );
        let json = serde_json::to_value(dashboard).unwrap();
        assert_eq!(json["chatgpt"]["accounts"][0]["alias"], "主号");
        assert_eq!(json["usageGuard"]["enabled"], true);
        assert_eq!(json["usageGuard"]["fiveHourPercent"], 70);
        assert_eq!(json["usageGuard"]["sevenDayPercent"], 90);
    }

    #[test]
    fn dashboard_exposes_minimax_cn_section_with_independent_guard() {
        let st = SwitchState {
            minimax_cn_active: Some("mmcn-1".into()),
            minimax_cn_usage_guard: UsageGuard {
                enabled: true,
                five_hour_percent: 65,
                seven_day_percent: 75,
            },
            ..Default::default()
        };
        let mut accounts = opencode_vault::OpencodeAccounts::default();
        let entry = opencode_vault::OpencodeAccount {
            id: "mmcn-1".into(),
            label: "国内主号".into(),
            api_key: "sk-minimax-secret-9999".into(),
            added_at: 1,
            control_key: None,
            workspace_id: None,
        };
        accounts.entries.insert(entry.id.clone(), entry);
        let dashboard = dashboard_from_vaults(
            st,
            no_chatgpt(),
            Ok(opencode_vault::OpencodeAccounts::default()),
            Ok(accounts),
            Ok(opencode_vault::OpencodeAccounts::default()),
        );
        let json = serde_json::to_value(dashboard).unwrap();
        assert_eq!(json["minimaxCn"]["activeId"], "mmcn-1");
        assert_eq!(json["minimaxCn"]["accounts"][0]["label"], "国内主号");
        assert_eq!(json["minimaxCn"]["accounts"][0]["maskedKey"], "sk-…9999");
        assert_eq!(json["minimaxCn"]["accounts"][0]["active"], true);
        assert_eq!(json["minimaxCnUsageGuard"]["enabled"], true);
        assert_eq!(json["minimaxCnUsageGuard"]["fiveHourPercent"], 65);
        assert_eq!(json["minimaxCnUsageGuard"]["sevenDayPercent"], 75);
        assert_eq!(json["usageGuard"]["enabled"], false);
        assert!(json["opencode"]["accounts"].as_array().unwrap().is_empty());
    }

    #[test]
    fn empty_pool_auto_adopts_only_current_keys_never_removed_by_user() {
        let empty = opencode_vault::OpencodeAccounts::default();
        let sources = vec![
            ("default".to_string(), "oc_s-current-key".to_string()),
            ("other".to_string(), "  ".to_string()),
        ];
        assert!(
            should_auto_adopt_current_keys(&empty, &sources, &[]),
            "空池且当前工作台 Key 从未被移除时应自动纳管"
        );

        let mut accounts = opencode_vault::OpencodeAccounts::default();
        let entry = opencode_vault::OpencodeAccount {
            id: "oc-existing".into(),
            label: "旧账号".into(),
            api_key: "oc_s-old-key".into(),
            added_at: 1,
            control_key: None,
            workspace_id: None,
        };
        accounts.entries.insert(entry.id.clone(), entry);
        assert!(
            !should_auto_adopt_current_keys(&accounts, &sources, &[]),
            "账号池已有账号时保持手动导入提示，不静默追加"
        );

        let owned = vec![state::key_fingerprint("oc_s-current-key").unwrap()];
        assert!(
            !should_auto_adopt_current_keys(&empty, &sources, &owned),
            "用户主动移除过的 Key 不能被自动恢复"
        );
        assert!(
            !should_auto_adopt_current_keys(&empty, &[], &[]),
            "没有当前工作台 Key 时无事可做"
        );
        assert!(
            !should_auto_adopt_current_keys(
                &empty,
                &[("default".to_string(), "   ".to_string())],
                &[]
            ),
            "空白 Key 不是可纳管凭据"
        );
    }

    #[test]
    fn dashboard_history_falls_back_to_last_result_when_empty() {
        let legacy = SwitchState {
            last_result: Some(state::SwitchResult {
                at: 42,
                provider: "minimax_cn".into(),
                instance: Some("dsh:default-dev".into()),
                from: Some("m1".into()),
                to: Some("m2".into()),
                reason: "usage-threshold-switched".into(),
            }),
            ..Default::default()
        };
        let dashboard = dashboard_from_vaults(
            legacy,
            no_chatgpt(),
            Ok(opencode_vault::OpencodeAccounts::default()),
            Ok(opencode_vault::OpencodeAccounts::default()),
            Ok(opencode_vault::OpencodeAccounts::default()),
        );
        let json = serde_json::to_value(dashboard).unwrap();
        assert_eq!(json["history"].as_array().unwrap().len(), 1);
        assert_eq!(json["history"][0]["at"], 42);
        assert_eq!(json["history"][0]["reason"], "usage-threshold-switched");
    }

    fn relay_target(route: &str, model: &str) -> RelayTarget {
        RelayTarget {
            route: route.into(),
            model: model.into(),
            reasoning_effort: None,
        }
    }

    #[test]
    fn set_relay_normalizes_order_targets_and_rejects_invalid_input() {
        let cfg = normalize_relay_config(
            true,
            vec!["minimax_cn".into(), "chatgpt".into()],
            RelayTargets {
                chatgpt: None,
                opencode: Some(RelayTarget {
                    route: "opencode-go".into(),
                    model: "  oc model  ".into(),
                    reasoning_effort: Some("  high  ".into()),
                }),
                minimax_cn: Some(RelayTarget {
                    route: "minimax-cn".into(),
                    model: " mm ".into(),
                    reasoning_effort: Some("   ".into()),
                }),
                opendesign: None,
            },
        )
        .unwrap();
        assert!(cfg.enabled);
        assert_eq!(
            cfg.order,
            vec!["minimaxCn", "chatgpt", "opencode", "opendesign"]
        );
        let opencode = cfg.targets.opencode.unwrap();
        assert_eq!(opencode.model, "oc model");
        assert_eq!(opencode.reasoning_effort.as_deref(), Some("high"));
        let minimax = cfg.targets.minimax_cn.unwrap();
        assert_eq!(minimax.model, "mm");
        assert_eq!(minimax.reasoning_effort, None);

        let filled =
            normalize_relay_config(false, vec!["opencode".into()], RelayTargets::default())
                .unwrap();
        assert_eq!(
            filled.order,
            vec!["opencode", "chatgpt", "minimaxCn", "opendesign"]
        );

        let err = normalize_relay_config(true, vec!["gemini".into()], RelayTargets::default())
            .unwrap_err();
        assert!(err.contains("未知厂商"), "{err}");
        let err = normalize_relay_config(
            true,
            vec!["chatgpt".into(), "chatgpt".into()],
            RelayTargets::default(),
        )
        .unwrap_err();
        assert!(err.contains("重复厂商"), "{err}");
        let err = normalize_relay_config(
            true,
            vec!["minimaxCn".into(), "minimax_cn".into()],
            RelayTargets::default(),
        )
        .unwrap_err();
        assert!(err.contains("重复厂商"), "{err}");

        for (targets, needle) in [
            (
                RelayTargets {
                    chatgpt: Some(relay_target("opencode", "m")),
                    ..Default::default()
                },
                "xlink-openai-chatgpt",
            ),
            (
                RelayTargets {
                    opencode: Some(relay_target("minimax-cn", "m")),
                    ..Default::default()
                },
                "opencode-go",
            ),
            (
                RelayTargets {
                    minimax_cn: Some(relay_target("opencode", "m")),
                    ..Default::default()
                },
                "minimax-cn",
            ),
            (
                RelayTargets {
                    chatgpt: Some(relay_target("xlink-openai-chatgpt", "   ")),
                    ..Default::default()
                },
                "不能为空",
            ),
        ] {
            let err = normalize_relay_config(true, vec![], targets).unwrap_err();
            assert!(err.contains(needle), "{err}");
        }
        let err = normalize_relay_config(
            true,
            vec![],
            RelayTargets {
                opencode: Some(relay_target("opencode", "m")),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.contains("仅支持 opencode-go"), "{err}");
    }

    #[test]
    fn relay_catalog_status_checks_route_model_and_effort() {
        let catalogs = HashMap::from([(
            "opencode-go".to_string(),
            vec![broker::RelayCatalogModel {
                id: "model-a".into(),
                name: "Model A".into(),
                efforts: vec![broker::RelayCatalogEffort {
                    id: "high".into(),
                    name: "High".into(),
                }],
                default_effort: Some("high".into()),
            }],
        )]);
        assert_eq!(relay_catalog_status(None, &catalogs), (true, None));
        let ok = RelayTarget {
            route: "opencode-go".into(),
            model: "model-a".into(),
            reasoning_effort: Some("high".into()),
        };
        assert_eq!(relay_catalog_status(Some(&ok), &catalogs), (true, None));
        let mut missing_route = ok.clone();
        missing_route.route = "missing".into();
        assert_eq!(
            relay_catalog_status(Some(&missing_route), &catalogs),
            (false, Some("catalog-unavailable"))
        );
        let mut missing_model = ok.clone();
        missing_model.model = "missing".into();
        assert_eq!(
            relay_catalog_status(Some(&missing_model), &catalogs),
            (false, Some("model-not-in-catalog"))
        );
        let mut bad_effort = ok.clone();
        bad_effort.reasoning_effort = Some("low".into());
        assert_eq!(
            relay_catalog_status(Some(&bad_effort), &catalogs),
            (false, Some("effort-not-supported"))
        );
        let mut no_effort = ok;
        no_effort.reasoning_effort = None;
        assert_eq!(
            relay_catalog_status(Some(&no_effort), &catalogs),
            (false, Some("effort-required"))
        );
        let plain = RelayTarget {
            route: "opencode-go".into(),
            model: "model-b".into(),
            reasoning_effort: None,
        };
        let mut plain_catalogs = catalogs;
        plain_catalogs
            .get_mut("opencode-go")
            .unwrap()
            .push(broker::RelayCatalogModel {
                id: "model-b".into(),
                name: "Model B".into(),
                efforts: vec![],
                default_effort: None,
            });
        assert_eq!(
            relay_catalog_status(Some(&plain), &plain_catalogs),
            (true, None)
        );
    }

    #[test]
    fn dashboard_relay_reports_catalog_status_without_account_counts() {
        let mut st = SwitchState::default();
        st.relay.enabled = true;
        st.relay.targets.opencode = Some(relay_target(
            "unavailable-route-for-dashboard-test",
            "model-a",
        ));
        st.paused.chatgpt = vec!["sub-2".into()];
        let chatgpt = Ok(flow::AccountsSnapshot {
            active: Some("sub-1".into()),
            accounts: vec![
                flow::AccountView {
                    sub: "sub-1".into(),
                    email: None,
                    reauth_required: false,
                },
                flow::AccountView {
                    sub: "sub-2".into(),
                    email: None,
                    reauth_required: false,
                },
                flow::AccountView {
                    sub: "sub-3".into(),
                    email: None,
                    reauth_required: true,
                },
            ],
        });
        let mut opencode_accounts = opencode_vault::OpencodeAccounts::default();
        for (id, key) in [("oc-1", "sk-valid"), ("oc-2", "   ")] {
            let entry = opencode_vault::OpencodeAccount {
                id: id.into(),
                label: id.into(),
                api_key: key.into(),
                added_at: 1,
                control_key: None,
                workspace_id: None,
            };
            opencode_accounts.entries.insert(entry.id.clone(), entry);
        }
        let dashboard = dashboard_from_vaults(
            st,
            chatgpt,
            Ok(opencode_accounts),
            Err("国内站不可用".into()),
            Ok(opencode_vault::OpencodeAccounts::default()),
        );
        let json = serde_json::to_value(dashboard).unwrap();
        assert_eq!(json["relay"]["enabled"], true);
        assert_eq!(
            json["relay"]["order"],
            serde_json::json!(["chatgpt", "opencode", "minimaxCn", "opendesign"])
        );
        assert_eq!(
            json["relay"]["targets"]["opencode"]["route"],
            "unavailable-route-for-dashboard-test"
        );
        assert!(
            json["relay"]["providers"]["chatgpt"]
                .get("usableAccounts")
                .is_none(),
            "接力面板与账号可用数无关"
        );
        assert!(json["relay"]["providers"]["opencode"]
            .get("usableAccounts")
            .is_none());
        assert_eq!(json["relay"]["providers"]["chatgpt"]["catalogOk"], true);
        assert!(json["relay"]["providers"]["chatgpt"]["catalogReason"].is_null());
        assert_eq!(json["relay"]["providers"]["opencode"]["catalogOk"], false);
        assert_eq!(
            json["relay"]["providers"]["opencode"]["catalogReason"],
            "catalog-unavailable"
        );
        assert!(json["relay"]["catalogs"].is_object());
    }

    #[test]
    fn opendesign_dashboard_and_relay_normalization_include_provider() {
        let mut st = SwitchState {
            enabled: true,
            relay: RelayConfig {
                enabled: true,
                order: vec!["opendesign".into(), "chatgpt".into()],
                targets: RelayTargets {
                    opendesign: Some(relay_target("xlink-opendesign", "gpt-6-luna")),
                    ..Default::default()
                },
            },
            ..Default::default()
        };
        st.opendesign_active = Some("od-1".into());
        st.order.opendesign = vec!["od-1".into()];
        st.opendesign_usage_guard = UsageGuard {
            enabled: true,
            five_hour_percent: 65,
            seven_day_percent: 75,
        };
        let mut accounts = opencode_vault::OpencodeAccounts::default();
        let entry = opencode_vault::OpencodeAccount {
            id: "od-1".into(),
            label: "OD 主号".into(),
            api_key: "sk-od-runtime-1234".into(),
            added_at: 1,
            control_key: Some("vela_ctrl_secret".into()),
            workspace_id: Some("ws-od".into()),
        };
        accounts.entries.insert(entry.id.clone(), entry);
        let dashboard = dashboard_from_vaults(
            st,
            no_chatgpt(),
            Ok(opencode_vault::OpencodeAccounts::default()),
            Ok(opencode_vault::OpencodeAccounts::default()),
            Ok(accounts),
        );
        let json = serde_json::to_value(dashboard).unwrap();
        assert_eq!(json["opendesign"]["accounts"][0]["label"], "OD 主号");
        assert_eq!(json["opendesign"]["accounts"][0]["maskedKey"], "sk-…1234");
        assert_eq!(json["opendesignUsageGuard"]["sevenDayPercent"], 75);
        assert!(json["relay"]["providers"]["opendesign"]
            .get("usableAccounts")
            .is_none());
        assert_eq!(
            json["relay"]["order"],
            serde_json::json!(["opendesign", "chatgpt", "opencode", "minimaxCn"])
        );
        assert_eq!(
            json["relay"]["targets"]["opendesign"]["route"],
            "xlink-opendesign"
        );

        let cfg = normalize_relay_config(
            true,
            vec!["opendesign".into()],
            RelayTargets {
                opendesign: Some(relay_target("xlink-opendesign", "gpt-6-luna")),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(cfg.targets.opendesign.unwrap().model, "gpt-6-luna");
        let err = normalize_relay_config(
            true,
            vec![],
            RelayTargets {
                opendesign: Some(relay_target("opencode", "m")),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.contains("xlink-opendesign"), "{err}");
    }

    #[test]
    fn approved_login_retries_after_fetch_or_store_failure_without_cancelling_pending() {
        let flow = "test-approved-retry-flow";
        opendesign::seed_pending_for_test(flow);
        let err = finish_approved_opendesign_login(
            flow,
            || Err("network timeout".to_string()),
            |_| panic!("fetch 失败不应写库"),
        )
        .unwrap_err();
        assert!(err.contains("读取当前工作区失败"), "{err}");
        assert!(opendesign::is_pending(flow), "网络失败后必须保留待登录态");

        let err = finish_approved_opendesign_login(
            flow,
            || Ok("ws-1".to_string()),
            |workspace| {
                assert_eq!(workspace, "ws-1");
                Err("vault busy".to_string())
            },
        )
        .unwrap_err();
        assert_eq!(err, "vault busy");
        assert!(opendesign::is_pending(flow), "落盘失败后必须保留待登录态");

        let mut stored = String::new();
        finish_approved_opendesign_login(
            flow,
            || Ok("ws-2".to_string()),
            |workspace| {
                stored = workspace.to_string();
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(stored, "ws-2");
        assert!(!opendesign::is_pending(flow), "成功后清掉待登录态");
    }

    #[test]
    fn cancelled_login_is_never_stored_after_approval_or_during_workspace_fetch() {
        let flow = "test-cancel-race-flow";
        opendesign::seed_pending_for_test(flow);
        opendesign::cancel_login(flow);
        let mut stored = false;
        let err = finish_approved_opendesign_login(
            flow,
            || panic!("已取消不应再请求工作区"),
            |_| {
                stored = true;
                Ok(())
            },
        )
        .unwrap_err();
        assert!(err.contains("已取消") || err.contains("过期"), "{err}");
        assert!(!stored, "已取消后不得写账号");

        opendesign::seed_pending_for_test(flow);
        let err = finish_approved_opendesign_login(
            flow,
            || {
                opendesign::cancel_login(flow);
                Ok("ws-race".to_string())
            },
            |_| {
                stored = true;
                Ok(())
            },
        )
        .unwrap_err();
        assert!(err.contains("已取消") || err.contains("过期"), "{err}");
        assert!(!stored, "读取工作区期间被取消后不得写账号");
        assert!(!opendesign::is_pending(flow));
    }
}
