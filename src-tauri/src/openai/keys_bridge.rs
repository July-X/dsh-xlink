//! 管理面板 → 运行中的 DSH 内核 → `xlink-openai-keys` 内置插件的本地 RPC 代理。
//!
//! 组织、Key、Admin key 与账单只存在插件 Host 和 DSH 凭据库里；壳管理面板
//! 不复制一套状态，也不直接改 `.credentials.yaml`。这条命令从 `AppState` 取
//! 当前工作台的 launch URL，用内核自己的 token 换 cookie，再以普通客户端身份
//! 调插件已经注册的 exact fetch route。
//!
//! 安全边界：
//! - token / cookie 只在 Rust 内使用，响应里不会回传；
//! - 方法名有白名单，不允许管理面板借这条通道调用插件未公开的入口；
//! - 请求体上限 128 KiB，响应体上限 8 MiB；
//! - 只接受回环地址，避免把本机 token 发到别的 host。

use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager};
use url::Url;

const REQUEST_LIMIT_BYTES: usize = 128 * 1024;
const RESPONSE_LIMIT_BYTES: usize = 8 * 1024 * 1024;
const ALLOWED_METHODS: &[&str] = &[
    "state",
    "addAccount",
    "renameAccount",
    "removeAccount",
    "addKey",
    "removeKey",
    "activateKey",
    "restoreOriginal",
    "setAdminKey",
    "clearAdminKey",
    "billing",
];

static RPC_SEQUENCE: AtomicU64 = AtomicU64::new(1);

fn parse_loopback_origin(launch_url: &str) -> Result<(String, u16), String> {
    let parsed = Url::parse(launch_url)
        .map_err(|error| format!("工作台地址无法解析（{error}）；请在概览页重新启动工作台"))?;
    if parsed.scheme() != "http" {
        return Err("工作台不是本机 HTTP 地址，拒绝转发 OpenAI Key RPC".into());
    }
    let host = parsed.host_str().unwrap_or_default();
    if host != "127.0.0.1" && host != "localhost" {
        return Err("工作台不是回环地址，拒绝转发 OpenAI Key RPC".into());
    }
    let port = parsed
        .port()
        .ok_or_else(|| "工作台地址没有端口；请在概览页重新启动工作台".to_string())?;
    Ok((format!("http://{host}:{port}"), port))
}

fn validate_method(method: &str) -> Result<(), String> {
    if ALLOWED_METHODS.contains(&method) {
        Ok(())
    } else {
        Err(format!("不支持的 OpenAI Key 管理动作：{method}"))
    }
}

fn rpc_id() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let sequence = RPC_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("dsh-xlink-keys-{millis}-{sequence}")
}

/// 管理面板的统一入口。`payload` 原样交给插件，响应只回传插件的 `value`。
#[tauri::command]
pub async fn openai_keys_rpc(
    app: AppHandle,
    method: String,
    payload: Option<Value>,
) -> Result<Value, String> {
    validate_method(&method)?;
    let payload = payload.unwrap_or_else(|| json!({}));
    let request_body = serde_json::to_string(&json!({
        "type": "client-request",
        "rpcId": rpc_id(),
        "method": method,
        "payload": payload,
    }))
    .map_err(|error| format!("OpenAI Key 请求无法序列化：{error}"))?;
    if request_body.len() > REQUEST_LIMIT_BYTES {
        return Err("OpenAI Key 请求过大，已拒绝发送".into());
    }

    let launch_url = {
        let state = app.state::<crate::commands::AppState>();
        let value = crate::lock(&state.harness_url).clone();
        value
    }
    .ok_or_else(|| "工作台还没有打开；请先启动工作台，再管理 OpenAI Key".to_string())?;
    crate::commands::blocking(move || forward_rpc(&launch_url, &request_body)).await
}

fn forward_rpc(launch_url: &str, request_body: &str) -> Result<Value, String> {
    let (origin, port) = parse_loopback_origin(launch_url)?;
    let cookie = crate::notify::task::fetch_auth_cookie(launch_url, port)?;
    let agent = crate::notify::task::loopback_agent(Duration::from_secs(30));
    let response = agent
        .post(format!("{origin}/api/xlink-openai-keys"))
        .header("content-type", "application/json")
        .header("cookie", &cookie)
        .send(request_body)
        .map_err(|error| format!("OpenAI Key 管理请求发送失败：{error}"))?;
    let status = response.status().as_u16();
    if status == 401 || status == 403 {
        return Err("工作台认证失败；请关闭并重新打开工作台后重试".to_string());
    }
    if !(200..300).contains(&status) {
        return Err(format!("OpenAI Key 管理请求返回 HTTP {status}"));
    }
    let mut response = response;
    let text = response
        .body_mut()
        .with_config()
        .limit(RESPONSE_LIMIT_BYTES as u64)
        .read_to_string()
        .map_err(|error| format!("OpenAI Key 管理响应读取失败：{error}"))?;
    let envelope: Value = serde_json::from_str(&text)
        .map_err(|_| "OpenAI Key 管理响应不是 JSON；请确认内置插件已启用".to_string())?;
    if envelope.get("type").and_then(Value::as_str) != Some("server-response") {
        return Err("OpenAI Key 管理响应信封不正确；请确认内置插件已启用".into());
    }
    let result = envelope
        .get("result")
        .ok_or_else(|| "OpenAI Key 管理响应缺少 result".to_string())?;
    if result.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(result.get("value").cloned().unwrap_or(Value::Null))
    } else {
        Err(result
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("OpenAI Key 管理操作失败")
            .to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::thread;

    fn read_http_request(stream: &mut TcpStream) -> String {
        let mut data = Vec::new();
        let mut buffer = [0u8; 4096];
        loop {
            let read = stream.read(&mut buffer).expect("read request");
            if read == 0 {
                break;
            }
            data.extend_from_slice(&buffer[..read]);
            let Some(header_end) = data.windows(4).position(|window| window == b"\r\n\r\n") else {
                continue;
            };
            let headers = String::from_utf8_lossy(&data[..header_end + 4]);
            let content_length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            if data.len() >= header_end + 4 + content_length {
                break;
            }
        }
        String::from_utf8_lossy(&data).to_string()
    }

    #[test]
    fn accepts_only_loopback_launch_urls() {
        assert_eq!(
            parse_loopback_origin("http://127.0.0.1:5090/?token=secret").unwrap(),
            ("http://127.0.0.1:5090".to_string(), 5090)
        );
        assert!(parse_loopback_origin("https://127.0.0.1:5090/?token=x").is_err());
        assert!(parse_loopback_origin("http://example.com:5090/?token=x").is_err());
        assert!(parse_loopback_origin("http://127.0.0.1/?token=x").is_err());
    }

    #[test]
    fn rejects_methods_outside_the_manager_surface() {
        assert!(validate_method("state").is_ok());
        assert!(validate_method("billing").is_ok());
        assert!(validate_method("setAdminKey").is_ok());
        assert!(validate_method("renameAccount").is_ok());
        assert!(validate_method("removeAccount").is_ok());
        assert!(validate_method("removeKey").is_ok());
        assert!(validate_method("renameKey").is_err());
        assert!(validate_method("setTargetRef").is_err());
    }

    #[test]
    fn forwards_with_the_kernel_cookie_and_parses_the_envelope() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake kernel");
        let port = listener.local_addr().expect("fake kernel addr").port();
        let server = thread::spawn(move || {
            let (mut first, _) = listener.accept().expect("accept auth request");
            let auth = read_http_request(&mut first);
            assert!(
                auth.starts_with("GET /?token=secret"),
                "unexpected auth: {auth}"
            );
            first
                .write_all(
                    b"HTTP/1.1 303 See Other\r\nSet-Cookie: dsh-auth-test=v1; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .expect("write auth response");

            let (mut second, _) = listener.accept().expect("accept rpc request");
            let rpc = read_http_request(&mut second);
            assert!(
                rpc.starts_with("POST /api/xlink-openai-keys"),
                "unexpected rpc: {rpc}"
            );
            assert!(
                rpc.to_ascii_lowercase()
                    .contains("cookie: dsh-auth-test=v1"),
                "missing auth cookie: {rpc}"
            );
            let body = rpc.split("\r\n\r\n").nth(1).expect("rpc body");
            let request: Value = serde_json::from_str(body).expect("request json");
            let rpc_id = request["rpcId"].as_str().expect("rpc id");
            let response = serde_json::to_string(&json!({
                "type": "server-response",
                "rpcId": rpc_id,
                "result": { "ok": true, "value": { "probe": "ok" } },
            }))
            .expect("response json");
            second
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        response.len(),
                        response
                    )
                    .as_bytes(),
                )
                .expect("write rpc response");
        });

        let request = serde_json::to_string(&json!({
            "type": "client-request",
            "rpcId": "probe",
            "method": "state",
            "payload": {},
        }))
        .expect("request json");
        let value = forward_rpc(&format!("http://127.0.0.1:{port}/?token=secret"), &request)
            .expect("forward rpc");
        assert_eq!(value["probe"], "ok");
        server.join().expect("fake kernel thread");
    }
}
