//! 多账号 API Key 池（OpenCode / MiniMax 国内站）的逐账号额度查询。
//!
//! 仅在对应账号池存在 >= 2 个账号时启用：当前活跃账号若与主凭据指纹一致，
//! 直接复用主查询结果（零额外 HTTP 请求）；其余账号复用 `refresh_provider_entry`
//! 的 TTL 缓存与 keep-last-good 策略，结果单独存入 `doc.account_quotas`。
//! 明文 API Key 绝不进入缓存、日志或序列化视图。

use std::collections::HashSet;
use std::path::Path;

use serde::Serialize;

use super::credentials::{CredentialSource, ResolvedCredential};
use super::subscription::{
    self, FetchOutcome, ProviderCacheEntry, SubscriptionCacheDoc, TierView, PROVIDER_MINIMAX_CN,
    PROVIDER_OPENCODE, PROVIDER_OPENDESIGN,
};
use crate::account_switch::broker::{provider_lock, Provider};
use crate::account_switch::opencode_vault::{
    self, OpencodeAccount, OpencodeAccounts, MINIMAX_CN_VAULT, OPENCODE_VAULT, OPENDESIGN_VAULT,
};
use crate::account_switch::state;
use crate::openai::vault;
use crate::shell::{paths, settings};

#[derive(Serialize, Debug, Clone)]
pub struct AccountQuotaView {
    pub id: String,
    pub label: String,
    pub active: bool,
    pub queried_at_ms: Option<u64>,
    pub error: Option<String>,
    pub fetch_error: Option<String>,
    pub tiers: Vec<TierView>,
}

fn pool_spec(provider_id: &str) -> Option<(Provider, opencode_vault::VaultKind)> {
    match provider_id {
        PROVIDER_OPENCODE => Some((Provider::Opencode, OPENCODE_VAULT)),
        PROVIDER_MINIMAX_CN => Some((Provider::MinimaxCn, MINIMAX_CN_VAULT)),
        PROVIDER_OPENDESIGN => Some((Provider::Opendesign, OPENDESIGN_VAULT)),
        _ => None,
    }
}

fn cache_prefix(provider_id: &str) -> String {
    format!("{provider_id}::")
}

fn prune_prefix(doc: &mut SubscriptionCacheDoc, prefix: &str, keep: &HashSet<String>) -> bool {
    let before = doc.account_quotas.len();
    doc.account_quotas
        .retain(|key, _| !key.starts_with(prefix) || keep.contains(key));
    doc.account_quotas.len() != before
}

/// 解析多账号池中每个账号的额度（`>= 2` 个账号才返回列表；否则清理旧缓存并返回空）。
pub(super) fn resolve_pool_quotas(
    provider_id: &str,
    dsh_home: &Path,
    doc: &mut SubscriptionCacheDoc,
    primary_entry: Option<&ProviderCacheEntry>,
    force: bool,
    now_ms: u64,
) -> Result<(Vec<AccountQuotaView>, bool), (&'static str, String)> {
    let Some((switch_provider, vault_kind)) = pool_spec(provider_id) else {
        return Ok((Vec::new(), false));
    };
    let mode = settings::current_mode().as_str().to_string();
    let xlink_home = paths::xlink_home();
    resolve_pool_quotas_with(
        provider_id,
        switch_provider,
        dsh_home,
        doc,
        primary_entry,
        force,
        now_ms,
        || {
            opencode_vault::load_accounts_with_kind(
                vault_kind,
                &opencode_vault::vault_file_for(vault_kind),
                &mode,
                &xlink_home,
                vault::keyring_get,
            )
        },
    )
}

/// `load` 可注入，便于离线测试。读账号库失败（钥匙串锁着 / 拒绝授权）≠ 没有账号：
/// 保留逐账号缓存，不写盘。
#[allow(clippy::too_many_arguments)]
fn resolve_pool_quotas_with(
    provider_id: &str,
    switch_provider: Provider,
    dsh_home: &Path,
    doc: &mut SubscriptionCacheDoc,
    primary_entry: Option<&ProviderCacheEntry>,
    force: bool,
    now_ms: u64,
    load: impl FnOnce() -> Result<OpencodeAccounts, String>,
) -> Result<(Vec<AccountQuotaView>, bool), (&'static str, String)> {
    // 与增删账号和切换共用 provider → state 锁序。读钥匙串时不占 state，
    // 解析实例、查询额度和写缓存时两把锁均已释放。
    let (accounts, st) = {
        let _provider = provider_lock(switch_provider)
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let accounts = load().map_err(|err| ("账号库读取失败，请检查系统凭据库后刷新", err))?;
        let prefix = cache_prefix(provider_id);
        if accounts.entries.is_empty()
            && !doc
                .account_quotas
                .keys()
                .any(|key| key.starts_with(&prefix))
        {
            return Ok((Vec::new(), false));
        }
        let _state = state::state_lock()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let st = state::load_state(&state::state_file()).map_err(|err| {
            (
                "账号切换状态文件损坏或无法读取，请检查文件和访问权限后刷新",
                err,
            )
        })?;
        (accounts, st)
    };
    let ids: Vec<String> = accounts.entries.keys().cloned().collect();
    let ordered: Vec<OpencodeAccount> = state::effective_order(st.order_for(switch_provider), &ids)
        .into_iter()
        .filter_map(|id| accounts.entries.get(&id).cloned())
        .collect();
    let active_id = st.active_for(switch_provider).map(str::to_string);

    Ok(refresh_pool_quotas_with(
        provider_id,
        &ordered,
        active_id.as_deref(),
        doc,
        primary_entry,
        force,
        now_ms,
        |id, key| subscription::fetch_provider(id, key, dsh_home, None),
    ))
}

#[allow(clippy::too_many_arguments)]
fn refresh_pool_quotas_with(
    provider_id: &str,
    ordered_accounts: &[OpencodeAccount],
    configured_active_id: Option<&str>,
    doc: &mut SubscriptionCacheDoc,
    primary_entry: Option<&ProviderCacheEntry>,
    force: bool,
    now_ms: u64,
    fetch: impl Fn(&str, &str) -> FetchOutcome + Sync,
) -> (Vec<AccountQuotaView>, bool) {
    let prefix = cache_prefix(provider_id);
    if ordered_accounts.len() < 2 {
        let dirty = prune_prefix(doc, &prefix, &HashSet::new());
        return (Vec::new(), dirty);
    }

    // OpenDesign 的额度凭据是 Control Key + workspace；其余池仍用 API Key。
    let switch_provider = pool_spec(provider_id).map(|(provider, _)| provider);
    let quota_key = |acct: &OpencodeAccount| -> String {
        switch_provider
            .and_then(|provider| acct.quota_key(provider))
            .unwrap_or_default()
    };
    let resolved_active_id = configured_active_id
        .filter(|id| ordered_accounts.iter().any(|acct| acct.id == *id))
        .map(str::to_string)
        .or_else(|| {
            let primary_fp = primary_entry?.credential_fingerprint.as_str();
            ordered_accounts
                .iter()
                .find(|acct| subscription::credential_fingerprint(&quota_key(acct)) == primary_fp)
                .map(|acct| acct.id.clone())
        });

    let reuses_primary = |acct: &OpencodeAccount| {
        resolved_active_id.as_deref() == Some(acct.id.as_str())
            && primary_entry.is_some_and(|entry| {
                entry.credential_fingerprint
                    == subscription::credential_fingerprint(&quota_key(acct))
            })
    };
    let pool_credential = |acct: &OpencodeAccount| {
        let key = quota_key(acct);
        ResolvedCredential {
            reference: format!("account-pool:{provider_id}:{}", acct.id),
            value: (!key.is_empty()).then_some(key),
            source: CredentialSource::CredentialsYaml,
            cache_binding: None,
        }
    };

    // 非活跃账号的查询并发发出：断网 / 代理黑洞时最坏耗时从 30s×N 降到 30s。
    // 线程只拿自己的缓存副本，缓存文档仍只在主线程改。
    let fetch = &fetch;
    let mut fetched = std::thread::scope(|scope| {
        let handles: Vec<_> = ordered_accounts
            .iter()
            .filter(|acct| !reuses_primary(acct))
            .map(|acct| {
                let cached = doc
                    .account_quotas
                    .get(&format!("{prefix}{}", acct.id))
                    .cloned();
                let cred = pool_credential(acct);
                scope.spawn(move || {
                    subscription::refresh_provider_entry(
                        provider_id,
                        Some(cred),
                        cached,
                        force,
                        now_ms,
                        |id, key| fetch(id, key),
                    )
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().ok())
            .collect::<Vec<_>>()
    })
    .into_iter();

    let mut dirty = false;
    let mut keep_keys = HashSet::with_capacity(ordered_accounts.len());
    let mut views = Vec::with_capacity(ordered_accounts.len());

    for acct in ordered_accounts {
        let cache_key = format!("{prefix}{}", acct.id);
        keep_keys.insert(cache_key.clone());
        let is_active = resolved_active_id.as_deref() == Some(acct.id.as_str());

        let (entry, fetch_error) = if reuses_primary(acct) {
            let primary = primary_entry.expect("checked above").clone();
            if doc.account_quotas.get(&cache_key) != Some(&primary) {
                doc.account_quotas
                    .insert(cache_key.clone(), primary.clone());
                dirty = true;
            }
            (Some(primary), None)
        } else {
            let (next_entry, ferr, entry_dirty) = match fetched.next().flatten() {
                Some(result) => result,
                // 查询线程 panic：按瞬时失败处理，保留上次好数据。
                None => (
                    doc.account_quotas.get(&cache_key).cloned(),
                    Some("额度查询线程异常".to_string()),
                    false,
                ),
            };
            if entry_dirty {
                dirty = true;
                match next_entry.clone() {
                    Some(val) => {
                        doc.account_quotas.insert(cache_key.clone(), val);
                    }
                    None => {
                        doc.account_quotas.remove(&cache_key);
                    }
                }
            }
            let cached_err = || next_entry.as_ref().and_then(|e| e.error.clone());
            let failure = ferr
                .clone()
                .or_else(|| entry_dirty.then(cached_err).flatten());
            if let Some(message) = failure {
                subscription::log_subscription_line(format!(
                    "subscription 多账号查询 provider={provider_id} account={} 失败：{message}{}",
                    acct.id,
                    pool_credential(acct).log_hint()
                ));
            }
            (next_entry, ferr)
        };

        let (queried_at_ms, error, tiers) = match entry {
            Some(e) => (
                (e.queried_at_ms > 0).then_some(e.queried_at_ms),
                e.error,
                e.tiers
                    .into_iter()
                    .map(|tier| TierView {
                        name: tier.name,
                        remaining_percent: tier.remaining_percent,
                        resets_at_ms: tier.resets_at_ms,
                        unlimited: tier.unlimited,
                    })
                    .collect(),
            ),
            None => (None, None, Vec::new()),
        };

        views.push(AccountQuotaView {
            id: acct.id.clone(),
            label: acct.label.clone(),
            active: is_active,
            queried_at_ms,
            error,
            fetch_error,
            tiers,
        });
    }

    dirty |= prune_prefix(doc, &prefix, &keep_keys);
    (views, dirty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::subscription::{CacheTier, ProviderData, CREDENTIAL_VALID};

    fn acct(id: &str, label: &str, key: &str) -> OpencodeAccount {
        OpencodeAccount {
            id: id.to_string(),
            label: label.to_string(),
            api_key: key.to_string(),
            added_at: 1,
            control_key: None,
            workspace_id: None,
        }
    }

    fn plan_entry(key: &str, pct: f64, at_ms: u64) -> ProviderCacheEntry {
        ProviderCacheEntry {
            kind: "plan".to_string(),
            credential_fingerprint: subscription::credential_fingerprint(key),
            credential_status: CREDENTIAL_VALID.to_string(),
            queried_at_ms: at_ms,
            tiers: vec![CacheTier {
                name: "5h".to_string(),
                remaining_percent: pct,
                resets_at_ms: Some(at_ms + 3_600_000),
                unlimited: false,
            }],
            ..ProviderCacheEntry::default()
        }
    }

    #[test]
    fn fewer_than_two_accounts_returns_empty_and_prunes_stale_entries() {
        let mut doc = SubscriptionCacheDoc::default();
        doc.account_quotas
            .insert("minimax_cn::old".into(), plan_entry("sk-old", 50.0, 1000));
        doc.account_quotas.insert(
            "opencode_go::keep".into(),
            plan_entry("sk-keep", 80.0, 1000),
        );
        let (views, dirty) = refresh_pool_quotas_with(
            PROVIDER_MINIMAX_CN,
            &[acct("mm-1", "m1", "sk-one")],
            Some("mm-1"),
            &mut doc,
            None,
            false,
            2000,
            |_, _| panic!("must not fetch"),
        );
        assert!(views.is_empty());
        assert!(dirty);
        assert!(!doc.account_quotas.contains_key("minimax_cn::old"));
        assert!(doc.account_quotas.contains_key("opencode_go::keep"));
    }

    #[test]
    fn reuses_primary_for_active_account_and_fetches_other_accounts() {
        let mut doc = SubscriptionCacheDoc::default();
        let primary = plan_entry("sk-secret-m1", 67.0, 100_000);
        let accounts = vec![
            acct("mm-1", "m1", "sk-secret-m1"),
            acct("mm-2", "m2", "sk-secret-m2"),
        ];
        let fetched_keys = std::sync::Mutex::new(Vec::new());
        let (views, dirty) = refresh_pool_quotas_with(
            PROVIDER_MINIMAX_CN,
            &accounts,
            Some("mm-1"),
            &mut doc,
            Some(&primary),
            false,
            100_000,
            |_, key| {
                fetched_keys.lock().unwrap().push(key.to_string());
                FetchOutcome::Success(ProviderData::Plan {
                    tiers: vec![CacheTier {
                        name: "5h".to_string(),
                        remaining_percent: 42.0,
                        resets_at_ms: Some(103_600_000),
                        unlimited: false,
                    }],
                })
            },
        );
        assert!(dirty);
        assert_eq!(*fetched_keys.lock().unwrap(), vec!["sk-secret-m2"]);
        assert_eq!(views.len(), 2);
        assert_eq!(views[0].label, "m1");
        assert!(views[0].active);
        assert_eq!(views[0].tiers[0].remaining_percent, 67.0);
        assert_eq!(views[1].label, "m2");
        assert!(!views[1].active);
        assert_eq!(views[1].tiers[0].remaining_percent, 42.0);
        let serialized = serde_json::to_string(&views).unwrap();
        assert!(!serialized.contains("sk-secret-m1"));
        assert!(!serialized.contains("sk-secret-m2"));
    }

    #[test]
    fn respects_ttl_cache_and_keeps_last_good_on_transient_failure() {
        let dir = crate::shell::paths::test_helpers::temp_dir("quota-logs");
        let _home = crate::tests::scoped_xlink_home(&dir);
        let mut doc = SubscriptionCacheDoc::default();
        doc.account_quotas.insert(
            "opencode_go::oc-2".into(),
            plan_entry("sk-oc-2", 88.0, 100_000),
        );
        let accounts = vec![
            acct("oc-1", "主号", "sk-oc-1"),
            acct("oc-2", "备用", "sk-oc-2"),
        ];
        let primary = plan_entry("sk-oc-1", 55.0, 100_000);
        // Within TTL: zero fetches.
        let (views, _) = refresh_pool_quotas_with(
            PROVIDER_OPENCODE,
            &accounts,
            Some("oc-1"),
            &mut doc,
            Some(&primary),
            false,
            120_000,
            |_, _| panic!("TTL hit must not fetch"),
        );
        assert_eq!(views[1].tiers[0].remaining_percent, 88.0);
        // Force + transient failure: keeps last-good 88% and surfaces fetch_error.
        let (views, _) = refresh_pool_quotas_with(
            PROVIDER_OPENCODE,
            &accounts,
            Some("oc-1"),
            &mut doc,
            Some(&primary),
            true,
            120_000,
            |_, _| FetchOutcome::Transient("网络超时".into()),
        );
        assert_eq!(views[1].tiers[0].remaining_percent, 88.0);
        assert_eq!(views[1].fetch_error.as_deref(), Some("网络超时"));
    }

    #[test]
    fn falls_back_to_primary_fingerprint_when_state_has_no_active_account() {
        let mut doc = SubscriptionCacheDoc::default();
        doc.account_quotas.insert(
            "minimax_cn::mm-2".into(),
            plan_entry("sk-secret-m2", 42.0, 100_000),
        );
        let primary = plan_entry("sk-secret-m1", 67.0, 100_000);
        let accounts = vec![
            acct("mm-1", "m1", "sk-secret-m1"),
            acct("mm-2", "m2", "sk-secret-m2"),
        ];
        let (views, _) = refresh_pool_quotas_with(
            PROVIDER_MINIMAX_CN,
            &accounts,
            None,
            &mut doc,
            Some(&primary),
            false,
            100_000,
            |_, _| panic!("指纹匹配的账号复用主结果，TTL 内的账号不该发请求"),
        );
        assert!(views[0].active);
        assert_eq!(views[0].tiers[0].remaining_percent, 67.0);
        assert!(!views[1].active);
        assert_eq!(views[1].tiers[0].remaining_percent, 42.0);
    }

    fn test_pool() -> OpencodeAccounts {
        let mut pool = OpencodeAccounts::default();
        for id in ["a", "b"] {
            pool.entries.insert(id.to_string(), acct(id, id, id));
        }
        pool
    }

    #[test]
    fn concurrent_switch_cannot_split_pool_snapshot() {
        let dir = crate::shell::paths::test_helpers::temp_dir("quota-snapshot");
        let _home = crate::tests::scoped_xlink_home(&dir);
        let mut st = state::SwitchState {
            opencode_active: Some("b".into()),
            ..Default::default()
        };
        st.order.opencode = vec!["b".into(), "a".into()];
        let path = state::state_file();
        state::save_state(&path, &st).unwrap();
        let mut doc = SubscriptionCacheDoc::default();
        for id in ["a", "b"] {
            doc.account_quotas.insert(
                format!("{PROVIDER_OPENCODE}::{id}"),
                plan_entry(id, 40.0, 1000),
            );
        }
        let (views, _) = resolve_pool_quotas_with(
            PROVIDER_OPENCODE,
            Provider::Opencode,
            Path::new(""),
            &mut doc,
            None,
            false,
            1001,
            || {
                let accounts = test_pool();
                // 精确停在账号库读取与状态读取之间，模拟同一提供商删除 b 并改选 a。
                std::thread::scope(|scope| {
                    scope
                        .spawn(|| {
                            if let Ok(_writer) = provider_lock(Provider::Opencode).try_lock() {
                                let _state = state::state_lock().lock().unwrap();
                                st.opencode_active = Some("a".into());
                                st.order.opencode = vec!["a".into()];
                                state::save_state(&path, &st).unwrap();
                            }
                        })
                        .join()
                        .unwrap();
                });
                Ok(accounts)
            },
        )
        .unwrap();
        assert_eq!(views[0].id, "b");
        assert!(views[0].active);
        assert_eq!(views[1].id, "a");
        assert!(!views[1].active);
    }

    #[test]
    fn broken_state_does_not_prune_cached_accounts() {
        let dir = crate::shell::paths::test_helpers::temp_dir("quota-invalid");
        let _home = crate::tests::scoped_xlink_home(&dir);
        let path = state::state_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{broken").unwrap();
        let mut doc = SubscriptionCacheDoc::default();
        doc.account_quotas.insert(
            format!("{PROVIDER_MINIMAX_CN}::old"),
            plan_entry("old", 50.0, 1000),
        );
        let before = doc.account_quotas.clone();
        let query = |doc: &mut SubscriptionCacheDoc| {
            resolve_pool_quotas_with(
                PROVIDER_MINIMAX_CN,
                Provider::MinimaxCn,
                Path::new(""),
                doc,
                None,
                false,
                1001,
                || Ok(OpencodeAccounts::default()),
            )
        };
        let (msg, detail) = query(&mut doc).unwrap_err();
        assert!(msg.contains("账号切换状态"));
        assert!(detail.contains("state.json"));
        assert_eq!(doc.account_quotas, before);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{broken");
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        let (msg, detail) = query(&mut doc).unwrap_err();
        assert!(msg.contains("无法读取"));
        assert!(detail.contains("state.json"));
        assert_eq!(doc.account_quotas, before);
        std::fs::remove_dir(&path).unwrap();
        assert!(
            query(&mut doc).unwrap().1,
            "缺失按首次使用处理，正常清理空池缓存"
        );
        assert!(!path.exists());
        for id in ["a", "b"] {
            doc.account_quotas.insert(
                format!("{PROVIDER_MINIMAX_CN}::{id}"),
                plan_entry(id, 40.0, 1000),
            );
        }
        let mut st = state::SwitchState::default();
        st.set_active_for(Provider::MinimaxCn, Some("b".into()));
        state::save_state(&path, &st).unwrap();
        let (views, _) = resolve_pool_quotas_with(
            PROVIDER_MINIMAX_CN,
            Provider::MinimaxCn,
            Path::new(""),
            &mut doc,
            None,
            false,
            1001,
            || Ok(test_pool()),
        )
        .unwrap();
        assert_eq!(views.iter().find(|v| v.active).unwrap().id, "b");
    }

    #[test]
    fn vault_read_failure_keeps_cached_account_quotas() {
        let mut doc = SubscriptionCacheDoc::default();
        doc.account_quotas.insert(
            "minimax_cn::mm-1".into(),
            plan_entry("sk-secret-m1", 67.0, 100_000),
        );
        let (error, detail) = resolve_pool_quotas_with(
            PROVIDER_MINIMAX_CN,
            Provider::MinimaxCn,
            Path::new(""),
            &mut doc,
            None,
            false,
            200_000,
            || Err("钥匙串不可用".to_string()),
        )
        .unwrap_err();
        assert!(error.contains("账号库读取失败"));
        assert_eq!(detail, "钥匙串不可用");
        assert_eq!(doc.account_quotas.len(), 1);
    }

    #[test]
    fn fetches_non_active_accounts_concurrently() {
        let dir = crate::shell::paths::test_helpers::temp_dir("quota-logs");
        let _home = crate::tests::scoped_xlink_home(&dir);
        use std::sync::{Condvar, Mutex};
        use std::time::Duration;
        let mut doc = SubscriptionCacheDoc::default();
        let primary = plan_entry("sk-secret-m1", 67.0, 100_000);
        let accounts = vec![
            acct("mm-1", "m1", "sk-secret-m1"),
            acct("mm-2", "m2", "sk-secret-m2"),
            acct("mm-3", "m3", "sk-secret-m3"),
        ];
        // （已进入查询数，同时在途峰值）
        let in_flight = Mutex::new((0usize, 0usize));
        let changed = Condvar::new();
        let (views, _) = refresh_pool_quotas_with(
            PROVIDER_MINIMAX_CN,
            &accounts,
            Some("mm-1"),
            &mut doc,
            Some(&primary),
            false,
            100_000,
            |_, _| {
                let mut guard = in_flight.lock().unwrap();
                guard.0 += 1;
                guard.1 = guard.1.max(guard.0);
                changed.notify_all();
                // 等两个查询都进来再返回；串行实现会在这里超时，峰值停在 1。
                let (mut guard, _) = changed
                    .wait_timeout_while(guard, Duration::from_secs(2), |(started, _)| *started < 2)
                    .unwrap();
                guard.0 -= 1;
                drop(guard);
                FetchOutcome::Transient("网络超时".into())
            },
        );
        assert_eq!(views.len(), 3);
        assert_eq!(in_flight.lock().unwrap().1, 2);
    }
}
