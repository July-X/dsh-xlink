//! DSH 工作台经鉴权桥使用官方 CLI，进程与取消仍由 Broker 管理。
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::AppHandle;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use super::broker;
use crate::openai::http::{self, RequestHead};

pub(crate) const ROUTE: &str = "/v1/acp/native-turn";
static APP: OnceLock<AppHandle> = OnceLock::new();
static PROJECTS: OnceLock<Mutex<HashMap<String, PathBuf>>> = OnceLock::new();
static ACTIVE: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
static CONFIRMING: Mutex<()> = Mutex::new(());

pub(crate) fn configure(app: &AppHandle) {
    let _ = APP.set(app.clone());
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Turn {
    session_id: String,
    cwd: String,
    resume: bool,
    action: Action,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Models {},
    Prompt {
        text: String,
        model: Option<String>,
        thought: Option<String>,
        mode: Option<String>,
        #[serde(default)]
        images: Vec<broker::NativeImage>,
    },
}

struct TurnChoice<'a> {
    model: Option<&'a str>,
    thought: Option<&'a str>,
    mode: Option<&'a str>,
    images: &'a [broker::NativeImage],
}

fn validate(turn: &Turn) -> Option<PathBuf> {
    let cwd = Path::new(&turn.cwd);
    if turn.session_id.is_empty()
        || turn.session_id.len() > 128
        || !cwd.is_absolute()
        || turn.cwd.chars().any(char::is_control)
        || match &turn.action {
            Action::Models {} => false,
            Action::Prompt {
                text,
                model,
                thought,
                mode,
                images,
            } => {
                (text.trim().is_empty() && images.is_empty())
                    || text.len() > 64 * 1024
                    || images.len() > 4
                    || images.iter().any(|image| {
                        image.data.is_empty()
                            || image.data.len() > 8 * 1024 * 1024
                            || !matches!(
                                image.mime_type.as_str(),
                                "image/png" | "image/jpeg" | "image/webp" | "image/gif"
                            )
                    })
                    || model
                        .as_deref()
                        .is_some_and(|value| value.is_empty() || value.len() > 512)
                    || thought
                        .as_deref()
                        .is_some_and(|value| value.is_empty() || value.len() > 64)
                    || mode
                        .as_deref()
                        .is_some_and(|value| value.is_empty() || value.len() > 64)
            }
        }
    {
        return None;
    }
    let canonical = cwd.canonicalize().ok()?;
    let path = canonical.to_str()?;
    (canonical.is_dir() && canonical.parent().is_some() && !path.chars().any(char::is_control))
        .then_some(canonical)
}

fn confirm_with(app: &AppHandle, title: &str, message: String, ok: &str, cancel: &str) -> bool {
    app.dialog()
        .message([title, "", &message].join("\n"))
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            ok.into(),
            cancel.into(),
        ))
        .blocking_show()
}

fn confirm(app: &AppHandle, title: &str, message: String) -> bool {
    confirm_with(app, title, message, "同意并继续", "取消")
}

fn prepare(
    app: &AppHandle,
    binding: &str,
    project: &Path,
    shutdown: &AtomicBool,
) -> Result<(), &'static str> {
    let projects = PROJECTS.get_or_init(Mutex::default);
    let authorized = || {
        crate::lock(projects)
            .get(binding)
            .is_some_and(|path| path == project)
    };
    let remembered = broker::project_remembered(app, project);
    if (authorized() || remembered) && broker::configured_program(app).is_some() {
        return Ok(());
    }
    let _guard = CONFIRMING.try_lock().map_err(|_| "busy")?;
    if broker::configured_program(app).is_none() {
        let candidate = super::verify::discover_program().ok_or("cli_missing")?;
        if !confirm(
            app,
            "确认 Antigravity CLI",
            [
                "只在确认程序来自 Google 官方安装渠道后继续。".into(),
                String::new(),
                candidate.display().to_string(),
            ]
            .join("\n"),
        ) {
            return Err("consent_denied");
        }
        if shutdown.load(Ordering::SeqCst) {
            return Err("disabled");
        }
        let path = candidate.to_str().ok_or("cli_missing")?.to_owned();
        broker::set_cli_path(app, Some(path)).map_err(|_| "cannot_save_cli")?;
    }
    if !authorized() && !remembered {
        let message = [format!("项目：{}", display_path(project)), String::new(),
            "官方 Antigravity 会在此项目目录下运行，可能会读取或修改文件、执行命令，并将内容发送给 Google 服务。应用无法逐次拦截 CLI 自行执行的操作；请仅选择不含敏感数据的项目目录。".into()].join("\n");
        if !confirm(app, "允许 Antigravity 使用此项目？", message) {
            return Err("consent_denied");
        }
        if shutdown.load(Ordering::SeqCst) {
            return Err("disabled");
        }
        let remember = confirm_with(app, "记住此项目？", [format!("项目：{}", display_path(project)), String::new(),
            "记住后，下次启动不再弹出项目确认；官方 Antigravity 仍可能读取或修改此项目。可在「设置 → 实验 → Gemini · Antigravity」里清除。".into()].join("\n"),
            "记住此项目", "仅本次");
        if remember {
            if let Err(error) = broker::remember_project(app, project) {
                crate::shell::shell_events::record(
                    "acp-native",
                    &format!("记住 Gemini 项目授权失败：{error}"),
                );
            }
        }
        crate::lock(projects).insert(binding.to_owned(), project.to_path_buf());
    }
    Ok(())
}

/** Windows canonicalize 会带 `\\?\` 前缀；弹窗给人看，去掉它。 */
fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        text.into_owned()
    }
}

pub(crate) fn serve(
    stream: &mut TcpStream,
    request: &RequestHead,
    scope: &str,
    shutdown: &AtomicBool,
) {
    let reply = |stream: &mut TcpStream, status, data: Value| {
        let _ = http::write_response(stream, status, "application/json", &data.to_string());
    };
    let Some(app) = APP
        .get()
        .filter(|_| scope.starts_with("dsh:") && !shutdown.load(Ordering::SeqCst))
    else {
        return reply(stream, 403, json!({"error": "disabled"}));
    };
    let parsed = http::read_body(stream, request, 24 * 1024 * 1024)
        .ok()
        .and_then(|body| serde_json::from_slice::<Turn>(&body).ok());
    let Some(turn) = parsed else {
        return reply(stream, 400, json!({"error": "invalid_request"}));
    };
    let Some(project) = validate(&turn) else {
        return reply(stream, 400, json!({"error": "invalid_project"}));
    };
    let binding = format!(
        "{}{}",
        broker::NATIVE_PREFIX,
        crate::shell::digest::hex(Sha256::digest(
            serde_json::to_vec(&(scope, &turn.session_id)).expect("two strings")
        ))
    );
    let active = ACTIVE.get_or_init(Mutex::default);
    if !crate::lock(active).insert(binding.clone()) {
        return reply(stream, 409, json!({"error": "busy"}));
    }
    if stream
        .set_read_timeout(Some(Duration::from_millis(40)))
        .is_err()
        || stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .is_err()
    {
        crate::lock(active).remove(&binding);
        return;
    }
    let result = (|| {
        prepare(app, &binding, &project, shutdown)?;
        if disconnected(stream, shutdown) {
            return Err("disabled");
        }
        broker::open_native(
            app,
            &binding,
            project.to_string_lossy().into_owned(),
            turn.resume,
        )
        .map_err(|error| {
            crate::shell::shell_events::record("acp-native", &error);
            "cannot_open"
        })?;
        let outcome = match &turn.action {
            Action::Prompt {
                text,
                model,
                thought,
                mode,
                images,
            } => run_turn(
                stream,
                app,
                &binding,
                text,
                TurnChoice {
                    model: model.as_deref(),
                    thought: thought.as_deref(),
                    mode: mode.as_deref(),
                    images,
                },
                shutdown,
            )
            .map(|stop| json!({"stop": stop})),
            Action::Models {} => Some(model_request(stream, app, &binding, shutdown)),
        };
        let closed = broker::close_session(app, &binding);
        if let Err(error) = &closed {
            crate::shell::shell_events::record("acp-native", error);
        }
        Ok(outcome.map(|value| {
            if closed.is_ok() {
                value
            } else if matches!(turn.action, Action::Prompt { .. }) {
                json!({"stop":"error"})
            } else {
                json!({"error":"cannot_open"})
            }
        }))
    })();
    crate::lock(active).remove(&binding);
    match result {
        Ok(Some(value)) if matches!(turn.action, Action::Prompt { .. }) => {
            let _ = writeln!(stream, "{value}");
        }
        Ok(Some(value)) => reply(stream, 200, value),
        Ok(None) => {}
        Err(code) => reply(stream, 409, json!({"error": code})),
    }
}

fn disconnected(stream: &TcpStream, shutdown: &AtomicBool) -> bool {
    shutdown.load(Ordering::SeqCst)
        || !matches!(stream.peek(&mut [0]), Err(error)
        if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut))
}

fn model_request(
    stream: &TcpStream,
    app: &AppHandle,
    binding: &str,
    shutdown: &AtomicBool,
) -> Value {
    let deadline = Instant::now() + Duration::from_secs(90);
    while !disconnected(stream, shutdown) && Instant::now() < deadline {
        match broker::native_state(app, binding).0.as_str() {
            "opening" => {}
            "needs_login" => return json!({"error":"needs_login"}),
            "idle" => {
                let result = broker::native_models(app, binding);
                if let Err(error) = &result {
                    crate::shell::shell_events::record("acp-native", error);
                }
                return result.unwrap_or_else(|_| json!({"error":"model_unavailable"}));
            }
            _ => break,
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    json!({"error":"cannot_open"})
}

fn run_turn(
    stream: &mut TcpStream,
    app: &AppHandle,
    id: &str,
    text: &str,
    choice: TurnChoice<'_>,
    shutdown: &AtomicBool,
) -> Option<String> {
    http::write_stream_start(stream, "application/x-ndjson").ok()?;
    let mut started = false;
    let mut sent = 0;
    // 工具型模型（Orchestrator 等）会连续读取/搜索项目，单轮放宽到 10 分钟；用户可随时停止。
    let deadline = Instant::now() + Duration::from_secs(600);
    while !disconnected(stream, shutdown) && Instant::now() < deadline {
        let (status, output, reason) = broker::native_state(app, id);
        if let Some(delta) = output.get(sent..).filter(|s| !s.is_empty()) {
            if writeln!(stream, "{}", json!({"text": delta})).is_err() {
                break;
            }
            sent = output.len();
        }
        match status.as_str() {
            "opening" | "prompting" | "awaiting_permission" => {}
            "idle" if !started => {
                let updates = match broker::native_updates(
                    app,
                    id,
                    choice.model,
                    choice.thought,
                    choice.mode,
                ) {
                    Ok(updates) => updates,
                    Err(error) => {
                        crate::shell::shell_events::record("acp-native", &error);
                        return Some("model_unavailable".into());
                    }
                };
                for (config_id, value) in updates {
                    if let Err(error) = broker::set_config(app, id, &config_id, &value) {
                        crate::shell::shell_events::record("acp-native", &error);
                        return Some("model_unavailable".into());
                    }
                }
                if disconnected(stream, shutdown) {
                    break;
                }
                if broker::prompt_with_images(app, id, text, choice.images).is_err() {
                    break;
                }
                started = true;
            }
            "idle" => return Some(reason.unwrap_or_else(|| "error".into())),
            "needs_login" => return reason,
            _ => break,
        }
        std::thread::sleep(Duration::from_millis(15));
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
    fn consent_dialogs_hide_windows_verbatim_prefixes() {
        assert_eq!(
            super::display_path(Path::new(r"\\?\C:\workdir\dsh-xlink")),
            r"C:\workdir\dsh-xlink"
        );
        assert_eq!(
            super::display_path(Path::new(r"\\?\UNC\server\share")),
            r"\\server\share"
        );
        assert_eq!(
            super::display_path(Path::new(r"C:\workdir\dsh-xlink")),
            r"C:\workdir\dsh-xlink"
        );
    }

    #[test]
    fn selects_only_absolute_existing_projects_and_excludes_prompt_fields_from_model_requests() {
        let dir = std::env::temp_dir().join(format!("xlink-acp-{:016x}", rand::random::<u64>()));
        std::fs::create_dir(&dir).unwrap();
        let mut wire =
            json!({"sessionId":"probe", "cwd":dir, "resume":false, "action":{"action":"models"}});
        assert!(validate(&serde_json::from_value(wire.clone()).unwrap()).is_some());
        wire["text"] = json!("this must not reach the CLI");
        assert!(serde_json::from_value::<Turn>(wire.clone()).is_err());
        assert!(serde_json::from_value::<Turn>(json!({"sessionId":"probe", "cwd":dir, "resume":false, "action":{"action":"models", "text":"bad"}})).is_err());
        wire.as_object_mut().unwrap().remove("text");
        wire["action"] = json!({"action":"prompt","text":"hello"});
        assert!(validate(&serde_json::from_value(wire.clone()).unwrap()).is_some());
        wire["action"] = json!({"action":"prompt","text":"hello","images":[{"mimeType":"image/png","data":"abc"}]});
        assert!(validate(&serde_json::from_value(wire.clone()).unwrap()).is_some());
        wire["action"] =
            json!({"action":"prompt","text":"","images":[{"mimeType":"image/png","data":"abc"}]});
        assert!(validate(&serde_json::from_value(wire.clone()).unwrap()).is_some());
        wire["action"] = json!({"action":"prompt","text":"","images":[]});
        assert!(validate(&serde_json::from_value(wire.clone()).unwrap()).is_none());
        wire["action"] = json!({"action":"prompt","text":"hello","images":[{"mimeType":"image/bmp","data":"abc"}]});
        assert!(validate(&serde_json::from_value(wire.clone()).unwrap()).is_none());
        wire["action"] = json!({"action":"prompt","text":"hello","mode":"plan"});
        assert!(validate(&serde_json::from_value(wire.clone()).unwrap()).is_some());
        wire["action"] = json!({"action":"prompt","text":"hello","mode":""});
        assert!(validate(&serde_json::from_value(wire.clone()).unwrap()).is_none());
        wire["action"] = json!({"action":"prompt","text":"hello"});
        wire["cwd"] = json!(".");
        assert!(validate(&serde_json::from_value(wire).unwrap()).is_none());
        std::fs::remove_dir(dir).unwrap();
    }
}
