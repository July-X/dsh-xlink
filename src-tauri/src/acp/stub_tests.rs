//! ACP 测试桩端到端：真实子进程 + 公开 JSON-RPC，覆盖握手、流式输出、权限请求、
//! 停止、重放、坏帧与进程回收。只在测试构建编译；本机没有 node 时打印原因后跳过。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::rpc::{AgentChild, Frame, Handler, Reply, RpcError};
use super::verify;

pub(super) fn stub_script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/acp_stub_agent.mjs")
}

pub(super) fn node_available() -> bool {
    std::process::Command::new("node")
        .arg("--version")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

fn temp_project(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("dsh-xlink-acp-stub-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp project");
    dir
}

struct Spawned {
    agent: Arc<AgentChild>,
    events: Arc<Mutex<Vec<Value>>>,
}

fn spawn(cwd: &Path, mode: Option<&str>, auto_approve: bool) -> Spawned {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let handler: Handler = Arc::new(move |frame| match frame {
        Frame::Notification { method, params } => {
            crate::lock(&sink).push(json!({ "method": method, "params": params }));
            Reply::Later
        }
        Frame::Request { method, .. } if method == "session/request_permission" => {
            if auto_approve {
                Reply::Now(Ok(
                    json!({ "outcome": { "outcome": "selected", "optionId": "allow-1" } }),
                ))
            } else {
                Reply::Later
            }
        }
        Frame::Request { method, .. } => Reply::Now(Err(RpcError::unsupported(method))),
        Frame::Response { .. } => Reply::Later,
    });
    let mut args = vec![
        stub_script().to_string_lossy().to_string(),
        "acp".to_string(),
    ];
    if let Some(mode) = mode {
        args.push(mode.to_string());
    }
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let agent = AgentChild::spawn(Path::new("node"), &arg_refs, cwd, handler, Arc::new(|_| {}))
        .expect("spawn stub agent");
    Spawned { agent, events }
}

fn wait_for<F: Fn(&[Value]) -> bool>(events: &Arc<Mutex<Vec<Value>>>, predicate: F) -> Vec<Value> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        {
            let current = crate::lock(events);
            if predicate(&current) {
                return current.clone();
            }
        }
        if Instant::now() >= deadline {
            panic!("等待测试桩事件超时");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn chunks(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .filter(|event| {
            event["method"] == "session/update"
                && event["params"]["update"]["sessionUpdate"] == "agent_message_chunk"
        })
        .filter_map(|event| event["params"]["update"]["content"]["text"].as_str())
        .map(str::to_string)
        .collect()
}

#[test]
fn intentional_cli_close_does_not_report_transport_exit() {
    if !node_available() {
        return;
    }
    let cwd = temp_project("intentional-close");
    let script = stub_script();
    let (exit, reported) = std::sync::mpsc::channel();
    let agent = AgentChild::spawn(
        Path::new("node"),
        &[script.to_str().unwrap(), "acp"],
        &cwd,
        Arc::new(|_| Reply::Later),
        Arc::new(move |reason| {
            let _ = exit.send(reason);
        }),
    )
    .expect("spawn stub agent");
    verify::initialize(&agent).expect("initialize");
    agent.close();
    assert!(reported.try_recv().is_err());
    std::fs::remove_dir_all(cwd).unwrap();
}

#[test]
fn stub_turn_streams_chunks_permission_and_tool_progress() {
    if !node_available() {
        eprintln!("跳过 ACP 测试桩：本机 PATH 里没有 node");
        return;
    }
    let cwd = temp_project("turn");
    let Spawned { agent, events } = spawn(&cwd, None, true);
    let initialized = verify::initialize(&agent).expect("initialize");
    let handshake = verify::parse_handshake(&initialized);
    assert!(handshake.compatible);
    assert!(handshake.load_session && handshake.resume && handshake.close);
    let created = agent
        .request(
            "session/new",
            json!({ "cwd": cwd, "mcpServers": [] }),
            Some(Duration::from_secs(10)),
        )
        .expect("session/new");
    assert_eq!(created["sessionId"], "stub-session-1");
    assert_eq!(created["configOptions"].as_array().map(Vec::len), Some(2));
    let response = agent
        .request(
            "session/prompt",
            json!({ "sessionId": "stub-session-1", "prompt": [{ "type": "text", "text": "写个文件" }] }),
            Some(Duration::from_secs(20)),
        )
        .expect("prompt");
    assert_eq!(response["stopReason"], "end_turn");
    let collected = crate::lock(&events).clone();
    assert_eq!(
        chunks(&collected),
        vec!["分块".to_string(), "文本".to_string()]
    );
    let tool_completed = collected.iter().any(|event| {
        event["params"]["update"]["sessionUpdate"] == "tool_call_update"
            && event["params"]["update"]["status"] == "completed"
    });
    assert!(tool_completed, "工具状态更新应到达客户端：{collected:?}");
    // 未声明的 fs 请求由客户端拒绝；测试桩收到错误后回一条通知，可能与轮次
    // 终态并发到达，所以等到它出现再断言。
    let refused = wait_for(&events, |current| {
        current
            .iter()
            .any(|event| event["method"] == "stub/fs-refused")
    });
    assert!(refused
        .iter()
        .any(|event| event["method"] == "stub/fs-refused"));
    assert_eq!(agent.close(), "已停止");
    let _ = std::fs::remove_dir_all(&cwd);
}

#[test]
fn stub_cancel_returns_cancelled_and_reaps_the_process() {
    if !node_available() {
        eprintln!("跳过 ACP 测试桩：本机 PATH 里没有 node");
        return;
    }
    let cwd = temp_project("cancel");
    let Spawned { agent, events } = spawn(&cwd, None, false);
    verify::initialize(&agent).expect("initialize");
    agent
        .request(
            "session/new",
            json!({ "cwd": cwd, "mcpServers": [] }),
            Some(Duration::from_secs(10)),
        )
        .expect("session/new");
    let prompt_agent = Arc::clone(&agent);
    let prompt = std::thread::spawn(move || {
        prompt_agent.request(
            "session/prompt",
            json!({ "sessionId": "stub-session-1", "prompt": [{ "type": "text", "text": "先别结束" }] }),
            Some(Duration::from_secs(20)),
        )
    });
    wait_for(&events, |current| !chunks(current).is_empty());
    agent
        .notify("session/cancel", json!({ "sessionId": "stub-session-1" }))
        .expect("cancel");
    let response = prompt
        .join()
        .expect("prompt thread")
        .expect("prompt result");
    assert_eq!(response["stopReason"], "cancelled");
    #[cfg(unix)]
    let pid = agent.pid();
    assert_eq!(agent.close(), "已停止");
    #[cfg(unix)]
    {
        let alive = unsafe { libc::kill(pid as i32, 0) } == 0;
        assert!(!alive, "关闭后进程 {pid} 仍然存活");
    }
    let _ = std::fs::remove_dir_all(&cwd);
}

#[test]
fn background_prompt_waits_for_terminal_rpc_but_daemon_does_not_block() {
    if !node_available() {
        return;
    }
    let cwd = temp_project("background");
    let Spawned { agent, events } = spawn(&cwd, Some("background"), false);
    verify::initialize(&agent).unwrap();
    agent
        .request(
            "session/new",
            json!({"cwd":cwd,"mcpServers":[]}),
            Some(Duration::from_secs(5)),
        )
        .unwrap();
    let prompt =
        |text: &'static str| {
            let agent = Arc::clone(&agent);
            std::thread::spawn(move || {
                agent.request(
                "session/prompt",
                json!({"sessionId":"stub-session-1","prompt":[{"type":"text","text":text}]}),
                Some(Duration::from_secs(5)),
            ).unwrap()
            })
        };
    let wait_for_task = || {
        wait_for(&events, |seen| {
            seen.iter()
                .any(|event| event["params"]["update"]["status"] == "in_progress")
        })
    };
    let pending = prompt("non-daemon");
    let live = wait_for_task();
    assert!(!chunks(&live).is_empty());
    assert!(!pending.is_finished());
    agent.notify("stub/finish_background", json!({})).unwrap();
    assert_eq!(pending.join().unwrap()["stopReason"], "end_turn");
    assert_eq!(
        crate::lock(&events).last().unwrap()["params"]["update"]["status"],
        "completed"
    );

    crate::lock(&events).clear();
    let pending = prompt("non-daemon");
    wait_for_task();
    agent
        .notify("session/cancel", json!({"sessionId":"stub-session-1"}))
        .unwrap();
    assert_eq!(pending.join().unwrap()["stopReason"], "cancelled");
    assert_eq!(prompt("next").join().unwrap()["stopReason"], "end_turn");

    crate::lock(&events).clear();
    assert_eq!(prompt("daemon").join().unwrap()["stopReason"], "end_turn");
    assert_eq!(
        crate::lock(&events).last().unwrap()["params"]["update"]["status"],
        "in_progress"
    );
    agent.close();
    let _ = std::fs::remove_dir_all(&cwd);
}

#[test]
fn stub_load_replays_identical_questions_and_applies_config() {
    if !node_available() {
        eprintln!("跳过 ACP 测试桩：本机 PATH 里没有 node");
        return;
    }
    let cwd = temp_project("load");
    let Spawned { agent, events } = spawn(&cwd, None, true);
    verify::initialize(&agent).expect("initialize");
    agent
        .request(
            "session/load",
            json!({ "sessionId": "stub-session-1", "cwd": cwd, "mcpServers": [] }),
            Some(Duration::from_secs(10)),
        )
        .expect("session/load");
    let users: Vec<String> = {
        let collected = crate::lock(&events);
        collected
            .iter()
            .filter(|event| event["params"]["update"]["sessionUpdate"] == "user_message_chunk")
            .filter_map(|event| event["params"]["update"]["content"]["text"].as_str())
            .map(str::to_string)
            .collect()
    };
    assert_eq!(
        users,
        vec!["同样的问题".to_string(), "同样的问题".to_string()]
    );
    let configured = agent
        .request(
            "session/set_config_option",
            json!({ "sessionId": "stub-session-1", "configId": "model", "type": "select", "value": "m2" }),
            Some(Duration::from_secs(10)),
        )
        .expect("set_config_option");
    let model = configured["configOptions"]
        .as_array()
        .and_then(|options| options.iter().find(|option| option["id"] == "model"))
        .expect("model option");
    assert_eq!(model["currentValue"], "m2");
    assert_eq!(agent.close(), "已停止");
    let _ = std::fs::remove_dir_all(&cwd);
}

#[test]
fn bad_frame_fails_explicitly() {
    if !node_available() {
        eprintln!("跳过 ACP 测试桩：本机 PATH 里没有 node");
        return;
    }
    let cwd = temp_project("bad-frame");
    let Spawned { agent, .. } = spawn(&cwd, Some("bad-frame"), true);
    verify::initialize(&agent).expect("initialize");
    std::thread::sleep(Duration::from_millis(200));
    let error = agent
        .request(
            "session/new",
            json!({ "cwd": cwd, "mcpServers": [] }),
            Some(Duration::from_secs(5)),
        )
        .expect_err("坏帧必须让请求显式失败");
    assert!(
        error.message.contains("断开") || error.message.contains("解析"),
        "坏帧错误应可理解：{}",
        error.message
    );
    let _ = agent.close();
    let _ = std::fs::remove_dir_all(&cwd);
}
