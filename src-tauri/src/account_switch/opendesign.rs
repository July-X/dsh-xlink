//! OpenDesign 的 vela 设备码登录（`vela login` 同一套公开但未文档化端点）。
//!
//! 流程：POST 创建设备授权（无凭据）→ 前端展示 userCode 并打开官方授权页 →
//! 轮询 token。成功后服务端在响应顶层返回 `controlKey` 与 `runtimeKey`；壳把两者
//! 写入仅本机可解的账号 vault，绝不回显或落日志。这里只负责协议与临时轮询状态，
//! 账号存取/激活由 `cmd.rs` 在 provider 锁内完成。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};

use super::state::now_ms;
use crate::pkg::net_proxy::{is_ureq_transport_error, routes_for_url, Route};
use crate::usage::subscription_opendesign::{API_BASE, CONTROL_KEY_PREFIX};

const DEVICE_START_PATH: &str = "/api/v1/cli/device-authorizations";
const CLI_VERSION: &str = "0.0.33";
const HOST_NAME: &str = "dsh-xlink";
const PROFILE_NAME: &str = "prod";
const ACTIVATION_URL_PREFIX: &str = "https://open-design.ai/cloud/cli/activate";
const USER_AGENT: &str = concat!("dsh-xlink/", env!("CARGO_PKG_VERSION"));
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_BODY_BYTES: u64 = 1024 * 1024;
const LOGIN_TIMEOUT_MS: u64 = 5 * 60 * 1000;
const DEFAULT_EXPIRES_MS: u64 = 10 * 60 * 1000;
const MAX_EXPIRES_MS: u64 = 15 * 60 * 1000;
const DEFAULT_POLL_INTERVAL_MS: u64 = 2000;
const MIN_POLL_INTERVAL_MS: u64 = 1000;
const MAX_POLL_INTERVAL_MS: u64 = 15_000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OpendesignLoginStart {
    pub(crate) flow_id: String,
    pub(crate) user_code: String,
    pub(crate) activation_url: String,
    pub(crate) expires_at_ms: u64,
    pub(crate) poll_interval_ms: u64,
}

#[derive(Debug, Clone)]
struct PendingLogin {
    device_id: String,
    device_secret: String,
    user_code: String,
    activation_url: String,
    expires_at_ms: u64,
    started_at_ms: u64,
    poll_interval_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LoginOutcome {
    Pending,
    Approved {
        control_key: String,
        runtime_key: String,
    },
}

fn pending() -> &'static Mutex<HashMap<String, PendingLogin>> {
    static PENDING: OnceLock<Mutex<HashMap<String, PendingLogin>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock_pending() -> std::sync::MutexGuard<'static, HashMap<String, PendingLogin>> {
    pending()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn safe_ascii_token(value: &str, max_len: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_len
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn valid_user_code(value: &str) -> bool {
    (4..=16).contains(&value.len()) && value.chars().all(|c| c.is_ascii_alphanumeric())
}

fn valid_control_key(value: &str) -> bool {
    value.starts_with(CONTROL_KEY_PREFIX)
        && (16..=4096).contains(&value.len())
        && !value.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn valid_runtime_key(value: &str) -> bool {
    // 文档写 sk-amr_…，实测夹具写 sk-amr-…；前缀不统一，只要求非空且可进 HTTP 头。
    (8..=4096).contains(&value.len()) && !value.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn body_string(root: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    root.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn json_body(value: &Value) -> Option<&serde_json::Map<String, Value>> {
    value.as_object()
}

fn arr_field(root: &serde_json::Map<String, Value>) -> Option<&serde_json::Map<String, Value>> {
    root.get("data").and_then(Value::as_object)
}

fn parse_start_fields(
    content: &serde_json::Map<String, Value>,
    now_ms: u64,
) -> Result<PendingLogin, String> {
    let device_id = body_string(content, "deviceId")
        .filter(|value| safe_ascii_token(value, 128))
        .ok_or_else(|| "OpenDesign 授权响应缺少合法的 deviceId".to_string())?;
    let device_secret = body_string(content, "deviceSecret")
        .filter(|value| safe_ascii_token(value, 256))
        .ok_or_else(|| "OpenDesign 授权响应缺少合法的 deviceSecret".to_string())?;
    let user_code = body_string(content, "userCode")
        .filter(|value| valid_user_code(value))
        .ok_or_else(|| "OpenDesign 授权响应缺少合法的 userCode".to_string())?;
    let upstream_url = body_string(content, "activationUrl")
        .ok_or_else(|| "OpenDesign 授权响应缺少 activationUrl".to_string())?;
    if !upstream_url.starts_with("https://open-design.ai/") {
        return Err("OpenDesign 授权页地址不是官方域名，已拒绝打开".to_string());
    }
    let activation_url =
        format!("{ACTIVATION_URL_PREFIX}?deviceId={device_id}&userCode={user_code}");
    let poll_interval_ms = content
        .get("pollIntervalSeconds")
        .and_then(Value::as_f64)
        .filter(|seconds| *seconds > 0.0)
        .map(|seconds| (seconds * 1000.0).round() as u64)
        .map(|ms| ms.clamp(MIN_POLL_INTERVAL_MS, MAX_POLL_INTERVAL_MS))
        .unwrap_or(DEFAULT_POLL_INTERVAL_MS);
    let expires_at_ms = content
        .get("expiresAt")
        .and_then(crate::usage::subscription::parse_epoch_ms)
        .unwrap_or(now_ms.saturating_add(DEFAULT_EXPIRES_MS))
        .min(now_ms.saturating_add(MAX_EXPIRES_MS));
    Ok(PendingLogin {
        device_id,
        device_secret,
        user_code,
        activation_url,
        expires_at_ms,
        started_at_ms: now_ms,
        poll_interval_ms,
    })
}

fn parse_start_response(body: &str, now_ms: u64) -> Result<PendingLogin, String> {
    let value: Value =
        serde_json::from_str(body).map_err(|_| "OpenDesign 授权响应不是合法 JSON".to_string())?;
    parse_start_fields(
        json_body(&value).ok_or_else(|| "OpenDesign 授权响应格式无法识别".to_string())?,
        now_ms,
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokenReply {
    Pending,
    Approved {
        control_key: String,
        runtime_key: String,
    },
    Expired,
    Denied,
    Cancelled,
}

fn reply_from_fields(content: &serde_json::Map<String, Value>) -> Result<TokenReply, String> {
    let control = body_string(content, "controlKey");
    let runtime = body_string(content, "runtimeKey");
    if control.is_some() || runtime.is_some() {
        let control = control.unwrap_or_default();
        let runtime = runtime.unwrap_or_default();
        if !valid_control_key(&control) || !valid_runtime_key(&runtime) {
            return Err("OpenDesign 登录响应缺少完整的 controlKey / runtimeKey".to_string());
        }
        return Ok(TokenReply::Approved {
            control_key: control,
            runtime_key: runtime,
        });
    }
    let status = content
        .get("status")
        .and_then(Value::as_str)
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match status.as_str() {
        "pending" | "" => Ok(TokenReply::Pending),
        "expired" => Ok(TokenReply::Expired),
        "denied" | "rejected" => Ok(TokenReply::Denied),
        "canceled" | "cancelled" => Ok(TokenReply::Cancelled),
        "approved" => Err("OpenDesign 登录响应缺少完整的 controlKey / runtimeKey".to_string()),
        _ => Ok(TokenReply::Pending),
    }
}

fn parse_token_response(body: &str) -> Result<TokenReply, String> {
    let value: Value = serde_json::from_str(body)
        .map_err(|_| "OpenDesign 登录轮询响应不是合法 JSON".to_string())?;
    let root =
        json_body(&value).ok_or_else(|| "OpenDesign 登录轮询响应格式无法识别".to_string())?;
    let content = arr_field(root).unwrap_or(root);
    reply_from_fields(content)
}

fn post_json(url: &str, payload: &Value) -> Result<(u16, String), String> {
    let routes = routes_for_url(&crate::pkg::net_proxy::routes(), url);
    let mut transport_note = String::new();
    for route in &routes {
        let proxy = match route {
            Route::Direct => None,
            Route::Proxy { url, .. } => Some(
                ureq::Proxy::new(url.as_str())
                    .map_err(|error| format!("代理地址不合法：{error}"))?,
            ),
        };
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(HTTP_TIMEOUT))
            .http_status_as_error(false)
            .max_redirects(0)
            .proxy(proxy)
            .build()
            .new_agent();
        let request = agent
            .post(url)
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .header("User-Agent", USER_AGENT);
        match request.send_json(payload) {
            Ok(mut response) => {
                let status = response.status().as_u16();
                let text = response
                    .body_mut()
                    .with_config()
                    .limit(MAX_BODY_BYTES)
                    .read_to_string()
                    .map_err(|error| format!("读取 OpenDesign 响应失败：{error}"))?;
                return Ok((status, text));
            }
            Err(error) if is_ureq_transport_error(&error) => {
                transport_note = error.to_string();
            }
            Err(error) => return Err(format!("OpenDesign 请求失败：{error}")),
        }
    }
    Err(format!(
        "OpenDesign 请求失败（网络不可达或超时）：{transport_note}"
    ))
}

/// 发起 vela 设备码登录，返回待展示的 userCode 与官方授权页。
pub(crate) fn start_login() -> Result<OpendesignLoginStart, String> {
    let now = now_ms();
    {
        let mut guard = lock_pending();
        guard.retain(|_, item| item.expires_at_ms > now);
    }
    let payload = json!({
        "cliVersion": CLI_VERSION,
        "host": HOST_NAME,
        "profile": PROFILE_NAME,
    });
    let (status, body) = post_json(&format!("{API_BASE}{DEVICE_START_PATH}"), &payload)?;
    if !(200..300).contains(&status) {
        return Err(format!("OpenDesign 登录发起失败（HTTP {status}）"));
    }
    let pending = parse_start_response(&body, now)?;
    let start = OpendesignLoginStart {
        flow_id: pending.device_id.clone(),
        user_code: pending.user_code.clone(),
        activation_url: pending.activation_url.clone(),
        expires_at_ms: pending.expires_at_ms,
        poll_interval_ms: pending.poll_interval_ms,
    };
    lock_pending().insert(pending.device_id.clone(), pending);
    Ok(start)
}

fn remove_pending(flow_id: &str) {
    lock_pending().remove(flow_id);
}

/// 单次轮询。成功时暂不删除待定状态，由调用方完成账号落盘后再 `complete_login`。
pub(crate) fn poll_login(flow_id: &str) -> Result<LoginOutcome, String> {
    let item = {
        let guard = lock_pending();
        let Some(item) = guard.get(flow_id) else {
            return Err("OpenDesign 登录已过期或已取消，请重新发起".to_string());
        };
        item.clone()
    };
    let now = now_ms();
    if now >= item.started_at_ms.saturating_add(LOGIN_TIMEOUT_MS) {
        remove_pending(flow_id);
        return Err("OpenDesign 登录超时，请重新发起".to_string());
    }
    if now >= item.expires_at_ms {
        remove_pending(flow_id);
        return Err("OpenDesign 登录已过期，请重新发起".to_string());
    }
    let payload = json!({ "deviceSecret": item.device_secret });
    let url = format!("{API_BASE}{DEVICE_START_PATH}/{}/token", item.device_id);
    let (status, body) = match post_json(&url, &payload) {
        Ok(result) => result,
        Err(_) => return Ok(LoginOutcome::Pending),
    };
    if matches!(status, 401 | 404 | 410) {
        remove_pending(flow_id);
        return Err("OpenDesign 登录已过期或设备码失效，请重新发起".to_string());
    }
    let reply = match parse_token_response(&body) {
        Ok(reply) => reply,
        Err(_) if !(200..300).contains(&status) => return Ok(LoginOutcome::Pending),
        Err(message) => {
            remove_pending(flow_id);
            return Err(message);
        }
    };
    match reply {
        TokenReply::Pending => Ok(LoginOutcome::Pending),
        TokenReply::Approved {
            control_key,
            runtime_key,
        } => Ok(LoginOutcome::Approved {
            control_key,
            runtime_key,
        }),
        TokenReply::Expired => {
            remove_pending(flow_id);
            Err("OpenDesign 登录已过期，请重新发起".to_string())
        }
        TokenReply::Denied => {
            remove_pending(flow_id);
            Err("OpenDesign 授权被拒绝".to_string())
        }
        TokenReply::Cancelled => {
            remove_pending(flow_id);
            Err("OpenDesign 授权已取消".to_string())
        }
    }
}

pub(crate) fn complete_login(flow_id: &str) {
    remove_pending(flow_id);
}

pub(crate) fn cancel_login(flow_id: &str) {
    remove_pending(flow_id);
}

/// 当前是否仍有这次待登录（取消、完成或过期后为 false）。
pub(crate) fn is_pending(flow_id: &str) -> bool {
    lock_pending().contains_key(flow_id)
}

#[cfg(test)]
pub(crate) fn seed_pending_for_test(flow_id: &str) {
    let body = format!(
        r#"{{"deviceId":"{flow_id}","deviceSecret":"secret","userCode":"ABCD","activationUrl":"https://open-design.ai/cloud/cli/activate?deviceId={flow_id}&userCode=ABCD","status":"pending","pollIntervalSeconds":1,"expiresAt":"2099-01-01T00:00:00.000Z"}}"#
    );
    let pending = parse_start_response(&body, now_ms()).expect("合法待登录夹具");
    lock_pending().insert(flow_id.to_string(), pending);
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: &str = r#"{"deviceId":"dev-abc123","deviceSecret":"secret-abc123","userCode":"ABC123","activationUrl":"https://open-design.ai/cloud/cli/activate?deviceId=dev-abc123&userCode=ABC123","status":"pending","pollIntervalSeconds":1,"expiresAt":"2026-12-31T13:30:00.000Z"}"#;

    #[test]
    fn start_response_is_validated_and_activation_url_rebuilt() {
        let now = 1_798_723_000_000u64;
        let pending = parse_start_response(START, now).unwrap();
        assert_eq!(pending.device_id, "dev-abc123");
        assert_eq!(pending.user_code, "ABC123");
        assert_eq!(
            pending.activation_url,
            "https://open-design.ai/cloud/cli/activate?deviceId=dev-abc123&userCode=ABC123"
        );
        assert_eq!(pending.poll_interval_ms, 1000);
        assert_eq!(pending.expires_at_ms, 1_798_723_800_000);
        let missing_expiry = START.replace(",\"expiresAt\":\"2026-12-31T13:30:00.000Z\"", "");
        assert_eq!(
            parse_start_response(&missing_expiry, now)
                .unwrap()
                .expires_at_ms,
            now + 10 * 60 * 1000
        );
        assert!(parse_start_response(
            &START.replace("https://open-design.ai/", "https://evil.example/"),
            now
        )
        .is_err());
    }

    #[test]
    fn poll_interval_and_expiry_are_clamped() {
        let now = 1_000_000u64;
        let fast = START.replace("\"pollIntervalSeconds\":1", "\"pollIntervalSeconds\":0.1");
        assert_eq!(
            parse_start_response(&fast, now).unwrap().poll_interval_ms,
            1000
        );
        let slow = START
            .replace("\"pollIntervalSeconds\":1", "\"pollIntervalSeconds\":60")
            .replace("2026-12-31T13:30:00.000Z", "2099-01-01T00:00:00.000Z");
        assert_eq!(
            parse_start_response(&slow, now).unwrap().poll_interval_ms,
            15_000
        );
        assert_eq!(
            parse_start_response(&slow, now).unwrap().expires_at_ms,
            now + 15 * 60 * 1000
        );
    }

    #[test]
    fn token_replies_cover_pending_approved_denied_and_cancelled() {
        assert_eq!(
            parse_token_response(r#"{"status":"pending","controlKey":null,"runtimeKey":null}"#)
                .unwrap(),
            TokenReply::Pending
        );
        assert_eq!(
            parse_token_response(r#"{"status":"denied"}"#).unwrap(),
            TokenReply::Denied
        );
        assert_eq!(
            parse_token_response(r#"{"status":"cancelled"}"#).unwrap(),
            TokenReply::Cancelled
        );
        assert_eq!(
            parse_token_response(r#"{"status":"expired"}"#).unwrap(),
            TokenReply::Expired
        );
        let approved = parse_token_response(
            r#"{"status":"approved","controlKey":"vela_ctrl_1234567890abcdef","runtimeKey":"sk-amr-1234567890abcdef","user":{"id":"u-1"}}"#,
        )
        .unwrap();
        assert_eq!(
            approved,
            TokenReply::Approved {
                control_key: "vela_ctrl_1234567890abcdef".into(),
                runtime_key: "sk-amr-1234567890abcdef".into(),
            }
        );
        assert!(parse_token_response(
            r#"{"status":"approved","controlKey":"vela_ctrl_1234567890abcdef"}"#
        )
        .is_err());
        assert!(parse_token_response(
            r#"{"status":"approved","controlKey":"sk-bad","runtimeKey":"sk-amr-1234567890abcdef"}"#
        )
        .is_err());
    }

    #[test]
    fn control_and_runtime_keys_are_validated_without_prefix_drift() {
        assert!(valid_control_key("vela_ctrl_1234567890abcdef"));
        assert!(!valid_control_key("sk-amr-1234567890abcdef"));
        assert!(valid_runtime_key("sk-amr_1234567890"));
        assert!(valid_runtime_key("sk-amr-1234567890"));
        assert!(!valid_runtime_key("bad key"));
    }

    #[test]
    fn pending_login_is_cleared_by_cancel_and_complete() {
        let flow = "test-is-pending-flow";
        seed_pending_for_test(flow);
        assert!(is_pending(flow));
        cancel_login(flow);
        assert!(!is_pending(flow));
        seed_pending_for_test(flow);
        complete_login(flow);
        assert!(!is_pending(flow));
    }
}
