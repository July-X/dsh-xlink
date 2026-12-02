//! 开发版原型：DSH 会话仅通过现役鉴权桥发送一轮文本，进程与取消仍由 Broker 管理。
use std::collections::HashSet;
use std::io::Write;
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use tauri::AppHandle;

use super::broker;
use crate::openai::http::{self, RequestHead};

pub(crate) const ROUTE: &str = "/v1/acp/native-turn";
static APP: OnceLock<AppHandle> = OnceLock::new();
static ACTIVE: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

pub(crate) fn enabled() -> bool {
    cfg!(debug_assertions)
        && std::env::var("DSH_XLINK_ACP_NATIVE").as_deref() == Ok("1")
        && std::env::var_os("DSH_XLINK_ACP_NATIVE_PROJECT")
            .is_some_and(|path| PathBuf::from(path).is_absolute())
}

pub(crate) fn configure(app: &AppHandle) {
    if enabled() {
        let _ = APP.set(app.clone());
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Turn {
    session_id: String,
    cwd: String,
    text: String,
    resume: bool,
}

fn validate(turn: &Turn, allowed: PathBuf) -> Option<PathBuf> {
    let cwd = PathBuf::from(&turn.cwd);
    if turn.session_id.is_empty()
        || turn.session_id.len() > 128
        || turn.text.trim().is_empty()
        || turn.text.len() > 64 * 1024
        || !cwd.is_absolute()
        || !allowed.is_absolute()
    {
        return None;
    }
    let cwd = cwd.canonicalize().ok()?;
    (cwd.is_dir() && cwd == allowed.canonicalize().ok()?).then_some(cwd)
}

pub(crate) fn serve(
    stream: &mut TcpStream,
    request: &RequestHead,
    scope: &str,
    shutdown: &AtomicBool,
) {
    let reply = |stream: &mut TcpStream, status, code| {
        let _ = http::write_response(
            stream,
            status,
            "application/json",
            &json!({"error": code}).to_string(),
        );
    };
    let Some(app) = APP
        .get()
        .filter(|_| enabled() && scope.starts_with("dsh:") && !shutdown.load(Ordering::SeqCst))
    else {
        return reply(stream, 403, "disabled");
    };
    let parsed = http::read_body(stream, request, 128 * 1024)
        .ok()
        .and_then(|body| serde_json::from_slice::<Turn>(&body).ok());
    let Some(turn) = parsed else {
        return reply(stream, 400, "invalid_request");
    };
    let allowed = std::env::var_os("DSH_XLINK_ACP_NATIVE_PROJECT").map(PathBuf::from);
    let Some(project) = allowed.and_then(|allowed| validate(&turn, allowed)) else {
        return reply(stream, 403, "project_not_allowed");
    };
    let binding = format!(
        "{}{}",
        broker::NATIVE_PREFIX,
        crate::shell::digest::hex(Sha256::digest(
            serde_json::to_vec(&(scope, &turn.session_id)).expect("two strings"),
        ))
    );
    let active = ACTIVE.get_or_init(Mutex::default);
    if !crate::lock(active).insert(binding.clone()) {
        return reply(stream, 409, "busy");
    }
    if let Err(error) = broker::open_native(
        app,
        &binding,
        project.to_string_lossy().into_owned(),
        turn.resume,
    ) {
        crate::shell::shell_events::record("acp-native", &error);
        reply(stream, 409, "cannot_open");
    } else {
        let stop = run_turn(stream, app, &binding, &turn.text, shutdown);
        let closed = broker::close_session(app, &binding);
        if let Err(error) = &closed {
            crate::shell::shell_events::record("acp-native", error);
        }
        crate::lock(active).remove(&binding);
        if let Some(stop) = stop {
            let _ = writeln!(
                stream,
                "{}",
                json!({"stop": if closed.is_ok() { &stop } else { "error" }})
            );
        }
        return;
    }
    crate::lock(active).remove(&binding);
}

fn run_turn(
    stream: &mut TcpStream,
    app: &AppHandle,
    id: &str,
    text: &str,
    shutdown: &AtomicBool,
) -> Option<String> {
    if stream
        .set_read_timeout(Some(Duration::from_millis(40)))
        .is_err()
        || stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .is_err()
    {
        return None;
    }
    let gone = |stream: &TcpStream| {
        shutdown.load(Ordering::SeqCst)
            || !matches!(stream.peek(&mut [0]), Err(error) if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut))
    };
    http::write_stream_start(stream, "application/x-ndjson").ok()?;
    let mut started = false;
    let mut sent = 0;
    // shortcut: 固定轮次时限；正式版再区分握手与长任务超时。
    let deadline = Instant::now() + Duration::from_secs(120);
    while !gone(stream) && Instant::now() < deadline {
        let (status, output, reason) = broker::native_state(app, id);
        if let Some(delta) = output.get(sent..).filter(|s| !s.is_empty()) {
            if writeln!(stream, "{}", json!({"text": delta})).is_err() {
                break;
            }
            sent = output.len();
        }
        match status.as_str() {
            "opening" | "prompting" => {}
            "idle" if !started => {
                if broker::prompt(app, id, text).is_err() {
                    break;
                }
                started = true;
            }
            "idle" => return Some(reason.unwrap_or_else(|| "error".into())),
            "needs_login" => return reason,
            _ => break,
        }
    }
    if started && broker::stop(app, id).is_ok() {
        let deadline = Instant::now() + Duration::from_secs(16);
        while broker::native_state(app, id).0 == "stopping" && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(40));
        }
    }
    Some("error".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_must_be_the_explicitly_allowed_absolute_directory() {
        let allowed =
            std::env::temp_dir().join(format!("acp-native-{:016x}", rand::random::<u64>()));
        std::fs::create_dir(&allowed).unwrap();
        let mut turn = Turn {
            session_id: "sample".into(),
            cwd: allowed.to_string_lossy().into_owned(),
            text: "first".into(),
            resume: false,
        };
        assert!(validate(&turn, allowed.clone()).is_some());
        assert!(validate(&turn, std::env::temp_dir()).is_none());
        turn.cwd = ".".into();
        assert!(validate(&turn, allowed.clone()).is_none());
        std::fs::remove_dir(&allowed).unwrap();
    }
}
