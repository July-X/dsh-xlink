//! DSH 工作台经鉴权桥使用官方 CLI，进程与取消仍由 Broker 管理。
use std::collections::HashMap;
use std::io::Write;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;

use super::{broker, mcp};
use crate::openai::http::{self, RequestHead};

pub(crate) const ROUTE: &str = "/v1/acp/native-turn";
static APP: OnceLock<AppHandle> = OnceLock::new();
static PROJECTS: OnceLock<Mutex<HashMap<String, PathBuf>>> = OnceLock::new();
static PICKED_PROJECTS: OnceLock<Mutex<HashMap<String, PathBuf>>> = OnceLock::new();
static ACTIVE: OnceLock<ActiveRequests> = OnceLock::new();
static CONSENTS: OnceLock<Mutex<HashMap<String, Consent>>> = OnceLock::new();
static CONFIRMING: Mutex<()> = Mutex::new(());
const CONSENT_TIMEOUT: Duration = Duration::from_secs(180);
const STOP_DRAIN_TIMEOUT: Duration = broker::STOP_GRACE.saturating_add(Duration::from_secs(7));
const RUNNING_GRACE: Duration = Duration::from_millis(200);

type ActiveRequests = (Mutex<HashMap<String, ActivePhase>>, Condvar);

#[derive(Clone, Copy)]
enum ActivePhase {
    Running,
    Stopping,
}

struct ActiveRequest<'a> {
    active: &'a ActiveRequests,
    binding: &'a str,
    source: Option<&'a str>,
}

impl Drop for ActiveRequest<'_> {
    fn drop(&mut self) {
        let mut active = crate::lock(&self.active.0);
        active.remove(self.binding);
        if let Some(source) = self.source {
            active.remove(source);
        }
        self.active.1.notify_all();
    }
}

impl<'a> ActiveRequest<'a> {
    fn try_idle(active: &'a ActiveRequests, binding: &'a str) -> Option<Self> {
        let mut requests = crate::lock(&active.0);
        if requests.contains_key(binding) {
            return None;
        }
        requests.insert(binding.to_owned(), ActivePhase::Running);
        Some(Self {
            active,
            binding,
            source: None,
        })
    }

    fn acquire(
        active: &'a ActiveRequests,
        binding: &'a str,
        source: Option<&'a str>,
        stream: &TcpStream,
        shutdown: &AtomicBool,
        timeout: Duration,
    ) -> Result<Self, &'static str> {
        let mut deadline = Instant::now() + RUNNING_GRACE;
        let mut draining = false;
        loop {
            let mut requests = crate::lock(&active.0);
            let source_phase = source.and_then(|id| requests.get(id).copied());
            match (requests.get(binding).copied(), source_phase) {
                (_, Some(ActivePhase::Running)) => return Err("session_in_use"),
                (Some(ActivePhase::Stopping), _) | (_, Some(ActivePhase::Stopping))
                    if !draining =>
                {
                    deadline = Instant::now() + timeout;
                    draining = true;
                }
                (Some(ActivePhase::Running), None) if draining => return Err("session_in_use"),
                (None, None) => {
                    requests.insert(binding.to_owned(), ActivePhase::Running);
                    if let Some(source) = source {
                        requests.insert(source.to_owned(), ActivePhase::Running);
                    }
                    return Ok(Self {
                        active,
                        binding,
                        source,
                    });
                }
                _ => {}
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(if draining {
                    "stopping"
                } else {
                    "session_in_use"
                });
            }
            drop(
                active
                    .1
                    .wait_timeout(requests, remaining.min(Duration::from_millis(40)))
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
            );
            if disconnected(stream, shutdown) {
                return Err("disabled");
            }
        }
    }

    fn stopping(&self) {
        let mut active = crate::lock(&self.active.0);
        active.insert(self.binding.to_owned(), ActivePhase::Stopping);
        if let Some(source) = self.source {
            active.insert(source.to_owned(), ActivePhase::Stopping);
        }
        self.active.1.notify_all();
    }

    fn close_session(&self, close: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        self.stopping();
        close()
    }
}

struct Consent {
    id: String,
    issued: Instant,
    target: ConsentTarget,
}

#[derive(Clone, PartialEq, Eq)]
enum ConsentTarget {
    Cli(PathBuf),
    Project { path: PathBuf, program: PathBuf },
    FullAccess { session: String, program: PathBuf },
}

fn binding_id(scope: &str, session_id: &str) -> String {
    format!(
        "{}{}",
        broker::NATIVE_PREFIX,
        crate::shell::digest::hex(Sha256::digest(
            serde_json::to_vec(&(scope, session_id)).expect("two strings")
        ))
    )
}

pub(super) fn workbench_binding(session_id: &str) -> Result<String, String> {
    if session_id.is_empty() || session_id.len() > 128 || session_id.chars().any(char::is_control) {
        return Err("Antigravity 会话标识无效".into());
    }
    let (family, instance) = crate::shell::instance::resolve_default();
    Ok(binding_id(
        &crate::plugins::builtin::bridge::scope_key(family, instance),
        session_id,
    ))
}

pub(crate) fn configure(app: &AppHandle) {
    let _ = APP.set(app.clone());
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Turn {
    session_id: String,
    #[serde(default)]
    cwd: String,
    promotion_source: Option<String>,
    resume: bool,
    protocol: Option<u8>,
    goal_tool: Option<mcp::GoalTarget>,
    side_fork: Option<SideFork>,
    action: Action,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SideFork {
    parent_id: Option<String>,
    text: String,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Catalog {},
    PickProject {},
    SaveMode {
        value: String,
    },
    Models {},
    NewBinding {},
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
    structured: bool,
    fork_text: Option<&'a str>,
    parent_guard: Option<ActiveRequest<'a>>,
}

fn validate_prompt(action: &Action) -> Result<(), &'static str> {
    let Action::Prompt {
        text,
        model,
        thought,
        mode,
        images,
    } = action
    else {
        return Ok(());
    };
    if text.len() > 64 * 1024 {
        return Err("text_too_large");
    }
    if text.trim().is_empty() && images.is_empty() {
        return Err("empty_prompt");
    }
    if images.len() > 4 {
        return Err("too_many_images");
    }
    if images.iter().any(|image| {
        !matches!(
            image.mime_type.as_str(),
            "image/png" | "image/jpeg" | "image/webp" | "image/gif"
        )
    }) {
        return Err("image_format");
    }
    if images
        .iter()
        .any(|image| image.data.is_empty() || image.data.len() > 8 * 1024 * 1024)
    {
        return Err("image_size");
    }
    if model
        .as_deref()
        .is_some_and(|value| value.is_empty() || value.len() > 512)
        || [thought, mode].iter().any(|choice| {
            choice
                .as_deref()
                .is_some_and(|value| value.is_empty() || value.len() > 64)
        })
    {
        return Err("invalid_request");
    }
    Ok(())
}

fn validate_project(raw: &Path) -> Option<PathBuf> {
    if !raw.is_absolute() || raw.to_str()?.chars().any(char::is_control) {
        return None;
    }
    let canonical = raw.canonicalize().ok()?;
    let path = canonical.to_str()?;
    (canonical.is_dir() && canonical.parent().is_some() && !path.chars().any(char::is_control))
        .then_some(canonical)
}

fn resolve_project(app: &AppHandle, binding: &str, cwd: &str) -> Result<PathBuf, &'static str> {
    if !cwd.is_empty() {
        return validate_project(Path::new(cwd)).ok_or("invalid_project");
    }
    let picked = PICKED_PROJECTS.get_or_init(Mutex::default);
    let path = crate::lock(picked)
        .get(binding)
        .cloned()
        .or_else(|| broker::native_project(app, binding))
        .ok_or("project_required")?;
    validate_project(&path).ok_or("invalid_project")
}

fn pick_project(app: &AppHandle, binding: &str) -> Value {
    let _activation = match try_confirmation() {
        Ok(activation) => activation,
        Err(error) => return error,
    };
    if broker::native_project(app, binding).is_some() {
        return json!({"error":"project_already_bound"});
    }
    let picked = app
        .dialog()
        .file()
        .blocking_pick_folder()
        .and_then(|path| path.into_path().ok());
    let Some(picked) = picked else {
        return json!({"error":"consent_denied"});
    };
    let Some(path) = validate_project(&picked) else {
        return json!({"error":"invalid_project"});
    };
    crate::lock(PICKED_PROJECTS.get_or_init(Mutex::default)).insert(binding.to_owned(), path);
    json!({"ok":true})
}

fn request_consent(binding: &str, target: ConsentTarget) -> Value {
    let (kind, path) = match &target {
        ConsentTarget::Cli(path) => ("cli", display_path(path)),
        ConsentTarget::Project { path, .. } => ("project", display_path(path)),
        ConsentTarget::FullAccess { .. } => ("full_access", String::new()),
    };
    let mut pending = crate::lock(CONSENTS.get_or_init(Mutex::default));
    {
        let picked = crate::lock(PICKED_PROJECTS.get_or_init(Mutex::default));
        // Keep the matching ticket so a late cancel can still discard a tentative folder.
        pending.retain(|binding, entry| {
            entry.issued.elapsed() < CONSENT_TIMEOUT
                || matches!(&entry.target, ConsentTarget::Project { path, .. } if picked.get(binding) == Some(path))
        });
    }
    let entry = pending
        .entry(binding.to_owned())
        .or_insert_with(|| Consent {
            id: format!("{:032x}", rand::random::<u128>()),
            issued: Instant::now(),
            target: target.clone(),
        });
    if entry.target != target || entry.issued.elapsed() >= CONSENT_TIMEOUT {
        *entry = Consent {
            id: format!("{:032x}", rand::random::<u128>()),
            issued: Instant::now(),
            target,
        };
    }
    json!({"error":"confirmation_required","confirmation":{
        "id":entry.id,"kind":kind,"path":path,
    }})
}

fn take_consent(binding: &str, id: &str, cancel: bool) -> Result<ConsentTarget, String> {
    let mut pending = crate::lock(CONSENTS.get_or_init(Mutex::default));
    let valid = pending.get(binding).is_some_and(|request| {
        request.id == id && (cancel || request.issued.elapsed() < CONSENT_TIMEOUT)
    });
    if !valid {
        return Err("确认请求已过期，请重新加载 Gemini 模型".into());
    }
    Ok(pending
        .remove(binding)
        .expect("checked while holding lock")
        .target)
}

pub(super) fn answer_consent(
    app: &AppHandle,
    binding: &str,
    id: &str,
    decision: &str,
) -> Result<Value, String> {
    let _activation = crate::lock(&CONFIRMING);
    match (take_consent(binding, id, decision == "cancel")?, decision) {
        (ConsentTarget::Project { path, .. }, "cancel") => {
            let cleared = broker::native_project(app, binding).is_none()
                && cancel_picked_project(binding, &path);
            Ok(json!({"ok":true,"projectRequired":cleared}))
        }
        (_, "cancel") => Ok(json!({"ok":true})),
        (ConsentTarget::Cli(path), "continue") => {
            if broker::configured_program(app).is_some() {
                return Err("CLI 路径已另行确认，请重新加载 Gemini 模型".into());
            }
            let current = super::verify::discover_program();
            if current.as_ref() != Some(&path) {
                return Err("发现的 CLI 已变化，请重新核对完整路径".into());
            }
            broker::set_cli_path(
                app,
                Some(path.to_str().ok_or("CLI 路径无法显示")?.to_owned()),
            )?;
            Ok(json!({"ok":true}))
        }
        (ConsentTarget::Project { path, program }, "once" | "remember") => {
            if broker::configured_program(app).as_ref() != Some(&program)
                || validate_project(&path).as_ref() != Some(&path)
            {
                return Err("CLI 或项目路径已变化，请重新核对".into());
            }
            crate::lock(PROJECTS.get_or_init(Mutex::default))
                .insert(binding.to_owned(), path.clone());
            if decision == "remember" {
                if let Err(error) = broker::remember_project(app, &path) {
                    crate::shell::shell_events::record("acp-native", &error);
                    return Ok(
                        json!({"ok":true,"warning":"本次已允许，保存项目授权失败。请查看壳日志。"}),
                    );
                }
            }
            Ok(json!({"ok":true}))
        }
        (ConsentTarget::FullAccess { session, program }, "full_access") => {
            let active = crate::lock(&ACTIVE.get_or_init(ActiveRequests::default).0);
            if active.contains_key(binding)
                || broker::configured_program(app).as_ref() != Some(&program)
            {
                return Err("Gemini 会话正在使用或 CLI 已变化，请重新确认完全访问".into());
            }
            broker::save_native_mode(
                &broker::state_of(app),
                binding,
                broker::FULL_ACCESS_MODE,
                Some(&session),
            )?;
            Ok(json!({"ok":true}))
        }
        _ => Err("确认选项与当前请求不匹配".into()),
    }
}

fn cancel_picked_project(binding: &str, path: &Path) -> bool {
    let mut picked = crate::lock(PICKED_PROJECTS.get_or_init(Mutex::default));
    if picked.get(binding).is_some_and(|current| current == path) {
        picked.remove(binding);
        return true;
    }
    false
}

fn move_once_consent(
    projects: &mut HashMap<String, PathBuf>,
    source: &str,
    target: &str,
    path: &Path,
) {
    if projects.get(source).is_some_and(|granted| granted == path) {
        projects.remove(source);
        projects.insert(target.to_owned(), path.to_owned());
    }
}

fn try_confirmation() -> Result<MutexGuard<'static, ()>, Value> {
    CONFIRMING.try_lock().map_err(|_| json!({"error":"busy"}))
}

fn prepare(app: &AppHandle, binding: &str, project: &Path) -> Result<(), Value> {
    let _activation = try_confirmation()?;
    let Some(program) = broker::configured_program(app) else {
        let candidate =
            super::verify::discover_program().ok_or_else(|| json!({"error":"cli_missing"}))?;
        return Err(request_consent(binding, ConsentTarget::Cli(candidate)));
    };
    let projects = PROJECTS.get_or_init(Mutex::default);
    let authorized = crate::lock(projects)
        .get(binding)
        .is_some_and(|path| path == project);
    if !authorized && !broker::project_remembered(app, project) {
        return Err(request_consent(
            binding,
            ConsentTarget::Project {
                path: project.to_owned(),
                program,
            },
        ));
    }
    Ok(())
}

/** Windows canonicalize 会带 `\\?\` 前缀；弹窗给人看，去掉它。 */
pub(super) fn display_path(path: &Path) -> String {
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
    let body = match http::read_body(stream, request, 24 * 1024 * 1024) {
        Ok(body) => body,
        Err(_) => return reply(stream, 413, json!({"error":"request_too_large"})),
    };
    let Ok(turn) = serde_json::from_slice::<Turn>(&body) else {
        return reply(stream, 400, json!({"error":"invalid_request"}));
    };
    if !matches!(turn.protocol, None | Some(1 | 2)) {
        return reply(stream, 400, json!({"error":"invalid_request"}));
    }
    if matches!(turn.action, Action::Catalog {}) {
        return reply(stream, 200, cached_catalog(app, scope));
    }
    let invalid_id = |id: &str| id.is_empty() || id.len() > 128 || id.chars().any(char::is_control);
    if invalid_id(&turn.session_id)
        || turn
            .promotion_source
            .as_deref()
            .is_some_and(|id| invalid_id(id) || id == turn.session_id)
    {
        return reply(stream, 400, json!({"error":"invalid_request"}));
    }
    let binding = binding_id(scope, &turn.session_id);
    let replace_binding = matches!(turn.action, Action::NewBinding {});
    if replace_binding && (turn.resume || turn.promotion_source.is_some()) {
        return reply(stream, 400, json!({"error":"invalid_request"}));
    }
    if replace_binding {
        broker::clear_failure(app);
    } else {
        broker::note_session_activity(app, &binding);
    }
    let source = turn
        .promotion_source
        .as_deref()
        .map(|id| binding_id(scope, id));
    if matches!(turn.action, Action::PickProject {}) {
        let result = pick_project(app, &binding);
        return reply(stream, 200, result);
    }
    if let Err(error) = validate_prompt(&turn.action) {
        return reply(stream, 400, json!({"error":error}));
    }
    if let Some(fork) = &turn.side_fork {
        let Action::Prompt { images, .. } = &turn.action else {
            return reply(stream, 400, json!({"error":"invalid_request"}));
        };
        if !turn.session_id.starts_with("session-xlink-side-")
            || source.is_some()
            || fork.parent_id.as_deref().is_some_and(|id| {
                invalid_id(id) || id == turn.session_id || id.starts_with("session-xlink-side-")
            })
        {
            return reply(stream, 400, json!({"error":"invalid_request"}));
        }
        if fork.text.len() > 64 * 1024 {
            return reply(stream, 400, json!({"error":"text_too_large"}));
        }
        if fork.text.trim().is_empty() && images.is_empty() {
            return reply(stream, 400, json!({"error":"empty_prompt"}));
        }
    }
    if turn.goal_tool.as_ref().is_some_and(|target| {
        turn.protocol != Some(2)
            || !matches!(turn.action, Action::Prompt { .. })
            || !target.is_valid()
    }) {
        return reply(stream, 400, json!({"error":"invalid_request"}));
    }
    if stream
        .set_read_timeout(Some(Duration::from_millis(40)))
        .is_err()
        || stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .is_err()
    {
        return;
    }
    let active = match ActiveRequest::acquire(
        ACTIVE.get_or_init(ActiveRequests::default),
        &binding,
        source.as_deref(),
        stream,
        shutdown,
        STOP_DRAIN_TIMEOUT,
    ) {
        Ok(active) => active,
        Err(error) => return reply(stream, 409, json!({"error":error})),
    };
    if disconnected(stream, shutdown) {
        return reply(stream, 409, json!({"error":"disabled"}));
    }
    if let Action::SaveMode { value } = &turn.action {
        if value.len() > 64 || value.chars().any(char::is_control) {
            return reply(stream, 400, json!({"error":"invalid_request"}));
        }
        let state = broker::state_of(app);
        if value == broker::FULL_ACCESS_MODE {
            let _confirmation = match try_confirmation() {
                Ok(guard) => guard,
                Err(data) => return reply(stream, 409, data),
            };
            let Some(session) = broker::native_bound_session(&state, &binding) else {
                return reply(stream, 409, json!({"error":"binding_missing"}));
            };
            let Some(program) = broker::configured_program(app) else {
                return reply(stream, 409, json!({"error":"cli_missing"}));
            };
            // Release before the response so the WebView can answer immediately.
            drop(active);
            return reply(
                stream,
                409,
                request_consent(&binding, ConsentTarget::FullAccess { session, program }),
            );
        }
        return match broker::save_native_mode(&state, &binding, value, None) {
            Ok(()) => reply(stream, 200, json!({"ok":true})),
            Err(error) => {
                crate::shell::shell_events::record("acp-native", &error);
                reply(stream, 409, json!({"error":"cannot_save_mode"}));
            }
        };
    }
    let project = match resolve_project(app, &binding, &turn.cwd).or_else(|error| {
        if error != "project_required" {
            return Err(error);
        }
        resolve_project(app, source.as_deref().ok_or(error)?, &turn.cwd)
    }) {
        Ok(project) => project,
        Err(error) => return reply(stream, 400, json!({"error":error})),
    };
    let result = (|| {
        let open_failure = |error: broker::OpenError| {
            let code = error.code();
            let message = error.into_message();
            crate::shell::shell_events::record("acp-native", &message);
            json!({"error":code,"message":broker::sanitize_failure_message(&message)})
        };
        let state = broker::state_of(app);
        let project_path = project.to_string_lossy();
        if let Some(source) = &source {
            broker::promote_native(&state, source, &binding, &project_path)
                .map_err(open_failure)?;
            move_once_consent(
                &mut crate::lock(PROJECTS.get_or_init(Mutex::default)),
                source,
                &binding,
                &project,
            );
        }
        let bound = broker::native_resume_binding(&state, &binding, &project_path, turn.resume)
            .map_err(open_failure)?;
        prepare(app, &binding, &project)?;
        let parent = turn
            .side_fork
            .as_ref()
            .and_then(|fork| fork.parent_id.as_deref())
            .filter(|_| !turn.resume)
            .map(|id| binding_id(scope, id));
        let (parent_guard, side_fork_source) = parent
            .as_deref()
            .and_then(|parent| {
                let guard = ActiveRequest::try_idle(active.active, parent)?;
                let source =
                    broker::native_side_fork_source(&state, parent, &binding, &project_path)?;
                Some((guard, source))
            })
            .unzip();
        let goal_tool = turn.goal_tool.and_then(|target| {
            let port = stream.local_addr().ok()?.port();
            use super::workspace_read::Workspace;
            let searchable = target
                .workspace_search
                .then(|| Workspace::pin_for_search(&project, &turn.cwd))
                .flatten()
                .filter(Workspace::supports_search);
            let search_available = searchable.is_some();
            let workspace = searchable
                .or_else(|| {
                    target
                        .workspace_read
                        .then(|| Workspace::pin(&project, &turn.cwd))
                        .flatten()
                })
                .map(std::sync::Arc::new);
            let mut bridge = mcp::GoalBridge::new(scope, port, target);
            bridge.workspace = workspace;
            bridge.search_available = search_available;
            (!bridge.is_empty()).then_some(bridge)
        });
        let identity = broker::cli_identity(app);
        broker::open_native(
            app,
            (scope, &binding),
            project_path.into_owned(),
            bound,
            replace_binding,
            goal_tool,
            side_fork_source,
        )
        .map_err(open_failure)?;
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
                &active,
                text,
                TurnChoice {
                    model: model.as_deref(),
                    thought: thought.as_deref(),
                    mode: mode.as_deref(),
                    images,
                    structured: turn.protocol == Some(2),
                    fork_text: turn.side_fork.as_ref().map(|fork| fork.text.as_str()),
                    parent_guard,
                },
                shutdown,
            ),
            Action::Models {} | Action::NewBinding {} => {
                Some(model_request(stream, app, &binding, shutdown))
            }
            Action::Catalog {} | Action::PickProject {} | Action::SaveMode { .. } => {
                unreachable!("handled before opening")
            }
        };
        let closed = active.close_session(|| broker::close_session(app, &binding));
        if let Err(error) = &closed {
            crate::shell::shell_events::record("acp-native", error);
        }
        Ok(outcome.map(|value| {
            if closed.is_ok() {
                if matches!(turn.action, Action::Models {} | Action::NewBinding {}) {
                    if let Err(error) = save_catalog(app, scope, identity.as_ref(), &value) {
                        crate::shell::shell_events::record("acp-native", &error);
                    }
                }
                value
            } else if matches!(turn.action, Action::Prompt { .. }) {
                json!({"stop":"error"})
            } else {
                json!({"error":"cannot_open"})
            }
        }))
    })();
    drop(active);
    match result {
        Ok(Some(value)) if matches!(turn.action, Action::Prompt { .. }) => {
            let _ = writeln!(stream, "{value}");
        }
        Ok(Some(value)) => reply(stream, 200, value),
        Ok(None) => {}
        Err(data) => reply(stream, 409, data),
    }
}

/// Only the fixed MCP child credential is accepted here. The regular bridge
/// bearer does not grant access to a pending DSH tool invocation.
pub(crate) fn serve_goal_call(
    stream: &mut TcpStream,
    request: &RequestHead,
    scope: &str,
    shutdown: &AtomicBool,
) {
    let state = APP
        .get()
        .filter(|_| !shutdown.load(Ordering::SeqCst))
        .map(broker::state_of);
    serve_tool_call(stream, request, scope, state.as_ref());
}

pub(super) fn serve_tool_call(
    stream: &mut TcpStream,
    request: &RequestHead,
    scope: &str,
    state: Option<&broker::AcpState>,
) {
    let result = (|| {
        let state = state?;
        let secret = request
            .headers
            .get("authorization")?
            .strip_prefix("Bearer ")?;
        let body = http::read_body(stream, request, mcp::MAX_CALL).ok()?;
        let call = mcp::parse_call(&serde_json::from_slice::<Value>(&body).ok()?)?;
        let (target, ticket) = broker::take_tool_access(state, scope, secret, &call)?;
        let result = target.invoke(&call, ticket.as_deref());
        if let Some(ticket) = ticket {
            broker::discard_workspace_read(state, scope, &ticket);
        }
        Some(result)
    })()
    .unwrap_or_else(mcp::failure);
    let _ = http::write_response(stream, 200, "application/json", &result.to_string());
}

pub(crate) fn serve_workspace_read(
    stream: &mut TcpStream,
    request: &RequestHead,
    scope: &str,
    shutdown: &AtomicBool,
) {
    let result = (|| {
        let app = APP.get().filter(|_| !shutdown.load(Ordering::SeqCst))?;
        let body = http::read_body(stream, request, 128).ok()?;
        let ticket = serde_json::from_slice::<String>(&body).ok()?;
        let (workspace, call) =
            broker::take_workspace_read(&broker::state_of(app), scope, &ticket)?;
        call.run_workspace(&workspace)
    })();
    let status = if result.is_some() { 200 } else { 403 };
    let body = result.map_or_else(
        || json!({"error":"workspace_read_denied"}),
        |text| json!({"text":text}),
    );
    let _ = http::write_response(stream, status, "application/json", &body.to_string());
}

fn cached_catalog(app: &AppHandle, scope: &str) -> Value {
    broker::cli_identity(app)
        .and_then(|identity| super::store::load_model_catalog(scope, &identity))
        .unwrap_or_else(|| json!({"models":[]}))
}

fn save_catalog(
    app: &AppHandle,
    scope: &str,
    identity: Option<&(String, Option<String>)>,
    result: &Value,
) -> Result<(), String> {
    let Some(identity) =
        identity.filter(|original| broker::cli_identity(app).as_ref() == Some(*original))
    else {
        return Ok(());
    };
    let Some(models) = result
        .get("models")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
    else {
        return Ok(());
    };
    super::store::save_model_catalog(
        scope,
        identity,
        json!({
            "models": models,
            "thoughts": result["thoughts"],
        }),
    )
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
        let (status, _, reason, _) = broker::native_state(app, binding, None);
        match status.as_str() {
            "opening" => {}
            "needs_login" => return json!({"error":"needs_login"}),
            "binding_missing" => return json!({"error":"binding_missing"}),
            "resume_failed" => return json!({"error":"resume_failed"}),
            "interrupted" if reason.as_deref() == Some(broker::SHARED_FRONTEND_LOST) => {
                return json!({"error":broker::SHARED_FRONTEND_LOST})
            }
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
    json!({"error":if Instant::now() >= deadline {"connection_timeout"} else {"cannot_open"}})
}

fn stop_value(stop: &str, message: Option<String>) -> Value {
    let mut value = json!({ "stop": stop });
    if let Some(message) = message.filter(|message| !message.is_empty()) {
        value["message"] = json!(message);
    }
    value
}

fn timeout_stop(timed_out: bool) -> Value {
    if timed_out {
        stop_value("connection_timeout", None)
    } else {
        stop_value("error", None)
    }
}

/// 超时收尾的唯一出口：测试用它断言「返回 connection_timeout」和
/// 「同时触发 note_turn_failure」是同一段接线，而不是两份独立判断。
fn timeout_exit(timed_out: bool, note: impl FnOnce(&'static str)) -> Value {
    if timed_out {
        note("connection_timeout");
    }
    timeout_stop(timed_out)
}

fn run_turn(
    stream: &mut TcpStream,
    app: &AppHandle,
    active: &ActiveRequest<'_>,
    text: &str,
    mut choice: TurnChoice<'_>,
    shutdown: &AtomicBool,
) -> Option<Value> {
    http::write_stream_start(stream, "application/x-ndjson").ok()?;
    let id = active.binding;
    let mut started = false;
    let mut sent = 0;
    // 工具型模型（Orchestrator 等）会连续读取/搜索项目，单轮放宽到 10 分钟；用户可随时停止。
    let deadline = Instant::now() + Duration::from_secs(600);
    while !disconnected(stream, shutdown) && Instant::now() < deadline {
        let (status, frames, reason, detail) = broker::native_state(app, id, Some(&mut sent));
        if frames
            .iter()
            .any(|frame| writeln!(stream, "{frame}").is_err())
        {
            break;
        }
        match status.as_str() {
            "opening" | "prompting" => {}
            "awaiting_permission" => broker::expire_native_approval(&broker::state_of(app), id),
            "idle" if !started => {
                // The source is pinned only while ACP copies its history. The side
                // prompt and any later stop run independently from the workbench.
                drop(choice.parent_guard.take());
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
                        return Some(stop_value("model_unavailable", None));
                    }
                };
                for (config_id, value) in updates {
                    if let Err(error) = broker::set_config(app, id, &config_id, &value) {
                        crate::shell::shell_events::record("acp-native", &error);
                        return Some(stop_value("model_unavailable", None));
                    }
                }
                if disconnected(stream, shutdown) {
                    break;
                }
                let text = choice
                    .fork_text
                    .filter(|_| broker::native_side_forked(app, id))
                    .unwrap_or(text);
                if broker::prompt_with_images(app, id, text, choice.images, choice.structured)
                    .is_err()
                {
                    break;
                }
                started = true;
            }
            "idle" => {
                let stop = reason.unwrap_or_else(|| "error".into());
                return Some(stop_value(&stop, detail));
            }
            "needs_login" | "binding_missing" | "resume_failed" | "interrupted" | "error"
            | "incompatible" | "missing" => {
                let stop = reason.unwrap_or(status);
                return Some(stop_value(&stop, detail));
            }
            _ => break,
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    let timed_out = Instant::now() >= deadline;
    active.stopping();
    // A background tool may keep the ACP prompt alive after the last text frame.
    // Cancel the outstanding prompt and drain it before admitting the next one.
    if started && broker::stop(app, id).is_ok() {
        let deadline = Instant::now() + broker::STOP_GRACE;
        while broker::native_state(app, id, None).0 == "stopping" && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(40));
        }
    }
    Some(timeout_exit(timed_out, |code| {
        broker::note_turn_failure(app, id, code);
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Shutdown, TcpListener};

    fn bridge_connection() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        server
            .set_read_timeout(Some(Duration::from_millis(25)))
            .unwrap();
        (peer, server)
    }

    #[test]
    fn bridge_timeout_is_reported_as_connection_timeout() {
        let mut noted = None;
        let value = timeout_exit(true, |code| noted = Some(code));
        assert_eq!(value["stop"], "connection_timeout");
        assert_eq!(noted, Some("connection_timeout"));

        let mut noted = None;
        let value = timeout_exit(false, |code| noted = Some(code));
        assert_eq!(value["stop"], "error");
        assert_eq!(noted, None);
    }

    #[test]
    fn stopped_prompt_hands_binding_to_the_waiting_prompt_or_mode_change() {
        for already_stopping in [true, false] {
            let active = ActiveRequests::default();
            let shutdown = AtomicBool::new(false);
            let (_old_peer, old) = bridge_connection();
            let (_next_peer, next) = bridge_connection();
            let acquire = |stream| {
                ActiveRequest::acquire(
                    &active,
                    "binding",
                    None,
                    stream,
                    &shutdown,
                    STOP_DRAIN_TIMEOUT,
                )
            };
            let previous = acquire(&old).unwrap();
            if already_stopping {
                previous.stopping();
            }
            let (sent, received) = std::sync::mpsc::channel();
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    sent.send(acquire(&next).map(|_| ())).unwrap();
                });
                assert!(received.recv_timeout(Duration::from_millis(40)).is_err());
                previous.stopping();
                assert!(received.recv_timeout(Duration::from_millis(40)).is_err());
                drop(previous);
                assert_eq!(
                    received.recv_timeout(Duration::from_secs(2)).unwrap(),
                    Ok(())
                );
            });
            assert!(crate::lock(&active.0).is_empty());
        }
    }

    #[test]
    fn bridge_wait_distinguishes_concurrency_stop_timeout_and_disconnect() {
        let active = ActiveRequests::default();
        let shutdown = AtomicBool::new(false);
        let (_peer, old) = bridge_connection();
        let (next_peer, next) = bridge_connection();
        let acquire = |stream, timeout| {
            ActiveRequest::acquire(&active, "binding", None, stream, &shutdown, timeout)
        };
        let previous = acquire(&old, STOP_DRAIN_TIMEOUT).unwrap();
        assert_eq!(
            acquire(&next, STOP_DRAIN_TIMEOUT).err(),
            Some("session_in_use")
        );
        previous.stopping();
        assert_eq!(acquire(&next, Duration::ZERO).err(), Some("stopping"));
        next_peer.shutdown(Shutdown::Both).unwrap();
        assert_eq!(acquire(&next, STOP_DRAIN_TIMEOUT).err(), Some("disabled"));
        assert!(matches!(
            crate::lock(&active.0).get("binding"),
            Some(ActivePhase::Stopping)
        ));
    }

    #[test]
    fn stopping_pending_resume_drains_before_retry_and_keeps_the_conversation_id() {
        use crate::acp::{rpc, stub_tests, verify};
        use std::sync::{mpsc, Arc};

        if !stub_tests::node_available() {
            return;
        }
        let active = ActiveRequests::default();
        let shutdown = AtomicBool::new(false);
        let (_old_peer, old) = bridge_connection();
        let (_next_peer, next) = bridge_connection();
        let acquire = |stream, timeout| {
            ActiveRequest::acquire(&active, "binding", None, stream, &shutdown, timeout)
        };
        let previous = acquire(&old, STOP_DRAIN_TIMEOUT).unwrap();
        let script = stub_tests::stub_script();
        let temp = std::env::temp_dir();
        let start = |mode, handler| {
            rpc::AgentChild::spawn(
                Path::new("node"),
                &[script.to_str().unwrap(), "acp", mode],
                &temp,
                handler,
                Arc::new(|_| {}),
            )
            .unwrap()
        };
        let (seen, started) = mpsc::channel();
        let agent = start(
            "resume-hold",
            Arc::new(move |frame: &rpc::Frame| {
                if let rpc::Frame::Notification { method, params } = frame {
                    if method == "stub/resume-held" {
                        seen.send(params["sessionId"].clone()).unwrap();
                    }
                }
                rpc::Reply::Later
            }),
        );
        let resume = |agent: &rpc::AgentChild, id| {
            agent.request(
                "session/resume",
                json!({"sessionId":id, "cwd":temp, "mcpServers":[]}),
                Some(Duration::from_secs(10)),
            )
        };
        verify::initialize(&agent).unwrap();
        let (ready, waiting) = mpsc::channel();
        std::thread::scope(|scope| {
            let old_resume = scope.spawn(|| resume(&agent, "stub-session-1"));
            assert_eq!(
                started.recv_timeout(Duration::from_secs(5)).unwrap(),
                "stub-session-1"
            );
            previous.stopping();
            scope.spawn(|| ready.send(acquire(&next, STOP_DRAIN_TIMEOUT)).unwrap());
            assert!(waiting.recv_timeout(Duration::from_millis(40)).is_err());
            previous
                .close_session(|| {
                    agent.close();
                    let failure = old_resume.join().unwrap().unwrap_err();
                    assert_eq!(verify::resume_failure(&failure, "stub-session-1"), None);
                    assert!(waiting.try_recv().is_err());
                    Ok(())
                })
                .unwrap();
            drop(previous);
            let _next = waiting
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .unwrap();
            let agent = start("normal", Arc::new(|_| rpc::Reply::Later));
            verify::initialize(&agent).unwrap();
            assert!(resume(&agent, "stub-session-1").unwrap()["configOptions"].is_array());
            for (id, code) in [
                ("missing-session", "binding_missing"),
                ("rejected-session", "resume_failed"),
            ] {
                let failure = resume(&agent, id).unwrap_err();
                assert_eq!(verify::resume_failure(&failure, id), Some(code));
            }
            agent.close();
        });
    }

    #[test]
    fn close_marks_the_binding_stopping_before_calling_the_broker() {
        let active = ActiveRequests::default();
        let shutdown = AtomicBool::new(false);
        let (_old_peer, old) = bridge_connection();
        let (_next_peer, next) = bridge_connection();
        let acquire = |stream, timeout| {
            ActiveRequest::acquire(&active, "binding", None, stream, &shutdown, timeout)
        };
        let previous = acquire(&old, STOP_DRAIN_TIMEOUT).unwrap();
        previous
            .close_session(|| {
                assert_eq!(acquire(&next, Duration::ZERO).err(), Some("stopping"));
                Ok(())
            })
            .unwrap();
        assert_eq!(acquire(&next, Duration::ZERO).err(), Some("stopping"));
        drop(previous);
        assert!(acquire(&next, Duration::ZERO).is_ok());
    }

    #[test]
    fn promotion_waits_for_its_stopping_source_and_reclaims_both_bindings() {
        let active = ActiveRequests::default();
        let shutdown = AtomicBool::new(false);
        let (_old_peer, old) = bridge_connection();
        let (_next_peer, next) = bridge_connection();
        let previous = ActiveRequest::acquire(
            &active,
            "formal",
            Some("side"),
            &old,
            &shutdown,
            STOP_DRAIN_TIMEOUT,
        )
        .unwrap();
        let promote = |timeout| {
            ActiveRequest::acquire(&active, "target", Some("side"), &next, &shutdown, timeout)
        };
        assert_eq!(promote(Duration::ZERO).err(), Some("session_in_use"));
        previous.stopping();
        assert_eq!(promote(Duration::ZERO).err(), Some("stopping"));
        let (sent, received) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| sent.send(promote(STOP_DRAIN_TIMEOUT)).unwrap());
            assert!(received.recv_timeout(Duration::from_millis(40)).is_err());
            drop(previous);
            let next = received
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .unwrap();
            let requests = crate::lock(&active.0);
            assert_eq!(requests.len(), 2);
            assert!(requests.contains_key("side") && requests.contains_key("target"));
            drop(requests);
            drop(next);
        });
        assert!(crate::lock(&active.0).is_empty());
    }

    #[test]
    fn confirmation_lock_contention_still_reports_busy() {
        let _activation = crate::lock(&CONFIRMING);
        assert_eq!(try_confirmation().unwrap_err(), json!({"error":"busy"}));
    }

    #[test]
    fn promotion_moves_once_consent_only_for_the_same_project() {
        let path = PathBuf::from("project");
        let mut projects = HashMap::from([
            ("side".to_owned(), path.clone()),
            ("parent".to_owned(), path.clone()),
        ]);
        move_once_consent(&mut projects, "side", "formal", Path::new("other"));
        assert_eq!(projects.get("side"), Some(&path));
        assert!(!projects.contains_key("formal"));
        for _ in 0..2 {
            move_once_consent(&mut projects, "side", "formal", &path);
        }
        assert_eq!(projects.get("formal"), Some(&path));
        assert_eq!(projects.get("parent"), Some(&path));
        assert!(!projects.contains_key("side"));
    }

    #[test]
    fn consent_ids_are_stable_for_a_retry_and_rotate_with_context() {
        let session = format!("test-{}", rand::random::<u64>());
        let first = binding_id("dsh:first", &session);
        let second = binding_id("dsh:second", &session);
        let target = ConsentTarget::Cli(PathBuf::from("/synthetic/agy"));
        let issued = request_consent(&first, target.clone());
        let same = request_consent(&first, target.clone());
        let other = request_consent(&second, target);
        let replaced = request_consent(&first, ConsentTarget::Cli(PathBuf::from("/other/agy")));
        assert_eq!(issued["confirmation"]["id"], same["confirmation"]["id"]);
        assert_ne!(issued["confirmation"]["id"], other["confirmation"]["id"]);
        assert_ne!(issued["confirmation"]["id"], replaced["confirmation"]["id"]);
    }

    #[test]
    fn expired_project_consent_can_only_cancel_the_matching_pick() {
        let binding = format!("test-{}", rand::random::<u64>());
        let path = PathBuf::from("first");
        let target = ConsentTarget::Project {
            path: path.clone(),
            program: PathBuf::from("agy"),
        };
        crate::lock(PICKED_PROJECTS.get_or_init(Mutex::default))
            .insert(binding.clone(), path.clone());
        let request = request_consent(&binding, target);
        let id = request["confirmation"]["id"].as_str().unwrap();
        crate::lock(CONSENTS.get_or_init(Mutex::default))
            .get_mut(&binding)
            .unwrap()
            .issued -= CONSENT_TIMEOUT;
        let other = format!("{binding}-other");
        request_consent(&other, ConsentTarget::Cli(PathBuf::from("another-agy")));
        assert!(take_consent(&binding, id, false).is_err());
        assert!(take_consent(&binding, "wrong", true).is_err());
        assert!(!cancel_picked_project(&binding, Path::new("old")));
        let ConsentTarget::Project { path, .. } = take_consent(&binding, id, true).unwrap() else {
            panic!("expected a project consent");
        };
        assert!(cancel_picked_project(&binding, &path));
        assert!(take_consent(&binding, id, true).is_err());
        assert!(!cancel_picked_project(&binding, &path));
    }

    #[test]
    fn refreshing_expired_project_consent_replaces_its_cancel_ticket() {
        let binding = format!("test-{}", rand::random::<u64>());
        let path = PathBuf::from("project");
        let target = ConsentTarget::Project {
            path: path.clone(),
            program: PathBuf::from("agy"),
        };
        crate::lock(PICKED_PROJECTS.get_or_init(Mutex::default))
            .insert(binding.clone(), path.clone());
        let previous = request_consent(&binding, target.clone());
        crate::lock(CONSENTS.get_or_init(Mutex::default))
            .get_mut(&binding)
            .unwrap()
            .issued -= CONSENT_TIMEOUT;
        let fresh = request_consent(&binding, target);
        let old = previous["confirmation"]["id"].as_str().unwrap();
        let new = fresh["confirmation"]["id"].as_str().unwrap();
        assert_ne!(old, new);
        assert!(take_consent(&binding, old, true).is_err());
        assert!(take_consent(&binding, new, true).is_ok());
        assert!(cancel_picked_project(&binding, &path));
    }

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
        let valid =
            |wire: Value| validate_prompt(&serde_json::from_value::<Turn>(wire).unwrap().action);
        assert!(validate_project(&dir).is_some());
        assert!(validate_project(Path::new(".")).is_none());
        assert_eq!(valid(wire.clone()), Ok(()));
        wire["action"]["text"] = json!("this must not reach the CLI");
        assert!(serde_json::from_value::<Turn>(wire.clone()).is_err());
        wire["action"] = json!({"action":"prompt","text":"hello"});
        assert_eq!(valid(wire.clone()), Ok(()));
        wire["action"] =
            json!({"action":"prompt","text":"","images":[{"mimeType":"image/png","data":"abc"}]});
        assert_eq!(valid(wire.clone()), Ok(()));
        wire["action"]["images"][0]["mimeType"] = json!("image/bmp");
        assert_eq!(valid(wire.clone()), Err("image_format"));
        wire["action"]["images"] = json!([]);
        assert_eq!(valid(wire.clone()), Err("empty_prompt"));
        wire["action"]["text"] = json!("a".repeat(64 * 1024 + 1));
        assert_eq!(valid(wire.clone()), Err("text_too_large"));
        wire["action"] = json!({"action":"prompt","text":"hello","mode":""});
        assert_eq!(valid(wire), Err("invalid_request"));
        std::fs::remove_dir(dir).unwrap();
    }
}
