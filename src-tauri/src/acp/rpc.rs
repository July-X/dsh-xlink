//! ACP v1 传输层：行分隔 JSON-RPC over 子进程 stdio。
//!
//! 设计稿 §5 要求优先使用 ACP Rust SDK。本轮**没有**引入 `agent-client-protocol`
//!（5.6.0）：它的连接是「builder + 连接期回调」框架，而本仓需要的是一条连接绑定
//! 一个 Tauri 会话、由命令面随时读写、可被进程组回收的对象；框架把会话状态机与
//! 生命周期回收拆到框架内外两半，反而更难保证「旧连接迟到事件不进新会话」。
//! 因此按 ACP v1 公开的 JSON-RPC over stdio 规范直接实现所需子集（不是私有 RPC），
//! 决定记录在 `docs/features/gemini-acp/design.md` §5。
//!
//! 三条硬约束：
//! - 单帧上限 [`MAX_FRAME_BYTES`]；超限与非法 UTF-8 / 非法 JSON 一律判为坏帧，
//!   连接显式失败（设计稿 A1）。
//! - 任意一方（请求 / 通知）都不会阻塞另一条管道：读线程只做分发与最小状态更新，
//!   需要等用户答复的权限请求由会话层暂存，读线程继续消费后续帧。
//! - 子进程在 Unix 上独立进程组、Windows 上按进程树回收；只回收本连接自己派生的
//!   进程，绝不按进程名杀用户自己启动的 CLI。

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

/// 单帧上限。ACP 的流式分块远小于它；一个 4 MiB 的「一帧」几乎必然是坏帧或
/// 恶意输出，继续攒内存只会把壳一起拖垮。
pub(crate) const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
/// stderr 只在内存里留最后若干行，用于本地排障；**不向前端与日志输出正文**
///（可能含令牌、授权 URL 查询串或工具输出，见设计稿 §2.2）。
const STDERR_TAIL_LINES: usize = 40;

#[derive(Debug, Clone)]
pub(crate) struct RpcError {
    pub(crate) code: i64,
    pub(crate) message: String,
}

impl RpcError {
    pub(crate) fn transport(message: impl Into<String>) -> Self {
        Self {
            code: 0,
            message: message.into(),
        }
    }

    pub(crate) fn unsupported(method: &str) -> Self {
        Self {
            code: -32601,
            message: format!("应用暂不支持该操作：{method}"),
        }
    }
}

/// 解析后的协议帧。响应 id 只接受无符号整数：请求 id 由本客户端生成，
/// agent 只能回同一个 id。
#[derive(Debug)]
pub(crate) enum Frame {
    Response {
        id: u64,
        result: Result<Value, RpcError>,
    },
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
}

/// 读线程对 agent 请求的答复：`None` 表示由会话层稍后显式答复
///（权限请求），`Some` 立即写回。
pub(crate) enum Reply {
    Later,
    Now(Result<Value, RpcError>),
}

pub(crate) type Handler = Arc<dyn Fn(&Frame) -> Reply + Send + Sync>;
pub(crate) type ExitHook = Arc<dyn Fn(String) + Send + Sync>;

pub(crate) fn parse_frame(line: &str) -> Result<Frame, String> {
    let value: Value = serde_json::from_str(line)
        .map_err(|error| format!("CLI 返回格式异常（非有效 JSON）：{error}"))?;
    let object = value
        .as_object()
        .ok_or_else(|| "CLI 返回格式异常（应为 JSON 对象）".to_string())?;
    let id = object.get("id");
    let method = object.get("method").and_then(Value::as_str);
    match (id, method) {
        (Some(id), Some(method)) => Ok(Frame::Request {
            id: id.clone(),
            method: method.to_string(),
            params: object.get("params").cloned().unwrap_or(Value::Null),
        }),
        (Some(id), None) => {
            let id = id
                .as_u64()
                .ok_or_else(|| "响应 id 不是无符号整数".to_string())?;
            if let Some(error) = object.get("error") {
                Ok(Frame::Response {
                    id,
                    result: Err(RpcError {
                        code: error.get("code").and_then(Value::as_i64).unwrap_or(0),
                        message: error
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("CLI 返回了没有说明的错误")
                            .to_string(),
                    }),
                })
            } else if let Some(result) = object.get("result") {
                Ok(Frame::Response {
                    id,
                    result: Ok(result.clone()),
                })
            } else {
                Err("响应既没有 result 也没有 error".to_string())
            }
        }
        (None, Some(method)) => Ok(Frame::Notification {
            method: method.to_string(),
            params: object.get("params").cloned().unwrap_or(Value::Null),
        }),
        (None, None) => Err("帧既没有 id 也没有 method".to_string()),
    }
}

/// 读一行；上限 [`MAX_FRAME_BYTES`]，兼容 CRLF，且按字节切行（UTF-8 多字节
/// 序列里不可能出现 `\n`，因此分块读取不会把字符切断）。
pub(crate) fn read_frame_line<R: BufRead>(reader: &mut R) -> std::io::Result<Option<String>> {
    let mut buffer: Vec<u8> = Vec::new();
    loop {
        let (found, consumed) = {
            let available = reader.fill_buf()?;
            if available.is_empty() {
                if buffer.is_empty() {
                    return Ok(None);
                }
                break;
            }
            match available.iter().position(|byte| *byte == b'\n') {
                Some(position) => {
                    buffer.extend_from_slice(&available[..position]);
                    (true, position + 1)
                }
                None => {
                    buffer.extend_from_slice(available);
                    (false, available.len())
                }
            }
        };
        reader.consume(consumed);
        if buffer.len() > MAX_FRAME_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("单帧超过 {MAX_FRAME_BYTES} 字节"),
            ));
        }
        if found {
            break;
        }
    }
    if buffer.last() == Some(&b'\r') {
        buffer.pop();
    }
    String::from_utf8(buffer).map(Some).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "CLI 返回内容编码无效（非 UTF-8）",
        )
    })
}

struct Shared {
    pending: Mutex<HashMap<u64, Waiting>>,
    closed: AtomicBool,
    next_id: AtomicU64,
    stderr: Mutex<Vec<String>>,
}

struct Waiting {
    session: Option<String>,
    sender: SyncSender<Result<Value, RpcError>>,
}

#[cfg(windows)]
type Tree = std::os::windows::io::OwnedHandle;
#[cfg(not(windows))]
type Tree = ();

#[cfg(windows)]
fn managed_tree(child: &Child) -> std::io::Result<Tree> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    // SAFETY: the new job is unnamed and unshared, and the owned handles stay valid across calls.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let owned = Tree::from_raw_handle(job);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
        ) == 0
            || AssignProcessToJobObject(job, child.as_raw_handle()) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        Ok(owned)
    }
}

#[cfg(not(windows))]
fn managed_tree(_: &Child) -> std::io::Result<Tree> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
type ReplyObserver = Box<dyn Fn(&Value, &Result<Value, RpcError>) + Send>;

/// 一条受管子进程连接。命令面只经它发请求 / 通知 / 权限答复。
pub(crate) struct AgentChild {
    shared: Arc<Shared>,
    writer: Arc<Mutex<Option<ChildStdin>>>,
    child: Mutex<Child>,
    tree: Option<Mutex<Option<Tree>>>,
    threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
    shutdown: Mutex<bool>,
    #[cfg(test)]
    reply_observer: Mutex<Option<ReplyObserver>>,
}

impl AgentChild {
    /// 启动 CLI 并接入 stdio。`args` 由调用方给定（本仓固定 `agy acp`），
    /// 工作目录是用户选定的项目根；API key 不随子进程继承，避免替代个人套餐登录。
    pub(crate) fn spawn(
        program: &Path,
        args: &[&str],
        cwd: &Path,
        handler: Handler,
        on_exit: ExitHook,
    ) -> Result<Arc<Self>, String> {
        Self::spawn_inner(program, args, cwd, handler, on_exit, false)
    }

    pub(super) fn spawn_managed(
        program: &Path,
        args: &[&str],
        cwd: &Path,
        handler: Handler,
        on_exit: ExitHook,
    ) -> Result<Arc<Self>, String> {
        Self::spawn_inner(program, args, cwd, handler, on_exit, true)
    }

    fn spawn_inner(
        program: &Path,
        args: &[&str],
        cwd: &Path,
        handler: Handler,
        on_exit: ExitHook,
        managed: bool,
    ) -> Result<Arc<Self>, String> {
        let mut command = std::process::Command::new(program);
        command
            .args(args)
            .current_dir(cwd)
            .env_remove("GEMINI_API_KEY")
            .env_remove("GOOGLE_API_KEY")
            .env_remove("GOOGLE_APPLICATION_CREDENTIALS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        crate::shell::process::quiet(&mut command);
        crate::shell::process::isolate_process(&mut command);
        crate::shell::node_options::apply_to(&mut command);
        let mut child = command
            .spawn()
            .map_err(|error| format!("无法启动 CLI（{}）：{error}", program.display()))?;
        let tree = if managed {
            match managed_tree(&child) {
                Ok(tree) => Some(Mutex::new(Some(tree))),
                Err(error) => {
                    crate::shell::process::terminate_process_group(&mut child);
                    return Err(format!("ACP Job Object: {error}"));
                }
            }
        } else {
            None
        };
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "CLI 标准输入不可用".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "CLI 标准输出不可用".to_string())?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| "CLI 标准错误不可用".to_string())?;
        let shared = Arc::new(Shared {
            pending: Mutex::new(HashMap::new()),
            closed: AtomicBool::new(false),
            next_id: AtomicU64::new(0),
            stderr: Mutex::new(Vec::new()),
        });
        let writer = Arc::new(Mutex::new(Some(stdin)));
        let mut threads = Vec::new();

        let reader_shared = Arc::clone(&shared);
        let reader_writer = Arc::clone(&writer);
        let reader_exit = Arc::clone(&on_exit);
        let reader = std::thread::Builder::new()
            .name("acp-reader".to_string())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                let reason = loop {
                    match read_frame_line(&mut reader) {
                        Ok(Some(line)) => {
                            if line.trim().is_empty() {
                                continue;
                            }
                            match parse_frame(&line) {
                                Ok(Frame::Response { id, result }) => {
                                    let waiting = crate::lock(&reader_shared.pending).remove(&id);
                                    if let Some(waiting) = waiting {
                                        let _ = waiting.sender.send(result);
                                    }
                                }
                                Ok(frame) => match handler(&frame) {
                                    Reply::Later => {}
                                    Reply::Now(result) => {
                                        if let Frame::Request { id, .. } = &frame {
                                            let _ = write_value(
                                                &reader_writer,
                                                &reply_value(id, result),
                                            );
                                        }
                                    }
                                },
                                Err(error) => break format!("协议帧无法解析：{error}"),
                            }
                        }
                        Ok(None) => break "CLI 已关闭输出".to_string(),
                        Err(error) => break format!("读取 CLI 输出失败：{error}"),
                    }
                };
                let already_closing = reader_shared.closed.swap(true, Ordering::SeqCst);
                fail_pending(&reader_shared, &reason);
                // The owner reports the actual operation result when it closes the CLI.
                if !already_closing {
                    reader_exit(reason);
                }
            })
            .map_err(|error| format!("无法启动协议读线程：{error}"))?;
        threads.push(reader);

        let stderr_shared = Arc::clone(&shared);
        let stderr_thread = std::thread::Builder::new()
            .name("acp-stderr".to_string())
            .spawn(move || {
                let mut reader = BufReader::new(stderr);
                let mut line = Vec::new();
                loop {
                    line.clear();
                    match reader.read_until(b'\n', &mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let text = String::from_utf8_lossy(&line).trim_end().to_string();
                            if text.is_empty() {
                                continue;
                            }
                            let mut tail = crate::lock(&stderr_shared.stderr);
                            tail.push(text);
                            if tail.len() > STDERR_TAIL_LINES {
                                tail.remove(0);
                            }
                        }
                    }
                }
            })
            .map_err(|error| format!("无法启动诊断读线程：{error}"))?;
        threads.push(stderr_thread);

        let agent = Arc::new(Self {
            shared,
            writer,
            child: Mutex::new(child),
            tree,
            threads: Mutex::new(threads),
            shutdown: Mutex::new(false),
            #[cfg(test)]
            reply_observer: Mutex::new(None),
        });
        if managed {
            let watched = agent.clone();
            if let Err(error) = std::thread::Builder::new()
                .name("acp-frontend-watch".into())
                .spawn(move || loop {
                    if watched.is_closed() {
                        watched.close();
                        break;
                    }
                    if !matches!(crate::lock(&watched.child).try_wait(), Ok(None)) {
                        let unexpected = !watched.shared.closed.swap(true, Ordering::SeqCst);
                        watched.stop_managed_tree();
                        if unexpected {
                            on_exit("ACP frontend exited".into());
                        }
                        watched.close();
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(40));
                })
            {
                agent.close();
                return Err(error.to_string());
            }
        }
        Ok(agent)
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::SeqCst)
    }

    #[cfg(all(test, unix))]
    pub(crate) fn pid(&self) -> u32 {
        crate::lock(&self.child).id()
    }

    /// 发请求并等响应。`timeout = None` 表示一直等到响应、连接关闭或显式关闭；
    /// 轮次请求用它——`session/prompt` 的合法耗时没有上限。
    pub(crate) fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Option<Duration>,
    ) -> Result<Value, RpcError> {
        let id = self.shared.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        let (sender, receiver) = mpsc::sync_channel(1);
        {
            let mut pending = crate::lock(&self.shared.pending);
            if self.is_closed() {
                return Err(RpcError::transport("CLI 连接已断开"));
            }
            let session = params
                .get("sessionId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            pending.insert(id, Waiting { session, sender });
        }
        let payload = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        if let Err(error) = write_value(&self.writer, &payload) {
            crate::lock(&self.shared.pending).remove(&id);
            return Err(RpcError::transport(error));
        }
        let result = match timeout {
            Some(limit) => receiver.recv_timeout(limit).unwrap_or_else(|error| {
                Err(match error {
                    mpsc::RecvTimeoutError::Timeout => RpcError::transport(format!(
                        "等待 CLI 响应超时（{method}，{}s）",
                        limit.as_secs()
                    )),
                    mpsc::RecvTimeoutError::Disconnected => RpcError::transport("CLI 连接已断开"),
                })
            }),
            None => receiver
                .recv()
                .unwrap_or_else(|_| Err(RpcError::transport("CLI 连接已断开"))),
        };
        crate::lock(&self.shared.pending).remove(&id);
        result
    }

    pub(crate) fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        write_value(
            &self.writer,
            &json!({ "jsonrpc": "2.0", "method": method, "params": params }),
        )
    }

    pub(super) fn fail_session(&self, remote: &str) {
        crate::lock(&self.shared.pending)
            .retain(|_, waiting| waiting.session.as_deref() != Some(remote));
    }

    pub(super) fn stop_managed_tree(&self) {
        if let Some(tree) = &self.tree {
            self.shared.closed.store(true, Ordering::SeqCst);
            crate::lock(tree).take();
            fail_pending(&self.shared, "ACP frontend closed");
        }
    }

    #[cfg(test)]
    pub(super) fn observe_replies(
        &self,
        observe: impl Fn(&Value, &Result<Value, RpcError>) + Send + 'static,
    ) {
        *crate::lock(&self.reply_observer) = Some(Box::new(observe));
    }

    /// 答复 agent 发起的请求（权限请求）。按连接代次与请求 id 只应答一次，
    /// 由会话层保证；这里只写帧。
    pub(crate) fn respond(
        &self,
        id: &Value,
        result: Result<Value, RpcError>,
    ) -> Result<(), String> {
        #[cfg(test)]
        if let Some(observe) = crate::lock(&self.reply_observer).as_ref() {
            observe(id, &result);
        }
        write_value(&self.writer, &reply_value(id, result))
    }

    /// 回收本连接自己派生的进程组，并等读线程收尾。返回值如实描述结果，
    /// `StillAlive` / `Unknown` 都不是「已停止」。
    pub(crate) fn close(&self) -> String {
        {
            let mut done = crate::lock(&self.shutdown);
            if *done {
                return "已关闭".to_string();
            }
            *done = true;
        }
        self.shared.closed.store(true, Ordering::SeqCst);
        self.stop_managed_tree();
        crate::lock(&self.writer).take();
        let outcome = {
            let mut child = crate::lock(&self.child);
            if self.tree.is_some() {
                let _ = child.wait();
                "已停止".to_owned()
            } else {
                match crate::shell::process::terminate_process_group(&mut child) {
                    crate::shell::process::GroupStopOutcome::Stopped => "已停止".to_string(),
                    crate::shell::process::GroupStopOutcome::StillAlive => {
                        "CLI 进程仍在运行，请手动结束它".to_string()
                    }
                    crate::shell::process::GroupStopOutcome::Unknown(reason) => {
                        format!("无法确认 CLI 进程已停止：{reason}")
                    }
                }
            }
        };
        fail_pending(&self.shared, "CLI 连接已关闭");
        let threads: Vec<_> = crate::lock(&self.threads).drain(..).collect();
        for thread in threads {
            let _ = thread.join();
        }
        outcome
    }
}

fn reply_value(id: &Value, result: Result<Value, RpcError>) -> Value {
    match result {
        Ok(value) => json!({ "jsonrpc": "2.0", "id": id, "result": value }),
        Err(error) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": error.code, "message": error.message },
        }),
    }
}

fn write_value(writer: &Mutex<Option<ChildStdin>>, value: &Value) -> Result<(), String> {
    let mut guard = crate::lock(writer);
    let Some(stdin) = guard.as_mut() else {
        return Err("CLI 连接已关闭".to_string());
    };
    let mut line = serde_json::to_vec(value).map_err(|error| format!("消息序列化失败：{error}"))?;
    line.push(b'\n');
    stdin
        .write_all(&line)
        .and_then(|_| stdin.flush())
        .map_err(|error| format!("发送消息给 CLI 失败：{error}"))
}

fn fail_pending(shared: &Shared, reason: &str) {
    let pending: Vec<_> = crate::lock(&shared.pending)
        .drain()
        .map(|(_, waiting)| waiting.sender)
        .collect();
    for sender in pending {
        let _ = sender.send(Err(RpcError::transport(reason)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn response_ids_must_be_numeric() {
        assert!(parse_frame(r#"{"jsonrpc":"2.0","id":"abc","result":{}}"#).is_err());
        assert!(parse_frame(r#"{"jsonrpc":"2.0","id":7,"result":{}}"#).is_ok());
    }

    #[test]
    fn error_response_keeps_code_and_message() {
        let frame = parse_frame(
            r#"{"jsonrpc":"2.0","id":3,"error":{"code":-32000,"message":"auth required"}}"#,
        )
        .expect("frame");
        match frame {
            Frame::Response {
                id,
                result: Err(error),
            } => {
                assert_eq!(id, 3);
                assert_eq!(error.code, -32000);
                assert_eq!(error.message, "auth required");
            }
            other => panic!("unexpected frame: {other:?}"),
        }
    }

    #[test]
    fn notifications_have_no_id() {
        let frame = parse_frame(
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1"}}"#,
        )
        .expect("frame");
        assert!(matches!(frame, Frame::Notification { .. }));
    }

    #[test]
    fn lines_are_bounded_and_crlf_tolerant() {
        let mut reader = Cursor::new(b"{\"a\":1}\r\nnext\n".to_vec());
        assert_eq!(
            read_frame_line(&mut reader).expect("line").as_deref(),
            Some("{\"a\":1}")
        );
        assert_eq!(
            read_frame_line(&mut reader).expect("line").as_deref(),
            Some("next")
        );
        assert!(read_frame_line(&mut reader).expect("eof").is_none());

        let oversized = vec![b'x'; MAX_FRAME_BYTES + 1];
        let mut reader = Cursor::new(oversized);
        assert!(read_frame_line(&mut reader).is_err());
    }

    #[test]
    fn invalid_utf8_is_rejected() {
        let mut reader = Cursor::new(vec![0xff, 0xfe, b'\n']);
        assert!(read_frame_line(&mut reader).is_err());
    }

    #[test]
    fn trailing_line_without_newline_is_returned() {
        let mut reader = Cursor::new(b"no-newline".to_vec());
        assert_eq!(
            read_frame_line(&mut reader).expect("line").as_deref(),
            Some("no-newline")
        );
        assert!(read_frame_line(&mut reader).expect("eof").is_none());
    }
}
