//! OpenDesign 套餐额度：控制面 `amr-api.open-design.ai` 的 5h / 7d 窗口、钱包余额与档位。
//!
//! 与其余 provider 的关键区别：额度查询凭据是 Control Key（`vela_ctrl_…`）+ workspace，
//! 不是模型设置里的推理 Key（`sk-amr-…` 只能调 `amr-link`，查额度会 401）。Control Key
//! 由壳侧账号 vault 加密持有（vela 设备码登录存入），绝不进入 DSH 模型凭据层。
//!
//! 只访问三个固定的官方 HTTPS GET 端点（不发送 Cookie、不跟随重定向）：
//! `workspaces/current`、`billing/preflight`、`wallet/balance`。

use std::time::Duration;

use super::credentials::{CredentialSource, ResolvedCredential};
use super::subscription::{
    self, CacheBalance, CacheTier, FetchOutcome, ProviderData, PROVIDER_OPENDESIGN,
};
use crate::pkg::net_proxy::{is_ureq_transport_error, routes_for_url, Route};

pub(crate) const API_BASE: &str = "https://amr-api.open-design.ai";
const WORKSPACES_CURRENT_PATH: &str = "/api/v1/workspaces/current";
const PREFLIGHT_PATH: &str = "/api/v1/workspaces/{workspace}/billing/preflight";
const WALLET_PATH: &str = "/api/v1/workspaces/{workspace}/wallet/balance";

/// 设备码登录成功响应里的 Control Key 前缀；运行时 Key 不在这里校验（只做非空与空白检查）。
pub(crate) const CONTROL_KEY_PREFIX: &str = "vela_ctrl_";
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_HTTP_BODY_BYTES: u64 = 1024 * 1024;
const USER_AGENT: &str = concat!("dsh-xlink/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, PartialEq)]
struct Preflight {
    plan_name: Option<String>,
    eligible: bool,
    tiers: Vec<CacheTier>,
    balance_usd: Option<String>,
    member_id: Option<String>,
}

fn valid_workspace_id(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphanumeric()
        && value.len() <= 128
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn split_quota_key(key: &str) -> Option<(&str, &str)> {
    let (control, workspace) = key.split_once('\n')?;
    let control = control.trim();
    let workspace = workspace.trim();
    (!control.is_empty() && valid_workspace_id(workspace)).then_some((control, workspace))
}

fn nonempty(value: Option<&serde_json::Value>) -> Option<String> {
    value
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn amount_string(value: Option<&serde_json::Value>) -> Option<String> {
    match value? {
        serde_json::Value::String(text) => {
            let text = text.trim();
            is_amount(text).then(|| text.to_string())
        }
        serde_json::Value::Number(number) => {
            let text = number.to_string();
            is_amount(&text).then_some(text)
        }
        _ => None,
    }
}

fn is_amount(text: &str) -> bool {
    let body = text.strip_prefix('-').unwrap_or(text);
    let (whole, fraction) = match body.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (body, None),
    };
    let whole_ok =
        !whole.is_empty() && whole.len() <= 12 && whole.chars().all(|c| c.is_ascii_digit());
    let fraction_ok = fraction.is_none_or(|fraction| {
        !fraction.is_empty() && fraction.len() <= 12 && fraction.chars().all(|c| c.is_ascii_digit())
    });
    whole_ok && fraction_ok
}

fn parse_credit(value: Option<&serde_json::Value>) -> Option<u128> {
    let text = value?.as_str()?.trim();
    if text.is_empty() || !text.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn display_plan_name(tier: &str) -> String {
    match tier.trim().to_ascii_lowercase().as_str() {
        "go" => "Go".to_string(),
        "go_plus" | "goplus" => "Go Plus".to_string(),
        "go_pro" | "gopro" => "Go Pro".to_string(),
        "go_max" | "gomax" => "Go Max".to_string(),
        "go_ultra" | "goultra" => "Go Ultra".to_string(),
        "free" => "Free".to_string(),
        other => other
            .split(['_', '-', ' '])
            .filter(|word| !word.is_empty())
            .map(|word| {
                let mut chars = word.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// 解析 preflight 响应为窗口 + 钱包兜底 + 成员身份。逐字段防御式：读不出的窗口跳过，
/// 绝不把缺失/无效读数补成 0% 或 100%。
fn parse_preflight(body: &str, workspace_id: &str) -> Result<Preflight, String> {
    let value: serde_json::Value = serde_json::from_str(body).map_err(|_| {
        format!(
            "接口返回了无法解析的数据（非 JSON）。{}",
            subscription::UNRECOGNIZED_STRUCTURE
        )
    })?;
    let root = value
        .as_object()
        .ok_or_else(|| subscription::UNRECOGNIZED_STRUCTURE.to_string())?;
    if let Some(workspace) = root.get("workspaceId").filter(|value| !value.is_null()) {
        if workspace.as_str() != Some(workspace_id) {
            return Err("OpenDesign 返回了其他工作区的套餐数据，已拒绝展示".to_string());
        }
    }
    let outer_member = nonempty(root.get("workspaceMemberId"));
    let plan = root
        .get("codingPlan")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| subscription::UNRECOGNIZED_STRUCTURE.to_string())?;
    if let Some(workspace) = plan.get("workspaceId").filter(|value| !value.is_null()) {
        if workspace.as_str() != Some(workspace_id) {
            return Err("OpenDesign 返回了其他工作区的套餐数据，已拒绝展示".to_string());
        }
    }
    let inner_member = nonempty(plan.get("workspaceMemberId"));
    let member_id = match (outer_member, inner_member) {
        (Some(outer), Some(inner)) if outer != inner => {
            return Err("OpenDesign 返回的账号身份不一致，已拒绝展示".to_string())
        }
        (Some(outer), _) => Some(outer),
        (None, inner) => inner,
    };
    let eligible = plan
        .get("eligible")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let tier = plan.get("tier").and_then(serde_json::Value::as_str);
    let plan_name = if eligible {
        tier.map(display_plan_name)
    } else {
        None
    };
    let mut tiers = Vec::new();
    if eligible {
        let windows = match plan.get("windows") {
            None => &[][..],
            Some(serde_json::Value::Array(items)) => items.as_slice(),
            Some(_) => return Err(subscription::UNRECOGNIZED_STRUCTURE.to_string()),
        };
        for window in windows {
            if let Some((duration, tier)) = parse_window(window) {
                tiers.push((duration, tier));
            }
        }
        tiers.sort_by_key(|(duration, _)| *duration);
    }
    let tiers = tiers.into_iter().map(|(_, tier)| tier).collect();
    Ok(Preflight {
        plan_name,
        eligible,
        tiers,
        balance_usd: amount_string(root.get("balanceUsd")),
        member_id,
    })
}

fn parse_window(value: &serde_json::Value) -> Option<(u64, CacheTier)> {
    let object = value.as_object()?;
    let duration = object
        .get("durationSeconds")
        .and_then(serde_json::Value::as_u64)?;
    let name = match duration {
        18_000 => "5h",
        604_800 => "weekly",
        _ => return None,
    };
    let used = parse_credit(object.get("usedCredits"))?;
    let limit = parse_credit(object.get("limitCredits"))?;
    if limit == 0 {
        return None;
    }
    let remaining = match object.get("remainingCredits") {
        Some(value) => parse_credit(Some(value))?,
        None => limit.saturating_sub(used),
    };
    if remaining > limit || remaining != limit.saturating_sub(used) {
        return None;
    }
    let resets_at_ms = match object.get("resetsAt") {
        None | Some(serde_json::Value::Null) => None,
        Some(value) if value.is_string() || value.is_number() => {
            subscription::parse_epoch_ms(value)
        }
        Some(_) => return None,
    };
    Some((
        duration,
        CacheTier {
            name: name.to_string(),
            remaining_percent: subscription::clamp_percent(remaining as f64 * 100.0 / limit as f64),
            resets_at_ms,
            unlimited: false,
        },
    ))
}

fn parse_wallet(
    body: &str,
    workspace_id: &str,
    expected_member: Option<&str>,
) -> Result<CacheBalance, String> {
    let value: serde_json::Value = serde_json::from_str(body).map_err(|_| {
        format!(
            "接口返回了无法解析的数据（非 JSON）。{}",
            subscription::UNRECOGNIZED_STRUCTURE
        )
    })?;
    let root = value
        .as_object()
        .ok_or_else(|| subscription::UNRECOGNIZED_STRUCTURE.to_string())?;
    if root.get("workspaceId").and_then(serde_json::Value::as_str) != Some(workspace_id) {
        return Err("OpenDesign 钱包返回了其他工作区的数据，已拒绝展示".to_string());
    }
    if root
        .get("billingScopeVersion")
        .and_then(serde_json::Value::as_u64)
        != Some(2)
    {
        return Err(subscription::UNRECOGNIZED_STRUCTURE.to_string());
    }
    let member = nonempty(root.get("workspaceMemberId"))
        .ok_or_else(|| subscription::UNRECOGNIZED_STRUCTURE.to_string())?;
    if expected_member.is_some_and(|expected| expected != member) {
        return Err("OpenDesign 返回的账号身份不一致，已拒绝展示".to_string());
    }
    let total = amount_string(root.get("balanceUsd"))
        .ok_or_else(|| subscription::UNRECOGNIZED_STRUCTURE.to_string())?;
    Ok(CacheBalance {
        currency: "USD".to_string(),
        total,
        granted: None,
        topped_up: None,
    })
}

/// 固定官方 HTTPS GET：Bearer Control Key，不发 Cookie、不跟随重定向（max_redirects=0）。
/// 只允许调用本模块内的固定路径常量；Control Key 仅在这个请求头里出现。
fn get_workspace_json(
    path: &str,
    control_key: &str,
    workspace_id: &str,
) -> Result<String, FetchOutcome> {
    let url = format!("{API_BASE}{path}");
    let routes = routes_for_url(&crate::pkg::net_proxy::routes(), &url);
    let auth = format!("Bearer {control_key}");
    let mut transport_note = String::new();
    for route in &routes {
        let proxy = match route {
            Route::Direct => None,
            Route::Proxy { url, .. } => Some(ureq::Proxy::new(url.as_str()).map_err(|error| {
                FetchOutcome::Transient(format!("系统代理地址不合法：{error}"))
            })?),
        };
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(HTTP_TIMEOUT))
            .http_status_as_error(false)
            .max_redirects(0)
            .proxy(proxy)
            .build()
            .new_agent();
        let mut request = agent
            .get(&url)
            .header("Authorization", auth.as_str())
            .header("Accept", "application/json")
            .header("User-Agent", USER_AGENT);
        if !workspace_id.is_empty() {
            request = request.header("x-vela-workspace-id", workspace_id);
        }
        match request.call() {
            Ok(mut response) => {
                let status = response.status().as_u16();
                if matches!(status, 401 | 403) {
                    return Err(FetchOutcome::Deterministic(
                        format!(
                            "OpenDesign 凭据无效或无权限（HTTP {status}）。请在「用量分析 → AI 账号」重新连接 OpenDesign，或更新 Control Key"
                        ),
                        true,
                    ));
                }
                if (300..400).contains(&status) {
                    return Err(FetchOutcome::Deterministic(
                        "OpenDesign 接口返回了重定向，已拒绝跟随".to_string(),
                        false,
                    ));
                }
                if !(200..300).contains(&status) {
                    return Err(FetchOutcome::Transient(format!(
                        "服务返回 HTTP {status}。已保留上次结果，稍后可重试"
                    )));
                }
                let text = response
                    .body_mut()
                    .with_config()
                    .limit(MAX_HTTP_BODY_BYTES)
                    .read_to_string()
                    .map_err(|error| {
                        FetchOutcome::Transient(format!(
                            "读取 OpenDesign 响应失败（{error}）。已保留上次结果，可点击刷新重试"
                        ))
                    })?;
                return Ok(text);
            }
            Err(error) if is_ureq_transport_error(&error) => {
                transport_note = error.to_string();
            }
            Err(error) => {
                return Err(FetchOutcome::Transient(format!(
                    "查询失败（{error}）。已保留上次结果，可点击刷新重试"
                )));
            }
        }
    }
    Err(FetchOutcome::Transient(format!(
        "查询失败（网络不可达或超时：{transport_note}）。已保留上次结果，可点击刷新重试"
    )))
}

fn prepare_request(key: &str) -> Result<(&str, &str), FetchOutcome> {
    split_quota_key(key).ok_or_else(|| {
        FetchOutcome::Deterministic(
            "OpenDesign 账号凭据不完整，请在「用量分析 → AI 账号」重新连接 OpenDesign".to_string(),
            false,
        )
    })
}

fn fetch_preflight(control_key: &str, workspace_id: &str) -> Result<Preflight, FetchOutcome> {
    let body = get_workspace_json(
        &PREFLIGHT_PATH.replace("{workspace}", workspace_id),
        control_key,
        workspace_id,
    )?;
    parse_preflight(&body, workspace_id).map_err(|message| {
        subscription::log_unrecognized_structure(PROVIDER_OPENDESIGN, &body);
        FetchOutcome::Deterministic(message, false)
    })
}

/// 套餐卡完整数据：preflight 的窗口与档位 + 钱包余额（钱包失败时用 preflight 的 balanceUsd 兜底）。
pub(crate) fn fetch(key: &str) -> FetchOutcome {
    let (control_key, workspace_id) = match prepare_request(key) {
        Ok(parts) => parts,
        Err(outcome) => return outcome,
    };
    let preflight = match fetch_preflight(control_key, workspace_id) {
        Ok(value) => value,
        Err(outcome) => return outcome,
    };
    let mut balances = Vec::new();
    let wallet_path = WALLET_PATH.replace("{workspace}", workspace_id);
    match get_workspace_json(&wallet_path, control_key, workspace_id) {
        Ok(body) => match parse_wallet(&body, workspace_id, preflight.member_id.as_deref()) {
            Ok(balance) => balances.push(balance),
            Err(message) if message.contains("身份不一致") => {
                return FetchOutcome::Deterministic(message, false);
            }
            Err(message) => {
                subscription::log_subscription_line(format!(
                    "subscription 查询 provider=opendesign wallet 失败：{message}"
                ));
                if let Some(total) = preflight.balance_usd.clone() {
                    balances.push(CacheBalance {
                        currency: "USD".to_string(),
                        total,
                        granted: None,
                        topped_up: None,
                    });
                }
            }
        },
        Err(outcome) => {
            let message = match outcome {
                FetchOutcome::Deterministic(message, _) | FetchOutcome::Transient(message) => {
                    message
                }
                FetchOutcome::Success(_) => "钱包查询失败".to_string(),
            };
            subscription::log_subscription_line(format!(
                "subscription 查询 provider=opendesign wallet 失败：{message}"
            ));
            if let Some(total) = preflight.balance_usd.clone() {
                balances.push(CacheBalance {
                    currency: "USD".to_string(),
                    total,
                    granted: None,
                    topped_up: None,
                });
            }
        }
    }
    FetchOutcome::Success(ProviderData::PlanWithBalance {
        plan_name: preflight.plan_name,
        tiers: preflight.tiers,
        balances,
    })
}

/// 只取窗口（自动切换/接力判定额度时不需要钱包，少一次请求）。
pub(crate) fn fetch_plan(key: &str) -> FetchOutcome {
    let (control_key, workspace_id) = match prepare_request(key) {
        Ok(parts) => parts,
        Err(outcome) => return outcome,
    };
    match fetch_preflight(control_key, workspace_id) {
        Ok(preflight) => FetchOutcome::Success(ProviderData::Plan {
            tiers: preflight.tiers,
        }),
        Err(outcome) => outcome,
    }
}

fn parse_workspace_body(body: &str) -> Result<String, String> {
    let value: serde_json::Value = serde_json::from_str(body).map_err(|_| {
        format!(
            "OpenDesign 工作区响应无法解析（非 JSON）。{}",
            subscription::UNRECOGNIZED_STRUCTURE
        )
    })?;
    let root = value
        .as_object()
        .ok_or_else(|| subscription::UNRECOGNIZED_STRUCTURE.to_string())?;
    let workspace = nonempty(root.get("activeWorkspaceId"))
        .or_else(|| nonempty(root.get("workspaceId")))
        .ok_or_else(|| "OpenDesign 账号没有返回当前工作区".to_string())?;
    if !valid_workspace_id(&workspace) {
        return Err("OpenDesign 返回的工作区 ID 格式无效".to_string());
    }
    Ok(workspace)
}

/// 用 Control Key 读取当前活动工作区（GET，只读）。
pub(crate) fn fetch_workspace(control_key: &str) -> Result<String, String> {
    let body = get_workspace_json(WORKSPACES_CURRENT_PATH, control_key, "").map_err(|outcome| {
        match outcome {
            FetchOutcome::Deterministic(message, _) | FetchOutcome::Transient(message) => message,
            FetchOutcome::Success(_) => "读取 OpenDesign 工作区失败".to_string(),
        }
    })?;
    parse_workspace_body(&body)
}

/// 当前 active OpenDesign 账号的额度查询凭据（Control Key + workspace 组合串）。
/// 只在激活账号存在且两项凭据完整时返回；没有账号/未选中时 provider 不可见。
pub(crate) fn resolved_active() -> Option<ResolvedCredential> {
    use crate::account_switch::broker::{provider_lock, Provider};
    use crate::account_switch::{opencode_vault, state};
    let mode = crate::shell::settings::current_mode().as_str().to_string();
    let xlink_home = crate::shell::paths::xlink_home();
    let _guard = provider_lock(Provider::Opendesign)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let accounts = opencode_vault::load_accounts_with_kind(
        opencode_vault::OPENDESIGN_VAULT,
        &opencode_vault::vault_file_for(opencode_vault::OPENDESIGN_VAULT),
        &mode,
        &xlink_home,
        crate::openai::vault::keyring_get,
    )
    .ok()?;
    let st = {
        let _state = state::state_lock()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state::load_state(&state::state_file()).ok()?
    };
    let active_id = st.active_for(Provider::Opendesign)?;
    let entry = accounts.entries.get(active_id)?;
    let quota_key = entry.quota_key(Provider::Opendesign)?;
    Some(ResolvedCredential {
        reference: format!("account-pool:opendesign:{}", entry.id),
        value: Some(quota_key),
        source: CredentialSource::CredentialsYaml,
        cache_binding: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PREFLIGHT: &str = r#"{"schemaVersion":1,"workspaceId":"ws-preflight","workspaceMemberId":"member-1","modelId":null,"generatedAt":"2026-10-17T16:25:11.680Z","balanceUsd":"1.5000","codingPlan":{"workspaceId":"ws-preflight","generatedAt":"2026-10-17T16:25:11.680Z","eligible":true,"tier":"go","windows":[{"policyId":"p5","durationSeconds":18000,"resetMode":"anchored_recurring","usedCredits":"15940","limitCredits":"50000","remainingCredits":"34060","windowStart":"2026-10-17T12:00:00Z","resetsAt":"2026-10-17T17:00:00Z"},{"policyId":"p7","durationSeconds":604800,"resetMode":"anchored_recurring","usedCredits":"15940","limitCredits":"150000","remainingCredits":"134060","windowStart":"2026-10-17T00:00:00Z","resetsAt":"2026-10-20T00:00:00Z"}]},"modelCovered":null,"funding":"wallet"}"#;
    const WALLET: &str = r#"{"billingScopeVersion":2,"workspaceId":"ws-preflight","workspaceMemberId":"member-1","balanceUsd":"2.0000"}"#;

    #[test]
    fn preflight_sample_maps_windows_tier_and_balance() {
        let preflight = parse_preflight(PREFLIGHT, "ws-preflight").unwrap();
        assert_eq!(preflight.plan_name.as_deref(), Some("Go"));
        assert!(preflight.eligible);
        assert_eq!(preflight.member_id.as_deref(), Some("member-1"));
        assert_eq!(preflight.balance_usd.as_deref(), Some("1.5000"));
        assert_eq!(preflight.tiers.len(), 2);
        assert_eq!(preflight.tiers[0].name, "5h");
        assert_eq!(preflight.tiers[0].remaining_percent, 68.12);
        assert!(preflight.tiers[0].resets_at_ms.is_some());
        assert_eq!(preflight.tiers[1].name, "weekly");
        assert_eq!(preflight.tiers[1].remaining_percent, 89.37333333333333);
    }

    #[test]
    fn windows_are_sorted_by_duration_not_response_order() {
        let reordered = PREFLIGHT.replace("\"p5\"", "\"x\"");
        let mut value: serde_json::Value = serde_json::from_str(&reordered).unwrap();
        let windows = value.pointer_mut("/codingPlan/windows").unwrap();
        windows.as_array_mut().unwrap().reverse();
        let parsed = parse_preflight(&value.to_string(), "ws-preflight").unwrap();
        let names: Vec<_> = parsed.tiers.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["5h", "weekly"]);
    }

    #[test]
    fn ineligible_plan_has_no_windows_or_tier() {
        let body =
            r#"{"workspaceId":"ws","codingPlan":{"eligible":false,"tier":"free","windows":[]}}"#;
        let preflight = parse_preflight(body, "ws").unwrap();
        assert!(!preflight.eligible);
        assert!(preflight.tiers.is_empty());
        assert_eq!(preflight.plan_name, None);
    }

    #[test]
    fn bad_windows_are_skipped_and_other_workspace_is_rejected() {
        let body = r#"{"workspaceId":"ws","codingPlan":{"eligible":true,"windows":[{"durationSeconds":18000,"usedCredits":"10","limitCredits":"0","remainingCredits":"0"},{"durationSeconds":604800,"usedCredits":"10","limitCredits":"100","remainingCredits":"95"}]}}"#;
        let preflight = parse_preflight(body, "ws").unwrap();
        assert!(preflight.tiers.is_empty(), "不一致/零上限窗口必须跳过");
        let other = PREFLIGHT.replace("ws-preflight", "ws-other");
        assert!(parse_preflight(&other, "ws-preflight").is_err());
    }

    #[test]
    fn wallet_requires_v2_and_matching_identity() {
        let balance = parse_wallet(WALLET, "ws-preflight", Some("member-1")).unwrap();
        assert_eq!(balance.currency, "USD");
        assert_eq!(balance.total, "2.0000");
        assert!(parse_wallet(WALLET, "ws-other", None).is_err());
        assert!(parse_wallet(WALLET, "ws-preflight", Some("member-2")).is_err());
        let v1 = WALLET.replace("\"billingScopeVersion\":2", "\"billingScopeVersion\":1");
        assert!(parse_wallet(&v1, "ws-preflight", None).is_err());
    }

    #[test]
    fn workspace_and_quota_key_are_validated() {
        assert_eq!(
            parse_workspace_body(r#"{"activeWorkspaceId":"ws-1"}"#).unwrap(),
            "ws-1"
        );
        assert_eq!(
            parse_workspace_body(r#"{"workspaceId":"ws_2"}"#).unwrap(),
            "ws_2"
        );
        assert!(parse_workspace_body(r#"{"activeWorkspaceId":"../bad"}"#).is_err());
        assert_eq!(
            split_quota_key("vela_ctrl_x\nws-1"),
            Some(("vela_ctrl_x", "ws-1"))
        );
        assert!(split_quota_key("vela_ctrl_x").is_none());
    }
}
