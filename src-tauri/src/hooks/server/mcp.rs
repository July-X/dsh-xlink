//! Streamable HTTP for one authenticated Hook source. No session carries authority.
use super::{
    http, persist_event, protocol, rate_limited, read_json_body, receipt_row, request_id, store,
    EndpointAuth, Failure, Response, ServerState,
};
use base64::Engine as _;
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{io::Read, net::IpAddr};

const MODERN: &str = "2026-07-28";
const LEGACY: &str = "2025-11-25";

fn tools() -> Value {
    let result_fields = json!({"event_id":{"type":"string"},"state":{"type":"string"}});
    let mut receipt_fields = result_fields.clone();
    receipt_fields["received_at"] = json!({"type":"integer", "description":"Unix 毫秒"});
    json!([
        {
            "name":"hook_submit",
            "description":"将文本和可选的结构化参数投递到此 XLink 来源。首次调用前确定 external_id 与发生时间；响应丢失时重放全部原参数。ready 表示已完整入箱。",
            "inputSchema":{"type":"object", "additionalProperties":false, "required":["external_id","occurred_at","text"],
                "properties":{"external_id":{"type":"string","minLength":1,"maxLength":protocol::MAX_EXTERNAL_ID_CHARS,"description":"同一业务事件的稳定标识"},
                    "occurred_at":{"type":"string","format":"date-time"},"text":{"type":"string","minLength":1},
                    "title":{"type":"string"},"parameters":{"type":"object"}}},
            "outputSchema":{"type":"object","properties":result_fields,"required":["event_id","state"]}
        },
        {
            "name":"hook_receipt",
            "description":"用投递返回的 event_id 查询此来源的入箱状态及接收时间。",
            "annotations":{"readOnlyHint":true},
            "inputSchema":{"type":"object","additionalProperties":false,"required":["event_id"],"properties":{"event_id":{"type":"string","minLength":1}}},
            "outputSchema":{"type":"object","properties":receipt_fields,"required":["event_id","state","received_at"]}
        }
    ])
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Submit {
    external_id: String,
    occurred_at: String,
    text: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    parameters: serde_json::Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    event_id: String,
}

fn call(
    name: &str,
    args: Value,
    state: &ServerState,
    connection: &mut Connection,
    endpoint: &EndpointAuth,
    body_size: usize,
    peer_ip: IpAddr,
) -> Result<Value, Failure> {
    match name {
        "hook_submit" => {
            if let Some(delay) = rate_limited(state, &endpoint.id) {
                return Err(Failure::rate_limited(delay).with_endpoint(&endpoint.id));
            }
            let input: Submit = serde_json::from_value(args)
                .map_err(|_| Failure::invalid("检查投递参数的字段名、必填项和类型"))?;
            if input.text.trim().is_empty() {
                return Err(Failure::invalid("text 必须包含非空正文"));
            }
            let event = protocol::CreateEventRequest {
                schema_version: protocol::SCHEMA_VERSION.into(),
                event_type: "ai.message".into(),
                external_id: input.external_id,
                occurred_at: input.occurred_at,
                text: Some(input.text),
                title: Some(input.title),
                parameters: Some(Value::Object(input.parameters)),
                commit: true,
                sender_policy: None,
                attachments: None,
            };
            let (row, _) = persist_event(connection, endpoint, event, body_size, peer_ip)?;
            Ok(json!({"event_id":row.id,"state":row.state}))
        }
        "hook_receipt" => {
            let input: Receipt =
                serde_json::from_value(args).map_err(|_| Failure::invalid("需要 event_id"))?;
            if input.event_id.trim().is_empty() {
                return Err(Failure::invalid("需要 event_id"));
            }
            let row = receipt_row(connection, endpoint, &input.event_id)?;
            Ok(json!({"event_id":row.id,"state":row.state,"received_at":row.received_at}))
        }
        _ => Err(Failure::new(400, "unknown_tool", "Unknown tool")),
    }
}

fn rpc_error(status: u16, id: &Value, code: i32, message: &str) -> Response {
    Response::json(
        status,
        &json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}),
    )
}

fn name_matches(header: Option<&str>, name: Option<&str>) -> bool {
    if let Some(encoded) = header.and_then(|h| h.strip_prefix("=?base64?")?.strip_suffix("?=")) {
        return name.is_some_and(|n| {
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .is_ok_and(|v| v == n.as_bytes())
        });
    }
    header == name
}

fn protocol_version(
    head: &http::RequestHead,
    method: &str,
    params: &Value,
    id: &Value,
) -> Result<&'static str, Response> {
    let header = |key: &str| head.headers.get(key).map(String::as_str);
    let meta = &params["_meta"];
    let version = header("mcp-protocol-version");
    let body_version = meta.get("io.modelcontextprotocol/protocolVersion");
    let modern = body_version.is_some() || version == Some(MODERN) || method == "server/discover";
    if modern {
        let expected_name = match method {
            "tools/call" | "prompts/get" => params["name"].as_str(),
            "resources/read" => params["uri"].as_str(),
            _ => None,
        };
        if version.is_none()
            || version != body_version.and_then(Value::as_str)
            || header("mcp-method") != Some(method)
            || !name_matches(header("mcp-name"), expected_name)
        {
            return Err(rpc_error(
                400,
                id,
                -32020,
                "MCP headers do not match request metadata",
            ));
        }
    }
    if (modern && version != Some(MODERN))
        || (!modern && method != "initialize" && version != Some(LEGACY))
    {
        return Err(Response::json(
            400,
            &json!({"jsonrpc":"2.0","id":id,"error":{
                "code":-32022,"message":"Unsupported protocol version","data":{"supported":[MODERN,LEGACY],"requested":version}
            }}),
        ));
    }
    if modern
        && !(meta["io.modelcontextprotocol/clientInfo"]["name"].is_string()
            && meta["io.modelcontextprotocol/clientInfo"]["version"].is_string()
            && meta["io.modelcontextprotocol/clientCapabilities"].is_object())
    {
        return Err(rpc_error(400, id, -32602, "Missing MCP client metadata"));
    }
    Ok(if modern { MODERN } else { LEGACY })
}

pub(super) fn handle(
    stream: &mut impl Read,
    state: &ServerState,
    connection: &mut Connection,
    endpoint: &EndpointAuth,
    head: &http::RequestHead,
    peer_ip: IpAddr,
) -> Result<Response, Failure> {
    if head.method != "POST" {
        return Ok(
            Response::json(405, &json!({"error":"Use POST"})).with_header("Allow", "POST".into())
        );
    }
    if let Some(delay) = rate_limited(state, &format!("mcp:{}", endpoint.id)) {
        return Err(Failure::rate_limited(delay).with_endpoint(&endpoint.id));
    }
    let body = read_json_body(stream, head, state.limits.max_body_bytes)
        .map_err(|e| e.with_endpoint(&endpoint.id))?;
    let Ok(mut rpc) = serde_json::from_slice::<Value>(&body) else {
        return Ok(rpc_error(400, &Value::Null, -32700, "Invalid JSON"));
    };
    let id = rpc["id"].clone();
    let Some(method) = rpc["method"].as_str() else {
        return Ok(rpc_error(400, &Value::Null, -32600, "Missing method"));
    };
    let params = &rpc["params"];
    let notification = rpc.get("id").is_none();
    if rpc["jsonrpc"] != "2.0"
        || !(notification || id.is_string() || id.is_i64() || id.is_u64())
        || rpc.get("params").is_some_and(|v| !v.is_object())
    {
        return Ok(rpc_error(400, &Value::Null, -32600, "Invalid request"));
    }

    let modern = match protocol_version(head, method, params, &id) {
        Ok(version) => version == MODERN,
        Err(error) => return Ok(error),
    };
    if notification {
        if !modern && method.starts_with("notifications/") {
            return Ok(Response {
                status: 202,
                body: String::new(),
                headers: Vec::new(),
            });
        }
        return Ok(rpc_error(400, &Value::Null, -32600, "Request id required"));
    }
    let info = json!({"name":"dsh-xlink-hooks","version":env!("CARGO_PKG_VERSION")});
    let mut result = match method {
        "server/discover" if modern => {
            json!({"supportedVersions":[MODERN,LEGACY],"capabilities":{"tools":{}},
            "_meta":{"io.modelcontextprotocol/serverInfo":info}})
        }
        "initialize" if !modern => {
            if !(params["protocolVersion"].is_string()
                && params["capabilities"].is_object()
                && params["clientInfo"].is_object())
            {
                return Ok(rpc_error(400, &id, -32602, "Invalid initialize parameters"));
            }
            json!({"protocolVersion":LEGACY,"capabilities":{"tools":{}},"serverInfo":info})
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools":tools()}),
        "tools/call" => {
            let Some(name) = params["name"].as_str() else {
                return Ok(rpc_error(400, &id, -32602, "Missing tool name"));
            };
            let name = name.to_owned();
            let args = rpc["params"]["arguments"].take();
            match call(
                &name,
                args,
                state,
                connection,
                endpoint,
                body.len(),
                peer_ip,
            ) {
                Ok(value) => {
                    json!({"content":[{"type":"text","text":value.to_string()}],"structuredContent":value})
                }
                Err(err) if err.code == "unknown_tool" => {
                    return Ok(rpc_error(200, &id, -32602, &err.message))
                }
                Err(err) if err.status == 429 => return Err(err),
                Err(err) => {
                    let trace = request_id();
                    if err.status != 404 {
                        store::record_error(connection, &trace, Some(&endpoint.id), None, err.code);
                    }
                    json!({"isError":true,"content":[{"type":"text","text":format!("{}: {} ({trace})",err.code,err.message)}]})
                }
            }
        }
        _ => {
            return Ok(rpc_error(
                if modern { 404 } else { 200 },
                &id,
                -32601,
                "Method not found",
            ))
        }
    };
    if modern {
        result["resultType"] = json!("complete");
    }
    Ok(Response::json(
        200,
        &json!({"jsonrpc":"2.0","id":id,"result":result}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modern_requests_validate_mirrored_headers_and_negotiation() {
        let mut head = http::RequestHead {
            method: "POST".into(),
            path: "/mcp/hooks/ep".into(),
            headers: [
                ("mcp-protocol-version".into(), MODERN.into()),
                ("mcp-method".into(), "tools/call".into()),
                ("mcp-name".into(), "hook_submit".into()),
            ]
            .into(),
            body_prefix: Vec::new(),
        };
        let id = json!(1);
        let mut params = json!({"name":"hook_submit","_meta":{
            "io.modelcontextprotocol/protocolVersion":MODERN,
            "io.modelcontextprotocol/clientInfo":{"name":"test","version":"1"},
            "io.modelcontextprotocol/clientCapabilities":{}
        }});
        assert_eq!(
            protocol_version(&head, "tools/call", &params, &id).ok(),
            Some(MODERN)
        );
        let error_code = |head: &http::RequestHead, params: &Value| {
            let error = protocol_version(head, "tools/call", params, &id)
                .err()
                .unwrap();
            assert_eq!(error.status, 400);
            serde_json::from_str::<Value>(&error.body).unwrap()["error"]["code"].clone()
        };
        head.headers.remove("mcp-name");
        assert_eq!(error_code(&head, &params), -32020);
        head.headers
            .insert("mcp-name".into(), "hook_receipt".into());
        assert_eq!(error_code(&head, &params), -32020);
        head.headers.insert("mcp-name".into(), "hook_submit".into());
        head.headers
            .insert("mcp-protocol-version".into(), "2099-01-01".into());
        assert_eq!(error_code(&head, &params), -32020);
        params["_meta"]["io.modelcontextprotocol/protocolVersion"] = json!("2099-01-01");
        assert_eq!(error_code(&head, &params), -32022);
    }
}
