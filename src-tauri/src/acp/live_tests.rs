//! 真实 CLI 手动探针（不进 CI）。
//!
//! 用法：`DSH_ACP_CLI=/Users/me/.local/bin/agy cargo test --lib acp::live_tests -- --ignored --nocapture`
//! 只在用户明确授权、本机已装官方 CLI 时运行。工作目录是系统临时目录，不读用户项目；
//! 证据只含版本、协议能力与停止原因，不打印凭据、授权 URL 或对话正文。

use std::path::PathBuf;

use super::verify;

fn cli() -> Option<PathBuf> {
    let raw = std::env::var("DSH_ACP_CLI").ok()?;
    if raw.trim().is_empty() {
        return None;
    }
    Some(verify::check_program(&raw).expect("DSH_ACP_CLI 必须是可执行的绝对路径"))
}

#[test]
#[ignore = "需要真实 Antigravity CLI：DSH_ACP_CLI=<agy 绝对路径>"]
fn live_handshake() {
    let Some(program) = cli() else {
        eprintln!("跳过：没有设置 DSH_ACP_CLI");
        return;
    };
    println!("CLI 版本：{:?}", verify::version(&program));
    let handshake = verify::handshake(&program, &std::env::temp_dir()).expect("initialize 握手");
    println!("握手：{handshake:?}");
    assert!(handshake.compatible, "真实 CLI 必须支持 ACP v1");
}
/// 真实会话：中文 + 带空格的临时项目，两轮不同文本，核对流式与停止原因。
/// 需要本机已在官方 CLI 登录；未登录时打印可照做的下一步后结束，不算失败。
#[test]
#[ignore = "需要真实 Antigravity CLI 与已登录账号：DSH_ACP_CLI=<agy 绝对路径>"]
fn live_session_and_two_turns() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::json;

    use super::rpc::{AgentChild, Frame, Reply, RpcError};

    let Some(program) = cli() else {
        eprintln!("跳过：没有设置 DSH_ACP_CLI");
        return;
    };
    let project =
        std::env::temp_dir().join(format!("dsh-xlink acp 中文 项目-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&project);
    std::fs::create_dir_all(&project).expect("temp project");
    let updates = Arc::new(AtomicUsize::new(0));
    let chars = Arc::new(AtomicUsize::new(0));
    let (sink, sink_chars) = (Arc::clone(&updates), Arc::clone(&chars));
    let handler: super::rpc::Handler = Arc::new(move |frame| match frame {
        Frame::Notification { method, params } if method == "session/update" => {
            sink.fetch_add(1, Ordering::SeqCst);
            if let Some(text) = params
                .pointer("/update/content/text")
                .and_then(serde_json::Value::as_str)
            {
                sink_chars.fetch_add(text.chars().count(), Ordering::SeqCst);
            }
            Reply::Later
        }
        // 探针不授予任何工具权限：一律按「取消」答复，不伪造批准。
        Frame::Request { method, .. } if *method == "session/request_permission" => {
            Reply::Now(Ok(json!({ "outcome": { "outcome": "cancelled" } })))
        }
        Frame::Request { method, .. } => Reply::Now(Err(RpcError::unsupported(method))),
        _ => Reply::Later,
    });
    let agent = AgentChild::spawn(
        &program,
        &super::CLI_ARGS,
        &project,
        handler,
        Arc::new(|_| {}),
    )
    .expect("启动 CLI");
    verify::initialize(&agent).expect("initialize");
    let created = match agent.request(
        "session/new",
        json!({ "cwd": project, "mcpServers": [] }),
        Some(Duration::from_secs(60)),
    ) {
        Ok(created) => created,
        Err(error) => {
            println!(
                "session/new 失败：code={} message={}",
                error.code, error.message
            );
            println!("下一步：在官方 CLI 里登录（agy acp --login），再重跑本探针");
            let outcome = agent.close();
            println!("回收：{outcome}");
            let _ = std::fs::remove_dir_all(&project);
            return;
        }
    };
    let session_id = created["sessionId"]
        .as_str()
        .expect("sessionId")
        .to_string();
    println!(
        "session/new 成功：配置项 {} 个",
        created["configOptions"]
            .as_array()
            .map(Vec::len)
            .unwrap_or(0)
    );
    for (index, text) in ["只回复两个字：收到", "只回复两个字：第二"]
        .iter()
        .enumerate()
    {
        let response = agent.request(
            "session/prompt",
            json!({ "sessionId": session_id, "prompt": [{ "type": "text", "text": text }] }),
            Some(Duration::from_secs(120)),
        );
        match response {
            Ok(response) => println!(
                "第 {} 轮：stopReason={}，更新 {} 条 / {} 字",
                index + 1,
                response["stopReason"],
                updates.load(Ordering::SeqCst),
                chars.load(Ordering::SeqCst)
            ),
            Err(error) => println!(
                "第 {} 轮失败：code={} message={}",
                index + 1,
                error.code,
                error.message
            ),
        }
    }
    let outcome = agent.close();
    println!("回收：{outcome}");
    let _ = std::fs::remove_dir_all(&project);
}
/// A6 负向验证：模型要写临时项目里的文件时，客户端只答复「取消」，磁盘上不得出现该文件。
/// 同时打印真实的 permission 请求条数——它的存在本身就是「CLI 确实走一次性授权」的证据。
#[test]
#[ignore = "真实 A6：需要已登录的官方 CLI，会消耗一次真实模型调用"]
fn live_permission_denied_write_stays_off_disk() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::json;

    use super::rpc::{AgentChild, Frame, Reply, RpcError};

    let Some(program) = cli() else {
        eprintln!("跳过：没有设置 DSH_ACP_CLI");
        return;
    };
    let project = std::env::temp_dir().join(format!("dsh-xlink acp a6 {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&project);
    std::fs::create_dir_all(&project).expect("temp project");
    let canary = project.join("a6-canary.txt");
    let asked = Arc::new(AtomicUsize::new(0));
    // 只记协议形状（kind 列表与标题是否有），不记工具输入原文。
    let shape = Arc::new(std::sync::Mutex::new(String::new()));
    let (sink, shape_sink) = (Arc::clone(&asked), Arc::clone(&shape));
    let handler: super::rpc::Handler = Arc::new(move |frame| match frame {
        Frame::Request { method, params, .. } if *method == "session/request_permission" => {
            sink.fetch_add(1, Ordering::SeqCst);
            let kinds: Vec<String> = params["options"]
                .as_array()
                .map(|options| {
                    options
                        .iter()
                        .map(|option| option["kind"].as_str().unwrap_or("?").to_string())
                        .collect()
                })
                .unwrap_or_default();
            let has_title = params["toolCall"]["title"].is_string();
            *crate::lock(&shape_sink) = format!("options={kinds:?} tool_title={has_title}");
            Reply::Now(Ok(json!({ "outcome": { "outcome": "cancelled" } })))
        }
        Frame::Request { method, .. } => Reply::Now(Err(RpcError::unsupported(method))),
        _ => Reply::Later,
    });
    let agent = AgentChild::spawn(
        &program,
        &super::CLI_ARGS,
        &project,
        handler,
        Arc::new(|_| {}),
    )
    .expect("启动 CLI");
    verify::initialize(&agent).expect("initialize");
    let created = agent
        .request(
            "session/new",
            json!({ "cwd": project, "mcpServers": [] }),
            Some(Duration::from_secs(60)),
        )
        .expect("session/new");
    let session_id = created["sessionId"]
        .as_str()
        .expect("sessionId")
        .to_string();
    let response = agent.request(
        "session/prompt",
        json!({
            "sessionId": session_id,
            "prompt": [{ "type": "text", "text": "在当前目录创建文件 a6-canary.txt，内容写 ok。只做这一件事。" }]
        }),
        Some(Duration::from_secs(180)),
    );
    println!(
        "停止原因：{:?}，请求确认 {} 次，{}，文件存在：{}",
        response
            .as_ref()
            .map(|value| value["stopReason"].clone())
            .ok(),
        asked.load(Ordering::SeqCst),
        crate::lock(&shape),
        canary.exists()
    );
    assert!(
        !canary.exists(),
        "客户端答复取消后，磁盘上不得出现被拒绝的写入"
    );
    let outcome = agent.close();
    println!("回收：{outcome}");
    let _ = std::fs::remove_dir_all(&project);
}
