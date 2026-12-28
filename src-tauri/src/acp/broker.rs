//! ACP 会话状态机：一条受管连接对应一个会话，事件按（本地会话 ID, 连接代次）路由。
//!
//! 设计稿 §4/§5 的关键不变量：
//! - 只有用户主动开启、选定项目后才会派生 CLI；同时最多 [`MAX_LIVE`] 条连接。
//! - 旧连接迟到的数据带上旧代次，落在当前 [`Live`] 之外时直接丢弃，不写进新连接。
//! - 流式事件只发「被改动的那一条」，整份会话视图只在结构变化时发；UI 按条目 ID
//!   覆盖，重复或乱序的同一条不会渲染成两条。
//! - 权限答复只按用户点击、只答一次；停止 / 失效 / 界面未就绪一律回 cancelled。
//! - 用户输入、工具标题与目录一律按非可信文本处理，只做 JSON 往返，不做执行或求值。

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};

use super::mcp::{self, GoalBridge, GoalTarget, ToolCall};
use super::pool;
use super::rpc::{AgentChild, Frame, Handler, Reply, RpcError};
use super::store::{self, Entry, SessionRecord, ToolEntry};
use super::verify;
use crate::usage::subscription_antigravity::{self, LoginProbe};

pub(crate) const EVENT: &str = "acp-event";
/// 每个壳同时持有的 CLI 连接上限（设计稿 §4 建议初始 2）。
pub(crate) const MAX_LIVE: usize = 2;
const OPEN_TIMEOUT: Duration = Duration::from_secs(60);
const CONFIG_TIMEOUT: Duration = Duration::from_secs(30);
/// 停止后等待原 session/prompt 返回终态的上限；过了就回收连接并标「中断」。
pub(super) const STOP_GRACE: Duration = Duration::from_secs(15);
pub(super) const NATIVE_PREFIX: &str = "native-";
pub(super) const SHARED_FRONTEND_LOST: &str = "shared_frontend_lost";

pub(super) fn is_native(id: &str) -> bool {
    id.starts_with(NATIVE_PREFIX)
}

static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Default)]
pub struct AcpState {
    inner: Arc<Mutex<Inner>>,
    pool: Arc<pool::Pool>,
}

#[derive(Default)]
struct Inner {
    config: store::Config,
    records: Vec<SessionRecord>,
    live: HashMap<String, Live>,
    loaded: bool,
    probe: Option<Probe>,
    signed_in: Option<bool>,
    /// 最近一次登录验证的时间；`signed_in` 为 None 时不对外输出。
    login_verified_at: Option<u64>,
    /// 登录结论的代际；每次结论变化自增，迟到的探测据此丢弃。
    login_generation: u64,
}

impl Inner {
    fn accepts_check(&self, confirmed_path: Option<&str>) -> bool {
        // 启用开关已随独立会话面板移除，检测不能再被它挡住，否则按钮静默无效。
        // 已保存路径也视为用户确认过：手动「重新检测」会显式带上它，用于
        // 刷新登录结论；候选路径仍要求与最近一次扫描结果一致。
        confirmed_path.is_none_or(|path| {
            self.config.cli_path.as_deref() == Some(path)
                || self
                    .probe
                    .as_ref()
                    .and_then(|p| p.candidate_path.as_deref())
                    == Some(path)
        })
    }
}

#[derive(Clone, Default)]
struct Probe {
    state: String,
    detail: Option<String>,
    handshake: Option<verify::AgentHandshake>,
    candidate_path: Option<String>,
}

struct Live {
    generation: u64,
    project: PathBuf,
    acp_session_id: Option<String>,
    full_access: bool,
    agent: Option<Arc<AgentChild>>,
    lease: Option<Arc<pool::Lease>>,
    handshake: Option<verify::AgentHandshake>,
    status: String,
    transcript: Vec<Entry>,
    config_options: Vec<ConfigOption>,
    config_values: BTreeMap<String, String>,
    pending: HashMap<String, PendingPermission>,
    pending_order: Vec<String>,
    native_approval: Option<NativeApproval>,
    goal_tool: Option<GoalBridge>,
    native_has_text: bool,
    native_output: Option<NativeOutput>,
    native_permission_rejected: bool,
    stop_reason: Option<String>,
    error: Option<String>,
    read_only: bool,
    /// session/load 回放期间只写这块缓冲，成功后整体替换；失败保留旧缓存。
    replay: Option<Vec<Entry>>,
    title: String,
    updated_at: u64,
    turn: Option<u128>,
    commands: Vec<Value>,
}

#[derive(Default)]
struct NativeOutput {
    frames: Vec<String>,
    bytes: usize,
    has_reasoning: bool,
    occupancy: Option<(u64, u64)>,
}

const NATIVE_OUTPUT_BYTES: usize = 1024 * 1024;

fn usage_count(value: &Value) -> Option<u64> {
    value.as_u64().filter(|count| *count < (1 << 53))
}

fn native_usage_frame(output: &NativeOutput, response: &Value) -> Option<String> {
    let (used, size) = output.occupancy?;
    let mut usage = json!({ "contextWindow": size });
    let actual = &response["usage"];
    for (from, to) in [
        ("inputTokens", "inputTokens"),
        ("outputTokens", "outputTokens"),
        ("cachedReadTokens", "cacheReadTokens"),
        ("cachedWriteTokens", "cacheWriteTokens"),
        ("thoughtTokens", "reasoningTokens"),
    ] {
        if let Some(count) = usage_count(&actual[from]) {
            usage[to] = json!(count);
        }
    }
    let frame = json!({ "v": 2, "type": "usage", "used": used, "usage": usage }).to_string();
    (output.bytes + frame.len() < NATIVE_OUTPUT_BYTES).then_some(frame)
}

struct PendingPermission {
    request_id: Value,
    allow: String,
    reject: String,
    title: String,
    detail: Option<String>,
}

struct NativeApproval {
    nonce: u128,
    request_id: Value,
    cancelled: Result<Value, RpcError>,
    view: Value,
    respondent: NativeRespondent,
    started: Instant,
}

type NativeRespondent = Box<dyn FnOnce(&Path, bool) -> Result<Value, RpcError> + Send>;
const NATIVE_APPROVAL_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Clone)]
struct ConfigOption {
    id: String,
    category: Option<String>,
    name: String,
    description: Option<String>,
    current_value: String,
    kind: String,
    values: Vec<(String, String)>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionSummary {
    id: String,
    title: String,
    project: String,
    updated_at: u64,
    status: String,
    cached: bool,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionView {
    id: String,
    title: String,
    project: String,
    status: String,
    generation: u64,
    acp_session_id: Option<String>,
    transcript: Vec<Entry>,
    config_options: Vec<ConfigOptionView>,
    stop_reason: Option<String>,
    error: Option<String>,
    read_only: bool,
    live: bool,
    resumable: bool,
    permission: Option<PermissionView>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConfigOptionView {
    id: String,
    name: String,
    description: Option<String>,
    current_value: String,
    kind: String,
    values: Vec<ConfigValueView>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConfigValueView {
    value: String,
    name: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PermissionView {
    request_id: String,
    title: String,
    detail: Option<String>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentInfoView {
    name: Option<String>,
    version: Option<String>,
    load_session: bool,
    resume: bool,
    close: bool,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FailureView {
    /// connection / login / quota / rate_limit / content_refused / other
    kind: String,
    /// Unix 时间戳（秒）。
    at: u64,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KernelVersionView {
    version: String,
    active: bool,
    compatible: bool,
    code: Option<&'static str>,
    reason: Option<String>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StatusView {
    enabled: bool,
    cli_path: Option<String>,
    cli_version: Option<String>,
    candidate_path: Option<String>,
    login_state: &'static str,
    /// 最近一次登录验证的 Unix 时间戳（秒）；`login_state` 为 `unknown` 时为 None。
    login_verified_at: Option<u64>,
    kernel_version: Option<String>,
    kernel_compatible: bool,
    kernel_compatibility_code: Option<&'static str>,
    kernel_compatibility_reason: Option<String>,
    /// 能力探测用的最低 DSH 版本；由 `kernel_compat` 维护，前端不另写一份。
    kernel_min_version: &'static str,
    /// 本机每个已安装内核版本的兼容结果。诊断页据此列出可一键切换的版本；
    /// 失败项保留机器码和原因，便于解释为什么不能选。
    kernel_versions: Vec<KernelVersionView>,
    state: String,
    detail: Option<String>,
    agent: Option<AgentInfoView>,
    sessions: Vec<SessionSummary>,
    approved_projects: Vec<String>,
    last_failure: Option<FailureView>,
    max_live: usize,
}

pub(super) fn state_of(app: &AppHandle) -> AcpState {
    app.state::<AcpState>().inner().clone()
}

fn with_inner<T>(state: &AcpState, action: impl FnOnce(&mut Inner) -> T) -> T {
    let mut guard = crate::lock(&state.inner);
    action(&mut guard)
}

fn ensure_loaded(inner: &mut Inner) {
    if inner.loaded {
        return;
    }
    inner.config = store::load_config();
    inner.records = store::load_sessions();
    // 登录结论只对保存时的 CLI 路径 / 版本有效；路径或版本变化时
    // `set_cli_path` / `record_cli_probe` 已清空并落盘，这里直接还原。
    inner.signed_in = match inner.config.login_state.as_deref() {
        Some("signed_in") => Some(true),
        Some("needs_login") => Some(false),
        _ => None,
    };
    inner.login_verified_at = inner
        .config
        .login_verified_at
        .filter(|at| *at > 0 && inner.signed_in.is_some());
    inner.loaded = true;
}

/// 只更新内存中的登录结论；落盘由调用方在本次锁释放后调用 `persist_config`。
/// 写盘失败只记 shell 日志，不回滚内存状态。
fn mark_login_state(inner: &mut Inner, signed_in: bool) {
    let at = crate::shell::process::epoch_secs();
    inner.signed_in = Some(signed_in);
    inner.login_verified_at = Some(at);
    inner.config.login_state = Some(
        (if signed_in {
            "signed_in"
        } else {
            "needs_login"
        })
        .to_string(),
    );
    inner.config.login_verified_at = Some(at);
    inner.login_generation = inner.login_generation.saturating_add(1);
}

/// CLI 路径 / 版本变化时清空内存与配置中的登录结论；调用方负责落盘。
fn forget_login_state(inner: &mut Inner) {
    inner.signed_in = None;
    inner.login_verified_at = None;
    inner.config.login_state = None;
    inner.config.login_verified_at = None;
    inner.login_generation = inner.login_generation.saturating_add(1);
}

fn login_view(inner: &Inner) -> (&'static str, Option<u64>) {
    match inner.signed_in {
        Some(true) => ("signed_in", inner.login_verified_at),
        Some(false) => ("needs_login", inner.login_verified_at),
        None => ("unknown", None),
    }
}

/// 启动时只核对配置里的 CLI 是否仍可用；失效路径不触发探测。
fn startup_probe_program(config: &store::Config) -> Option<PathBuf> {
    config
        .cli_path
        .as_deref()
        .and_then(|path| verify::check_program(path).ok())
}

/// 读取当前登录结论代际；调用方在发起探测前取一份，写回时据此丢弃迟到结果。
fn login_generation(state: &AcpState) -> u64 {
    with_inner(state, |inner| {
        ensure_loaded(inner);
        inner.login_generation
    })
}

/// 把一次 usage 登录探测写回内存与配置。只接受当前配置仍指向同一 CLI 且
/// 代际未变的结果；Unknown 保留已有结论（包括持久化的上次结果），不清空也不误报。
fn apply_login_probe(state: &AcpState, program: &Path, generation: u64, probe: LoginProbe) -> bool {
    let signed_in = match probe {
        LoginProbe::SignedIn => true,
        LoginProbe::SignedOut => false,
        LoginProbe::Unknown => return false,
    };
    let updated = with_inner(state, |inner| {
        ensure_loaded(inner);
        // 保存路径按 check_program 的口径 trim 后比较，兼容旧配置里的边缘空白。
        let same_cli = inner
            .config
            .cli_path
            .as_deref()
            .map(str::trim)
            .map(Path::new)
            == Some(program);
        if inner.login_generation != generation || !same_cli {
            return false;
        }
        mark_login_state(inner, signed_in);
        true
    });
    if updated {
        // 写盘失败只记 shell 日志；内存结论已经生效。
        persist_config(state);
    }
    updated
}

/// 握手成功后的登录刷新。探测函数由调用方注入，测试用假结果验证 StatusView
/// 与持久化接线。
fn refresh_login_after_handshake(
    state: &AcpState,
    program: &Path,
    probe: impl FnOnce(&Path) -> LoginProbe,
) -> bool {
    let generation = login_generation(state);
    apply_login_probe(state, program, generation, probe(program))
}

/// `acp_check` 的登录刷新只在用户显式确认路径时执行；启动后首次打开设置页
/// 自动触发的检测（confirmed_path 为 None）不额外跑 `agy usage`。
fn refresh_login_after_check(
    state: &AcpState,
    program: Option<PathBuf>,
    confirmed_path: Option<&str>,
    probe: impl FnOnce(&Path) -> LoginProbe,
) -> bool {
    if confirmed_path.is_none() {
        return false;
    }
    let Some(program) = program else {
        return false;
    };
    refresh_login_after_handshake(state, &program, probe)
}

/// 校验路径后再消费一次性启动守卫；空路径或失效路径不会吞掉守卫。
fn claim_startup_login_probe(config: &store::Config, started: &AtomicBool) -> Option<PathBuf> {
    let program = startup_probe_program(config)?;
    if started.swap(true, Ordering::SeqCst) {
        return None;
    }
    Some(program)
}

/// 启动探测的唯一编排入口：先校验路径、再占守卫、读代际，最后交给 `spawn`。
/// `spawn` 返回 false（例如线程创建失败）时复位守卫，允许后续重试。
fn start_startup_login_probe(
    state: &AcpState,
    config: &store::Config,
    started: &AtomicBool,
    spawn: impl FnOnce(PathBuf, u64) -> bool,
) -> bool {
    let Some(program) = claim_startup_login_probe(config, started) else {
        return false;
    };
    let generation = login_generation(state);
    if !spawn(program, generation) {
        started.store(false, Ordering::SeqCst);
        return false;
    }
    true
}

/// 壳启动时后台核对一次登录状态，不阻塞 UI；结果 Unknown 时保留上次结论。
pub(crate) fn spawn_startup_login_probe(app: &AppHandle) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    let config = store::load_config();
    let state = state_of(app);
    let _ = start_startup_login_probe(&state, &config, &STARTED, |program, generation| {
        let state = state.clone();
        let spawned = std::thread::Builder::new()
            .name("dsh-acp-login-probe".to_string())
            .spawn(move || {
                let probe = subscription_antigravity::probe_login(&program);
                apply_login_probe(&state, &program, generation, probe);
            });
        if spawned.is_err() {
            crate::shell::shell_events::record(
                "acp-login",
                "启动登录状态探测线程未启动；保留上次验证结果",
            );
        }
        spawned.is_ok()
    });
}

fn emit(app: &AppHandle, payload: Value) {
    let _ = app.emit(EVENT, payload);
}

fn emit_session_view(app: &AppHandle, id: &str, generation: u64, view: &SessionView) {
    if is_native(id) {
        return;
    }
    emit(
        app,
        json!({
            "sessionId": id,
            "generation": generation,
            "kind": "session",
            "session": view,
        }),
    );
}

fn emit_entry(app: &AppHandle, id: &str, generation: u64, entry: &Entry) {
    if is_native(id) {
        return;
    }
    emit(
        app,
        json!({
            "sessionId": id,
            "generation": generation,
            "kind": "entry",
            "entry": entry,
        }),
    );
}

fn emit_closed(app: &AppHandle, id: &str) {
    if !is_native(id) {
        emit(app, json!({ "sessionId": id, "kind": "closed" }));
    }
}
fn view_of(inner: &Inner, id: &str) -> Option<SessionView> {
    if let Some(live) = inner.live.get(id) {
        let permission = live
            .pending_order
            .iter()
            .filter_map(|key| live.pending.get(key))
            .next()
            .map(|pending| PermissionView {
                request_id: key_of(&pending.request_id),
                title: pending.title.clone(),
                detail: pending.detail.clone(),
            });
        return Some(SessionView {
            id: id.to_string(),
            title: live.title.clone(),
            project: live.project.to_string_lossy().to_string(),
            status: live.status.clone(),
            generation: live.generation,
            acp_session_id: live.acp_session_id.clone(),
            transcript: live.transcript.clone(),
            config_options: live
                .config_options
                .iter()
                .map(|option| ConfigOptionView {
                    id: option.id.clone(),
                    name: option.name.clone(),
                    description: option.description.clone(),
                    current_value: live
                        .config_values
                        .get(&option.id)
                        .cloned()
                        .unwrap_or_else(|| option.current_value.clone()),
                    kind: option.kind.clone(),
                    values: option
                        .values
                        .iter()
                        .map(|(value, name)| ConfigValueView {
                            value: value.clone(),
                            name: name.clone(),
                        })
                        .collect(),
                })
                .collect(),
            stop_reason: live.stop_reason.clone(),
            error: live.error.clone(),
            read_only: live.read_only,
            live: live.agent.is_some(),
            resumable: live.acp_session_id.is_some(),
            permission,
        });
    }
    let record = inner.records.iter().find(|record| record.id == id)?;
    Some(SessionView {
        id: record.id.clone(),
        title: record.title.clone(),
        project: record.project.clone(),
        status: "cached".to_string(),
        generation: 0,
        acp_session_id: record.acp_session_id.clone(),
        transcript: record.transcript.clone(),
        config_options: Vec::new(),
        stop_reason: None,
        error: None,
        read_only: false,
        live: false,
        resumable: record.acp_session_id.is_some(),
        permission: None,
    })
}

fn key_of(request_id: &Value) -> String {
    match request_id {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn sync_record(inner: &mut Inner, id: &str) {
    let Some(live) = inner.live.get(id) else {
        return;
    };
    let snapshot = SessionRecord {
        id: id.to_string(),
        acp_session_id: live.acp_session_id.clone(),
        full_access: live.full_access,
        project: live.project.to_string_lossy().to_string(),
        title: live.title.clone(),
        updated_at: live.updated_at,
        config_values: live.config_values.clone(),
        transcript: if is_native(id) {
            Vec::new()
        } else {
            live.transcript.clone()
        },
    };
    match inner.records.iter_mut().find(|record| record.id == id) {
        Some(record) => *record = snapshot,
        None => inner.records.push(snapshot),
    }
}

fn persist(state: &AcpState) -> bool {
    let outcome = with_inner(state, |inner| {
        inner
            .records
            .sort_by_key(|record| std::cmp::Reverse(record.updated_at));
        store::save_sessions(&inner.records)
    });
    if let Err(error) = outcome {
        crate::shell::shell_events::record("acp-cache", &error);
        return false;
    }
    true
}

fn persist_config(state: &AcpState) -> bool {
    let outcome = with_inner(state, |inner| store::save_config(&inner.config));
    if let Err(error) = outcome {
        crate::shell::shell_events::record("acp-cache", &error);
        return false;
    }
    true
}

fn message_has(message: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| message.contains(needle))
}

/// 从 CLI 返回的错误文案分类。只在消息文本层面归因；未知错误不猜。
fn classify_failure_message(message: &str) -> &'static str {
    let message = message.to_lowercase();
    // 额度优先于限流：Google 会把两者写成 "RESOURCE_EXHAUSTED: Quota exceeded"，
    // 先判 rate limit 会把额度耗尽误开放成「继续生成」。
    if message_has(
        &message,
        &[
            "quota",
            "insufficient balance",
            "insufficient credit",
            "out of credits",
            "credit balance",
            "额度",
            "余额",
            "配额",
        ],
    ) {
        return "quota";
    }
    if message_has(
        &message,
        &[
            "rate limit",
            "rate-limit",
            "too many requests",
            "resource_exhausted",
            "resource exhausted",
            "429",
            "限流",
            "限速",
            "频繁",
            "请求过多",
            "频率限制",
        ],
    ) {
        return "rate_limit";
    }
    if message_has(&message, &["timeout", "timed out", "超时"]) {
        return "connection_timeout";
    }
    if message_has(
        &message,
        &[
            "connection reset",
            "connection refused",
            "econnreset",
            "econnrefused",
            "broken pipe",
            "socket hang up",
            "socket",
            "unexpected eof",
            "connection closed",
            "连接已断开",
            "连接中断",
            "连接被重置",
            "连接失败",
            "网络",
        ],
    ) {
        return "connection_lost";
    }
    if message_has(
        &message,
        &["refusal", "content policy", "safety", "blocked"],
    ) {
        return "content_refused";
    }
    "error"
}

fn classify_rpc_failure(error: &RpcError) -> &'static str {
    if verify::is_auth_required(error) {
        return "needs_login";
    }
    classify_failure_message(&error.message)
}

/// 持久化只展示粗分类；RpcError 原文不落盘。
fn failure_category(code: &str) -> &'static str {
    match code {
        "needs_login" => "login",
        "connection_lost" | "connection_timeout" | SHARED_FRONTEND_LOST => "connection",
        "rate_limit" => "rate_limit",
        "quota" => "quota",
        "content_refused" | "refusal" => "content_refused",
        _ => "other",
    }
}

fn failure_code_for_stop(stop: &str) -> &'static str {
    match stop {
        "content_refused" => "content_refused",
        "rate_limit" => "rate_limit",
        "quota" => "quota",
        "needs_login" => "needs_login",
        "connection_lost" => "connection_lost",
        "connection_timeout" => "connection_timeout",
        "no_text" => "no_text",
        _ => "error",
    }
}

fn record_last_failure(inner: &mut Inner, code: &str, binding: &str) {
    inner.config.last_failure = Some(store::FailureRecord {
        kind: failure_category(code).to_string(),
        at: now(),
        binding: Some(binding.to_string()),
    });
}

fn clear_last_failure(inner: &mut Inner) -> bool {
    inner.config.last_failure.take().is_some()
}

/// 切换到另一个 Gemini 会话时，旧会话的失败提示不再适用。
fn clear_failure_for_other_session(inner: &mut Inner, binding: &str) -> bool {
    if inner
        .config
        .last_failure
        .as_ref()
        .is_some_and(|failure| failure.binding.as_deref() != Some(binding))
    {
        return clear_last_failure(inner);
    }
    false
}

fn clear_failure_for_other_session_loaded(inner: &mut Inner, binding: &str) -> bool {
    ensure_loaded(inner);
    clear_failure_for_other_session(inner, binding)
}

fn clear_failure_loaded(inner: &mut Inner) -> bool {
    ensure_loaded(inner);
    clear_last_failure(inner)
}

fn record_turn_failure_loaded(inner: &mut Inner, code: &str, binding: &str) {
    ensure_loaded(inner);
    record_last_failure(inner, code, binding);
}

/// 工作台打开/核对另一个会话时调用；只清其他会话留下的提示。
pub(super) fn note_session_activity(app: &AppHandle, binding: &str) {
    let state = state_of(app);
    let cleared = with_inner(&state, |inner| {
        clear_failure_for_other_session_loaded(inner, binding)
    });
    if cleared {
        persist_config(&state);
    }
}

/// 工作台显式新建绑定：历史失败不再属于当前会话。
pub(super) fn clear_failure(app: &AppHandle) {
    let state = state_of(app);
    let cleared = with_inner(&state, clear_failure_loaded);
    if cleared {
        persist_config(&state);
    }
}

/// native 轮次在 broker 之外结束（例如 600s 桥超时）时补记一次失败。
pub(super) fn note_turn_failure(app: &AppHandle, binding: &str, code: &str) {
    let state = state_of(app);
    with_inner(&state, |inner| {
        record_turn_failure_loaded(inner, code, binding);
    });
    persist_config(&state);
}

/// 把 CLI 错误原文压成可展示的一行；去掉控制字符、授权 URL 查询串和常见凭据。
pub(super) fn sanitize_failure_message(message: &str) -> String {
    const MAX_CHARS: usize = 300;
    let mut tokens: Vec<String> = Vec::new();
    let mut redact_next = false;
    for token in message.split_whitespace() {
        if redact_next {
            redact_next = false;
            tokens.push("<已隐藏>".to_string());
            continue;
        }
        let lower = token.to_ascii_lowercase();
        if lower == "bearer" || lower == "basic" {
            tokens.push(token.to_string());
            redact_next = true;
            continue;
        }
        if token.starts_with("http://") || token.starts_with("https://") {
            let cut = token.find(['?', '#']).unwrap_or(token.len());
            let visible = &token[..cut];
            tokens.push(if cut < token.len() {
                format!("{visible}?<已隐藏>")
            } else {
                visible.to_string()
            });
            continue;
        }
        let redacted = [
            "token=",
            "secret=",
            "password=",
            "access_token=",
            "refresh_token=",
            "api_key=",
        ]
        .iter()
        .find_map(|key| {
            lower
                .find(key)
                .map(|index| format!("{}<已隐藏>", &token[..index + key.len()]))
        });
        if let Some(value) = redacted {
            tokens.push(value);
            continue;
        }
        let path_like = token.contains('/') || token.contains('\\') || token.contains(":\\");
        let known_prefix = [
            "sk-",
            "ghp_",
            "github_pat_",
            "xoxb-",
            "xoxp-",
            "AIza",
            "eyJ",
            "ya29.",
            "1//",
        ]
        .iter()
        .any(|prefix| token.starts_with(prefix));
        let has_lower = token.chars().any(|ch| ch.is_ascii_lowercase());
        let has_upper = token.chars().any(|ch| ch.is_ascii_uppercase());
        let has_digit = token.chars().any(|ch| ch.is_ascii_digit());
        let hex = token.len() >= 32 && token.chars().all(|ch| ch.is_ascii_hexdigit());
        let mixed_secret = token.chars().count() >= 32 && has_lower && has_upper && has_digit;
        if known_prefix || (!path_like && (hex || mixed_secret)) {
            tokens.push("<已隐藏>".to_string());
            continue;
        }
        tokens.push(token.to_string());
    }
    let mut text = tokens.join(" ");
    text.retain(|ch| ch == ' ' || !ch.is_control());
    if text.chars().count() > MAX_CHARS {
        text = text.chars().take(MAX_CHARS).collect::<String>() + "…";
    }
    text
}

fn push_native_failure(live: &mut Live, code: &str, message: &str) {
    let Some(output) = &mut live.native_output else {
        return;
    };
    let message = sanitize_failure_message(message);
    let mut failure = json!({ "code": code, "at": now() });
    if !message.is_empty() {
        failure["message"] = json!(message);
    }
    let frame = json!({
        "v": 2,
        "type": "failure",
        "failure": failure,
    })
    .to_string();
    if output.bytes + frame.len() < NATIVE_OUTPUT_BYTES {
        output.bytes += frame.len() + 1;
        output.frames.push(frame);
    }
}

fn new_id() -> String {
    format!("{:016x}", rand::random::<u64>())
}

fn now() -> u64 {
    crate::shell::process::epoch_secs()
}

fn title_from(text: &str, project: &str) -> String {
    let Some(first) = text.lines().map(str::trim).find(|line| !line.is_empty()) else {
        return project_name(project);
    };
    let mut title: String = first.chars().take(48).collect();
    if title.is_empty() {
        return project_name(project);
    }
    if first.chars().count() > 48 {
        title.push('…');
    }
    title
}

fn project_name(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.to_string())
}

/// 列出本机已安装内核版本并逐个跑与接线相同的能力预检。
///
/// 版本来自 `kernel::lifecycle::list_installed`（完整安装才计入），预检复用
/// `kernel_compat::probe`，不按版本号猜能力。`active` 由调用方传入
/// `active.txt` 的当前值：诊断页要区分「已安装」与「这次启动会用的版本」。
fn kernel_version_views(data_dir: &Path, active: Option<&str>) -> Vec<KernelVersionView> {
    crate::kernel::lifecycle::list_installed(data_dir)
        .into_iter()
        .map(|installed| {
            let is_active = active == Some(installed.version.as_str());
            let root = crate::kernel::lifecycle::kernel_dir(data_dir, &installed.version);
            let error = super::kernel_compat::probe(&root).err();
            KernelVersionView {
                version: installed.version,
                active: is_active,
                compatible: error.is_none(),
                code: error.as_ref().map(|error| error.code()),
                reason: error.map(|error| error.to_string()),
            }
        })
        .collect()
}

pub(crate) fn status(app: &AppHandle) -> StatusView {
    let (family, instance) = crate::shell::instance::resolve_default();
    let selected = crate::kernel::lifecycle::instance_active_version(family, instance);
    let data_dir = crate::kernel::lifecycle::data_dir(family);
    let active = crate::kernel::lifecycle::read_active(&data_dir);
    let kernel = crate::plugins::builtin::cmd::resolve_kernel_root(family, selected.as_deref());
    let kernel_version = kernel
        .as_deref()
        .and_then(|root| crate::plugins::builtin::peers::package_version(root, "dsh").ok())
        .or_else(|| {
            crate::kernel::lifecycle::read_active(&crate::kernel::lifecycle::data_dir(family))
        })
        .or(selected);
    let kernel_incompatibility = kernel
        .as_deref()
        .ok_or(super::kernel_compat::IncompatibleKernel::MissingKernel)
        .and_then(super::kernel_compat::probe)
        .err();
    // 兼容时不需要可切换列表；只有不兼容才逐个预检已安装版本，避免每次
    // 打开设置都扫一遍全部内核树。
    let kernel_versions = if kernel_incompatibility.is_some() {
        kernel_version_views(&data_dir, active.as_deref())
    } else {
        Vec::new()
    };
    let state = state_of(app);
    with_inner(&state, |inner| {
        ensure_loaded(inner);
        let snapshots: Vec<SessionRecord> = inner.records.clone();
        let mut sessions: Vec<SessionSummary> = snapshots
            .iter()
            .filter(|record| !is_native(&record.id))
            .map(|record| summary_of_record(inner, record))
            .collect();
        for (id, live) in &inner.live {
            if !is_native(id) && !sessions.iter().any(|session| &session.id == id) {
                sessions.push(SessionSummary {
                    id: id.clone(),
                    title: live.title.clone(),
                    project: live.project.to_string_lossy().to_string(),
                    updated_at: live.updated_at,
                    status: live.status.clone(),
                    cached: false,
                });
            }
        }
        sessions.sort_by_key(|session| std::cmp::Reverse(session.updated_at));
        let (state_name, detail, agent) = probe_state(inner);
        let (login_state, login_verified_at) = login_view(inner);
        StatusView {
            enabled: inner.config.enabled,
            cli_path: inner.config.cli_path.clone(),
            cli_version: inner.config.cli_version.clone(),
            candidate_path: inner.probe.as_ref().and_then(|p| p.candidate_path.clone()),
            login_state,
            login_verified_at,
            kernel_version,
            kernel_compatible: kernel_incompatibility.is_none(),
            kernel_compatibility_code: kernel_incompatibility.as_ref().map(|error| error.code()),
            kernel_compatibility_reason: kernel_incompatibility.map(|error| error.to_string()),
            kernel_min_version: super::kernel_compat::MIN_VERSION,
            kernel_versions,
            state: state_name,
            detail,
            agent,
            sessions,
            approved_projects: inner.config.approved_projects.clone(),
            last_failure: inner
                .config
                .last_failure
                .as_ref()
                .map(|failure| FailureView {
                    kind: failure.kind.clone(),
                    at: failure.at,
                }),
            max_live: MAX_LIVE,
        }
    })
}

fn summary_of_record(inner: &Inner, record: &SessionRecord) -> SessionSummary {
    if let Some(live) = inner.live.get(&record.id) {
        return SessionSummary {
            id: record.id.clone(),
            title: live.title.clone(),
            project: live.project.to_string_lossy().to_string(),
            updated_at: live.updated_at,
            status: live.status.clone(),
            cached: false,
        };
    }
    SessionSummary {
        id: record.id.clone(),
        title: record.title.clone(),
        project: record.project.clone(),
        updated_at: record.updated_at,
        status: "cached".to_string(),
        cached: true,
    }
}

fn probe_state(inner: &Inner) -> (String, Option<String>, Option<AgentInfoView>) {
    match &inner.probe {
        None if inner.config.cli_path.is_none() => (
            "missing".to_string(),
            Some(
                "点「重新检测」查找本机的 agy，或手动选择从 Google 官方渠道安装的 CLI。"
                    .to_string(),
            ),
            None,
        ),
        None => ("unchecked".to_string(), None, None),
        Some(probe) => (
            probe.state.clone(),
            probe.detail.clone(),
            probe.handshake.as_ref().map(|handshake| AgentInfoView {
                name: handshake.agent_name.clone(),
                version: handshake.agent_version.clone(),
                load_session: handshake.load_session,
                resume: handshake.resume,
                close: handshake.close,
            }),
        ),
    }
}

pub(crate) fn list_sessions(app: &AppHandle) -> Vec<SessionSummary> {
    status(app).sessions
}

pub(crate) fn session(app: &AppHandle, id: &str) -> Result<SessionView, String> {
    let state = state_of(app);
    with_inner(&state, |inner| {
        ensure_loaded(inner);
        view_of(inner, id).ok_or_else(|| format!("找不到本地会话 {id}，请从列表重新打开"))
    })
}

/// 关闭旧面板时只回收该面板的进程；不影响原生工作台会话或官方登录。
pub(crate) fn set_enabled(app: &AppHandle, enabled: bool) -> Result<StatusView, String> {
    let state = state_of(app);
    let mut to_close = Vec::new();
    let mut closed_ids = Vec::new();
    with_inner(&state, |inner| {
        ensure_loaded(inner);
        inner.config.enabled = enabled;
        if !enabled {
            // 先落盘再回收：否则最后一次轮次结束后的可见历史会留在内存里丢掉。
            let ids: Vec<String> = inner
                .live
                .keys()
                .filter(|id| !is_native(id))
                .cloned()
                .collect();
            for id in &ids {
                sync_record(inner, id);
                if let Some(agent) = inner.live.remove(id).and_then(|live| live.agent) {
                    to_close.push(agent);
                }
            }
            closed_ids = ids;
            inner.probe = None;
        }
        store::save_config(&inner.config)
    })?;
    persist(&state);
    for id in closed_ids {
        emit_closed(app, &id);
    }
    for agent in to_close {
        agent.close();
    }
    Ok(status(app))
}

/// 保存用户确认的 CLI 路径。路径或版本变化时，旧登录结论不再对应当前
/// CLI，必须与配置一起清空，避免下次启动把旧结论当成当前状态。
fn apply_cli_path(
    inner: &mut Inner,
    path: Option<String>,
    version: Option<String>,
) -> Result<(), String> {
    let mut config = inner.config.clone();
    config.cli_path = path;
    config.cli_version = version;
    let changed = (
        inner.config.cli_path.as_ref(),
        inner.config.cli_version.as_ref(),
    ) != (config.cli_path.as_ref(), config.cli_version.as_ref());
    if changed {
        config.login_state = None;
        config.login_verified_at = None;
    }
    store::save_config(&config)?;
    if changed {
        forget_login_state(inner);
    }
    inner.config = config;
    inner.probe = None;
    Ok(())
}

pub(crate) fn set_cli_path(app: &AppHandle, path: Option<String>) -> Result<StatusView, String> {
    let state = state_of(app);
    let mut normalized = path;
    let mut version = None;
    if let Some(raw) = normalized.take() {
        let program = verify::check_program(&raw)?;
        version = verify::version(&program);
        // 保存校验后的 trim 路径，保证之后的探测结果能按同一份字符串比对。
        normalized = Some(program.to_string_lossy().into_owned());
    }
    with_inner(&state, |inner| {
        ensure_loaded(inner);
        apply_cli_path(inner, normalized, version)
    })?;
    Ok(status(app))
}

pub(crate) fn check(app: &AppHandle, confirmed_path: Option<String>) -> Result<StatusView, String> {
    let state = state_of(app);
    let program = check_cli(&state, confirmed_path.as_deref(), verify::discover_program)?;
    // 只有用户显式确认路径（重新检测 / 选择 CLI）才跑登录探测；启动后
    // 首次打开设置页的自动复验不额外等待 `agy usage`。握手未 ready 时
    // `program` 是 None，同样不探测。
    refresh_login_after_check(
        &state,
        program,
        confirmed_path.as_deref(),
        subscription_antigravity::probe_login,
    );
    Ok(status(app))
}

/// 项目确认是否已被用户明确记住（跨壳重启复用）。
pub(super) fn project_remembered(app: &AppHandle, project: &Path) -> bool {
    let state = state_of(app);
    with_inner(&state, |inner| {
        ensure_loaded(inner);
        let key = project.to_string_lossy();
        inner
            .config
            .approved_projects
            .iter()
            .any(|remembered| remembered == &*key)
    })
}

pub(super) fn remember_project(app: &AppHandle, project: &Path) -> Result<(), String> {
    let state = state_of(app);
    with_inner(&state, |inner| {
        ensure_loaded(inner);
        let key = project.to_string_lossy().to_string();
        if inner
            .config
            .approved_projects
            .iter()
            .any(|remembered| remembered == &key)
        {
            return Ok(());
        }
        let mut config = inner.config.clone();
        config.approved_projects.push(key);
        store::save_config(&config)?;
        inner.config = config;
        Ok(())
    })
}

/// 只撤销一个项目的免确认授权；key 不存在时按成功返回，不重写配置文件。
fn forget_project(inner: &mut Inner, project: &str) -> Result<bool, String> {
    if !inner
        .config
        .approved_projects
        .iter()
        .any(|remembered| remembered == project)
    {
        return Ok(false);
    }
    let mut config = inner.config.clone();
    config
        .approved_projects
        .retain(|remembered| remembered != project);
    store::save_config(&config)?;
    inner.config = config;
    Ok(true)
}

pub(super) fn forget_remembered_project(app: &AppHandle, project: &str) -> Result<(), String> {
    let state = state_of(app);
    with_inner(&state, |inner| {
        ensure_loaded(inner);
        forget_project(inner, project)?;
        Ok(())
    })
}

pub(super) fn forget_remembered_projects(app: &AppHandle) -> Result<(), String> {
    let state = state_of(app);
    with_inner(&state, |inner| {
        ensure_loaded(inner);
        let mut config = inner.config.clone();
        config.approved_projects.clear();
        store::save_config(&config)?;
        inner.config = config;
        Ok(())
    })
}

pub(super) fn configured_program(app: &AppHandle) -> Option<PathBuf> {
    with_inner(&state_of(app), |inner| {
        ensure_loaded(inner);
        verify::check_program(inner.config.cli_path.as_deref()?).ok()
    })
}

pub(super) fn cli_identity(app: &AppHandle) -> Option<(String, Option<String>)> {
    with_inner(&state_of(app), |inner| {
        ensure_loaded(inner);
        let path = inner.config.cli_path.as_deref()?;
        verify::check_program(path).ok()?;
        Some((path.to_owned(), inner.config.cli_version.clone()))
    })
}

pub(super) fn native_project(app: &AppHandle, id: &str) -> Option<PathBuf> {
    with_inner(&state_of(app), |inner| {
        ensure_loaded(inner);
        inner
            .records
            .iter()
            .find(|record| record.id == id && record.acp_session_id.is_some())
            .map(|record| PathBuf::from(&record.project))
    })
}

/// 扫描只公布候选路径。确认必须匹配后端上一次给出的候选，或本壳已保存的
/// 路径（手动重新检测），才能运行或保存它。
fn check_cli(
    state: &AcpState,
    confirmed_path: Option<&str>,
    discover: impl FnOnce() -> Option<PathBuf>,
) -> Result<Option<PathBuf>, String> {
    let (allowed, saved) = with_inner(state, |inner| {
        ensure_loaded(inner);
        (
            inner.accepts_check(confirmed_path),
            inner.config.cli_path.clone(),
        )
    });
    if !allowed {
        return Ok(None);
    }
    let selected = confirmed_path.or(saved.as_deref()).unwrap_or_default();
    let mut checked = None;
    let probe = match verify::check_program(selected) {
        Ok(program) => {
            let version = verify::version(&program);
            checked = Some((program.to_string_lossy().into_owned(), version.clone()));
            match verify::handshake(&program, &std::env::temp_dir()) {
                Err(error) => Probe {
                    state: "incompatible".to_string(),
                    detail: Some(format!("无法与 CLI 建立连接：{error}")),
                    ..Probe::default()
                },
                Ok(handshake) if !handshake.compatible => Probe {
                    state: "incompatible".to_string(),
                    detail: Some(format!(
                        "CLI 使用的通信协议版本为 {}，当前仅支持 v1",
                        handshake.protocol_version
                    )),
                    handshake: Some(handshake),
                    ..Probe::default()
                },
                Ok(handshake) => Probe {
                    state: "ready".to_string(),
                    detail: version,
                    handshake: Some(handshake),
                    ..Probe::default()
                },
            }
        }
        Err(reason) => match discover() {
            Some(path) => Probe {
                state: "detected".to_string(),
                detail: Some("请核对检测到的路径，确认这是你从 Google 官方渠道安装的 CLI。".to_string()),
                candidate_path: Some(path.to_string_lossy().into_owned()),
                ..Probe::default()
            },
            None => Probe {
                state: "missing".to_string(),
                detail: Some(format!("{reason}。在默认安装目录和 PATH 中均未找到 agy。请手动选择 CLI，或安装后重新检测。")),
                ..Probe::default()
            },
        },
    };
    let ready_program = if probe.state == "ready" {
        checked.as_ref().map(|(path, _)| PathBuf::from(path))
    } else {
        None
    };
    let recorded = with_inner(state, |inner| -> Result<bool, String> {
        if !inner.accepts_check(confirmed_path) || inner.config.cli_path != saved {
            return Ok(false);
        }
        record_cli_probe(inner, checked, probe)?;
        Ok(true)
    })?;
    Ok(if recorded { ready_program } else { None })
}

fn record_cli_probe(
    inner: &mut Inner,
    checked: Option<(String, Option<String>)>,
    probe: Probe,
) -> Result<(), String> {
    if let Some((path, version)) = checked {
        if inner.config.cli_path.as_ref() != Some(&path) || inner.config.cli_version != version {
            let mut config = inner.config.clone();
            config.cli_path = Some(path);
            config.cli_version = version;
            config.login_state = None;
            config.login_verified_at = None;
            store::save_config(&config)?;
            inner.config = config;
            forget_login_state(inner);
        }
    }
    inner.probe = Some(probe);
    Ok(())
}

struct Opened {
    program: PathBuf,
    project: PathBuf,
    record: SessionRecord,
    generation: u64,
    id: String,
}

enum OpenOutcome {
    Started(Opened),
    Running(SessionView),
}

#[derive(Debug)]
pub(super) enum OpenError {
    Other(String),
    InUse,
    SessionLimit,
    ProjectChanged,
    BindingMissing,
    Promoted,
    PromotionConflict,
}

impl OpenError {
    pub(super) fn code(&self) -> &'static str {
        match self {
            Self::Other(_) => "cannot_open",
            Self::InUse => "session_in_use",
            Self::SessionLimit => "session_limit",
            Self::ProjectChanged => "project_changed",
            Self::BindingMissing => "binding_missing",
            Self::Promoted => "session_promoted",
            Self::PromotionConflict => "promotion_conflict",
        }
    }

    pub(super) fn into_message(self) -> String {
        match self {
            Self::Other(message) => message,
            Self::InUse => "该 Antigravity 会话正在运行或回收，请稍后".into(),
            Self::SessionLimit => {
                format!("已同时打开 {MAX_LIVE} 个 Gemini 会话；请先关闭一个再新建")
            }
            Self::ProjectChanged => "原会话绑定的项目目录已变更，请新建会话".into(),
            Self::BindingMissing => "原 Antigravity 会话绑定不可用".into(),
            Self::PromotionConflict => {
                "正式会话已绑定另一个 Antigravity 会话，原侧聊绑定已保留".into()
            }
            Self::Promoted => "侧聊已转为正式会话，请打开正式会话继续".into(),
        }
    }
}

impl From<String> for OpenError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<&str> for OpenError {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

/// 一条会话是否真的占着连接（或正在建连接）。失败 / 中断的会话没有进程：既不该
/// 算进并发上限，重新连接时也应该重建一条连接，而不是把旧视图原样递回去。
fn holds_connection(live: &Live) -> bool {
    live.agent.is_some() || live.lease.is_some() || live.status == "opening"
}

/// 准备打开一个会话：校验开关与 CLI 路径、并发上限，复用已有连接或重建一条。
/// 只用「AcpState」，不碰 Tauri，所以「失败的会话必须重建」这一支可以直接测。
fn prepare_open(
    state: &AcpState,
    project: Option<String>,
    session_id: Option<String>,
    native_id: Option<&str>,
) -> Result<OpenOutcome, OpenError> {
    with_inner(state, |inner| -> Result<OpenOutcome, OpenError> {
        ensure_loaded(inner);
        if native_id.is_none() && !inner.config.enabled {
            return Err("Gemini · Antigravity 尚未启用，请先在「设置」中开启".into());
        }
        let raw = inner
            .config
            .cli_path
            .clone()
            .ok_or_else(|| "尚未选择 Antigravity CLI 路径".to_string())?;
        let program = verify::check_program(&raw)?;
        if let Some(id) = native_id {
            if inner.live.contains_key(id) {
                return Err(OpenError::InUse);
            }
        }
        // 只数「真的占着连接或正在建连接」的会话：失败的会话没有进程，
        // 不该继续挡住用户新建。
        let active = inner
            .live
            .values()
            .filter(|live| holds_connection(live))
            .count();
        if active >= MAX_LIVE {
            return Err(OpenError::SessionLimit);
        }
        if let Some(id) = session_id.as_deref() {
            if let Some(existing) = inner.live.get(id) {
                if holds_connection(existing) {
                    let view = view_of(inner, id).ok_or_else(|| "会话视图不可用".to_string())?;
                    return Ok(OpenOutcome::Running(view));
                }
                // 旧连接已经没了：摘掉这条死会话，按同一份记录重建连接（「重新连接」）。
                // 历史在上一次失败时已同步进 records，重建时照旧带回来。
                inner.live.remove(id);
            }
        }
        let (project_path, record) = match session_id {
            Some(id) => {
                let record = inner
                    .records
                    .iter()
                    .find(|record| record.id == id)
                    .cloned()
                    .ok_or_else(|| format!("找不到本地会话 {id}；请新建一个会话"))?;
                (PathBuf::from(&record.project), Some(record))
            }
            None => {
                let raw_project = project
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| "请选择项目目录".to_string())?;
                let path = PathBuf::from(raw_project);
                if !path.is_absolute() {
                    return Err("项目目录必须是绝对路径".into());
                }
                let canonical = std::fs::canonicalize(&path)
                    .map_err(|error| format!("项目目录不可用（{}）：{error}", path.display()))?;
                if !canonical.is_dir() {
                    return Err(format!("不是目录：{}", canonical.display()).into());
                }
                (canonical, None)
            }
        };
        if !project_path.is_dir() {
            return Err(format!("项目目录不存在：{}", project_path.display()).into());
        }
        let generation = NEXT_GENERATION.fetch_add(1, Ordering::SeqCst);
        let id = record
            .as_ref()
            .map(|record| record.id.clone())
            .unwrap_or_else(|| native_id.map(str::to_owned).unwrap_or_else(new_id));
        let title = record
            .as_ref()
            .map(|record| record.title.clone())
            .unwrap_or_else(|| project_name(&project_path.to_string_lossy()));
        let transcript = record
            .as_ref()
            .map(|record| record.transcript.clone())
            .unwrap_or_default();
        let config_values = record
            .as_ref()
            .map(|record| record.config_values.clone())
            .unwrap_or_default();
        let new_record = record.unwrap_or_else(|| SessionRecord {
            id: id.clone(),
            acp_session_id: None,
            full_access: false,
            project: project_path.to_string_lossy().to_string(),
            title: title.clone(),
            updated_at: now(),
            config_values: BTreeMap::new(),
            transcript: transcript.clone(),
        });
        inner.live.insert(
            id.clone(),
            Live {
                generation,
                project: project_path.clone(),
                acp_session_id: new_record.acp_session_id.clone(),
                full_access: new_record.full_access,
                agent: None,
                lease: None,
                handshake: None,
                status: "opening".to_string(),
                transcript,
                config_options: Vec::new(),
                config_values,
                pending: HashMap::new(),
                pending_order: Vec::new(),
                native_approval: None,
                goal_tool: None,
                native_has_text: false,
                native_output: None,
                native_permission_rejected: false,
                stop_reason: None,
                error: None,
                read_only: false,
                replay: None,
                title,
                updated_at: now(),
                turn: None,
                commands: Vec::new(),
            },
        );
        match inner.records.iter_mut().find(|entry| entry.id == id) {
            Some(existing) => *existing = new_record.clone(),
            None => inner.records.push(new_record.clone()),
        }
        Ok(OpenOutcome::Started(Opened {
            program,
            project: project_path,
            record: new_record,
            generation,
            id,
        }))
    })
}

/// 打开或恢复一个会话：先返回 opening 视图，连接在后台线程完成。
pub(crate) fn open(
    app: &AppHandle,
    project: Option<String>,
    session_id: Option<String>,
) -> Result<SessionView, String> {
    if session_id.as_deref().is_some_and(is_native) {
        return Err("此会话只由 DeepSeek 工作台管理".into());
    }
    start_open(app, project, session_id, None, false, None, None).map_err(OpenError::into_message)
}

pub(super) fn open_native(
    app: &AppHandle,
    (scope, id): (&str, &str),
    project: String,
    bound: bool,
    replace_binding: bool,
    goal_tool: Option<GoalBridge>,
    side_fork_source: Option<String>,
) -> Result<(), OpenError> {
    if bound && !replace_binding && pool_enabled() {
        let state = state_of(app);
        if native_bound_session(&state, id)
            .is_some_and(|remote| state.pool.has_remote(scope, &remote))
        {
            return Err(OpenError::InUse);
        }
    }
    start_open(
        app,
        Some(project),
        bound.then(|| id.to_string()),
        Some((scope, id)),
        replace_binding,
        goal_tool,
        side_fork_source,
    )
    .map(|_| ())
}

const NATIVE_PROMOTED_TO: &str = "xlink:promoted-to";
const NATIVE_PROMOTION_FORK: &str = "xlink:promotion-fork";
const NATIVE_EMPTY_BINDING: &str = "xlink:empty-binding";
const NATIVE_SIDE_FORKED: &str = "xlink:side-forked";

fn same_project(first: &str, second: &str) -> bool {
    std::path::Path::new(first) == std::path::Path::new(second)
        || std::fs::canonicalize(first)
            .is_ok_and(|path| std::fs::canonicalize(second).is_ok_and(|other| path == other))
}

pub(super) fn promote_native(
    state: &AcpState,
    source: &str,
    target: &str,
    project: &str,
) -> Result<(), OpenError> {
    with_inner(state, |inner| {
        ensure_loaded(inner);
        if inner.live.contains_key(source) || inner.live.contains_key(target) {
            return Err(OpenError::InUse);
        }
        let target_record = inner.records.iter().find(|record| record.id == target);
        if let Some(record) = target_record {
            if !same_project(&record.project, project) {
                return Err(OpenError::ProjectChanged);
            }
        }
        let target_bound = target_record.filter(|record| record.acp_session_id.is_some());
        let mut records = inner.records.clone();
        let Some(previous) = records.iter_mut().find(|record| record.id == source) else {
            // An explicitly recovered formal session may be the only record left.
            return target_bound.map(|_| ()).ok_or(OpenError::BindingMissing);
        };
        if !same_project(&previous.project, project) {
            return Err(OpenError::ProjectChanged);
        }
        if let Some(promoted_to) = previous.config_values.get(NATIVE_PROMOTED_TO) {
            if promoted_to != target {
                return Err(OpenError::Promoted);
            }
            return target_bound.map(|_| ()).ok_or(OpenError::BindingMissing);
        }
        if let Some(target_record) = target_bound {
            if previous.acp_session_id.is_some()
                && previous.acp_session_id != target_record.acp_session_id
            {
                return Err(OpenError::PromotionConflict);
            }
        } else if previous.acp_session_id.is_none() {
            return Err(OpenError::BindingMissing);
        }
        let mut promoted = target_bound.cloned().unwrap_or_else(|| {
            let mut record = previous.clone();
            record.full_access = false;
            record.config_values.remove(NATIVE_SIDE_FORKED);
            record.config_values.remove(NATIVE_EMPTY_BINDING);
            record
                .config_values
                .insert(NATIVE_PROMOTION_FORK.into(), "1".into());
            record
        });
        promoted.id = target.to_owned();
        previous.acp_session_id = None;
        previous.full_access = false;
        previous
            .config_values
            .insert(NATIVE_PROMOTED_TO.into(), target.into());
        records.retain(|record| record.id != target);
        records.push(promoted);
        store::save_sessions(&records)?;
        inner.records = records;
        Ok(())
    })
}

pub(super) fn native_side_fork_source(
    state: &AcpState,
    source: &str,
    target: &str,
    project: &str,
) -> Option<String> {
    with_inner(state, |inner| {
        ensure_loaded(inner);
        let parent = inner.records.iter().find(|record| record.id == source)?;
        let target = inner.records.iter().find(|record| record.id == target);
        if inner.live.contains_key(source)
            || parent.config_values.contains_key(NATIVE_PROMOTED_TO)
            || parent.config_values.contains_key(NATIVE_EMPTY_BINDING)
            || !same_project(&parent.project, project)
            || target.is_some_and(|record| {
                record.full_access
                    || record.config_values.contains_key(NATIVE_SIDE_FORKED)
                    || (record.acp_session_id.is_some()
                        && !record.config_values.contains_key(NATIVE_EMPTY_BINDING))
            })
        {
            return None;
        }
        parent.acp_session_id.clone()
    })
}

pub(super) fn native_side_forked(app: &AppHandle, id: &str) -> bool {
    with_inner(&state_of(app), |inner| {
        inner
            .live
            .get(id)
            .is_some_and(|live| live.config_values.contains_key(NATIVE_SIDE_FORKED))
    })
}

pub(super) fn native_resume_binding(
    state: &AcpState,
    id: &str,
    project: &str,
    resume: bool,
) -> Result<bool, OpenError> {
    with_inner(state, |inner| {
        ensure_loaded(inner);
        match inner.records.iter().find(|record| record.id == id) {
            Some(record) if record.config_values.contains_key(NATIVE_PROMOTED_TO) => {
                Err(OpenError::Promoted)
            }
            Some(record) if !same_project(&record.project, project) => {
                Err(OpenError::ProjectChanged)
            }
            record => {
                let bound = record.is_some_and(|record| record.acp_session_id.is_some());
                if resume && !bound {
                    return Err(OpenError::BindingMissing);
                }
                Ok(bound)
            }
        }
    })
}

fn start_open(
    app: &AppHandle,
    project: Option<String>,
    session_id: Option<String>,
    native: Option<(&str, &str)>,
    replace_binding: bool,
    goal_tool: Option<GoalBridge>,
    side_fork_source: Option<String>,
) -> Result<SessionView, OpenError> {
    let state = state_of(app);
    let outcome = prepare_open(&state, project, session_id, native.map(|(_, id)| id))?;
    let scope = native.map(|(scope, _)| scope.to_owned());
    let opened = match outcome {
        OpenOutcome::Running(view) => return Ok(view),
        OpenOutcome::Started(opened) => opened,
    };
    let id = opened.id.clone();
    let generation = opened.generation;
    let view = with_inner(&state, |inner| {
        inner.live.get_mut(&id)?.goal_tool = goal_tool;
        view_of(inner, &id)
    })
    .ok_or_else(|| "会话视图不可用".to_string())?;
    emit_session_view(app, &id, generation, &view);
    persist(&state);
    let app_for_thread = app.clone();
    let state_for_thread = state.clone();
    let result = std::thread::Builder::new()
        .name("acp-open".to_string())
        .spawn(move || {
            connect(
                app_for_thread,
                state_for_thread,
                opened,
                scope,
                replace_binding,
                side_fork_source,
            );
        });
    if let Err(error) = result {
        let detail = format!("无法启动连接线程：{error}");
        set_failure(app, &state, &id, generation, "error", detail.clone());
        if is_native(&id) {
            let _ = close_session(app, &id);
        }
        return Err(detail.into());
    }
    Ok(view)
}

fn pool_enabled() -> bool {
    cfg!(windows) && std::env::var("DSH_XLINK_ACP_POOL").as_deref() == Ok("1")
}

fn connect(
    app: AppHandle,
    state: AcpState,
    opened: Opened,
    scope: Option<String>,
    replace_binding: bool,
    side_fork_source: Option<String>,
) {
    let Opened {
        id,
        generation,
        project,
        record,
        program,
    } = opened;
    let handler_state = state.clone();
    let handler_app = app.clone();
    let handler_id = id.clone();
    let handler: Handler = Arc::new(move |frame| {
        on_frame(&handler_app, &handler_state, &handler_id, generation, frame)
    });
    let exit_state = state.clone();
    let exit_app = app.clone();
    let exit_id = id.clone();
    let on_exit: super::rpc::ExitHook = Arc::new(move |reason| {
        on_agent_exit(&exit_app, &exit_state, &exit_id, generation, reason);
    });
    let resume_id = record
        .acp_session_id
        .as_deref()
        .filter(|_| !replace_binding);
    let isolated = verify::process_per_session(&program);
    let (full_access, args) = session_launch_args(&record, resume_id, isolated);
    if !is_current(&state, &id, generation) {
        return;
    }
    let lease = scope
        .filter(|_| isolated && !full_access && pool_enabled())
        .and_then(|scope| {
            let metadata = program.metadata().ok()?;
            let canonical_program = std::fs::canonicalize(&program).ok()?;
            let canonical_project = std::fs::canonicalize(&project).ok()?;
            let modified = metadata.modified().ok()?;
            let (version, login_generation) = with_inner(&state, |inner| {
                (inner.signed_in == Some(true)
                    && inner.config.cli_path.as_deref().map(Path::new) == Some(program.as_path()))
                .then_some((inner.config.cli_version.clone()?, inner.login_generation))
            })?;
            let key = pool::Key {
                scope,
                project: canonical_project,
                program: canonical_program,
                version,
                modified,
                size: metadata.len(),
                login_generation,
                args: args.clone(),
            };
            state
                .pool
                .lease(key, generation, handler.clone(), on_exit.clone())
                .map(|lease| (lease, login_generation))
        });
    let _opening = lease.as_ref().map(|(lease, _)| crate::lock(&lease.opening));
    // Only opening RPCs serialize. Each worker can stream and stop while a peer opens.
    let _setup = lease.as_ref().map(|(lease, _)| lease.serialize_setup());
    let shared = lease
        .as_ref()
        .filter(|(lease, login_generation)| {
            with_inner(&state, |inner| {
                if !lease.accepts_setup()
                    || inner.signed_in != Some(true)
                    || inner.login_generation != *login_generation
                {
                    return false;
                }
                let Some(live) = inner
                    .live
                    .get_mut(&id)
                    .filter(|live| live.generation == generation && live.status == "opening")
                else {
                    return false;
                };
                live.lease = Some(lease.clone());
                true
            })
        })
        .map(|(lease, _)| lease);
    let (agent, handshake) = if let Some(lease) = shared {
        (lease.agent(), lease.handshake())
    } else {
        if !is_current(&state, &id, generation) {
            return;
        }
        let agent = match AgentChild::spawn(&program, &args, &project, handler, on_exit) {
            Ok(agent) => agent,
            Err(error) => {
                set_failure(&app, &state, &id, generation, "error", error);
                return;
            }
        };
        if !is_current(&state, &id, generation) {
            agent.close();
            return;
        }
        match verify::initialize(&agent) {
            Ok(response) => (agent, verify::parse_handshake(&response)),
            Err(error) => {
                agent.close();
                set_failure(&app, &state, &id, generation, "error", error);
                return;
            }
        }
    };
    if !handshake.compatible {
        agent.close();
        set_failure(
            &app,
            &state,
            &id,
            generation,
            "incompatible",
            format!(
                "CLI protocol version {} is not ACP v1",
                handshake.protocol_version
            ),
        );
        return;
    }
    let close_independent = || {
        if shared.is_none() {
            agent.close();
        }
    };
    if shared.is_some_and(|lease| resume_id.is_some_and(|id| lease.has_remote(id))) {
        set_failure(
            &app,
            &state,
            &id,
            generation,
            "error",
            "ACP conversation already has a worker".into(),
        );
        return;
    }
    let servers = with_inner(&state, |inner| match inner.live.get_mut(&id) {
        Some(live) if live.generation == generation => {
            live.agent = Some(agent.clone());
            live.handshake = Some(handshake.clone());
            live.goal_tool = live
                .goal_tool
                .take()
                .and_then(|bridge| bridge.for_launch(full_access));
            Some(live.goal_tool.as_ref().map(GoalBridge::server).transpose())
        }
        _ => None,
    });
    let promotion_fork = record.config_values.contains_key(NATIVE_PROMOTION_FORK);
    let fork_source = if replace_binding {
        None
    } else if promotion_fork {
        resume_id
    } else {
        side_fork_source.as_deref()
    };
    let mut forked = false;
    let mut restoring = false;
    let mut global_revision = None;
    let outcome = match servers {
        None => {
            close_independent();
            return;
        }
        Some(Err(error)) => Err(RpcError::transport(error)),
        Some(Ok(servers)) => {
            let response = fork_session(
                &handshake,
                &project,
                fork_source,
                resume_id,
                servers.as_ref(),
                |params| agent.request("session/fork", params, Some(Duration::from_secs(15))),
            )
            .or_else(|error| {
                // A timed-out fork can still create a worker. Never keep admitting to that frontend.
                if error.code == 0 && shared.is_some() {
                    return Err(error);
                }
                crate::shell::shell_events::record(
                    "acp-native",
                    &format!("session/fork fallback ({})", error.code),
                );
                Ok(None)
            });
            if let Err(error) = response {
                Err(error)
            } else if let Ok(Some(response)) = response {
                forked = true;
                crate::shell::shell_events::record("acp-native", "session/fork succeeded");
                Ok(response)
            } else {
                restoring = resume_id.is_some();
                session_request(&handshake, &project, resume_id, is_native(&id), servers).and_then(
                    |(method, mut params)| {
                        // ACP v1 permits systemPrompt only on these setup methods and only
                        // after capability negotiation. Never put rules into a user prompt.
                        if handshake.system_prompt {
                            let snapshot = crate::shell::global_agents::acp_snapshot()
                                .map_err(RpcError::transport)?;
                            global_revision =
                                attach_global_rules(&mut params, handshake.system_prompt, snapshot);
                        }
                        let replay = method == "session/load" && !is_native(&id);
                        if replay {
                            with_inner(&state, |inner| {
                                if let Some(live) = inner.live.get_mut(&id) {
                                    live.replay = Some(Vec::new());
                                }
                            });
                        }
                        let timeout = if shared.is_some() {
                            Duration::from_secs(15)
                        } else {
                            OPEN_TIMEOUT
                        };
                        let result = agent.request(method, params, Some(timeout));
                        if replay && result.is_err() {
                            with_inner(&state, |inner| {
                                if let Some(live) = inner.live.get_mut(&id) {
                                    live.replay = None;
                                }
                            });
                        }
                        result
                    },
                )
            }
        }
    };

    match outcome {
        Ok(response) => {
            let acp_session_id = response
                .get("sessionId")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_string);
            if is_native(&id)
                && !forked
                && (resume_id
                    .zip(acp_session_id.as_deref())
                    .is_some_and(|(old, new)| old != new)
                    || (resume_id.is_none() && acp_session_id.is_none()))
            {
                set_failure(
                    &app,
                    &state,
                    &id,
                    generation,
                    if restoring { "resume_failed" } else { "error" },
                    "Antigravity 会话标识无效".into(),
                );
                if let Some(lease) = shared {
                    lease.retire();
                }
                close_independent();
                return;
            }
            if let Some(lease) = shared {
                let remote = acp_session_id.as_deref().or(resume_id);
                if !remote.is_some_and(|remote| lease.bind(remote)) {
                    lease.retire();
                    set_failure(
                        &app,
                        &state,
                        &id,
                        generation,
                        "error",
                        "Invalid or duplicate ACP worker session ID".into(),
                    );
                    return;
                }
            }
            let options = parse_config_options(response.get("configOptions"));
            let (applied, login_updated) = with_inner(&state, |inner| {
                let Some(live) = inner.live.get_mut(&id) else {
                    return (false, false);
                };
                if live.generation != generation || agent.is_closed() {
                    return (false, false);
                }
                if let Some(acp_session_id) = acp_session_id {
                    live.acp_session_id = Some(acp_session_id);
                }
                if is_native(&id) {
                    live.config_values.remove(NATIVE_PROMOTION_FORK);
                    if forked {
                        live.config_values.remove(NATIVE_EMPTY_BINDING);
                        if !promotion_fork {
                            live.config_values
                                .insert(NATIVE_SIDE_FORKED.into(), "1".into());
                        }
                    } else if resume_id.is_none() {
                        live.config_values.remove(NATIVE_SIDE_FORKED);
                        live.config_values
                            .insert(NATIVE_EMPTY_BINDING.into(), "1".into());
                    }
                }
                live.full_access = full_access;
                if !forked {
                    if let Some(revision) = global_revision.as_ref() {
                        live.config_values
                            .insert("__xlink_global_agents_revision".into(), revision.clone());
                    } else if resume_id.is_none() {
                        // On resume, omission can preserve the prior system prompt. Do not
                        // claim that saving an empty central file clears a restored session.
                        live.config_values.remove("__xlink_global_agents_revision");
                    }
                }
                if !options.is_empty() {
                    for option in &options {
                        live.config_values
                            .entry(option.id.clone())
                            .or_insert_with(|| option.current_value.clone());
                    }
                    live.config_options = options;
                }
                if let Some(replay) = live.replay.take() {
                    if !replay.is_empty() {
                        live.transcript = replay;
                    }
                }
                live.error = None;
                live.read_only = false;
                live.updated_at = now();
                sync_record(inner, &id);
                let login_updated = inner.config.cli_path.as_deref().map(Path::new)
                    == Some(program.as_path())
                    && (shared.is_none() || inner.signed_in != Some(true));
                if login_updated {
                    mark_login_state(inner, true);
                }
                (true, login_updated)
            });
            if !applied {
                close_independent();
                return;
            }
            // 登录结论落盘失败只记日志；本次会话照常继续，内存里的结论仍生效。
            if login_updated {
                persist_config(&state);
            }
            if !persist(&state) && is_native(&id) {
                set_failure(
                    &app,
                    &state,
                    &id,
                    generation,
                    "error",
                    "无法保存 Antigravity 会话绑定".into(),
                );
                close_independent();
                return;
            }
            with_inner(&state, |inner| {
                if let Some(live) = inner
                    .live
                    .get_mut(&id)
                    .filter(|live| live.generation == generation && live.status == "opening")
                {
                    live.status = "idle".into();
                }
            });
            if let Some(view) = with_inner(&state, |inner| view_of(inner, &id)) {
                emit_session_view(&app, &id, generation, &view);
            }
        }
        Err(error) => {
            let auth = verify::is_auth_required(&error);
            if let Some(lease) = shared {
                if error.code == 0 || auth {
                    lease.retire();
                }
                if let Some(remote) = resume_id.filter(|_| restoring && error.code == 0) {
                    lease.fence_remote(remote);
                }
            }
            close_independent();
            if shared.is_some() && agent.is_closed() {
                set_failure(&app, &state, &id, generation, "interrupted", error.message);
                return;
            }
            if is_native(&id) && restoring && !auth {
                crate::shell::shell_events::record(
                    "acp-native",
                    &format!("session/resume ({}): {}", error.code, error.message),
                );
            }
            if auth {
                let login_updated = with_inner(&state, |inner| {
                    if inner
                        .live
                        .get(&id)
                        .is_some_and(|live| live.generation == generation)
                        && inner.config.cli_path.as_deref().map(Path::new)
                            == Some(program.as_path())
                    {
                        mark_login_state(inner, false);
                        true
                    } else {
                        false
                    }
                });
                if login_updated {
                    persist_config(&state);
                }
                set_failure(
                    &app,
                    &state,
                    &id,
                    generation,
                    "needs_login",
                    "Antigravity 尚未登录；请先在官方 CLI 中登录，再点「重新检测」".to_string(),
                );
            } else if let Some(code) = resume_id
                .filter(|_| is_native(&id) && restoring)
                .and_then(|id| verify::resume_failure(&error, id))
            {
                set_failure(
                    &app,
                    &state,
                    &id,
                    generation,
                    code,
                    "Antigravity CLI 无法读取原会话".into(),
                );
            } else {
                set_failure(&app, &state, &id, generation, "error", error.message);
            }
        }
    }
}

fn fork_session(
    handshake: &verify::AgentHandshake,
    project: &Path,
    source: Option<&str>,
    previous: Option<&str>,
    servers: Option<&Value>,
    request: impl FnOnce(Value) -> Result<Value, RpcError>,
) -> Result<Option<Value>, RpcError> {
    let Some(source) = source.filter(|_| handshake.fork) else {
        return Ok(None);
    };
    let response = request(
        json!({"cwd":project, "sessionId":source, "mcpServers":servers.unwrap_or(&json!([]))}),
    )?;
    let child = response.get("sessionId").and_then(Value::as_str);
    if child.is_some_and(|child| !child.is_empty() && child != source && Some(child) != previous) {
        Ok(Some(response))
    } else {
        Err(RpcError::transport(
            "Antigravity fork returned an invalid session ID",
        ))
    }
}

/// Called only after the official `sessionCapabilities.systemPrompt` object was advertised.
fn attach_global_rules(
    params: &mut Value,
    supported: bool,
    snapshot: Option<(String, String)>,
) -> Option<String> {
    if !supported {
        return None;
    }
    let (text, revision) = snapshot?;
    if text.trim().is_empty() {
        return None;
    }
    params["systemPrompt"] = json!({"mode":"append", "content":[{"type":"text", "text":text}]});
    Some(revision)
}

fn session_request(
    handshake: &verify::AgentHandshake,
    project: &Path,
    resume_id: Option<&str>,
    native: bool,
    servers: Option<Value>,
) -> Result<(&'static str, Value), RpcError> {
    let method = match resume_id {
        None => "session/new",
        Some(_) if handshake.resume => "session/resume",
        Some(_) if handshake.load_session && (!native || servers.is_some()) => "session/load",
        Some(_) => {
            return Err(RpcError {
                code: -32601,
                message: "当前 CLI 不支持恢复会话，只显示本地记录，可新建会话".to_owned(),
            })
        }
    };
    let mut request = json!({"cwd":project, "mcpServers":servers.unwrap_or_else(|| json!([]))});
    if let Some(session) = resume_id {
        request["sessionId"] = json!(session);
    }
    Ok((method, request))
}

fn is_current(state: &AcpState, id: &str, generation: u64) -> bool {
    with_inner(state, |inner| {
        inner
            .live
            .get(id)
            .map(|live| live.generation == generation)
            .unwrap_or(false)
    })
}

fn set_failure(
    app: &AppHandle,
    state: &AcpState,
    id: &str,
    generation: u64,
    status: &str,
    message: String,
) {
    let native = is_native(id);
    let (view, recorded) = with_inner(state, |inner| {
        let code = {
            let Some(live) = inner.live.get_mut(id) else {
                return (None, false);
            };
            if live.generation != generation {
                return (None, false);
            }
            let code = match status {
                "needs_login" => "needs_login",
                "binding_missing" => "binding_missing",
                "resume_failed" => "resume_failed",
                "interrupted" if live.lease.is_some() => SHARED_FRONTEND_LOST,
                "interrupted" => "connection_lost",
                "incompatible" => "error",
                _ => classify_failure_message(&message),
            };
            live.status = status.to_string();
            live.error = Some(message);
            live.agent = None;
            live.pending.clear();
            live.pending_order.clear();
            live.native_approval = None;
            live.replay = None;
            live.turn = None;
            live.updated_at = now();
            if native {
                live.stop_reason = Some(code.to_string());
                push_native_failure(live, code, "");
            }
            code
        };
        if native {
            record_last_failure(inner, code, id);
        }
        sync_record(inner, id);
        (view_of(inner, id), native)
    });
    persist(state);
    if recorded {
        persist_config(state);
    }
    if let Some(view) = view {
        emit_session_view(app, id, generation, &view);
    }
}
fn on_agent_exit(app: &AppHandle, state: &AcpState, id: &str, generation: u64, reason: String) {
    let current = with_inner(state, |inner| {
        inner
            .live
            .get(id)
            .map(|live| live.generation == generation && live.agent.is_some())
            .unwrap_or(false)
    });
    if !current {
        return;
    }
    set_failure(
        app,
        state,
        id,
        generation,
        "interrupted",
        format!("CLI 连接已断开：{reason}"),
    );
}

fn on_frame(app: &AppHandle, state: &AcpState, id: &str, generation: u64, frame: &Frame) -> Reply {
    match frame {
        Frame::Notification { method, params } if method == "session/update" => {
            apply_update(app, state, id, generation, params);
            Reply::Later
        }
        Frame::Notification { .. } => Reply::Later,
        Frame::Request {
            id: request_id,
            method,
            params,
        } if method == "session/request_permission" => {
            if is_native(id) {
                return native_permission(state, (id, generation), request_id, params);
            }
            request_permission(app, state, id, generation, request_id.clone(), params)
        }
        Frame::Request { method, params, .. } if method == "fs/read_text_file" => {
            read_text_file(state, id, generation, params)
        }
        Frame::Request {
            id: request_id,
            method,
            params,
        } if method == "fs/write_text_file" => {
            write_text_file(state, (id, generation), request_id, params)
        }
        Frame::Request { method, .. } => Reply::Now(Err(RpcError::unsupported(method))),
        Frame::Response { .. } => Reply::Later,
    }
}

fn chunk_text(update: &Value) -> String {
    let content = update.get("content");
    if content
        .and_then(|content| content.get("type"))
        .and_then(Value::as_str)
        != Some("text")
    {
        return String::new();
    }
    content
        .and_then(|content| content.get("text"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn append_chunk(transcript: &mut Vec<Entry>, role: &str, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = transcript.last_mut() {
        if last.role == role && last.tool.is_none() {
            last.text.push_str(text);
            return;
        }
    }
    transcript.push(Entry {
        id: format!("replay-{role}-{}", transcript.len()),
        role: role.to_string(),
        text: text.to_string(),
        tool: None,
        at: now(),
    });
}

fn turn_entry_id(id: &str, role: &str, turn: u128) -> String {
    format!("{id}-{role}-{turn:032x}")
}

fn append_user_prompt(live: &mut Live, id: &str, text: String) -> (u128, Entry) {
    // 新轮次 ID 会写入历史，重连、退出或重启后也不能从头编号。
    let turn = rand::random::<u128>();
    live.turn = Some(turn);
    live.native_has_text = false;
    live.native_permission_rejected = false;
    let entry = Entry {
        id: turn_entry_id(id, "user", turn),
        role: "user".to_string(),
        text,
        tool: None,
        at: live.updated_at,
    };
    live.transcript.push(entry.clone());
    (turn, entry)
}

fn append_agent_chunk(live: &mut Live, id: &str, text: String) -> Option<Entry> {
    let entry_id = turn_entry_id(id, "agent", live.turn?);
    if let Some(entry) = live
        .transcript
        .iter_mut()
        .find(|entry| entry.id == entry_id)
    {
        entry.text.push_str(&text);
        return Some(entry.clone());
    }
    let entry = Entry {
        id: entry_id,
        role: "agent".to_string(),
        text,
        tool: None,
        at: now(),
    };
    live.transcript.push(entry.clone());
    Some(entry)
}

fn upsert_tool(transcript: &mut Vec<Entry>, update: &Value) {
    let Some(call_id) = update.get("toolCallId").and_then(Value::as_str) else {
        return;
    };
    let entry_id = format!("tool-{call_id}");
    let title = update
        .get("title")
        .and_then(Value::as_str)
        .map(str::to_string);
    let status = update
        .get("status")
        .and_then(Value::as_str)
        .map(str::to_string);
    if let Some(entry) = transcript.iter_mut().find(|entry| entry.id == entry_id) {
        let previous_status = entry
            .tool
            .as_ref()
            .map(|tool| tool.status.clone())
            .unwrap_or_else(|| "pending".to_string());
        if let Some(title) = title {
            entry.text = title.clone();
            entry.tool = Some(ToolEntry {
                title,
                status: status.unwrap_or(previous_status),
            });
        } else if let Some(status) = status {
            if let Some(tool) = entry.tool.as_mut() {
                tool.status = status;
            }
        }
        return;
    }
    let title = title.unwrap_or_else(|| "工具调用".to_string());
    transcript.push(Entry {
        id: entry_id,
        role: "tool".to_string(),
        text: title.clone(),
        tool: Some(ToolEntry {
            title,
            status: status.unwrap_or_else(|| "pending".to_string()),
        }),
        at: now(),
    });
}

fn apply_native_output(live: &mut Live, id: &str, params: &Value, kind: &str, update: &Value) {
    if !matches!(live.status.as_str(), "prompting" | "awaiting_permission")
        || live.turn.is_none()
        || live.error.is_some()
        || params["sessionId"]
            .as_str()
            .is_none_or(|session| live.acp_session_id.as_deref() != Some(session))
    {
        return;
    }
    if let Some(output) = &mut live.native_output {
        let frame = match kind {
            "usage_update" => {
                match (usage_count(&update["used"]), usage_count(&update["size"])) {
                    (Some(used), Some(size)) if size > 0 && used <= size => {
                        output.occupancy = Some((used, size));
                    }
                    _ => crate::shell::shell_events::record(
                        "acp-native",
                        "忽略无效的 ACP 上下文占用",
                    ),
                }
                return;
            }
            "agent_message_chunk" | "agent_thought_chunk" => {
                let text = chunk_text(update);
                if text.is_empty() {
                    return;
                }
                let reasoning = kind == "agent_thought_chunk";
                if !text.trim().is_empty() {
                    output.has_reasoning |= reasoning;
                    live.native_has_text |= !reasoning;
                }
                json!({"v":2,"type":if reasoning {"reasoning"} else {"text"},"text":text})
            }
            "plan" => {
                let Some(text) = plan_text(update) else {
                    return;
                };
                json!({"v":2,"type":"reasoning","text":format!("计划：\n{}", text.replace("\n> ", "\n"))})
            }
            "tool_call" | "tool_call_update" => {
                let Some(tool) = native_tool_frame(kind, update) else {
                    return;
                };
                json!({"v":2,"type":"tool","tool":tool})
            }
            _ => return,
        };
        let line = frame.to_string();
        if output.bytes + line.len() + 1 > NATIVE_OUTPUT_BYTES {
            live.error = Some("CLI 回复内容过大（超过 1 MiB）".into());
            crate::shell::shell_events::record("acp-native", "结构化流超过本轮 1 MiB 上限");
            return;
        }
        output.bytes += line.len() + 1;
        output.frames.push(line);
        return;
    }
    let text = match kind {
        "agent_message_chunk" => Some(chunk_text(update)),
        "agent_thought_chunk" => {
            let text = chunk_text(update);
            (!text.is_empty()).then(|| format!("\n> 思考：{text}\n"))
        }
        "tool_call" => update["title"]
            .as_str()
            .filter(|title| !title.is_empty())
            .map(|title| format!("\n\n> 工具：{title}\n")),
        "tool_call_update" => tool_result_text(update).map(|text| format!("\n> 结果：{text}\n")),
        "plan" => plan_text(update).map(|text| format!("\n> 计划：\n> {text}\n")),
        _ => None,
    };
    let Some(text) = text.filter(|text| !text.is_empty()) else {
        return;
    };
    // shortcut: 按累计文本截住大输出，需要更大输出时换成有界增量队列。
    let len = live
        .transcript
        .last()
        .filter(|entry| entry.role == "agent")
        .map_or(0, |entry| entry.text.len());
    if len + text.len() > 1024 * 1024 {
        live.error = Some("CLI 回复内容过大（超过 1 MiB）".into());
        return;
    }
    if kind == "agent_message_chunk" && !text.trim().is_empty() {
        live.native_has_text = true;
    }
    append_agent_chunk(live, id, text);
    live.updated_at = now();
}

fn native_tool_frame(kind: &str, update: &Value) -> Option<Value> {
    let call_id = update["toolCallId"].as_str()?;
    if call_id.is_empty() || call_id.len() > 512 || call_id.chars().any(char::is_control) {
        return None;
    }
    let mut tool = json!({
        "callId":call_id,
        "phase":if kind == "tool_call" {"start"} else {"update"},
    });
    for field in ["title", "kind"] {
        if let Some(value) = update[field].as_str().filter(|value| !value.is_empty()) {
            tool[field] = json!(truncate_text(value, 1024));
        }
    }
    if let Some(status @ ("pending" | "in_progress" | "completed" | "failed" | "cancelled")) =
        update["status"].as_str()
    {
        tool["status"] = json!(status);
    }
    // Keep file references and already-visible output; arbitrary rawInput may hold credentials.
    if let Some(locations) = update["locations"].as_array() {
        let locations: Vec<_> = locations.iter().take(8).filter_map(|item| {
            Some(json!({"path":truncate_text(item["path"].as_str()?, 1024),"line":item["line"].as_u64()}))
        }).collect();
        if !locations.is_empty() {
            tool["locations"] = json!(locations);
        }
    }
    if let Some(text) = tool_result_text(update) {
        tool["result"] = json!({
            "truncated":text.chars().count() > 4000,
            "text":text,
            "isError":update["status"] == "failed",
        });
    }
    Some(tool)
}

fn apply_update(app: &AppHandle, state: &AcpState, id: &str, generation: u64, params: &Value) {
    if is_native(id) && params["update"]["sessionUpdate"] == "available_commands_update" {
        let commands = params["update"]["availableCommands"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        with_inner(state, |inner| {
            if let Some(live) = inner
                .live
                .get_mut(id)
                .filter(|live| live.generation == generation)
            {
                live.commands = commands;
                live.updated_at = now();
            }
        });
        return;
    }
    let mut entry_event: Option<Entry> = None;
    let mut session_event = false;
    with_inner(state, |inner| {
        let Some(live) = inner.live.get_mut(id) else {
            return;
        };
        if live.generation != generation {
            return;
        }
        if let (Some(expected), Some(actual)) = (
            live.acp_session_id.as_deref(),
            params.get("sessionId").and_then(Value::as_str),
        ) {
            if expected != actual {
                return;
            }
        }
        let update = params.get("update").cloned().unwrap_or(Value::Null);
        let kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if is_native(id) {
            apply_native_output(live, id, params, kind, &update);
            return;
        }
        if let Some(buffer) = live.replay.as_mut() {
            match kind {
                "user_message_chunk" => append_chunk(buffer, "user", &chunk_text(&update)),
                "agent_message_chunk" => append_chunk(buffer, "agent", &chunk_text(&update)),
                "tool_call" | "tool_call_update" => upsert_tool(buffer, &update),
                _ => {}
            }
            return;
        }
        match kind {
            "agent_message_chunk" => {
                let text = chunk_text(&update);
                if text.is_empty() {
                    return;
                }
                if let Some(entry) = append_agent_chunk(live, id, text) {
                    live.updated_at = now();
                    entry_event = Some(entry);
                }
            }
            "tool_call" | "tool_call_update" => {
                let before = live.transcript.len();
                upsert_tool(&mut live.transcript, &update);
                if let Some(call_id) = update.get("toolCallId").and_then(Value::as_str) {
                    let entry_id = format!("tool-{call_id}");
                    if let Some(entry) = live.transcript.iter().find(|entry| entry.id == entry_id) {
                        entry_event = Some(entry.clone());
                    }
                }
                if live.transcript.len() != before {
                    live.updated_at = now();
                }
            }
            "config_option_update" => {
                let options = parse_config_options(update.get("configOptions"));
                if !options.is_empty() {
                    for option in &options {
                        live.config_values
                            .entry(option.id.clone())
                            .or_insert_with(|| option.current_value.clone());
                    }
                    live.config_options = options;
                    live.updated_at = now();
                    session_event = true;
                }
            }
            _ => {}
        }
        sync_record(inner, id);
    });
    if let Some(entry) = entry_event {
        emit_entry(app, id, generation, &entry);
    }
    if session_event {
        persist(state);
        if let Some(view) = with_inner(state, |inner| view_of(inner, id)) {
            emit_session_view(app, id, generation, &view);
        }
    }
}

fn cancelled_outcome() -> Value {
    json!({ "outcome": { "outcome": "cancelled" } })
}

fn truncate_text(text: &str, max: usize) -> String {
    let mut out: String = text.chars().take(max).collect();
    if text.chars().count() > max {
        out.push_str("\n…（已截断）");
    }
    out
}

fn tool_result_text(update: &Value) -> Option<String> {
    let content = update.get("content")?.as_array()?;
    let mut parts = Vec::new();
    for item in content {
        if let Some(text) = item
            .get("content")
            .and_then(|content| content.get("text"))
            .and_then(Value::as_str)
        {
            parts.push(text.to_string());
        } else if let Some(text) = item.get("text").and_then(Value::as_str) {
            parts.push(text.to_string());
        }
    }
    let text = parts.join("\n").trim().to_string();
    (!text.is_empty()).then(|| truncate_text(&text, 4000))
}

fn plan_text(update: &Value) -> Option<String> {
    let entries = update.get("entries")?.as_array()?;
    let lines: Vec<String> = entries
        .iter()
        .filter_map(|entry| entry.get("content").and_then(Value::as_str))
        .map(|content| format!("- {content}"))
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n> "))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NativeToolPermission {
    ReadOnly,
    Ask,
    Deny,
}

/// 只读工具自动放行；写/删除/执行/未知工具弹原生确认；没有工具信息时拒绝。
fn native_tool_permission(tool: Option<&Value>) -> NativeToolPermission {
    match tool {
        None => NativeToolPermission::Deny,
        Some(tool) if matches!(tool["kind"].as_str(), Some("read" | "search")) => {
            NativeToolPermission::ReadOnly
        }
        Some(_) => NativeToolPermission::Ask,
    }
}

fn active_native_request(live: &Live, generation: u64, session: &Value) -> bool {
    live.generation == generation
        && live.turn.is_some()
        && live.status == "prompting"
        && session
            .as_str()
            .is_some_and(|session| live.acp_session_id.as_deref() == Some(session))
}

fn native_permission(
    state: &AcpState,
    (id, generation): (&str, u64),
    request_id: &Value,
    params: &Value,
) -> Reply {
    let cancelled = || Reply::Now(Ok(cancelled_outcome()));
    let Some(options) = params["options"].as_array() else {
        return cancelled();
    };
    let option = |kind: &str| {
        options
            .iter()
            .find(|item| item["kind"] == kind)
            .and_then(|item| item["optionId"].as_str())
            .filter(|id| !id.is_empty())
    };
    let (Some(allow), Some(reject)) = (option("allow_once"), option("reject_once")) else {
        return cancelled();
    };
    let tool = params.get("toolCall").filter(|tool| tool.is_object());
    let preset_tool = match tool.and_then(ToolCall::permission) {
        Some(Some(call))
            if with_inner(state, |inner| {
                inner
                    .live
                    .get_mut(id)
                    .filter(|live| active_native_request(live, generation, &params["sessionId"]))
                    .and_then(|live| live.goal_tool.as_mut())
                    .is_some_and(|bridge| {
                        bridge.approved = None;
                        bridge.allows(&call)
                    })
            }) =>
        {
            Some(call)
        }
        Some(_) => return cancelled(),
        None => None,
    };
    let permission = if preset_tool.is_some() {
        NativeToolPermission::Ask
    } else {
        native_tool_permission(tool)
    };
    if permission == NativeToolPermission::Deny {
        return cancelled();
    }
    fn selected(id: &str) -> Value {
        json!({ "outcome": { "outcome": "selected", "optionId": id } })
    }
    if permission == NativeToolPermission::ReadOnly {
        return with_inner(state, |inner| {
            if inner
                .live
                .get(id)
                .is_some_and(|live| active_native_request(live, generation, &params["sessionId"]))
            {
                Reply::Now(Ok(selected(allow)))
            } else {
                cancelled()
            }
        });
    }
    let tool = tool.expect("permission requires tool metadata");
    let title = tool["title"].as_str().unwrap_or("工具调用");
    let input = tool.get("rawInput").filter(|value| !value.is_null());
    let locations = tool
        .get("locations")
        .and_then(Value::as_array)
        .filter(|value| !value.is_empty());
    if tool["kind"] == "execute" && input.is_none()
        || matches!(tool["kind"].as_str(), Some("edit" | "delete" | "move"))
            && input.is_none()
            && locations.is_none()
    {
        return cancelled();
    }
    let detail = if input.is_some() || locations.is_some() {
        Some(json!({"input":input,"locations":locations}).to_string())
    } else {
        None
    };
    if title.len() + detail.as_deref().map_or(0, str::len) > 4096 {
        return cancelled();
    }
    let (allow, reject) = (allow.to_owned(), reject.to_owned());
    let goal_grant = preset_tool.map(|call| (state.clone(), id.to_owned(), call));
    ask_native(
        state,
        (id, generation),
        &params["sessionId"],
        request_id.clone(),
        Ok(cancelled_outcome()),
        json!({"title":"允许 Antigravity 运行工具？","target":title,"detail":detail}),
        move |_, approved| {
            if approved {
                if let Some((state, id, call)) = goal_grant {
                    with_inner(&state, |inner| {
                        if let Some(goal) = inner
                            .live
                            .get_mut(&id)
                            .filter(|live| {
                                live.generation == generation
                                    && live.status == "prompting"
                                    && live.turn.is_some()
                            })
                            .and_then(|live| live.goal_tool.as_mut())
                        {
                            goal.approved = Some(call);
                        }
                    });
                }
            }
            Ok(selected(if approved { &allow } else { &reject }))
        },
    )
}

pub(super) fn take_tool_access(
    state: &AcpState,
    scope: &str,
    secret: &str,
    call: &ToolCall,
) -> Option<(GoalTarget, Option<String>)> {
    with_inner(state, |inner| {
        inner.live.values_mut().find_map(|live| {
            let goal = live.goal_tool.as_mut()?;
            if goal.scope != scope
                || goal.secret != secret
                || live.status != "prompting"
                || live.turn.is_none()
                || !goal.allows(call)
            {
                return None;
            }
            if goal.approved.as_ref() != Some(call)
                && !(live.full_access && matches!(call, ToolCall::Goal))
            {
                return None;
            }
            let ticket = match call {
                ToolCall::Goal => None,
                ToolCall::Read(_) | ToolCall::Search(_) => {
                    if goal.reader.is_some() {
                        return None;
                    }
                    let ticket = mcp::new_secret();
                    goal.reader = Some((ticket.clone(), call.clone()));
                    Some(ticket)
                }
            };
            goal.approved = None;
            Some((goal.target.clone(), ticket))
        })
    })
}

pub(super) fn take_workspace_read(
    state: &AcpState,
    scope: &str,
    ticket: &str,
) -> Option<(std::sync::Arc<super::workspace_read::Workspace>, ToolCall)> {
    with_inner(state, |inner| {
        inner.live.values_mut().find_map(|live| {
            let bridge = live.goal_tool.as_mut()?;
            if bridge.scope != scope || live.status != "prompting" || live.turn.is_none() {
                return None;
            }
            let (_, call) = bridge.reader.take_if(|(key, _)| key == ticket)?;
            Some((bridge.workspace.as_ref()?.clone(), call))
        })
    })
}

pub(super) fn discard_workspace_read(state: &AcpState, scope: &str, ticket: &str) {
    with_inner(state, |inner| {
        for live in inner.live.values_mut() {
            if let Some(bridge) = live
                .goal_tool
                .as_mut()
                .filter(|bridge| bridge.scope == scope)
            {
                bridge.reader.take_if(|(key, _)| key == ticket);
            }
        }
    });
}

fn take_native_approval(
    live: &mut Live,
    generation: u64,
    matches: impl FnOnce(&NativeApproval) -> bool,
) -> Option<NativeApproval> {
    if live.generation != generation || live.status != "awaiting_permission" || live.turn.is_none()
    {
        return None;
    }
    let pending = live.native_approval.take_if(|pending| matches(pending))?;
    live.status = "prompting".into();
    Some(pending)
}

#[allow(clippy::too_many_arguments)]
fn ask_native(
    state: &AcpState,
    (id, generation): (&str, u64),
    session: &Value,
    request_id: Value,
    cancelled: Result<Value, RpcError>,
    mut view: Value,
    respond: impl FnOnce(&Path, bool) -> Result<Value, RpcError> + Send + 'static,
) -> Reply {
    let nonce = rand::random::<u128>();
    with_inner(state, |inner| {
        let Some(live) = inner.live.get_mut(id).filter(|live| {
            active_native_request(live, generation, session)
                && live.native_approval.is_none()
                && live.agent.is_some()
        }) else {
            return Reply::Now(cancelled);
        };
        view["id"] = json!(format!("{nonce:032x}"));
        view["directory"] = json!(super::native::display_path(&live.project));
        live.native_approval = Some(NativeApproval {
            nonce,
            request_id,
            cancelled,
            view,
            respondent: Box::new(respond),
            started: Instant::now(),
        });
        live.status = "awaiting_permission".into();
        Reply::Later
    })
}

pub(super) fn native_pending_approval(app: &AppHandle, id: &str) -> Value {
    with_inner(&state_of(app), |inner| {
        inner
            .live
            .get(id)
            .filter(|live| live.agent.as_ref().is_some_and(|agent| !agent.is_closed()))
            .and_then(|live| live.native_approval.as_ref())
            .map(|approval| approval.view.clone())
            .unwrap_or(Value::Null)
    })
}

pub(super) fn answer_native_approval(
    state: &AcpState,
    id: &str,
    request: &str,
    allow: bool,
) -> Result<Value, String> {
    let nonce = u128::from_str_radix(request, 16).map_err(|_| "无效的审批编号")?;
    let (agent, project, pending, expired) = with_inner(state, |inner| -> Result<_, String> {
        let live = inner.live.get_mut(id).ok_or("审批所属的会话已关闭")?;
        let agent = live
            .agent
            .clone()
            .filter(|agent| !agent.is_closed())
            .ok_or("Antigravity 连接已断开")?;
        let pending = take_native_approval(live, live.generation, |pending| pending.nonce == nonce)
            .ok_or("审批已过期或已处理")?;
        let expired = pending.started.elapsed() >= NATIVE_APPROVAL_TIMEOUT;
        if !expired && !allow {
            // The CLI may finish the turn as soon as it receives the rejection.
            live.native_permission_rejected = true;
        }
        Ok((agent, live.project.clone(), pending, expired))
    })?;
    if expired {
        agent.respond(&pending.request_id, pending.cancelled)?;
        return Err("审批已超时，请重新发起操作".into());
    }
    agent.respond(&pending.request_id, (pending.respondent)(&project, allow))?;
    Ok(json!({"ok":true}))
}

pub(super) fn expire_native_approval(state: &AcpState, id: &str) {
    let expired = with_inner(state, |inner| {
        let live = inner.live.get_mut(id)?;
        let pending = take_native_approval(live, live.generation, |pending| {
            pending.started.elapsed() >= NATIVE_APPROVAL_TIMEOUT
        })?;
        live.agent.clone().map(|agent| (agent, pending))
    });
    if let Some((agent, pending)) = expired {
        let _ = agent.respond(&pending.request_id, pending.cancelled);
    }
}

/// 写入工具同样只能落在项目内；新文件按父目录做边界，已有文件按 canonical 路径校验。
fn project_write_file(project: &Path, raw: &str) -> Result<PathBuf, String> {
    let mut raw = raw.trim().to_string();
    if raw.starts_with('/') && raw.as_bytes().get(2) == Some(&b':') {
        raw.remove(0);
    }
    let candidate = Path::new(&raw);
    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        project.join(candidate)
    };
    let root = project
        .canonicalize()
        .map_err(|error| format!("无法解析项目目录：{error}"))?;
    let parent = joined
        .parent()
        .ok_or_else(|| "缺少文件父目录".to_string())?;
    let parent = parent
        .canonicalize()
        .map_err(|error| format!("无法解析文件父目录：{error}"))?;
    if !parent.starts_with(&root) {
        return Err("文件不在当前项目内，已拒绝写入。".into());
    }
    let name = joined.file_name().ok_or_else(|| "缺少文件名".to_string())?;
    let file = parent.join(name);
    if file.exists() {
        let canonical = file
            .canonicalize()
            .map_err(|error| format!("无法解析目标文件：{error}"))?;
        if !canonical.starts_with(&root) {
            return Err("目标文件不在当前项目内，已拒绝写入。".into());
        }
        Ok(canonical)
    } else {
        Ok(file)
    }
}

fn write_text_file(
    state: &AcpState,
    (id, generation): (&str, u64),
    request_id: &Value,
    params: &Value,
) -> Reply {
    let refuse = |message: &str| Reply::Now(Err(RpcError::transport(message)));
    let session = &params["sessionId"];
    let project = with_inner(state, |inner| {
        inner
            .live
            .get(id)
            .filter(|live| active_native_request(live, generation, session))
            .map(|live| live.project.clone())
    });
    let Some(project) = project else {
        return refuse("没有可写入的在途会话");
    };
    let Some(raw) = params["path"]
        .as_str()
        .filter(|raw| !raw.trim().is_empty() && !raw.chars().any(char::is_control))
    else {
        return refuse("缺少有效的文件路径");
    };
    let Some(content) = params["content"].as_str() else {
        return refuse("缺少写入内容");
    };
    if content.len() > 4 * 1024 * 1024 {
        return refuse("文件过大，已拒绝写入");
    }
    let file = match project_write_file(&project, raw) {
        Ok(file) => file,
        Err(message) => return refuse(&message),
    };
    let view = json!({"title":"允许 Antigravity 写入此文件？","target":super::native::display_path(&file),
        "detail":format!("本次将新建文件或替换全部内容（{} 字节）。", content.len())});
    let raw = raw.to_owned();
    let content = content.to_owned();
    ask_native(
        state,
        (id, generation),
        session,
        request_id.clone(),
        Err(RpcError::transport("写入已取消")),
        view,
        move |project, approved| {
            if !approved {
                return Err(RpcError::transport("用户拒绝写入"));
            }
            let current = project_write_file(project, &raw).map_err(RpcError::transport)?;
            if current != file {
                return Err(RpcError::transport("确认后目标路径已变化，已拒绝写入"));
            }
            crate::shell::atomic_write::atomic_write_preserving_permissions(
                &file,
                content.as_bytes(),
            )
            .map_err(|error| RpcError::transport(format!("写入文件失败：{error}")))?;
            Ok(json!({}))
        },
    )
}

/// CLI 读取工具只能落在当前会话项目内；路径按 ACP 的 `/C:/...` 形式归一化。
fn project_file(project: &Path, raw: &str) -> Result<PathBuf, String> {
    let mut raw = raw.trim().to_string();
    if raw.starts_with('/') && raw.as_bytes().get(2) == Some(&b':') {
        raw.remove(0);
    }
    let candidate = Path::new(&raw);
    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        project.join(candidate)
    };
    let root = project
        .canonicalize()
        .map_err(|error| format!("无法解析项目目录：{error}"))?;
    let file = joined
        .canonicalize()
        .map_err(|error| format!("无法读取文件：{error}"))?;
    if !file.starts_with(&root) {
        return Err("文件不在当前项目内，已拒绝读取。".into());
    }
    Ok(file)
}

fn read_text_file(state: &AcpState, id: &str, generation: u64, params: &Value) -> Reply {
    let live = with_inner(state, |inner| {
        inner
            .live
            .get(id)
            .filter(|live| live.generation == generation)
            .map(|live| (live.project.clone(), live.acp_session_id.clone()))
    });
    let Some((project, expected)) = live else {
        return Reply::Now(Err(RpcError {
            code: -32000,
            message: "会话已不在连接表里".into(),
        }));
    };
    if let (Some(expected), Some(actual)) = (
        expected.as_deref(),
        params.get("sessionId").and_then(Value::as_str),
    ) {
        if expected != actual {
            return Reply::Now(Err(RpcError {
                code: -32000,
                message: "请求的会话 ID 与当前连接不一致".into(),
            }));
        }
    }
    let Some(raw) = params.get("path").and_then(Value::as_str) else {
        return Reply::Now(Err(RpcError {
            code: -32000,
            message: "缺少文件路径".into(),
        }));
    };
    let file = match project_file(&project, raw) {
        Ok(file) => file,
        Err(message) => {
            return Reply::Now(Err(RpcError {
                code: -32000,
                message,
            }))
        }
    };
    if std::fs::metadata(&file)
        .map(|meta| meta.len())
        .unwrap_or(u64::MAX)
        > 8 * 1024 * 1024
    {
        return Reply::Now(Err(RpcError {
            code: -32000,
            message: "文件过大，已拒绝读取".into(),
        }));
    }
    let content = match std::fs::read_to_string(&file) {
        Ok(content) => content,
        Err(error) => {
            return Reply::Now(Err(RpcError {
                code: -32000,
                message: format!("读取文件失败：{error}"),
            }))
        }
    };
    let line = params
        .get("line")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .max(1) as usize;
    let limit = params
        .get("limit")
        .and_then(Value::as_u64)
        .map(|limit| limit as usize);
    let content = match limit {
        Some(limit) => content
            .lines()
            .skip(line - 1)
            .take(limit)
            .collect::<Vec<_>>()
            .join("\n"),
        None if line > 1 => content
            .lines()
            .skip(line - 1)
            .collect::<Vec<_>>()
            .join("\n"),
        None => content,
    };
    Reply::Now(Ok(json!({ "content": content })))
}

fn prompt_content(text: &str, images: &[NativeImage]) -> Vec<Value> {
    let mut content = Vec::new();
    if !text.is_empty() {
        content.push(json!({ "type": "text", "text": text }));
    }
    for image in images {
        content.push(json!({
            "type": "image",
            "data": &image.data,
            "mimeType": &image.mime_type,
        }));
    }
    content
}

pub(super) fn native_state(
    app: &AppHandle,
    id: &str,
    cursor: Option<&mut usize>,
) -> (String, Vec<String>, Option<String>, Option<String>) {
    with_inner(&state_of(app), |inner| {
        let Some(live) = inner.live.get(id) else {
            return ("closed".into(), Vec::new(), None, None);
        };
        let frames = cursor.map_or_else(Vec::new, |sent| {
            if let Some(output) = &live.native_output {
                let frames = output.frames.get(*sent..).unwrap_or_default().to_vec();
                *sent = output.frames.len();
                return frames;
            }
            let Some(text) = live
                .transcript
                .last()
                .filter(|entry| entry.role == "agent")
                .map(|entry| entry.text.as_str())
            else {
                return Vec::new();
            };
            let Some(delta) = text.get(*sent..).filter(|delta| !delta.is_empty()) else {
                return Vec::new();
            };
            *sent = text.len();
            vec![json!({"text":delta}).to_string()]
        });
        let stop = live
            .stop_reason
            .clone()
            .or_else(|| (live.status == "needs_login").then(|| "needs_login".into()));
        let detail = live
            .error
            .as_deref()
            .map(sanitize_failure_message)
            .filter(|message| !message.is_empty());
        (live.status.clone(), frames, stop, detail)
    })
}

/// 自动取消权限请求时留一条可诊断的记录：只记原因与选项形状，不记工具输入。
/// 静默取消会让用户和排障的人都看不出「为什么这次操作没发生」。
fn note_permission_cancel(reason: &str, params: &Value) {
    let kinds: Vec<&str> = params
        .get("options")
        .and_then(Value::as_array)
        .map(|options| {
            options
                .iter()
                .filter_map(|option| option.get("kind").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    crate::shell::shell_events::record(
        "acp-permission",
        &format!("权限请求已按「取消」处理：{reason}；options={kinds:?}"),
    );
}

fn request_permission(
    app: &AppHandle,
    state: &AcpState,
    id: &str,
    generation: u64,
    request_id: Value,
    params: &Value,
) -> Reply {
    let key = key_of(&request_id);
    {
        let mut guard = crate::lock(&state.inner);
        let inner = &mut *guard;
        let Some(live) = inner.live.get_mut(id) else {
            note_permission_cancel("会话已不在连接表里", params);
            return Reply::Now(Ok(cancelled_outcome()));
        };
        if live.generation != generation
            || live.status == "stopping"
            || live.status == "closed"
            || live.agent.is_none()
        {
            note_permission_cancel("连接已失效或正在停止", params);
            return Reply::Now(Ok(cancelled_outcome()));
        }
        if let (Some(expected), Some(actual)) = (
            live.acp_session_id.as_deref(),
            params.get("sessionId").and_then(Value::as_str),
        ) {
            if expected != actual {
                note_permission_cancel("请求的会话 ID 与当前连接不一致", params);
                return Reply::Now(Ok(cancelled_outcome()));
            }
        }
        let mut allow = None;
        let mut reject = None;
        if let Some(options) = params.get("options").and_then(Value::as_array) {
            for option in options {
                let kind = option
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let option_id = option.get("optionId").and_then(Value::as_str);
                match (kind, option_id) {
                    ("allow_once", Some(option_id)) => allow = Some(option_id.to_string()),
                    ("reject_once", Some(option_id)) => reject = Some(option_id.to_string()),
                    _ => {}
                }
            }
        }
        // 缺一个能安全表达的一次性选项就打断，不伪造批准（设计稿 §5「审批」）。
        let (Some(allow), Some(reject)) = (allow, reject) else {
            note_permission_cancel("缺少一次性允许或拒绝选项", params);
            return Reply::Now(Ok(cancelled_outcome()));
        };
        let mut title = String::from("工具调用");
        let mut detail = None;
        if let Some(tool_call) = params.get("toolCall") {
            if let Some(text) = tool_call.get("title").and_then(Value::as_str) {
                title = text.to_string();
            }
            detail = describe_tool_input(tool_call.get("rawInput"));
        }
        live.pending.insert(
            key.clone(),
            PendingPermission {
                request_id,
                allow,
                reject,
                title,
                detail,
            },
        );
        if !live.pending_order.contains(&key) {
            live.pending_order.push(key);
        }
        if live.status == "prompting" {
            live.status = "awaiting_permission".to_string();
        }
    }
    if let Some(view) = with_inner(state, |inner| view_of(inner, id)) {
        emit_session_view(app, id, generation, &view);
    }
    Reply::Later
}

fn describe_tool_input(raw: Option<&Value>) -> Option<String> {
    let raw = raw?;
    let text = match raw {
        Value::String(text) => text.clone(),
        other => serde_json::to_string(other).ok()?,
    };
    let trimmed: String = text.chars().take(400).collect();
    if trimmed.trim().is_empty() {
        return None;
    }
    Some(trimmed)
}

fn take_cancelled_pending(live: &mut Live) -> Vec<(Value, Result<Value, RpcError>)> {
    let mut replies = Vec::new();
    if let Some(approval) = live.native_approval.take() {
        replies.push((approval.request_id, approval.cancelled));
    }
    replies.extend(
        live.pending
            .drain()
            .map(|(_, pending)| (pending.request_id, Ok(cancelled_outcome()))),
    );
    live.pending_order.clear();
    replies
}
pub(crate) fn answer(
    app: &AppHandle,
    id: &str,
    request_id: &str,
    decision: &str,
) -> Result<(), String> {
    let state = state_of(app);
    let mut request_reply: Option<(Arc<AgentChild>, Value, Value)> = None;
    let view = with_inner(&state, |inner| -> Result<Option<SessionView>, String> {
        let Some(live) = inner.live.get_mut(id) else {
            // 会话已关闭：迟到的点击不再放行任何东西。
            return Ok(None);
        };
        let Some(pending) = live.pending.remove(request_id) else {
            return Ok(None);
        };
        live.pending_order.retain(|key| key != request_id);
        let outcome = match decision {
            "allow" => json!({ "outcome": { "outcome": "selected", "optionId": pending.allow } }),
            "reject" => json!({ "outcome": { "outcome": "selected", "optionId": pending.reject } }),
            _ => cancelled_outcome(),
        };
        if let Some(agent) = live.agent.clone() {
            request_reply = Some((agent, pending.request_id, outcome));
        }
        if live.pending.is_empty() && live.status == "awaiting_permission" {
            live.status = "prompting".to_string();
        }
        sync_record(inner, id);
        Ok(view_of(inner, id))
    })?;
    if let Some((agent, request_id, outcome)) = request_reply {
        agent
            .respond(&request_id, Ok(outcome))
            .map_err(|error| format!("答复权限请求失败：{error}；请停止本轮并重试"))?;
    }
    persist(&state);
    if let Some(view) = view {
        emit_session_view(app, id, view.generation, &view);
    }
    Ok(())
}

pub(crate) fn prompt(app: &AppHandle, id: &str, text: &str) -> Result<(), String> {
    prompt_with_images(app, id, text, &[], false)
}

/// 原生附带的图片；`mime_type` 用 ACP 的 `mimeType` 字段。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NativeImage {
    pub(crate) mime_type: String,
    pub(crate) data: String,
}

pub(crate) fn prompt_with_images(
    app: &AppHandle,
    id: &str,
    text: &str,
    images: &[NativeImage],
    structured: bool,
) -> Result<(), String> {
    let state = state_of(app);
    let text = text.trim().to_string();
    let images = images.to_vec();
    if text.is_empty() && images.is_empty() {
        return Err("不能发送空消息".to_string());
    }
    let (agent, acp_session_id, generation, turn, user_entry, view, pooled) =
        with_inner(&state, |inner| -> Result<_, String> {
            let Some(live) = inner.live.get_mut(id) else {
                return Err("该会话没有打开的连接；请从列表重新打开".to_string());
            };
            match live.status.as_str() {
                "idle" => {}
                "prompting" | "awaiting_permission" => {
                    return Err("上一轮还没结束；请等待完成或先停止".to_string())
                }
                "stopping" => return Err("正在停止上一轮，请稍候".to_string()),
                _ => return Err("会话当前不可发送；请重新连接会话".to_string()),
            }
            if live.read_only {
                return Err("当前会话仅显示历史记录，请重新连接后再发送".to_string());
            }
            let Some(agent) = live.agent.clone() else {
                return Err("CLI 连接已断开；请重新连接会话".to_string());
            };
            let Some(acp_session_id) = live.acp_session_id.clone() else {
                return Err("会话尚未建立；请重新连接".to_string());
            };
            let project = live.project.to_string_lossy().to_string();
            if !is_native(id) && (live.title.is_empty() || live.title == project_name(&project)) {
                live.title = title_from(&text, &project);
            }
            live.status = "prompting".to_string();
            live.stop_reason = None;
            live.error = None;
            live.updated_at = now();
            let generation = live.generation;
            live.config_values.remove(NATIVE_EMPTY_BINDING);
            let pooled = live.lease.is_some();
            let (turn, entry) = append_user_prompt(live, id, text.clone());
            live.native_output = structured.then(NativeOutput::default);
            sync_record(inner, id);
            let view = view_of(inner, id).ok_or_else(|| "会话视图不可用".to_string())?;
            Ok((agent, acp_session_id, generation, turn, entry, view, pooled))
        })?;
    emit_entry(app, id, generation, &user_entry);
    emit_session_view(app, id, generation, &view);
    persist(&state);
    let app_for_thread = app.clone();
    let state_for_thread = state.clone();
    let id_for_thread = id.to_string();
    std::thread::Builder::new()
        .name("acp-prompt".to_string())
        .spawn(move || {
            // agy waits for non-daemon background work before replying. Text, tool
            // and usage notifications can arrive earlier and never finish the turn.
            let outcome = agent.request(
                "session/prompt",
                json!({
                    "sessionId": acp_session_id,
                    "prompt": prompt_content(&text, &images),
                }),
                None,
            );
            let mut view = None;
            let mut cancelled = Vec::new();
            let mut config_changed = false;
            let mut failure_message = None;
            with_inner(&state_for_thread, |inner| {
                let Some(live) = inner.live.get_mut(&id_for_thread) else {
                    return;
                };
                if live.generation != generation || live.turn != Some(turn) {
                    return;
                }
                live.turn = None;
                live.goal_tool = None;
                let native = is_native(&id_for_thread);
                if live.agent.is_some() {
                    cancelled = take_cancelled_pending(live);
                }
                let (failure_code, successful) = match &outcome {
                    Ok(response) => {
                        let reason = response
                            .get("stopReason")
                            .and_then(Value::as_str)
                            .unwrap_or(if native { "error" } else { "end_turn" })
                            .to_string();
                        let stop = if !native {
                            reason.clone()
                        } else {
                            native_stop_reason(live, &reason).to_string()
                        };
                        if matches!(stop.as_str(), "end_turn" | "max_tokens") {
                            if let Some(output) = &mut live.native_output {
                                if let Some(frame) = native_usage_frame(output, response) {
                                    output.bytes += frame.len() + 1;
                                    output.frames.push(frame);
                                }
                            }
                        }
                        live.stop_reason = Some(stop.clone());
                        live.status = "idle".to_string();
                        live.error = if reason == "refusal" {
                            Some("模型拒绝了本轮请求".to_string())
                        } else {
                            None
                        };
                        let failure = if native
                            && !matches!(
                                stop.as_str(),
                                "end_turn" | "max_tokens" | "cancelled" | "permission_rejected"
                            ) {
                            Some(failure_code_for_stop(&stop))
                        } else {
                            None
                        };
                        (
                            failure,
                            native && matches!(stop.as_str(), "end_turn" | "max_tokens"),
                        )
                    }
                    Err(error) => {
                        if let Some(lease) = live
                            .lease
                            .as_ref()
                            .filter(|_| verify::is_auth_required(error))
                        {
                            lease.retire();
                        }
                        live.status = "interrupted".to_string();
                        live.error = Some(format!("本轮中断：{}；请重新连接后重试", error.message));
                        live.agent = None;
                        if native {
                            let code = if pooled && agent.is_closed() {
                                SHARED_FRONTEND_LOST
                            } else {
                                classify_rpc_failure(error)
                            };
                            live.stop_reason = Some(code.to_string());
                            failure_message = Some(error.message.clone());
                            (Some(code), false)
                        } else {
                            (None, false)
                        }
                    }
                };
                live.read_only = live.agent.is_none();
                live.updated_at = now();
                sync_record(inner, &id_for_thread);
                if let Some(code) = failure_code {
                    if let Some(live) = inner.live.get_mut(&id_for_thread) {
                        push_native_failure(live, code, failure_message.as_deref().unwrap_or(""));
                    }
                    record_last_failure(inner, code, &id_for_thread);
                    config_changed = true;
                } else if successful && clear_last_failure(inner) {
                    config_changed = true;
                }
                view = view_of(inner, &id_for_thread);
            });
            for (request_id, reply) in cancelled {
                let _ = agent.respond(&request_id, reply);
            }
            persist(&state_for_thread);
            if config_changed {
                persist_config(&state_for_thread);
            }
            if let Some(view) = view {
                emit_session_view(&app_for_thread, &id_for_thread, generation, &view);
            }
            if outcome.is_err() && !pooled {
                agent.close();
            }
        })
        .map_err(|error| format!("无法启动发送线程：{error}"))?;
    Ok(())
}

fn native_stop_reason<'a>(live: &Live, reason: &'a str) -> &'a str {
    let has_output = live.native_has_text
        || live
            .native_output
            .as_ref()
            .is_some_and(|output| output.has_reasoning);
    if reason == "refusal" {
        "content_refused"
    } else if live.error.is_some() {
        "error"
    } else if reason == "end_turn" && !live.native_has_text && live.native_permission_rejected {
        "permission_rejected"
    } else if matches!(reason, "end_turn" | "max_tokens") && !has_output {
        "no_text"
    } else {
        reason
    }
}

// 在同一把会话锁内校验停止对象并摘掉连接，迟到的计时器不能命中新一轮。
fn expire_stop(live: &mut Live, generation: u64, turn: u128) -> bool {
    if live.generation != generation || live.turn != Some(turn) || live.status != "stopping" {
        return false;
    }
    live.status = "interrupted".to_string();
    live.error =
        Some("停止请求未在限期内完成，已回收连接；停止前已经发生的写入不会自动撤销".to_string());
    live.agent = None;
    live.turn = None;
    live.goal_tool = None;
    live.read_only = true;
    live.pending.clear();
    live.pending_order.clear();
    live.native_approval = None;
    live.updated_at = now();
    true
}

pub(crate) fn stop(app: &AppHandle, id: &str) -> Result<(), String> {
    let state = state_of(app);
    let (agent, acp_session_id, generation, turn, view, cancelled, pooled) =
        with_inner(&state, |inner| -> Result<_, String> {
            let Some(live) = inner.live.get_mut(id) else {
                return Err("该会话没有打开的连接".to_string());
            };
            if live.status != "prompting" && live.status != "awaiting_permission" {
                return Err("当前没有在途请求".to_string());
            }
            let Some(agent) = live.agent.clone() else {
                return Err("CLI 连接已断开".to_string());
            };
            let Some(acp_session_id) = live.acp_session_id.clone() else {
                return Err("会话尚未建立".to_string());
            };
            let turn = live.turn.ok_or_else(|| "当前没有在途请求".to_string())?;
            let cancelled = take_cancelled_pending(live);
            live.status = "stopping".to_string();
            live.stop_reason = None;
            live.updated_at = now();
            let generation = live.generation;
            let pooled = live.lease.is_some();
            sync_record(inner, id);
            let view = view_of(inner, id).ok_or_else(|| "会话视图不可用".to_string())?;
            Ok((
                agent,
                acp_session_id,
                generation,
                turn,
                view,
                cancelled,
                pooled,
            ))
        })?;
    for (request_id, reply) in cancelled {
        let _ = agent.respond(&request_id, reply);
    }
    emit_session_view(app, id, generation, &view);
    if let Err(error) = agent.notify("session/cancel", json!({ "sessionId": acp_session_id })) {
        // 通知都发不出去 ⇒ 这条连接已经废了：直接按「中断」收尾，别把会话挂在
        // stopping 上等一个不会到来的回执。
        if !pooled {
            agent.close();
        }
        set_failure(
            app,
            &state,
            id,
            generation,
            "interrupted",
            format!("发送停止请求失败：{error}；请重新连接会话"),
        );
        return Err(format!("发送停止请求失败：{error}"));
    }
    if is_native(id) {
        // The HTTP request waits and closes this child before releasing its binding.
        return Ok(());
    }
    let app_for_thread = app.clone();
    let state_for_thread = state.clone();
    let id_for_thread = id.to_string();
    let agent_for_watch = Arc::clone(&agent);
    std::thread::Builder::new()
        .name("acp-stop-watch".to_string())
        .spawn(move || {
            std::thread::sleep(STOP_GRACE);
            let view = with_inner(&state_for_thread, |inner| {
                let live = inner.live.get_mut(&id_for_thread)?;
                if !expire_stop(live, generation, turn) {
                    return None;
                }
                sync_record(inner, &id_for_thread);
                view_of(inner, &id_for_thread)
            });
            let Some(view) = view else {
                return;
            };
            // 先把连接从会话上摘掉再杀进程：读线程的退出回调看到 agent 为空，
            // 不会把「我们自己回收」误报成又一个故障。
            agent_for_watch.close();
            persist(&state_for_thread);
            emit_session_view(&app_for_thread, &id_for_thread, generation, &view);
        })
        .map_err(|error| format!("无法启动停止看护线程：{error}"))?;
    Ok(())
}
pub(crate) fn set_config(
    app: &AppHandle,
    id: &str,
    config_id: &str,
    value: &str,
) -> Result<SessionView, String> {
    let state = state_of(app);
    let (agent, acp_session_id, generation, kind) =
        with_inner(&state, |inner| -> Result<_, String> {
            let Some(live) = inner.live.get(id) else {
                return Err("该会话没有打开的连接".to_string());
            };
            if live.status != "idle" {
                return Err("回复生成中或有待确认权限请求时无法切换配置".to_string());
            }
            let option = live
                .config_options
                .iter()
                .find(|option| option.id == config_id)
                .ok_or_else(|| format!("CLI 未提供配置项 {config_id}"))?;
            if !option.values.is_empty() && !option.values.iter().any(|(item, _)| item == value) {
                return Err("该选项值不在 CLI 返回的列表里".to_string());
            }
            let Some(agent) = live.agent.clone() else {
                return Err("CLI 连接已断开".to_string());
            };
            let Some(acp_session_id) = live.acp_session_id.clone() else {
                return Err("会话尚未建立".to_string());
            };
            Ok((agent, acp_session_id, live.generation, option.kind.clone()))
        })?;
    let wire_value = if kind == "boolean" {
        json!(value == "true")
    } else {
        json!(value)
    };
    let response = agent
        .request(
            "session/set_config_option",
            json!({
                "sessionId": acp_session_id,
                "configId": config_id,
                "type": kind,
                "value": wire_value,
            }),
            Some(CONFIG_TIMEOUT),
        )
        .map_err(|error| {
            if is_native(id) {
                format!("CLI 拒绝了模型切换（ACP {}）", error.code)
            } else {
                format!("CLI 拒绝了配置变更：{}", error.message)
            }
        })?;
    let options = parse_config_options(response.get("configOptions"));
    if is_native(id)
        && !options.iter().any(|option| {
            option.id == config_id
                && option.current_value == value
                && option.values.iter().any(|(id, _)| id == value)
        })
    {
        return Err("官方 CLI 未确认选中的模型；未发送消息".into());
    }
    let view = with_inner(&state, |inner| {
        let live = inner.live.get_mut(id)?;
        if live.generation != generation {
            return None;
        }
        live.config_values
            .insert(config_id.to_string(), value.to_string());
        for option in &options {
            let current = option.current_value.clone();
            live.config_values.insert(option.id.clone(), current);
        }
        if !options.is_empty() {
            live.config_options = options;
        }
        live.updated_at = now();
        sync_record(inner, id);
        view_of(inner, id)
    });
    persist(&state);
    if let Some(view) = view.as_ref() {
        emit_session_view(app, id, generation, view);
    }
    view.ok_or_else(|| "会话已关闭".to_string())
}

fn model_option(options: &[ConfigOption]) -> Option<&ConfigOption> {
    options.iter().find(|option| {
        option.kind == "select"
            && !option.values.is_empty()
            && (option.category.as_deref() == Some("model") || option.id == "model")
    })
}

fn thought_option(options: &[ConfigOption]) -> Option<&ConfigOption> {
    options.iter().find(|option| {
        option.kind == "select"
            && !option.values.is_empty()
            && (option.category.as_deref() == Some("thought_level") || option.id == "thought_level")
    })
}

fn mode_option(options: &[ConfigOption]) -> Option<&ConfigOption> {
    options.iter().find(|option| {
        option.kind == "select"
            && !option.values.is_empty()
            && (option.category.as_deref() == Some("mode") || option.id == "mode")
    })
}

const MODE_OVERRIDE: &str = "xlink:mode-override";
pub(super) const FULL_ACCESS_MODE: &str = "full-access";

fn session_launch_args(
    record: &SessionRecord,
    resume_id: Option<&str>,
    isolated: bool,
) -> (bool, Vec<&'static str>) {
    let full_access = is_native(&record.id) && resume_id.is_some() && record.full_access;
    (full_access, verify::session_args(full_access, isolated))
}

pub(super) fn native_bound_session(state: &AcpState, id: &str) -> Option<String> {
    with_inner(state, |inner| {
        ensure_loaded(inner);
        inner
            .records
            .iter()
            .find(|record| record.id == id)?
            .acp_session_id
            .clone()
    })
}

pub(super) fn save_native_mode(
    state: &AcpState,
    id: &str,
    mode: &str,
    confirmed_session: Option<&str>,
) -> Result<(), String> {
    with_inner(state, |inner| {
        ensure_loaded(inner);
        if inner.live.contains_key(id) {
            return Err("请等当前 Gemini 操作结束后切换模式".into());
        }
        let position = inner
            .records
            .iter()
            .position(|record| record.id == id && record.acp_session_id.is_some())
            .ok_or("请先加载当前会话的 Gemini 选项")?;
        let mut records = inner.records.clone();
        let record = &mut records[position];
        let full_access = mode == FULL_ACCESS_MODE;
        if full_access
            && (confirmed_session.is_none()
                || confirmed_session != record.acp_session_id.as_deref())
        {
            return Err("Gemini 绑定已变化，请重新确认完全访问".into());
        }
        record.full_access = full_access;
        if mode.is_empty() || full_access {
            record.config_values.remove(MODE_OVERRIDE);
        } else {
            record
                .config_values
                .insert(MODE_OVERRIDE.to_owned(), mode.to_owned());
        }
        store::save_sessions(&records)?;
        inner.records = records;
        Ok(())
    })
}

pub(super) fn native_models(app: &AppHandle, id: &str) -> Result<Value, String> {
    with_inner(&state_of(app), |inner| {
        let live = inner
            .live
            .get(id)
            .filter(|live| live.status == "idle")
            .ok_or("Antigravity 会话未就绪")?;
        native_catalog(live)
    })
}

fn native_catalog(live: &Live) -> Result<Value, String> {
    let model = model_option(&live.config_options).ok_or("当前 CLI 未返回模型列表")?;
    let thoughts = thought_option(&live.config_options)
        .map(|option| {
            option
                .values
                .iter()
                .map(|(id, name)| json!({"id": id, "name": name}))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mode = mode_option(&live.config_options);
    let modes = mode
        .map(|option| {
            option
                .values
                .iter()
                .map(|(id, name)| json!({"id": id, "name": name}))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(json!({
        "models": model.values.iter().map(|(id, name)|
            json!({"id": id, "name": name})).collect::<Vec<_>>(),
        "thoughts": thoughts,
        "modes": modes,
        "mode": mode.map(|option| option.current_value.clone()).unwrap_or_default(),
        "modeOverride": if live.full_access { Some(FULL_ACCESS_MODE) }
            else { live.config_values.get(MODE_OVERRIDE).map(String::as_str) },
        "commands": live.commands,
    }))
}

/// 本轮要改的 CLI 配置：只返回与当前值不同的项。纯判断，便于单测。
fn native_updates_for(
    live: &Live,
    model: Option<&str>,
    thought: Option<&str>,
    mode: Option<&str>,
) -> Result<Vec<(String, String)>, &'static str> {
    let mut updates = Vec::new();
    if let Some(model) = model {
        let option = model_option(&live.config_options).ok_or("当前 CLI 未返回模型列表")?;
        if !option.values.iter().any(|(value, _)| value == model) {
            return Err("选中的 Gemini 模型已不可用，请重新选择");
        }
        if option.current_value != model {
            updates.push((option.id.clone(), model.to_string()));
        }
    }
    if let Some(thought) = thought {
        // CLI 偶尔在 session/new 或 resume 的 configOptions 里不带 thought_level；
        // 思考等级只是偏好，按 CLI 默认发送，不因为这一次缺失把整轮拒绝。
        if let Some(option) = thought_option(&live.config_options) {
            if !option.values.iter().any(|(value, _)| value == thought) {
                return Err("思考等级已不可用，请重新选择");
            }
            if option.current_value != thought {
                updates.push((option.id.clone(), thought.to_string()));
            }
        }
    }
    // 完全访问是进程参数，ACP 会话仍使用 default。
    let mode = if live.full_access {
        Some("default")
    } else {
        mode
    };
    if let Some(mode) = mode {
        let option = mode_option(&live.config_options).ok_or("当前 CLI 未返回模式列表")?;
        if !option.values.iter().any(|(value, _)| value == mode) {
            return Err("选中的模式已不可用，请重新选择");
        }
        if option.current_value != mode {
            updates.push((option.id.clone(), mode.to_string()));
        }
    }
    Ok(updates)
}

pub(super) fn native_updates(
    app: &AppHandle,
    id: &str,
    model: Option<&str>,
    thought: Option<&str>,
    mode: Option<&str>,
) -> Result<Vec<(String, String)>, String> {
    Ok(with_inner(
        &state_of(app),
        |inner| -> Result<Vec<(String, String)>, &'static str> {
            let live = inner
                .live
                .get(id)
                .filter(|live| live.status == "idle")
                .ok_or("Antigravity 会话未就绪")?;
            let updates = native_updates_for(live, model, thought, mode)?;
            if thought.is_some() && thought_option(&live.config_options).is_none() {
                crate::shell::shell_events::record(
                    "acp-native",
                    "CLI 未提供 thought_level，本轮按 CLI 默认思考等级发送",
                );
            }
            Ok(updates)
        },
    )?)
}

pub(crate) fn close_session(app: &AppHandle, id: &str) -> Result<(), String> {
    let state = state_of(app);
    let lease = with_inner(&state, |inner| {
        let live = inner.live.get_mut(id)?;
        if live.status == "opening" {
            live.status = "stopping".into();
        }
        live.lease.clone()
    });
    // session/close before the terminal resume response can leave a late worker behind.
    let _opened = lease.as_ref().map(|lease| crate::lock(&lease.opening));
    let removed = with_inner(&state, |inner| {
        let snapshot = inner.live.get(id).map(|live| SessionRecord {
            id: id.to_string(),
            acp_session_id: live.acp_session_id.clone(),
            full_access: live.full_access,
            project: live.project.to_string_lossy().to_string(),
            title: live.title.clone(),
            updated_at: now(),
            config_values: live.config_values.clone(),
            transcript: if is_native(id) {
                Vec::new()
            } else {
                live.transcript.clone()
            },
        });
        let live = inner.live.remove(id)?;
        if let Some(snapshot) = snapshot {
            match inner.records.iter_mut().find(|record| record.id == id) {
                Some(record) => *record = snapshot,
                None => inner.records.push(snapshot),
            }
        }
        Some(live)
    });
    let Some(live) = removed else {
        return Ok(());
    };
    let mut outcome = None;
    if let Some(lease) = &lease {
        if live.agent.is_some() {
            let mut live = live;
            let cancelled = take_cancelled_pending(&mut live);
            if let Some(agent) = live.agent {
                for (request_id, reply) in cancelled {
                    let _ = agent.respond(&request_id, reply);
                }
            }
        }
        lease.close();
    } else if let Some(agent) = live.agent {
        let can_close = live
            .handshake
            .as_ref()
            .map(|handshake| handshake.close)
            .unwrap_or(false);
        if live.status == "idle" && can_close {
            if let Some(acp_session_id) = live.acp_session_id.clone() {
                let _ = agent.request(
                    "session/close",
                    json!({ "sessionId": acp_session_id }),
                    Some(Duration::from_secs(5)),
                );
            }
        }
        outcome = Some(agent.close());
    }
    persist(&state);
    emit_closed(app, id);
    if let Some(outcome) = outcome {
        if outcome != "已停止" && outcome != "已关闭" {
            return Err(format!("{outcome}，可重试关闭或手动结束该进程"));
        }
    }
    Ok(())
}

pub(crate) fn delete_session(app: &AppHandle, id: &str) -> Result<(), String> {
    close_session(app, id)?;
    let state = state_of(app);
    with_inner(&state, |inner| {
        inner.records.retain(|record| record.id != id);
    });
    persist(&state);
    emit_closed(app, id);
    Ok(())
}

/// 壳退出 / 插件关闭：回收全部自有进程。只回收本壳派生的连接，
/// 不按进程名杀用户自己启动的 CLI。
pub(crate) fn shutdown(app: &AppHandle) {
    let state = state_of(app);
    let agents: Vec<Arc<AgentChild>> = with_inner(&state, |inner| {
        inner
            .live
            .drain()
            .filter_map(|(_, live)| live.agent)
            .collect()
    });
    for agent in agents {
        let outcome = agent.close();
        if outcome != "已停止" && outcome != "已关闭" {
            crate::shell::shell_events::record(
                "acp",
                &format!("退出时回收 Antigravity CLI 未确认成功：{outcome}"),
            );
        }
    }
}

fn parse_config_options(raw: Option<&Value>) -> Vec<ConfigOption> {
    let Some(array) = raw.and_then(Value::as_array) else {
        return Vec::new();
    };
    array
        .iter()
        .filter_map(|value| {
            let id = value.get("id").and_then(Value::as_str)?.to_string();
            let name = value
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string();
            let kind = value
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("select")
                .to_string();
            let description = value
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_string);
            let (current_value, values) = if kind == "boolean" {
                (
                    value
                        .get("currentValue")
                        .and_then(Value::as_bool)
                        .map(|current| current.to_string())
                        .unwrap_or_default(),
                    Vec::new(),
                )
            } else {
                (
                    value
                        .get("currentValue")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    collect_select_values(value.get("options")),
                )
            };
            Some(ConfigOption {
                id,
                category: value
                    .get("category")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                name,
                description,
                current_value,
                kind,
                values,
            })
        })
        .collect()
}

fn collect_select_values(raw: Option<&Value>) -> Vec<(String, String)> {
    let Some(array) = raw.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut values = Vec::new();
    for item in array {
        if let Some(options) = item.get("options").and_then(Value::as_array) {
            for option in options {
                if let Some(value) = option.get("value").and_then(Value::as_str) {
                    let name = option
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(value)
                        .to_string();
                    values.push((value.to_string(), name));
                }
            }
            continue;
        }
        if let Some(value) = item.get("value").and_then(Value::as_str) {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(value)
                .to_string();
            values.push((value.to_string(), name));
        }
    }
    values
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_stub_cli(home: &Path) -> PathBuf {
        let program = home.join(if cfg!(windows) { "agy.exe" } else { "agy" });
        std::fs::write(&program, b"stub").expect("stub cli");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
                .expect("executable stub cli");
        }
        program
    }

    /// 诊断页的可切换列表只认「完整安装 + 能力预检通过」：旧版本保留失败码，
    /// 当前 active.txt 指向的版本单独标出。这里直接调生产同一份组装函数。
    #[test]
    fn installed_kernel_versions_report_capability_and_active_state() {
        let data_dir = std::env::temp_dir().join(format!(
            "acp-kernel-versions-{:016x}",
            rand::random::<u64>()
        ));
        let write_kernel = |version: &str, fixture: bool| {
            let root = crate::kernel::lifecycle::kernel_dir(&data_dir, version);
            let dsh = crate::plugins::builtin::peers::package_path(&root, "dsh");
            std::fs::create_dir_all(dsh.join("lib")).unwrap();
            std::fs::write(
                dsh.join("package.json"),
                format!(r#"{{"version":"{version}"}}"#),
            )
            .unwrap();
            std::fs::write(
                root.join(crate::kernel::lifecycle::KERNEL_BIN_REL),
                "// kernel entry",
            )
            .unwrap();
            if fixture {
                crate::acp::kernel_compat::write_capability_fixture(&root);
            }
        };
        write_kernel("0.2.3-alpha.4", true);
        write_kernel("0.2.2-alpha.9", false);

        let views = kernel_version_views(&data_dir, Some("0.2.3-alpha.4"));
        let current = views
            .iter()
            .find(|view| view.version == "0.2.3-alpha.4")
            .expect("新版必须出现在列表里");
        assert!(current.active);
        assert!(current.compatible, "{:?}", current.reason);
        assert_eq!(current.code, None);

        let old = views
            .iter()
            .find(|view| view.version == "0.2.2-alpha.9")
            .expect("旧版也必须列出，供诊断解释");
        assert!(!old.active);
        assert!(!old.compatible);
        assert_eq!(old.code, Some("version_too_old"));
        assert!(old
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("0.2.3-alpha.3"));

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn goal_mcp_is_fixed_for_new_resume_and_load_only_when_enabled() {
        let target = serde_json::from_value(
            json!({"port":35011, "secret":"11111111111111111111111111111111"}),
        )
        .unwrap();
        let goal = GoalBridge::new("dsh:test", 35012, target);
        let definition = goal.server().unwrap();
        assert_eq!(definition[0]["name"], "xlink-dsh");
        assert_eq!(definition[0]["env"], json!([]));
        assert_eq!(definition[0]["args"][1], "35012");
        assert!(!definition
            .to_string()
            .contains("11111111111111111111111111111111"));
        let mut handshake = verify::AgentHandshake {
            compatible: true,
            protocol_version: 1,
            agent_name: None,
            agent_version: None,
            load_session: true,
            resume: true,
            close: true,
            fork: false,
            system_prompt: false,
        };
        let project = Path::new("isolated-project");
        for (id, method, resume) in [
            (None, "session/new", true),
            (Some("remote"), "session/resume", true),
            (Some("remote"), "session/load", false),
        ] {
            handshake.resume = resume;
            let (actual, request) =
                session_request(&handshake, project, id, true, Some(definition.clone())).unwrap();
            assert_eq!(actual, method);
            assert_eq!(request["mcpServers"], definition);
            assert_eq!(request["sessionId"].as_str(), id);
        }
        assert!(session_request(&handshake, project, Some("remote"), true, None).is_err());
        for (id, native) in [(None, true), (None, false), (Some("remote"), false)] {
            let (_, request) = session_request(&handshake, project, id, native, None).unwrap();
            assert_eq!(request["mcpServers"], json!([]));
        }
    }

    #[test]
    fn global_agents_acp_appends_only_on_negotiated_capability() {
        let plain = verify::parse_handshake(
            &json!({"protocolVersion":1, "agentCapabilities":{"sessionCapabilities":{}}}),
        );
        let invalid = verify::parse_handshake(
            &json!({"protocolVersion":1, "agentCapabilities":{"sessionCapabilities":{"systemPrompt":false}}}),
        );
        let supported = verify::parse_handshake(
            &json!({"protocolVersion":1, "agentCapabilities":{"sessionCapabilities":{"systemPrompt":{}}}}),
        );
        assert!(!plain.system_prompt && !invalid.system_prompt && supported.system_prompt);
        let mut params = json!({"cwd":"/project", "mcpServers": []});
        let original = params.clone();
        assert!(
            attach_global_rules(&mut params, false, Some(("rule".into(), "rev".into()))).is_none()
        );
        assert_eq!(params, original);
        assert!(attach_global_rules(&mut params, true, Some(("".into(), "rev".into()))).is_none());
        assert_eq!(params, original);
        assert_eq!(
            attach_global_rules(&mut params, true, Some(("rule".into(), "rev".into()))).as_deref(),
            Some("rev")
        );
        assert_eq!(
            params["systemPrompt"],
            json!({"mode":"append", "content":[{"type":"text","text":"rule"}]})
        );
        assert_eq!(params["cwd"], original["cwd"]);
    }

    #[test]
    fn mcp_http_checks_the_turn_bearer_and_denies_stale_or_stopped_calls() {
        use crate::openai::http;
        use std::io::{Read, Write};
        use std::net::{TcpListener, TcpStream};
        use std::time::Duration;

        let root =
            std::env::temp_dir().join(format!("acp-mcp-http-{:016x}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&root);
        let state = restored_connection(Vec::new());
        let host = TcpListener::bind("127.0.0.1:0").unwrap();
        let target = serde_json::from_value(json!({
            "port":host.local_addr().unwrap().port(), "secret":"11111111111111111111111111111111"
        }))
        .unwrap();
        let scope = "dsh:auth-test";
        let bridge = GoalBridge::new(scope, 35012, target);
        let credential = |secret: &str| format!("Bearer {secret}");
        let original = credential(&bridge.secret);
        with_inner(&state, |inner| {
            let live = inner.live.get_mut("s1").unwrap();
            append_user_prompt(live, "s1", "fixture".into());
            live.status = "prompting".into();
            live.full_access = true;
            live.goal_tool = Some(bridge);
        });
        let post = |bearer: Option<&str>, scope: &'static str| {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let state = state.clone();
            let responder = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let request = http::read_request(&mut stream).unwrap();
                assert_eq!(request.path, mcp::ROUTE);
                super::super::native::serve_tool_call(&mut stream, &request, scope, Some(&state));
            });
            let mut stream = TcpStream::connect(address).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let authorization =
                bearer.map_or_else(String::new, |value| format!("Authorization: {value}\r\n"));
            let body = r#"{"name":"get_goal","arguments":{}}"#;
            let request = format!(
                "POST {} HTTP/1.1\r\nHost: {address}\r\n{authorization}Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
                mcp::ROUTE, body.len(),
            );
            stream.write_all(request.as_bytes()).unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            responder.join().unwrap();
            assert!(response.starts_with("HTTP/1.1 200"), "{response}");
            serde_json::from_str::<Value>(response.split_once("\r\n\r\n").unwrap().1).unwrap()
        };
        for invalid in [
            None,
            Some("Basic wrong"),
            Some("Bearer builtin-example"),
            Some("Bearer wrong"),
        ] {
            assert_eq!(post(invalid, scope)["isError"], true);
        }
        assert_eq!(post(Some(&original), "dsh:other-scope")["isError"], true);
        let responder = std::thread::spawn(move || {
            let (mut stream, _) = host.accept().unwrap();
            let request = http::read_request(&mut stream).unwrap();
            assert_eq!(request.path, "/goal");
            assert_eq!(
                request.headers["authorization"],
                "Bearer 11111111111111111111111111111111"
            );
            http::write_response(
                &mut stream,
                200,
                "application/json",
                r#"{"content":[{"type":"text","text":"fixture goal"}]}"#,
            )
            .unwrap();
        });
        assert_eq!(
            post(Some(&original), scope)["content"][0]["text"],
            "fixture goal"
        );
        responder.join().unwrap();
        let current = with_inner(&state, |inner| {
            let bridge = inner
                .live
                .get_mut("s1")
                .unwrap()
                .goal_tool
                .as_mut()
                .unwrap();
            bridge.secret = mcp::new_secret();
            credential(&bridge.secret)
        });
        assert_eq!(post(Some(&original), scope)["isError"], true);
        with_inner(&state, |inner| {
            inner.live.get_mut("s1").unwrap().status = "stopping".into()
        });
        assert_eq!(post(Some(&current), scope)["isError"], true);
        with_inner(&state, |inner| inner.live.remove("s1"));
        assert_eq!(post(Some(&current), scope)["isError"], true);
    }

    #[test]
    fn goal_mcp_needs_a_single_current_approval_or_confirmed_full_access() {
        use crate::acp::stub_tests::{node_available, stub_script};

        if !node_available() {
            return;
        }
        let project = std::env::temp_dir().join(format!("acp-goal-{:016x}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&project);
        std::fs::create_dir(&project).unwrap();
        let state = restored_connection(Vec::new());
        let stub = stub_script();
        let agent = AgentChild::spawn(
            Path::new("node"),
            &[stub.to_str().unwrap(), "acp"],
            &project,
            Arc::new(|_| Reply::Later),
            Arc::new(|_| {}),
        )
        .unwrap();
        let target = serde_json::from_value(
            json!({"port":35011, "secret":"11111111111111111111111111111111"}),
        )
        .unwrap();
        let goal = GoalBridge::new("dsh:test", 35012, target);
        let token = goal.secret.clone();
        let access = |scope, token| take_tool_access(&state, scope, token, &ToolCall::Goal);
        let generation = with_inner(&state, |inner| {
            let live = inner.live.get_mut("s1").unwrap();
            live.agent = Some(agent.clone());
            live.goal_tool = Some(goal);
            live.full_access = false;
            append_user_prompt(live, "s1", "test".into());
            live.status = "prompting".into();
            live.generation
        });
        assert!(access("dsh:test", &token).is_none());
        let request = json!({
            "sessionId":"acp-1",
            "toolCall":{"kind":"other","title":mcp::APPROVAL_TITLE,"rawInput":{"toolSummary":"current goal"}},
            "options":[{"kind":"allow_once","optionId":"allow"},{"kind":"reject_once","optionId":"deny"}]
        });
        for approved in [false, true] {
            assert!(matches!(
                native_permission(&state, ("s1", generation), &json!(1), &request),
                Reply::Later
            ));
            assert!(access("dsh:test", &token).is_none());
            let id = with_inner(&state, |inner| {
                format!(
                    "{:032x}",
                    inner.live["s1"].native_approval.as_ref().unwrap().nonce
                )
            });
            answer_native_approval(&state, "s1", &id, approved).unwrap();
            assert!(access("dsh:other", &token).is_none());
            assert!(access("dsh:test", "wrong-token").is_none());
            assert_eq!(access("dsh:test", &token).is_some(), approved);
            assert!(access("dsh:test", &token).is_none());
        }
        #[cfg(windows)]
        {
            let canonical = project.canonicalize().unwrap();
            std::fs::create_dir_all(project.join(".git/objects")).unwrap();
            std::fs::write(project.join(".git/HEAD"), "ref: refs/heads/fixture").unwrap();
            let workspace = super::super::workspace_read::Workspace::pin_for_search(
                &canonical,
                project.to_str().unwrap(),
            )
            .unwrap();
            with_inner(&state, |inner| {
                let bridge = inner
                    .live
                    .get_mut("s1")
                    .unwrap()
                    .goal_tool
                    .as_mut()
                    .unwrap();
                bridge.target = serde_json::from_value(json!({
                    "port":35011, "secret":"11111111111111111111111111111111",
                    "workspaceRead":true,"workspaceSearch":true
                }))
                .unwrap();
                bridge.search_available = workspace.supports_search();
                bridge.workspace = Some(Arc::new(workspace));
            });
            std::fs::write(project.join("inside.txt"), "approved fixture").unwrap();
            let read =
                ToolCall::parse("read_workspace_file", &json!({"file_path":"inside.txt"})).unwrap();
            let other =
                ToolCall::parse("read_workspace_file", &json!({"file_path":"different.txt"}))
                    .unwrap();
            let mut request = request.clone();
            request["toolCall"]["title"] = json!("Run mcp_xlink-dsh_read_workspace_file");
            request["toolCall"]["rawInput"] =
                json!({"file_path":"inside.txt","toolSummary":"read"});
            for approved in [true, false, true] {
                assert!(matches!(
                    native_permission(&state, ("s1", generation), &json!(2), &request),
                    Reply::Later
                ));
                let id = with_inner(&state, |inner| {
                    format!(
                        "{:032x}",
                        inner.live["s1"].native_approval.as_ref().unwrap().nonce
                    )
                });
                assert!(take_tool_access(&state, "dsh:test", &token, &read).is_none());
                answer_native_approval(&state, "s1", &id, approved).unwrap();
                assert!(take_tool_access(&state, "dsh:test", &token, &other).is_none());
                let grant = take_tool_access(&state, "dsh:test", &token, &read);
                assert_eq!(grant.is_some(), approved);
                if let Some((_, Some(ticket))) = grant {
                    assert!(take_workspace_read(&state, "dsh:other", &ticket).is_none());
                    let (root, call) = take_workspace_read(&state, "dsh:test", &ticket).unwrap();
                    assert_eq!(
                        call.run_workspace(&root).as_deref(),
                        Some("approved fixture")
                    );
                    assert!(take_workspace_read(&state, "dsh:test", &ticket).is_none());
                }
            }
            let search = |literal| {
                ToolCall::parse(
                    "search_workspace",
                    &json!({"directory":".","query":literal}),
                )
                .unwrap()
            };
            request["toolCall"]["title"] = json!("Run mcp_xlink-dsh_search_workspace");
            request["toolCall"]["rawInput"] =
                json!({"directory":".","query":"approved","toolSummary":"search"});
            request["sessionId"] = json!("different-session");
            assert!(matches!(
                native_permission(&state, ("s1", generation), &json!(3), &request),
                Reply::Now(_)
            ));
            assert!(take_tool_access(&state, "dsh:test", &token, &search("approved")).is_none());
            request["sessionId"] = json!("acp-1");
            for approved in [false, true] {
                assert!(matches!(
                    native_permission(&state, ("s1", generation), &json!(3), &request),
                    Reply::Later
                ));
                let id = with_inner(&state, |inner| {
                    format!(
                        "{:032x}",
                        inner.live["s1"].native_approval.as_ref().unwrap().nonce
                    )
                });
                answer_native_approval(&state, "s1", &id, approved).unwrap();
                assert!(
                    take_tool_access(&state, "dsh:test", &token, &search("different")).is_none()
                );
                let access = take_tool_access(&state, "dsh:test", &token, &search("approved"));
                assert_eq!(access.is_some(), approved);
                if let Some((_, Some(ticket))) = access {
                    assert!(take_workspace_read(&state, "dsh:other", &ticket).is_none());
                    let (root, operation) =
                        take_workspace_read(&state, "dsh:test", &ticket).unwrap();
                    let result: Value =
                        serde_json::from_str(&operation.run_workspace(&root).unwrap()).unwrap();
                    assert_eq!(result["matches"][0]["snippet"], "approved fixture");
                    assert!(take_workspace_read(&state, "dsh:test", &ticket).is_none());
                }
            }
            with_inner(&state, |inner| {
                let live = inner.live.get_mut("s1").unwrap();
                let bridge = live.goal_tool.take().unwrap();
                assert_eq!(bridge.server().unwrap()[0]["args"][3], "7");
                let mut workspace_only = GoalBridge::new(
                    "dsh:test",
                    35012,
                    serde_json::from_value(json!({
                        "port":35011, "secret":"11111111111111111111111111111111",
                        "goal":false, "workspaceRead":true, "workspaceSearch":true
                    }))
                    .unwrap(),
                );
                workspace_only.workspace = bridge.workspace.clone();
                workspace_only.search_available = true;
                assert!(workspace_only.for_launch(true).is_none());
                let goal_only = bridge.for_launch(true).unwrap();
                assert_eq!(goal_only.server().unwrap()[0]["args"][3], "1");
                live.goal_tool = Some(goal_only);
                live.full_access = true;
            });
            assert!(take_tool_access(&state, "dsh:test", &token, &read).is_none());
            assert!(take_tool_access(&state, "dsh:test", &token, &search("approved")).is_none());
        }
        with_inner(&state, |inner| {
            inner.live.get_mut("s1").unwrap().full_access = true
        });
        assert!(access("dsh:test", &token).is_some());
        with_inner(&state, |inner| {
            inner.live.get_mut("s1").unwrap().status = "stopping".into()
        });
        assert!(access("dsh:test", &token).is_none());
        drop(state);
        agent.close();
        std::fs::remove_dir_all(&project).unwrap();
    }

    #[test]
    fn session_fork_requires_capability_and_rejects_missing_or_aliased_ids() {
        let project = Path::new("isolated-project");
        let mut handshake = verify::parse_handshake(&json!({"protocolVersion":1}));
        assert!(fork_session(
            &handshake,
            project,
            Some("parent"),
            Some("blank"),
            None,
            |_| { panic!("must not call session/fork without capability") }
        )
        .unwrap()
        .is_none());
        handshake.fork = true;
        let servers = json!([{"name":"target-only"}]);
        for child in [None, Some(""), Some("parent"), Some("blank"), Some("child")] {
            let result = fork_session(
                &handshake,
                project,
                Some("parent"),
                Some("blank"),
                Some(&servers),
                |params| {
                    assert_eq!(
                        params,
                        json!({"cwd":project,"sessionId":"parent","mcpServers":servers})
                    );
                    Ok(json!({"sessionId":child}))
                },
            );
            assert_eq!(result.is_ok(), child == Some("child"));
        }
        let error = fork_session(&handshake, project, Some("parent"), None, None, |_| {
            Err(RpcError::unsupported("session/fork"))
        })
        .unwrap_err();
        assert_eq!(error.code, -32601);
    }

    #[test]
    fn native_side_can_fork_only_an_existing_same_project_parent_to_an_empty_target() {
        let home = std::env::temp_dir().join(format!("acp-fork-{}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        std::fs::create_dir_all(&home).unwrap();
        let state = AcpState::default();
        let project = home.to_string_lossy();
        with_inner(&state, |inner| {
            inner.loaded = true;
            for (id, remote, values) in [
                ("native-parent", "parent", BTreeMap::new()),
                (
                    "native-side",
                    "blank",
                    BTreeMap::from([(NATIVE_EMPTY_BINDING.into(), "1".into())]),
                ),
            ] {
                inner.records.push(SessionRecord {
                    id: id.into(),
                    acp_session_id: Some(remote.into()),
                    project: project.to_string(),
                    config_values: values,
                    ..SessionRecord::default()
                });
            }
        });
        let candidate =
            |path: &str| native_side_fork_source(&state, "native-parent", "native-side", path);
        assert_eq!(candidate(&project).as_deref(), Some("parent"));
        assert!(candidate(&home.join("different").to_string_lossy()).is_none());
        with_inner(&state, |inner| inner.records[1].full_access = true);
        assert!(candidate(&project).is_none());
        with_inner(&state, |inner| {
            inner.records[1].full_access = false;
            inner.records[1].config_values.remove(NATIVE_EMPTY_BINDING);
        });
        assert!(candidate(&project).is_none());
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn native_binding_recovers_after_restart_and_prefers_resume() {
        let home = std::env::temp_dir().join(format!("acp-resume-{}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        let project = home.to_string_lossy();
        let id = "native-stable-binding";
        store::save_sessions(&[SessionRecord {
            id: id.into(),
            project: project.to_string(),
            acp_session_id: Some("stub-session-1".into()),
            ..SessionRecord::default()
        }])
        .unwrap();
        let verify_reopen = || {
            let state = AcpState::default();
            assert!(native_resume_binding(&state, id, &project, true).unwrap());
            let stored = with_inner(&state, |inner| inner.records[0].acp_session_id.clone());
            let caps = verify::parse_handshake(&json!({
                "protocolVersion":1, "agentCapabilities":{"loadSession":true,"sessionCapabilities":{"resume":{}}}
            }));
            let (method, request) =
                session_request(&caps, &home, stored.as_deref(), true, None).unwrap();
            assert_eq!(method, "session/resume");
            assert_eq!(request["sessionId"], "stub-session-1");
            assert_eq!(request["cwd"], project.as_ref());
            let other = home.join("different");
            assert!(matches!(
                native_resume_binding(&state, id, &other.to_string_lossy(), true),
                Err(OpenError::ProjectChanged)
            ));
        };
        verify_reopen();
        let primary = crate::shell::paths::acp_dir(crate::shell::paths::ShellMode::current())
            .join("native-bindings.json");
        std::fs::remove_file(primary).unwrap();
        verify_reopen();
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn native_promotion_moves_the_binding_and_permissions_once() {
        let home = std::env::temp_dir().join(format!("acp-promote-{}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        let state = AcpState::default();
        let project = home.to_string_lossy();
        with_inner(&state, |inner| {
            inner.loaded = true;
            inner.records.push(SessionRecord {
                id: "native-side".into(),
                project: project.to_string(),
                acp_session_id: Some("remote".into()),
                config_values: BTreeMap::from([(MODE_OVERRIDE.into(), "auto".into())]),
                ..SessionRecord::default()
            });
        });
        let other = home.join("other");
        let error = promote_native(
            &state,
            "native-side",
            "native-formal",
            &other.to_string_lossy(),
        )
        .unwrap_err();
        assert_eq!(error.code(), "project_changed");
        for _ in 0..2 {
            promote_native(&state, "native-side", "native-formal", &project).unwrap();
        }
        let persisted = crate::shell::paths::acp_dir(crate::shell::paths::ShellMode::current())
            .join("native-bindings.json");
        assert!(persisted.is_file());
        let records = store::load_sessions();
        let formal = records
            .iter()
            .find(|record| record.id == "native-formal")
            .unwrap();
        assert_eq!(formal.acp_session_id.as_deref(), Some("remote"));
        assert_eq!(formal.config_values[MODE_OVERRIDE], "auto");
        assert_eq!(formal.config_values[NATIVE_PROMOTION_FORK], "1");
        let reopened = AcpState::default();
        assert!(native_resume_binding(&reopened, "native-formal", &project, true).unwrap());
        std::fs::remove_file(persisted).unwrap();
        let reopened = AcpState::default();
        assert!(native_resume_binding(&reopened, "native-formal", &project, true).unwrap());
        assert_eq!(
            native_resume_binding(&reopened, "native-side", &project, false)
                .unwrap_err()
                .code(),
            "session_promoted"
        );
        assert_eq!(
            native_resume_binding(&state, "ordinary-fork", &project, true)
                .unwrap_err()
                .code(),
            "binding_missing"
        );
        assert!(!native_resume_binding(&state, "ordinary-fork", &project, false).unwrap());
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn promotion_missing_target_preserves_the_source_tombstone() {
        let home =
            std::env::temp_dir().join(format!("acp-promote-missing-{}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        let state = AcpState::default();
        let project = home.to_string_lossy();
        let (source, target) = ("native-side", "native-formal");
        with_inner(&state, |inner| {
            inner.loaded = true;
            inner.records.push(SessionRecord {
                id: source.into(),
                project: project.to_string(),
                acp_session_id: Some("remote".into()),
                ..SessionRecord::default()
            });
        });
        promote_native(&state, source, target, &project).unwrap();
        let mut records = store::load_sessions();
        records.retain(|record| record.id != target);
        store::save_sessions(&records).unwrap();

        let reopened = AcpState::default();
        let error = promote_native(&reopened, source, target, &project).unwrap_err();
        assert_eq!(error.code(), "binding_missing");
        assert!(matches!(
            promote_native(&reopened, source, "native-other", &project),
            Err(OpenError::Promoted)
        ));
        let tombstone = json!(records);
        assert_eq!(
            with_inner(&reopened, |inner| json!(inner.records)),
            tombstone
        );
        assert_eq!(json!(store::load_sessions()), tombstone);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn promotion_checks_both_live_slots_and_preexisting_target_binding() {
        let home =
            std::env::temp_dir().join(format!("acp-promote-bound-{}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        std::fs::create_dir_all(&home).unwrap();
        let state = AcpState::default();
        let project = home.to_string_lossy();
        let (source, target) = ("native-side", "native-formal");
        with_inner(&state, |inner| {
            inner.loaded = true;
            inner.config.cli_path = Some(std::env::current_exe().unwrap().to_string_lossy().into());
            inner
                .records
                .extend(
                    [(source, "original"), (target, "different")].map(|(id, remote)| {
                        SessionRecord {
                            id: id.into(),
                            project: project.to_string(),
                            acp_session_id: Some(remote.into()),
                            ..SessionRecord::default()
                        }
                    }),
                );
        });
        assert!(matches!(
            promote_native(&state, source, target, &project),
            Err(OpenError::PromotionConflict)
        ));
        assert!(native_resume_binding(&state, source, &project, true).unwrap());
        assert!(native_resume_binding(&state, target, &project, true).unwrap());
        with_inner(&state, |inner| {
            assert_eq!(inner.records[0].acp_session_id.as_deref(), Some("original"));
            assert_eq!(
                inner.records[1].acp_session_id.as_deref(),
                Some("different")
            );
            assert!(inner
                .records
                .iter()
                .all(|record| !record.config_values.contains_key(NATIVE_PROMOTED_TO)));
        });
        for id in [source, target] {
            prepare_open(&state, None, Some(id.into()), Some(id)).unwrap();
            assert!(matches!(
                promote_native(&state, source, target, &project),
                Err(OpenError::InUse)
            ));
            with_inner(&state, |inner| {
                inner.live.remove(id);
            });
        }
        with_inner(&state, |inner| {
            inner.records[1].acp_session_id = Some("original".into())
        });
        promote_native(&state, source, target, &project).unwrap();
        promote_native(&state, source, target, &project).unwrap();
        assert!(matches!(
            native_resume_binding(&AcpState::default(), source, &project, true),
            Err(OpenError::Promoted)
        ));
        assert!(native_resume_binding(&AcpState::default(), target, &project, true).unwrap());
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn native_open_distinguishes_reclaiming_from_full_capacity() {
        let state = AcpState::default();
        let project = std::env::temp_dir().to_string_lossy().into_owned();
        with_inner(&state, |inner| {
            inner.loaded = true;
            inner.config.cli_path = Some(
                std::env::current_exe()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
            );
        });
        for index in 0..MAX_LIVE {
            let id = format!("native-{index}");
            assert!(matches!(
                prepare_open(&state, Some(project.clone()), None, Some(&id)),
                Ok(OpenOutcome::Started(_))
            ));
        }
        let check = |id, code| {
            assert!(
                matches!(prepare_open(&state, Some(project.clone()), None, Some(id)), Err(error) if error.code() == code)
            );
        };
        check("native-0", "session_in_use");
        check("native-extra", "session_limit");
    }

    #[test]
    fn ordinary_native_fork_opens_a_fresh_binding_without_changing_parent() {
        let state = AcpState::default();
        let project = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        with_inner(&state, |inner| {
            inner.loaded = true;
            inner.config.cli_path = Some(
                std::env::current_exe()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
            );
            inner.records.push(SessionRecord {
                id: "native-parent".into(),
                project: project.clone(),
                acp_session_id: Some("parent-acp".into()),
                ..SessionRecord::default()
            });
        });
        assert!(matches!(
            native_resume_binding(&state, "native-fork", &project, true),
            Err(OpenError::BindingMissing)
        ));
        let bound = native_resume_binding(&state, "native-fork", &project, false).unwrap();
        assert!(!bound);
        assert!(matches!(
            prepare_open(&state, Some(project), None, Some("native-fork")),
            Ok(OpenOutcome::Started(_))
        ));
        with_inner(&state, |inner| {
            assert_eq!(
                inner
                    .records
                    .iter()
                    .find(|record| record.id == "native-parent")
                    .unwrap()
                    .acp_session_id
                    .as_deref(),
                Some("parent-acp")
            );
            assert!(inner
                .records
                .iter()
                .find(|record| record.id == "native-fork")
                .unwrap()
                .acp_session_id
                .is_none());
        });
    }

    #[cfg(windows)]
    #[test]
    fn windows_project_comparison_accepts_verbatim_prefix_and_case() {
        let dir = std::env::temp_dir().join(format!("ACP-MixedCase-{}", rand::random::<u64>()));
        std::fs::create_dir(&dir).unwrap();
        let canonical = dir.canonicalize().unwrap();
        let plain = super::super::native::display_path(&canonical);
        assert!(same_project(&canonical.to_string_lossy(), &plain));
        assert!(same_project(
            &canonical.to_string_lossy(),
            &plain.to_ascii_lowercase()
        ));
        assert!(!same_project(
            &canonical.to_string_lossy(),
            &dir.join("other").to_string_lossy()
        ));
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn native_catalog_returns_flat_and_grouped_acp_models_without_brand_filtering() {
        let options = parse_config_options(Some(&json!([
            {"id": "mode", "category": "mode", "type": "select", "name": "Mode",
             "currentValue": "default", "options": [{"value": "default", "name": "Default"}]},
            {"id": "provider-model", "category": "model", "type": "select", "name": "Model",
             "currentValue": "neon", "options": [
                {"value": "neon", "name": "Gemini 4 Neon"},
                {"group": "Other models", "options": [
                    {"value": "orchestrator", "name": "Orchestrator (Neon)"},
                    {"value": "claude", "name": "Claude Sonnet"},
                    {"value": "future-id", "name": "New model"}
                ]}
             ]},
        ])));
        let state = restored_connection(Vec::new());
        with_inner(&state, |inner| {
            let live = inner.live.get_mut("s1").unwrap();
            live.config_options = options;
            assert_eq!(
                super::native_catalog(live).unwrap()["models"],
                json!([
                    {"id":"neon","name":"Gemini 4 Neon"},
                    {"id":"orchestrator","name":"Orchestrator (Neon)"},
                    {"id":"claude","name":"Claude Sonnet"},
                    {"id":"future-id","name":"New model"},
                ])
            );
        });
    }

    #[test]
    fn native_turn_applies_only_the_requested_model_and_thought() {
        let state = AcpState::default();
        with_inner(&state, |inner| {
            inner.loaded = true;
            inner.config.cli_path = Some(
                std::env::current_exe()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
            );
            inner.records.push(SessionRecord {
                id: "native-test".into(),
                acp_session_id: Some("acp-1".into()),
                project: std::env::temp_dir().to_string_lossy().into_owned(),
                ..SessionRecord::default()
            });
        });
        assert!(matches!(
            prepare_open(
                &state,
                None,
                Some("native-test".into()),
                Some("native-test")
            )
            .unwrap(),
            OpenOutcome::Started(_)
        ));
        with_inner(&state, |inner| {
            let live = inner.live.get_mut("native-test").unwrap();
            live.status = "idle".into();
            live.config_options = parse_config_options(Some(&json!([
                {"id": "model", "category": "model", "type": "select", "name": "Model",
                 "currentValue": "neon", "options": [
                    {"value": "neon", "name": "Neon"},
                    {"value": "carbon", "name": "Carbon"}
                 ]},
                {"id": "thought_level", "category": "thought_level", "type": "select",
                 "name": "Thinking", "currentValue": "high", "options": [
                    {"value": "low", "name": "Low"},
                    {"value": "high", "name": "High"},
                    {"value": "xhigh", "name": "Extra"}
                 ]},
                {"id": "mode", "category": "mode", "type": "select", "name": "Mode",
                 "currentValue": "default", "options": [
                    {"value": "default", "name": "Default"},
                    {"value": "accept-edits", "name": "Accept Edits"},
                    {"value": "auto", "name": "Auto"},
                    {"value": "plan", "name": "Plan"}
                 ]},
            ])));
            assert_eq!(
                native_updates_for(live, Some("carbon"), Some("xhigh"), None),
                Ok(vec![
                    ("model".to_string(), "carbon".to_string()),
                    ("thought_level".to_string(), "xhigh".to_string())
                ])
            );
            // 已经是这两个值时不再重复调用 set_config。
            assert_eq!(
                native_updates_for(live, Some("neon"), Some("high"), None),
                Ok(Vec::new())
            );
            assert_eq!(
                native_updates_for(live, Some("retired"), None, None),
                Err("选中的 Gemini 模型已不可用，请重新选择")
            );
            assert_eq!(
                native_updates_for(live, None, Some("max"), None),
                Err("思考等级已不可用，请重新选择")
            );
            // 模式只在本轮显式选择时下发；非法值拒绝整轮，而不是静默回退。
            assert_eq!(
                native_updates_for(live, None, None, Some("plan")),
                Ok(vec![("mode".to_string(), "plan".to_string())])
            );
            assert_eq!(
                native_updates_for(live, None, None, Some("bogus")),
                Err("选中的模式已不可用，请重新选择")
            );
            assert_eq!(
                native_updates_for(live, None, None, Some("default")),
                Ok(Vec::new())
            );
            // CLI 没返回 thought_level 时按默认发送，不拒绝整轮。
            live.config_options = parse_config_options(Some(&json!([
                {"id": "model", "category": "model", "type": "select", "name": "Model",
                 "currentValue": "neon", "options": [{"value": "neon", "name": "Neon"}]},
            ])));
            assert_eq!(
                native_updates_for(live, Some("neon"), Some("high"), None),
                Ok(Vec::new())
            );
            live.config_options.clear();
            assert_eq!(
                native_updates_for(live, Some("neon"), None, None),
                Err("当前 CLI 未返回模型列表")
            );
            // 连 thought_level 配置项都没有时也只跳过思考等级，模型照常发送。
            assert_eq!(
                native_updates_for(live, None, Some("high"), None),
                Ok(Vec::new())
            );
        });
    }

    #[test]
    fn native_permissions_use_structured_kind_not_display_text() {
        use super::{native_tool_permission as classify, NativeToolPermission::*};
        assert_eq!(classify(Some(&json!({"kind":"read"}))), ReadOnly);
        assert_eq!(classify(Some(&json!({"kind":"search"}))), ReadOnly);
        assert_eq!(
            classify(Some(
                &json!({"kind":"other", "title":"Search files", "rawInput":{"query":"read"}})
            )),
            Ask
        );
        assert_eq!(
            classify(Some(&json!({"kind":"edit", "title":"Read file"}))),
            Ask
        );
        assert_eq!(classify(None), Deny);
    }

    #[test]
    fn native_approval_is_single_use_and_cannot_survive_stop_or_reconnect() {
        let state = restored_connection(Vec::new());
        with_inner(&state, |inner| {
            let live = inner.live.get_mut("s1").unwrap();
            let generation = live.generation;
            live.status = "prompting".into();
            let (turn, _) = append_user_prompt(live, "s1", "test".into());
            assert!(super::active_native_request(
                live,
                generation,
                &json!("acp-1")
            ));
            assert!(!super::active_native_request(
                live,
                generation,
                &json!(null)
            ));
            assert!(!super::active_native_request(
                live,
                generation,
                &json!("other")
            ));
            let approval = |nonce| super::NativeApproval {
                nonce,
                request_id: json!(1),
                cancelled: Ok(super::cancelled_outcome()),
                view: Value::Null,
                respondent: Box::new(|_, _| Ok(Value::Null)),
                started: Instant::now(),
            };
            live.status = "awaiting_permission".into();
            live.native_approval = Some(approval(1));
            assert!(take_native_approval(live, generation + 1, |_| true).is_none());
            assert!(take_native_approval(live, generation, |pending| pending.nonce == 2).is_none());
            assert!(take_native_approval(live, generation, |pending| pending.nonce == 1).is_some());
            assert_eq!(live.status, "prompting");
            assert!(take_native_approval(live, generation, |_| true).is_none());
            live.status = "awaiting_permission".into();
            let mut expired = approval(2);
            expired.started -= NATIVE_APPROVAL_TIMEOUT;
            expired.respondent = Box::new(|_, _| panic!("过期审批不能执行已请求的工具操作"));
            live.native_approval = Some(expired);
            let expired = take_native_approval(live, generation, |pending| {
                pending.started.elapsed() >= NATIVE_APPROVAL_TIMEOUT
            })
            .unwrap();
            assert_eq!(expired.cancelled.unwrap(), cancelled_outcome());
            assert_eq!(live.status, "prompting");
            live.native_approval = Some(approval(2));
            let [(request, outcome)] = take_cancelled_pending(live).try_into().unwrap();
            assert_eq!(request, json!(1));
            assert_eq!(outcome.unwrap(), cancelled_outcome());
            assert!(live.native_approval.is_none());
            live.status = "stopping".into();
            assert!(take_native_approval(live, generation, |_| true).is_none());
            assert!(super::expire_stop(live, generation, turn));
            assert!(live.native_approval.is_none());
        });
    }

    #[test]
    fn native_write_approval_releases_the_broker_lock_before_writing_or_replying() {
        use crate::acp::stub_tests::{node_available, stub_script};

        if !node_available() {
            eprintln!("找不到 node，跳过 ACP 子进程测试");
            return;
        }
        let home =
            std::env::temp_dir().join(format!("acp-approval-{:016x}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        std::fs::create_dir(&home).unwrap();
        let state = restored_connection(Vec::new());
        let script = stub_script();
        let agent = AgentChild::spawn(
            Path::new("node"),
            &[script.to_str().unwrap(), "acp"],
            &home,
            Arc::new(|_| Reply::Later),
            Arc::new(|_| {}),
        )
        .unwrap();
        let replies = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&replies);
        let inner = Arc::downgrade(&state.inner);
        agent.observe_replies(move |id, result| {
            assert!(
                inner.upgrade().unwrap().try_lock().is_ok(),
                "写回管道时仍持有 ACP 全局锁"
            );
            crate::lock(&recorded)
                .push((id.clone(), result.as_ref().err().map(|e| e.message.clone())));
        });
        let generation = with_inner(&state, |inner| {
            let live = inner.live.get_mut("s1").unwrap();
            live.project = home.clone();
            live.agent = Some(Arc::clone(&agent));
            live.status = "prompting".into();
            live.generation
        });

        for (index, (path, decision, expired, reply_error)) in [
            ("allowed.txt", Some(true), false, None),
            ("rejected.txt", Some(false), false, Some("用户拒绝写入")),
            ("late-click.txt", Some(true), true, Some("写入已取消")),
            ("expired.txt", None, true, Some("写入已取消")),
        ]
        .into_iter()
        .enumerate()
        {
            with_inner(&state, |inner| {
                append_user_prompt(inner.live.get_mut("s1").unwrap(), "s1", "test".into());
            });
            let id = json!(index + 1);
            let request = json!({"sessionId":"acp-1","path":path,"content":"approved"});
            assert!(matches!(
                write_text_file(&state, ("s1", generation), &id, &request),
                Reply::Later
            ));
            expire_native_approval(&state, "s1");
            assert!(crate::lock(&replies).is_empty(), "未到期的审批不能自动清除");
            let request_id = with_inner(&state, |inner| {
                let pending = inner
                    .live
                    .get_mut("s1")
                    .unwrap()
                    .native_approval
                    .as_mut()
                    .unwrap();
                let respondent =
                    std::mem::replace(&mut pending.respondent, Box::new(|_, _| unreachable!()));
                let inner = Arc::downgrade(&state.inner);
                pending.respondent = Box::new(move |project, allow| {
                    assert!(!expired, "过期审批不能执行写入回调");
                    assert!(
                        inner.upgrade().unwrap().try_lock().is_ok(),
                        "执行写入时仍持有 ACP 全局锁"
                    );
                    respondent(project, allow)
                });
                if expired {
                    pending.started -= NATIVE_APPROVAL_TIMEOUT;
                }
                format!("{:032x}", pending.nonce)
            });
            if let Some(allow) = decision {
                let result = answer_native_approval(&state, "s1", &request_id, allow);
                if expired {
                    assert!(result.unwrap_err().contains("审批已超时"));
                } else {
                    assert_eq!(result.unwrap(), json!({"ok":true}));
                }
            } else {
                expire_native_approval(&state, "s1");
            }
            assert!(answer_native_approval(&state, "s1", &request_id, true).is_err());
            with_inner(&state, |inner| {
                let live = &inner.live["s1"];
                let expected = if decision == Some(false) && !expired {
                    "permission_rejected"
                } else {
                    "no_text"
                };
                assert_eq!(super::native_stop_reason(live, "end_turn"), expected);
                assert_eq!(super::native_stop_reason(live, "max_tokens"), "no_text");
                assert_eq!(super::native_stop_reason(live, "cancelled"), "cancelled");
            });
            let actual = std::mem::take(&mut *crate::lock(&replies));
            assert_eq!(actual, [(id, reply_error.map(str::to_owned))]);
            if reply_error.is_none() {
                assert_eq!(
                    std::fs::read_to_string(home.join(path)).unwrap(),
                    "approved"
                );
            } else {
                assert!(!home.join(path).exists());
            }
        }
        let init = agent
            .request("initialize", json!({}), Some(Duration::from_secs(5)))
            .unwrap();
        assert_eq!(init["protocolVersion"], 1);
        agent.close();
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn native_mode_saves_and_clears_only_for_an_idle_bound_session() {
        let home = std::env::temp_dir().join(format!("acp-mode-{:016x}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        let state = restored_connection(Vec::new());
        assert!(save_native_mode(&state, "s1", "auto", None).is_err());
        with_inner(&state, |inner| {
            inner.live.remove("s1");
        });
        assert!(save_native_mode(&state, "unknown", "auto", None).is_err());
        save_native_mode(&state, "s1", "auto", None).unwrap();
        assert_eq!(
            store::load_sessions()[0].config_values[MODE_OVERRIDE],
            "auto"
        );
        save_native_mode(&state, "s1", "", None).unwrap();
        assert!(!store::load_sessions()[0]
            .config_values
            .contains_key(MODE_OVERRIDE));
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn native_full_access_requires_the_confirmed_remote_binding() {
        let home = std::env::temp_dir().join(format!("acp-access-{:016x}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        let state = AcpState::default();
        with_inner(&state, |inner| {
            inner.loaded = true;
            inner.records.push(SessionRecord {
                id: "native-test".into(),
                acp_session_id: Some("original".into()),
                project: home.to_string_lossy().into_owned(),
                ..SessionRecord::default()
            });
        });
        for stale in [None, Some("superseded")] {
            assert!(
                save_native_mode(&state, "native-test", super::FULL_ACCESS_MODE, stale).is_err()
            );
        }
        save_native_mode(
            &state,
            "native-test",
            super::FULL_ACCESS_MODE,
            Some("original"),
        )
        .unwrap();
        let record = store::load_sessions().pop().unwrap();
        assert!(record.full_access);
        assert_eq!(record.acp_session_id.as_deref(), Some("original"));
        assert!(native_resume_binding(&state, "native-test", &record.project, true).unwrap());
        assert_eq!(
            session_launch_args(&record, record.acp_session_id.as_deref(), true),
            (
                true,
                vec![
                    "acp",
                    "--dangerously-skip-permissions",
                    "--process-per-session"
                ]
            ),
        );
        assert_eq!(
            session_launch_args(&record, None, false),
            (false, vec!["acp", "--sandbox"])
        );
        save_native_mode(&state, "native-test", "accept-edits", None).unwrap();
        let downgraded = store::load_sessions().pop().unwrap();
        assert!(!downgraded.full_access);
        assert_eq!(downgraded.acp_session_id, record.acp_session_id);
        assert_eq!(
            session_launch_args(&downgraded, downgraded.acp_session_id.as_deref(), true),
            (false, vec!["acp", "--sandbox", "--process-per-session"]),
        );
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn ready_probe_preserves_the_known_login_state_for_the_same_cli() {
        let home = std::env::temp_dir().join(format!("acp-login-{:016x}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        let state = AcpState::default();
        with_inner(&state, |inner| {
            let path = "test-agy".to_owned();
            inner.config.cli_path = Some(path.clone());
            inner.config.cli_version = Some("1".into());
            inner.signed_in = Some(false);
            let ready = || Probe {
                state: "ready".into(),
                ..Probe::default()
            };
            record_cli_probe(inner, Some((path.clone(), Some("1".into()))), ready()).unwrap();
            assert_eq!(inner.signed_in, Some(false));
            record_cli_probe(inner, Some((path, Some("2".into()))), ready()).unwrap();
            assert_eq!(inner.signed_in, None);
        });
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn saved_login_state_survives_a_new_acp_state() {
        let home =
            std::env::temp_dir().join(format!("acp-login-restore-{:016x}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        let state = AcpState::default();
        with_inner(&state, |inner| {
            inner.loaded = true;
            inner.config.cli_path = Some("test-agy".to_string());
            inner.config.cli_version = Some("1".to_string());
            mark_login_state(inner, true);
        });
        assert!(persist_config(&state), "保存已登录结论");

        let reopened = AcpState::default();
        with_inner(&reopened, |inner| {
            ensure_loaded(inner);
            assert_eq!(inner.signed_in, Some(true));
            assert!(inner.login_verified_at.is_some());
            assert_eq!(inner.config.login_state.as_deref(), Some("signed_in"));
        });

        with_inner(&state, |inner| mark_login_state(inner, false));
        assert!(persist_config(&state), "保存需要登录结论");
        let reopened = AcpState::default();
        with_inner(&reopened, |inner| {
            ensure_loaded(inner);
            assert_eq!(inner.signed_in, Some(false));
            assert!(inner.login_verified_at.is_some());
            assert_eq!(inner.config.login_state.as_deref(), Some("needs_login"));
        });
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn cli_path_change_clears_the_persisted_login_state() {
        let home =
            std::env::temp_dir().join(format!("acp-login-path-{:016x}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        let state = AcpState::default();
        with_inner(&state, |inner| {
            inner.loaded = true;
            inner.config.cli_path = Some("first-agy".to_string());
            inner.config.cli_version = Some("1".to_string());
            mark_login_state(inner, true);
        });
        assert!(persist_config(&state));

        with_inner(&state, |inner| {
            apply_cli_path(inner, Some("second-agy".to_string()), Some("1".to_string())).unwrap();
            assert_eq!(inner.signed_in, None);
            assert_eq!(inner.login_verified_at, None);
            assert!(inner.config.login_state.is_none());
            assert!(inner.config.login_verified_at.is_none());
        });
        let saved = store::load_config();
        assert!(saved.login_state.is_none());
        assert!(saved.login_verified_at.is_none());

        let reopened = AcpState::default();
        with_inner(&reopened, |inner| {
            ensure_loaded(inner);
            assert_eq!(inner.signed_in, None);
            assert_eq!(inner.login_verified_at, None);
        });
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn cli_version_change_clears_the_persisted_login_state() {
        let home =
            std::env::temp_dir().join(format!("acp-login-version-{:016x}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        let state = AcpState::default();
        with_inner(&state, |inner| {
            inner.loaded = true;
            inner.config.cli_path = Some("test-agy".to_string());
            inner.config.cli_version = Some("1".to_string());
            mark_login_state(inner, true);
        });
        assert!(persist_config(&state));

        with_inner(&state, |inner| {
            record_cli_probe(
                inner,
                Some(("test-agy".to_string(), Some("2".to_string()))),
                Probe {
                    state: "ready".into(),
                    ..Probe::default()
                },
            )
            .unwrap();
            assert_eq!(inner.signed_in, None);
            assert_eq!(inner.login_verified_at, None);
            assert!(inner.config.login_state.is_none());
            assert!(inner.config.login_verified_at.is_none());
        });
        let saved = store::load_config();
        assert!(saved.login_state.is_none());
        assert!(saved.login_verified_at.is_none());

        let reopened = AcpState::default();
        with_inner(&reopened, |inner| {
            ensure_loaded(inner);
            assert_eq!(inner.signed_in, None);
            assert_eq!(inner.login_verified_at, None);
        });
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn login_state_stays_in_memory_when_persisting_fails() {
        let home =
            std::env::temp_dir().join(format!("acp-login-write-{:016x}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        let acp_dir = crate::shell::paths::acp_dir(crate::shell::paths::ShellMode::current());
        std::fs::create_dir_all(acp_dir.parent().unwrap()).unwrap();
        std::fs::write(&acp_dir, "blocked").unwrap();

        let state = AcpState::default();
        with_inner(&state, |inner| {
            inner.loaded = true;
            inner.config.cli_path = Some("test-agy".to_string());
            mark_login_state(inner, true);
        });
        assert!(!persist_config(&state), "配置目录被文件占用时写盘必须失败");
        with_inner(&state, |inner| {
            assert_eq!(inner.signed_in, Some(true));
            assert!(inner.login_verified_at.is_some());
            assert_eq!(inner.config.login_state.as_deref(), Some("signed_in"));
        });
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn status_login_fields_serialize_consistently() {
        let state = AcpState::default();
        let view = |inner: &Inner| {
            let (login_state, login_verified_at) = login_view(inner);
            serde_json::to_value(StatusView {
                enabled: false,
                cli_path: None,
                cli_version: None,
                candidate_path: None,
                login_state,
                login_verified_at,
                kernel_version: None,
                kernel_compatible: false,
                kernel_compatibility_code: None,
                kernel_compatibility_reason: None,
                kernel_min_version: crate::acp::kernel_compat::MIN_VERSION,
                kernel_versions: Vec::new(),
                state: "unchecked".to_string(),
                detail: None,
                agent: None,
                sessions: Vec::new(),
                approved_projects: Vec::new(),
                last_failure: None,
                max_live: MAX_LIVE,
            })
            .unwrap()
        };
        with_inner(&state, |inner| {
            mark_login_state(inner, true);
            let at = inner.login_verified_at.unwrap();
            let value = view(inner);
            assert_eq!(value["loginState"], "signed_in");
            assert_eq!(value["loginVerifiedAt"], serde_json::json!(at));

            mark_login_state(inner, false);
            let at = inner.login_verified_at.unwrap();
            let value = view(inner);
            assert_eq!(value["loginState"], "needs_login");
            assert_eq!(value["loginVerifiedAt"], serde_json::json!(at));

            inner.signed_in = None;
            let value = view(inner);
            assert_eq!(value["loginState"], "unknown");
            assert!(
                value["loginVerifiedAt"].is_null(),
                "未知状态不能带上次验证时间"
            );
        });
    }

    #[test]
    fn startup_login_probe_needs_a_valid_cli_and_runs_once() {
        let home =
            std::env::temp_dir().join(format!("acp-startup-login-{:016x}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        std::fs::create_dir_all(&home).unwrap();
        let program = write_stub_cli(&home);
        let config = store::Config {
            cli_path: Some(program.to_string_lossy().into_owned()),
            ..store::Config::default()
        };
        store::save_config(&config).unwrap();
        let state = AcpState::default();
        let started = AtomicBool::new(false);
        let mut calls = 0;

        // 先给空路径：不消费守卫，之后的合法路径仍能探测。
        assert!(!start_startup_login_probe(
            &state,
            &store::Config::default(),
            &started,
            |_, _| {
                calls += 1;
                true
            },
        ));
        assert_eq!(calls, 0, "没有 CLI 路径时既不探测也不消费守卫");

        assert!(start_startup_login_probe(
            &state,
            &config,
            &started,
            |path, generation| {
                calls += 1;
                assert_eq!(path, program);
                apply_login_probe(&state, &path, generation, LoginProbe::SignedIn)
            },
        ));
        assert!(!start_startup_login_probe(
            &state,
            &config,
            &started,
            |_, _| {
                calls += 1;
                true
            },
        ));
        assert_eq!(calls, 1, "同一个守卫只允许探测一次");
        with_inner(&state, |inner| {
            assert_eq!(inner.signed_in, Some(true));
            assert!(inner.login_verified_at.is_some());
            assert_eq!(inner.config.login_state.as_deref(), Some("signed_in"));
        });

        // 线程启动失败要复位守卫，后续还能重试。
        let retry = AtomicBool::new(false);
        assert!(!start_startup_login_probe(
            &state,
            &config,
            &retry,
            |_, _| false
        ));
        assert!(
            start_startup_login_probe(&state, &config, &retry, |_, _| true),
            "spawn 失败后守卫必须复位"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn unknown_login_probe_keeps_the_persisted_result() {
        let home =
            std::env::temp_dir().join(format!("acp-login-unknown-{:016x}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        std::fs::create_dir_all(&home).unwrap();
        let program = write_stub_cli(&home);
        let config = store::Config {
            cli_path: Some(program.to_string_lossy().into_owned()),
            ..store::Config::default()
        };
        store::save_config(&config).unwrap();

        let state = AcpState::default();
        with_inner(&state, |inner| {
            ensure_loaded(inner);
            mark_login_state(inner, true);
        });
        assert!(persist_config(&state));

        assert!(start_startup_login_probe(
            &state,
            &config,
            &AtomicBool::new(false),
            |path, generation| {
                assert!(!apply_login_probe(
                    &state,
                    &path,
                    generation,
                    LoginProbe::Unknown
                ));
                true
            },
        ));
        with_inner(&state, |inner| {
            assert_eq!(inner.signed_in, Some(true), "Unknown 不能覆盖已登录结论");
            assert!(inner.login_verified_at.is_some());
        });
        assert_eq!(
            store::load_config().login_state.as_deref(),
            Some("signed_in"),
            "Unknown 不落盘也不清空旧结论"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn login_probe_after_check_writes_status_and_config() {
        let home =
            std::env::temp_dir().join(format!("acp-login-check-{:016x}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        std::fs::create_dir_all(&home).unwrap();
        let program = write_stub_cli(&home);
        let config = store::Config {
            cli_path: Some(program.to_string_lossy().into_owned()),
            ..store::Config::default()
        };
        store::save_config(&config).unwrap();

        let state = AcpState::default();
        let mut calls = 0;
        assert!(!refresh_login_after_check(
            &state,
            Some(program.clone()),
            None,
            |_| {
                calls += 1;
                LoginProbe::SignedOut
            },
        ));
        assert_eq!(calls, 0, "自动复验 confirmedPath 为 None 时不跑登录探测");
        assert!(!refresh_login_after_check(
            &state,
            None,
            Some("confirmed"),
            |_| {
                calls += 1;
                LoginProbe::SignedOut
            }
        ));
        assert_eq!(calls, 0, "握手未 ready 时不跑登录探测");

        assert!(refresh_login_after_check(
            &state,
            Some(program.clone()),
            Some("confirmed"),
            |_| LoginProbe::SignedOut,
        ));
        with_inner(&state, |inner| {
            let (login_state, at) = login_view(inner);
            assert_eq!(login_state, "needs_login");
            assert!(at.is_some());
        });
        let saved = store::load_config();
        assert_eq!(saved.login_state.as_deref(), Some("needs_login"));
        assert!(saved.login_verified_at.is_some());

        assert!(refresh_login_after_check(
            &state,
            Some(program.clone()),
            Some("confirmed"),
            |_| LoginProbe::SignedIn,
        ));
        with_inner(&state, |inner| {
            let (login_state, at) = login_view(inner);
            assert_eq!(login_state, "signed_in");
            assert!(at.is_some());
            inner.login_verified_at = Some(4242);
        });
        assert!(!refresh_login_after_handshake(&state, &program, |_| {
            LoginProbe::Unknown
        }));
        with_inner(&state, |inner| {
            assert_eq!(inner.signed_in, Some(true), "Unknown 保留旧登录结论");
            assert_eq!(inner.login_verified_at, Some(4242), "Unknown 保留旧时间");
        });

        assert!(
            !refresh_login_after_handshake(&state, Path::new("/different/agy"), |_| {
                LoginProbe::SignedOut
            }),
            "CLI 路径已变化时丢弃迟到的探测结果"
        );
        with_inner(&state, |inner| assert_eq!(inner.signed_in, Some(true)));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn login_probe_matches_a_trimmed_saved_cli_path() {
        let home =
            std::env::temp_dir().join(format!("acp-login-trim-{:016x}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        std::fs::create_dir_all(&home).unwrap();
        let program = write_stub_cli(&home);
        let config = store::Config {
            cli_path: Some(format!("  {}  ", program.display())),
            ..store::Config::default()
        };
        store::save_config(&config).unwrap();
        let state = AcpState::default();
        let generation = with_inner(&state, |inner| {
            ensure_loaded(inner);
            inner.login_generation
        });

        assert!(
            apply_login_probe(&state, &program, generation, LoginProbe::SignedIn),
            "旧配置里的边缘空白不能挡住探测结果"
        );
        with_inner(&state, |inner| assert_eq!(inner.signed_in, Some(true)));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn stale_login_probe_does_not_overwrite_a_newer_conclusion() {
        let home =
            std::env::temp_dir().join(format!("acp-login-stale-{:016x}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        std::fs::create_dir_all(&home).unwrap();
        let program = write_stub_cli(&home);
        let config = store::Config {
            cli_path: Some(program.to_string_lossy().into_owned()),
            ..store::Config::default()
        };
        store::save_config(&config).unwrap();

        let state = AcpState::default();
        let stale_generation = with_inner(&state, |inner| {
            ensure_loaded(inner);
            inner.login_generation
        });
        with_inner(&state, |inner| {
            mark_login_state(inner, true);
            inner.login_verified_at = Some(4242);
        });

        assert!(
            !apply_login_probe(&state, &program, stale_generation, LoginProbe::SignedOut),
            "代际已变的探测结果必须丢弃"
        );
        with_inner(&state, |inner| {
            assert_eq!(inner.signed_in, Some(true), "迟到探测不能改回未登录");
            assert_eq!(
                inner.login_verified_at,
                Some(4242),
                "迟到探测不能覆盖新时间"
            );
        });
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn fs_reads_stay_inside_the_project() {
        let root = std::env::temp_dir().join(format!("acp-fs-{:016x}", rand::random::<u64>()));
        std::fs::create_dir_all(root.join("inside")).unwrap();
        let inside = root.join("inside/file.txt");
        std::fs::write(&inside, "ok").unwrap();
        let outside =
            std::env::temp_dir().join(format!("acp-out-{:016x}.txt", rand::random::<u64>()));
        std::fs::write(&outside, "no").unwrap();
        assert!(super::project_file(&root, "inside/file.txt").is_ok());
        let slash = format!("/{}", inside.to_string_lossy().replace('\\', "/"));
        assert!(super::project_file(&root, &slash).is_ok());
        assert!(super::project_file(&root, &outside.to_string_lossy()).is_err());
        assert!(super::project_file(&root, "../outside.txt").is_err());
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_file(outside);
    }
    #[test]
    fn fs_writes_stay_inside_the_project() {
        let root = std::env::temp_dir().join(format!("acp-fsw-{:016x}", rand::random::<u64>()));
        std::fs::create_dir_all(root.join("inside")).unwrap();
        std::fs::write(root.join("inside/file.txt"), "old").unwrap();
        assert!(super::project_write_file(&root, "inside/file.txt").is_ok());
        assert!(super::project_write_file(&root, "inside/new.txt").is_ok());
        assert!(super::project_write_file(&root, "../outside.txt").is_err());
        let outside =
            std::env::temp_dir().join(format!("acp-outw-{:016x}.txt", rand::random::<u64>()));
        std::fs::write(&outside, "no").unwrap();
        assert!(super::project_write_file(&root, &outside.to_string_lossy()).is_err());
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_file(outside);
    }

    #[test]
    fn prompt_content_keeps_text_and_images_in_order() {
        let images = vec![NativeImage {
            mime_type: "image/png".into(),
            data: "abc".into(),
        }];
        assert_eq!(
            prompt_content("hi", &images),
            vec![
                json!({"type": "text", "text": "hi"}),
                json!({"type": "image", "data": "abc", "mimeType": "image/png"}),
            ]
        );
        assert_eq!(prompt_content("", &images).len(), 1);
    }
    #[test]
    fn native_tool_results_and_plans_are_plain_text() {
        let result = json!({"content": [{"type": "content", "content": {"type": "text", "text": "hello\r\n"}}]});
        assert_eq!(super::tool_result_text(&result).as_deref(), Some("hello"));
        let plan = json!({"entries": [{"content": "a"}, {"content": "b"}]});
        assert_eq!(super::plan_text(&plan).as_deref(), Some("- a\n> - b"));
    }

    #[test]
    fn native_output_requires_body_and_caps_tool_progress() {
        let state = restored_connection(Vec::new());
        with_inner(&state, |inner| {
            let live = inner.live.get_mut("s1").unwrap();
            live.status = "prompting".into();
            append_user_prompt(live, "s1", "test".into());
            let frame = json!({"sessionId":"acp-1"});
            super::apply_native_output(
                live,
                "s1",
                &frame,
                "tool_call",
                &json!({"title":"Read file"}),
            );
            assert!(live.transcript.last().unwrap().text.contains("Read file"));
            assert_eq!(super::native_stop_reason(live, "end_turn"), "no_text");
            live.native_permission_rejected = true;
            let body = json!({"content":{"type":"text", "text":"reply"}});
            super::apply_native_output(live, "s1", &frame, "agent_message_chunk", &body);
            assert_eq!(super::native_stop_reason(live, "end_turn"), "end_turn");
            let large = json!({"title":"x".repeat(1024 * 1024)});
            super::apply_native_output(live, "s1", &frame, "tool_call", &large);
            assert_eq!(super::native_stop_reason(live, "end_turn"), "error");
            assert!(live.transcript.last().unwrap().text.len() < 1024 * 1024);
        });
    }

    #[test]
    fn prompt_failures_are_classified_for_actionable_messages() {
        let classify = |code: i64, message: &str| {
            super::classify_rpc_failure(&RpcError {
                code,
                message: message.to_string(),
            })
        };
        assert_eq!(classify(-32000, "whatever"), "needs_login");
        assert_eq!(
            classify(-32603, "RESOURCE_EXHAUSTED: rate limit"),
            "rate_limit"
        );
        assert_eq!(classify(-32603, "QUOTA exceeded"), "quota");
        assert_eq!(
            classify(-32603, "RESOURCE_EXHAUSTED: Quota exceeded"),
            "quota"
        );
        assert_eq!(
            classify(-32603, "RESOURCE_EXHAUSTED: rate limit"),
            "rate_limit"
        );
        assert_eq!(classify(0, "connection reset by peer"), "connection_lost");
        assert_eq!(classify(-32603, "ECONNRESET"), "connection_lost");
        assert_eq!(classify(-32603, "request timed out"), "connection_timeout");
        assert_eq!(
            classify(-32603, "content policy refusal"),
            "content_refused"
        );
        assert_eq!(classify(-32603, "boom"), "error");
        assert_eq!(classify(-32603, "请求过于频繁"), "rate_limit");
        assert_eq!(classify(-32603, "连接被重置"), "connection_lost");
        assert_eq!(failure_category("needs_login"), "login");
        assert_eq!(failure_category("connection_timeout"), "connection");
        assert_eq!(failure_category("rate_limit"), "rate_limit");
        assert_eq!(failure_category("quota"), "quota");
        assert_eq!(failure_category("content_refused"), "content_refused");
        assert_eq!(failure_category("no_text"), "other");
        assert_eq!(failure_code_for_stop("rate_limit"), "rate_limit");
        assert_eq!(failure_code_for_stop("max_turn_requests"), "error");
    }

    #[test]
    fn failure_previews_drop_control_secrets_urls_and_bound_length() {
        assert_eq!(sanitize_failure_message("plain failure"), "plain failure");
        let text = sanitize_failure_message(
            "connect https://auth.example/cb?code=secret&state=x Bearer abc123 token=abcdef",
        );
        assert!(!text.contains("code=secret"));
        assert!(!text.contains("state=x"));
        assert!(!text.contains("abc123"));
        assert!(!text.contains("abcdef"));
        assert!(text.contains("<已隐藏>"));
        assert!(!sanitize_failure_message("\u{1b}[31mred\u{7}").contains('\u{1b}'));
        let windows_path = r"C:\Users\tester\projects\very-long-project-name\src\main.rs";
        assert_eq!(sanitize_failure_message(windows_path), windows_path);
        let unix_path = "/home/tester/projects/very-long-project-name/src/main.rs";
        assert_eq!(sanitize_failure_message(unix_path), unix_path);
        assert_eq!(
            sanitize_failure_message("sk-1234567890abcdefghijklmnopqrstuv"),
            "<已隐藏>"
        );
        assert_eq!(
            sanitize_failure_message("1//0gAbCdEf0123456789AbCdEf0123456789"),
            "<已隐藏>"
        );
        assert_eq!(
            sanitize_failure_message("AbCdEf0123456789AbCdEf0123456789"),
            "<已隐藏>"
        );
        let long = sanitize_failure_message(&"ax ".repeat(200));
        assert_eq!(long.chars().count(), 301);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn native_refusal_stays_distinct_and_failure_frames_record_the_classification() {
        let state = restored_connection(Vec::new());
        with_inner(&state, |inner| {
            {
                let live = inner.live.get_mut("s1").unwrap();
                live.status = "prompting".into();
                append_user_prompt(live, "s1", "test".into());
                live.native_output = Some(NativeOutput::default());
                live.error = Some("模型拒绝了本轮请求".into());
                assert_eq!(native_stop_reason(live, "refusal"), "content_refused");
                push_native_failure(live, "content_refused", "model refused");
                let frame = live.native_output.as_ref().unwrap().frames.last().unwrap();
                assert!(frame.contains("\"type\":\"failure\""));
                assert!(frame.contains("\"code\":\"content_refused\""));
                assert!(frame.contains("\"message\":\"model refused\""));
            }
            record_last_failure(inner, "content_refused", "native-s1");
            let failure = inner.config.last_failure.as_ref().unwrap();
            assert_eq!(failure.kind, "content_refused");
            assert_eq!(failure.binding.as_deref(), Some("native-s1"));
            assert!(failure.at > 0);
            assert!(!clear_failure_for_other_session(inner, "native-s1"));
            assert!(clear_failure_for_other_session(inner, "native-s2"));
            assert!(inner.config.last_failure.is_none());
        });
    }

    #[test]
    fn last_failure_is_cleared_by_success_and_other_sessions() {
        let state = restored_connection(Vec::new());
        with_inner(&state, |inner| {
            record_last_failure(inner, "connection_lost", "native-s1");
            assert!(clear_last_failure(inner), "成功轮次清空最近失败");
            assert!(inner.config.last_failure.is_none());
            record_last_failure(inner, "quota", "native-s1");
            assert!(
                !clear_failure_for_other_session(inner, "native-s1"),
                "同一会话的后续检查不能清掉刚发生的失败"
            );
            assert_eq!(inner.config.last_failure.as_ref().unwrap().kind, "quota");
            assert!(
                clear_failure_for_other_session(inner, "native-s2"),
                "切到其他会话时清掉旧提示"
            );
            assert!(inner.config.last_failure.is_none());
        });
    }

    #[test]
    fn cold_start_failure_helpers_load_persisted_state_before_clearing() {
        let home =
            std::env::temp_dir().join(format!("acp-cold-failure-{:016x}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        std::fs::create_dir_all(&home).unwrap();
        let persisted = || store::Config {
            last_failure: Some(store::FailureRecord {
                kind: "quota".to_string(),
                at: now(),
                binding: Some("native-a".to_string()),
            }),
            ..store::Config::default()
        };
        store::save_config(&persisted()).unwrap();
        let state = AcpState::default();
        with_inner(&state, |inner| {
            assert!(!inner.loaded, "冷启动时还没有读过磁盘配置");
            assert!(clear_failure_for_other_session_loaded(inner, "native-b"));
            assert!(inner.loaded);
            assert!(inner.config.last_failure.is_none());
        });

        store::save_config(&persisted()).unwrap();
        let state = AcpState::default();
        with_inner(&state, |inner| {
            assert!(clear_failure_loaded(inner));
            assert!(inner.config.last_failure.is_none());
        });

        store::save_config(&persisted()).unwrap();
        let state = AcpState::default();
        with_inner(&state, |inner| {
            record_turn_failure_loaded(inner, "connection_timeout", "native-b");
            let failure = inner.config.last_failure.as_ref().unwrap();
            assert_eq!(failure.kind, "connection");
            assert_eq!(failure.binding.as_deref(), Some("native-b"));
        });
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn native_structured_output_preserves_reasoning_and_passive_tool_order() {
        let state = restored_connection(Vec::new());
        with_inner(&state, |inner| {
            let live = inner.live.get_mut("s1").unwrap();
            live.status = "prompting".into();
            append_user_prompt(live, "s1", "test".into());
            live.native_output = Some(super::NativeOutput::default());
            let frame = json!({"sessionId":"acp-1"});
            for (kind, data) in [
                (
                    "agent_thought_chunk",
                    json!({"content":{"type":"text","text":"think"}}),
                ),
                (
                    "tool_call",
                    json!({"toolCallId":"call","title":"Read a.txt","rawInput":{"secret":"do not record"}}),
                ),
                (
                    "tool_call_update",
                    json!({"toolCallId":"call","status":"completed",
                    "content":[{"type":"content","content":{"type":"text","text":"正文".repeat(3000)}}]}),
                ),
            ] {
                super::apply_native_output(live, "s1", &frame, kind, &data);
            }
            super::apply_native_output(
                live,
                "s1",
                &json!({"sessionId":"wrong"}),
                "agent_message_chunk",
                &json!({"content":{"type":"text","text":"ignore"}}),
            );
            let output = live.native_output.as_ref().unwrap();
            let events: Vec<Value> = output
                .frames
                .iter()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(events[0], json!({"v":2,"type":"reasoning","text":"think"}));
            assert_eq!(
                events[1]["tool"],
                json!({"phase":"start","callId":"call","title":"Read a.txt"})
            );
            assert_eq!(events[2]["tool"]["status"], "completed");
            assert_eq!(events[2]["tool"]["result"]["truncated"], true);
            assert_eq!(events.len(), 3);
            assert!(output.bytes < 64 * 1024);
            assert_eq!(super::native_stop_reason(live, "end_turn"), "end_turn");
            assert_eq!(live.transcript.last().unwrap().role, "user");
        });
    }

    #[test]
    fn native_usage_keeps_latest_valid_occupancy_and_maps_only_reported_counts() {
        let home = std::env::temp_dir().join(format!("acp-usage-{:016x}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        std::fs::create_dir(&home).unwrap();
        let state = restored_connection(Vec::new());
        with_inner(&state, |inner| {
            let live = inner.live.get_mut("s1").unwrap();
            live.status = "prompting".into();
            append_user_prompt(live, "s1", "test".into());
            live.native_output = Some(NativeOutput::default());
            for (session, used, size) in [
                ("acp-1", json!(0), json!(1048576)),
                ("acp-1", json!(11638), json!(1048576)),
                ("another", json!(99), json!(100)),
                ("acp-1", json!(3), json!(2)),
                ("acp-1", json!(0), json!(0)),
                ("acp-1", json!("3"), json!(5)),
                ("acp-1", json!(3), json!(9007199254740992_u64)),
            ] {
                apply_native_output(
                    live,
                    "s1",
                    &json!({"sessionId":session}),
                    "usage_update",
                    &json!({"used":used,"size":size}),
                );
            }
            assert_eq!(native_stop_reason(live, "end_turn"), "no_text");
            let output = live.native_output.as_mut().unwrap();
            assert!(
                output.frames.is_empty(),
                "usage is buffered until the ACP result"
            );
            let response = json!({"usage": {"inputTokens":2881,"outputTokens":38,"cachedReadTokens":8719,
                "cachedWriteTokens":0,"cachedContentTokenCount":999,"thoughtTokens":32,"totalTokens":11638}});
            let frame: Value =
                serde_json::from_str(&native_usage_frame(output, &response).unwrap()).unwrap();
            assert_eq!(
                frame,
                json!({"v":2,"type":"usage","used":11638,"usage":{"contextWindow":1048576,
                "inputTokens":2881,"outputTokens":38,"cacheReadTokens":8719,"cacheWriteTokens":0,"reasoningTokens":32}})
            );
            let frame: Value = serde_json::from_str(
                &native_usage_frame(
                    output,
                    &json!({"usage":{"inputTokens":10,"outputTokens":1}}),
                )
                .unwrap(),
            )
            .unwrap();
            assert_eq!(
                frame["usage"],
                json!({"contextWindow":1048576,"inputTokens":10,"outputTokens":1})
            );
            output.bytes = NATIVE_OUTPUT_BYTES;
            assert!(native_usage_frame(output, &response).is_none());
        });
        std::fs::remove_dir_all(home).unwrap();
    }

    fn restored_connection(transcript: Vec<Entry>) -> AcpState {
        let state = AcpState::default();
        with_inner(&state, |inner| {
            inner.loaded = true;
            inner.config.enabled = true;
            // 只走 prepare_open 的校验和状态分配，不启动任何子进程。
            inner.config.cli_path = Some(
                std::env::current_exe()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
            );
            inner.records.push(SessionRecord {
                id: "s1".into(),
                acp_session_id: Some("acp-1".into()),
                project: std::env::temp_dir().to_string_lossy().into_owned(),
                transcript,
                ..SessionRecord::default()
            });
        });
        assert!(matches!(
            prepare_open(&state, None, Some("s1".into()), None).unwrap(),
            OpenOutcome::Started(_)
        ));
        state
    }

    #[test]
    fn resumed_transcript_keeps_legacy_and_new_turns_separate() {
        let legacy = vec![
            Entry {
                id: "s1-user-1".into(),
                role: "user".into(),
                text: "旧问题".into(),
                ..Entry::default()
            },
            Entry {
                id: "s1-agent-1".into(),
                role: "agent".into(),
                text: "旧回答".into(),
                ..Entry::default()
            },
        ];
        let state = restored_connection(legacy);
        let saved = with_inner(&state, |inner| {
            let live = inner.live.get_mut("s1").unwrap();
            append_user_prompt(live, "s1", "第二问".into());
            append_agent_chunk(live, "s1", "第二答".into());
            // 模拟落盘再读取：从已保存的记录重建连接，不沿用当前连接中的轮次。
            sync_record(inner, "s1");
            inner.records[0].transcript.clone()
        });
        let state = restored_connection(saved);
        with_inner(&state, |inner| {
            let live = inner.live.get_mut("s1").unwrap();
            assert!(live.turn.is_none());
            append_user_prompt(live, "s1", "第三问".into());
            let first_chunk = append_agent_chunk(live, "s1", "第三".into()).unwrap();
            let second_chunk = append_agent_chunk(live, "s1", "答".into()).unwrap();
            assert_eq!(first_chunk.id, second_chunk.id);
            let texts: Vec<_> = live
                .transcript
                .iter()
                .map(|entry| entry.text.as_str())
                .collect();
            assert_eq!(
                texts,
                ["旧问题", "旧回答", "第二问", "第二答", "第三问", "第三答"]
            );
            let ids: std::collections::HashSet<_> =
                live.transcript.iter().map(|entry| &entry.id).collect();
            assert_eq!(ids.len(), live.transcript.len());
        });
    }

    #[test]
    fn stop_timeout_only_interrupts_its_exact_active_turn() {
        let state = restored_connection(Vec::new());
        with_inner(&state, |inner| {
            let live = inner.live.get_mut("s1").unwrap();
            let generation = live.generation;
            let (previous, _) = append_user_prompt(live, "s1", "第一问".into());
            let (current, _) = append_user_prompt(live, "s1", "第二问".into());
            live.status = "stopping".into();
            assert!(!expire_stop(live, generation, previous));
            assert!(!expire_stop(live, generation + 1, current));
            assert_eq!(live.status, "stopping");
            assert!(live.error.is_none());

            // 已返回终态的同一轮也不能被超时回收。
            live.status = "idle".into();
            assert!(!expire_stop(live, generation, current));

            live.status = "stopping".into();
            assert!(expire_stop(live, generation, current));
            assert_eq!(live.status, "interrupted");
            assert!(live.turn.is_none(), "迟到的原 prompt 结果不得覆盖超时状态");
            assert!(live.read_only);
            assert!(!expire_stop(live, generation, current));
        });
    }

    #[test]
    fn config_options_handle_flat_and_grouped_lists() {
        let raw = json!([
            {
                "id": "model",
                "name": "模型",
                "type": "select",
                "currentValue": "gemini-2",
                "options": [
                    { "value": "gemini-2", "name": "Gemini 2" },
                    { "value": "gemini-2-flash", "name": "Gemini 2 Flash" }
                ]
            },
            {
                "id": "thought",
                "name": "思考强度",
                "type": "select",
                "currentValue": "high",
                "options": [
                    {
                        "group": "levels",
                        "name": "级别",
                        "options": [{ "value": "high", "name": "高" }]
                    }
                ]
            }
        ]);
        let options = parse_config_options(Some(&raw));
        assert_eq!(options.len(), 2);
        assert_eq!(options[0].values.len(), 2);
        assert_eq!(
            options[1].values,
            vec![("high".to_string(), "高".to_string())]
        );
    }

    #[test]
    fn config_options_tolerate_missing_fields() {
        assert!(parse_config_options(None).is_empty());
        assert!(parse_config_options(Some(&json!({ "not": "array" }))).is_empty());
        let options = parse_config_options(Some(&json!([{ "id": "mode" }])));
        assert_eq!(options.len(), 1);
        assert_eq!(options[0].name, "mode");
    }

    #[test]
    fn replay_keeps_two_identical_questions() {
        let mut transcript = Vec::new();
        append_chunk(&mut transcript, "user", "同样的问题");
        append_chunk(&mut transcript, "agent", "回答");
        append_chunk(&mut transcript, "user", "同样的问题");
        assert_eq!(transcript.len(), 3);
        assert_eq!(transcript[0].text, "同样的问题");
        assert_eq!(transcript[2].text, "同样的问题");
    }

    #[test]
    fn replay_chunks_are_grouped_by_role() {
        let mut transcript = Vec::new();
        append_chunk(&mut transcript, "agent", "前半");
        append_chunk(&mut transcript, "agent", "后半");
        assert_eq!(transcript.len(), 1);
        assert_eq!(transcript[0].text, "前半后半");
    }

    #[test]
    fn tool_calls_are_upserted_by_id() {
        let mut transcript = Vec::new();
        upsert_tool(
            &mut transcript,
            &json!({ "toolCallId": "t1", "title": "读取文件", "status": "in_progress" }),
        );
        upsert_tool(
            &mut transcript,
            &json!({ "toolCallId": "t1", "status": "completed" }),
        );
        assert_eq!(transcript.len(), 1);
        let tool = transcript[0].tool.as_ref().expect("tool");
        assert_eq!(tool.status, "completed");
        assert_eq!(transcript[0].text, "读取文件");
    }

    #[test]
    fn titles_are_derived_from_the_first_line() {
        assert_eq!(title_from("  第一行\n第二行", "/tmp/demo"), "第一行");
        assert_eq!(title_from("   ", "/tmp/demo"), "demo");
        assert_eq!(project_name("/tmp/demo/"), "demo");
    }

    #[test]
    fn tool_preview_is_bounded() {
        let long = "x".repeat(2000);
        let detail = describe_tool_input(Some(&json!({ "command": long }))).expect("detail");
        assert_eq!(detail.chars().count(), 400);
    }

    #[test]
    fn rescan_requires_confirmation_before_using_a_discovered_cli() {
        let home = std::env::temp_dir().join(format!("acp-rescan-{}", rand::random::<u64>()));
        std::fs::create_dir(&home).unwrap();
        let _guard = crate::tests::scoped_xlink_home(&home);
        let state = AcpState::default();
        let no_scan = || panic!("确认已失效或路径有效时不应搜索");
        // 启用开关已随独立会话面板移除：默认未启用也必须能扫描。
        assert!(!with_inner(&state, |inner| inner.config.enabled));
        let path = home.join("agy-test");
        std::fs::write(&path, "invalid binary").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let raw = path.to_str().unwrap();
        assert!(
            check_cli(&state, None, || Some(path.clone()))
                .unwrap()
                .is_none(),
            "候选待确认时不能返回 ready 路径"
        );
        with_inner(&state, |inner| {
            assert_eq!(probe_state(inner).0, "detected");
            assert!(inner.accepts_check(Some(raw)));
            assert!(inner.config.cli_path.is_none());
        });
        assert!(store::load_config().cli_path.is_none());
        assert!(
            check_cli(&state, Some("other"), no_scan).unwrap().is_none(),
            "未确认的路径不执行检测"
        );
        // 确认前文件消失：重扫并报告缺失，不记住失效路径。
        let moved = home.join("moved");
        std::fs::rename(&path, &moved).unwrap();
        assert!(
            check_cli(&state, Some(raw), || None).unwrap().is_none(),
            "CLI 缺失时不能返回 ready 路径"
        );
        assert_eq!(with_inner(&state, |inner| probe_state(inner).0), "missing");
        assert!(
            check_cli(&state, Some(raw), no_scan).unwrap().is_none(),
            "候选已失效时不重复检测"
        );

        let stale = home.join("removed").to_string_lossy().into_owned();
        with_inner(&state, |inner| inner.config.cli_path = Some(stale.clone()));
        std::fs::rename(moved, &path).unwrap();
        assert!(
            check_cli(&state, None, || Some(path.clone()))
                .unwrap()
                .is_none(),
            "重新发现候选仍待确认，不是 ready"
        );
        with_inner(&state, |inner| {
            assert_eq!(inner.config.cli_path.as_ref(), Some(&stale))
        });
        assert!(
            check_cli(&state, Some(raw), no_scan).unwrap().is_none(),
            "握手不兼容时不能返回 ready 路径"
        );
        assert_eq!(store::load_config().cli_path.as_deref(), Some(raw));
        assert!(
            with_inner(&state, |inner| inner.accepts_check(Some(raw))),
            "已保存路径可由手动重新检测显式指定"
        );
        assert!(
            !with_inner(&state, |inner| inner.accepts_check(Some("other"))),
            "未确认路径仍必须匹配候选"
        );
        assert_eq!(
            with_inner(&state, |inner| probe_state(inner).0),
            "incompatible"
        );
        assert!(
            check_cli(&state, None, no_scan).unwrap().is_none(),
            "握手不兼容时不能返回 ready 路径"
        );
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn check_cli_discards_a_probe_when_the_saved_path_changes_mid_flight() {
        let home =
            std::env::temp_dir().join(format!("acp-check-race-{:016x}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        std::fs::create_dir_all(&home).unwrap();
        let candidate = home.join(if cfg!(windows) { "agy.exe" } else { "agy" });
        std::fs::write(&candidate, b"stub").unwrap();
        let state = AcpState::default();
        with_inner(&state, |inner| {
            inner.loaded = true;
            inner.config.cli_path = Some("old-agy".to_string());
        });

        let result = check_cli(&state, None, || {
            with_inner(&state, |inner| {
                inner.config.cli_path = Some("changed-agy".to_string());
            });
            Some(candidate)
        })
        .unwrap();
        assert!(result.is_none(), "配置在检测期间变化时必须丢弃本轮结果");
        with_inner(&state, |inner| {
            assert_eq!(inner.config.cli_path.as_deref(), Some("changed-agy"));
            assert!(inner.probe.is_none(), "竞态分支不能写入 probe");
        });
        let _ = std::fs::remove_dir_all(&home);
    }

    /// 「重新连接」必须真的重连：失败 / 中断的会话若被原样复用，按钮就是空操作。
    #[test]
    fn broken_sessions_reconnect_instead_of_returning_the_stale_view() {
        let home =
            std::env::temp_dir().join(format!("dsh-xlink-acp-reconnect-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("temp home");
        let _guard = crate::tests::scoped_xlink_home(&home);
        // 一个只会退出的假 CLI：连接必然失败，但足以证明 open 重建了连接。
        let program = home.join("fake-agy");
        std::fs::write(&program, "#!/bin/sh\nexit 0\n").expect("fake cli");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
                .expect("chmod fake cli");
        }
        let state = AcpState::default();
        with_inner(&state, |inner| {
            ensure_loaded(inner);
            inner.config.enabled = true;
            inner.config.cli_path = Some(program.to_string_lossy().to_string());
            inner.records.push(SessionRecord {
                id: "s1".to_string(),
                acp_session_id: Some("acp-1".to_string()),
                project: home.to_string_lossy().to_string(),
                title: "旧会话".to_string(),
                ..SessionRecord::default()
            });
            inner.live.insert(
                "s1".to_string(),
                Live {
                    generation: 0,
                    project: home.clone(),
                    acp_session_id: Some("acp-1".to_string()),
                    full_access: false,
                    agent: None,
                    lease: None,
                    handshake: None,
                    status: "interrupted".to_string(),
                    transcript: Vec::new(),
                    config_options: Vec::new(),
                    config_values: BTreeMap::new(),
                    pending: HashMap::new(),
                    pending_order: Vec::new(),
                    native_approval: None,
                    goal_tool: None,
                    native_has_text: false,
                    native_output: None,
                    native_permission_rejected: false,
                    stop_reason: None,
                    error: Some("CLI 连接已断开".to_string()),
                    read_only: true,
                    replay: None,
                    title: "旧会话".to_string(),
                    updated_at: 1,
                    turn: None,
                    commands: Vec::new(),
                },
            );
        });
        let outcome =
            prepare_open(&state, None, Some("s1".to_string()), None).expect("重新连接应当重建连接");
        match outcome {
            OpenOutcome::Started(opened) => {
                assert_eq!(opened.id, "s1");
                // 代次由全局计数器发放、从 1 起；复用旧会话会沿用 0。
                assert!(
                    opened.generation > 0,
                    "重连必须换新代次，旧连接的事件不再写回"
                );
            }
            OpenOutcome::Running(_) => panic!("失败会话被原样复用，重新连接等于空操作"),
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn forgetting_one_project_keeps_the_others_and_persists() {
        let home =
            std::env::temp_dir().join(format!("acp-forget-project-{:016x}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        let mut inner = Inner {
            loaded: true,
            config: store::Config {
                approved_projects: vec![
                    "/work/alpha".to_string(),
                    "/work/beta".to_string(),
                    "/work/gamma".to_string(),
                ],
                ..store::Config::default()
            },
            ..Inner::default()
        };
        assert!(forget_project(&mut inner, "/work/beta").unwrap());
        assert_eq!(
            inner.config.approved_projects,
            vec!["/work/alpha".to_string(), "/work/gamma".to_string()]
        );
        // 持久化只少了目标项；另外两项原样保留。
        assert_eq!(
            store::load_config().approved_projects,
            vec!["/work/alpha".to_string(), "/work/gamma".to_string()]
        );
        // 不存在的 key 与重复移除都幂等成功，不再写盘、也不动其它授权。
        assert!(!forget_project(&mut inner, "/work/missing").unwrap());
        assert!(!forget_project(&mut inner, "/work/beta").unwrap());
        assert_eq!(
            inner.config.approved_projects,
            vec!["/work/alpha".to_string(), "/work/gamma".to_string()]
        );
        assert_eq!(
            store::load_config().approved_projects,
            vec!["/work/alpha".to_string(), "/work/gamma".to_string()]
        );
        let _ = std::fs::remove_dir_all(&home);
    }
}
