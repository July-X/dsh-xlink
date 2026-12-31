//! MiniMax 工作台的按壳配置与受控子进程。

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::kernel::kernel_adapter::{
    mcode_node_supported, McodeAdapter, McodeLaunchConfig, McodeProcess,
};
use crate::kernel::lifecycle;
use crate::kernel::lifecycle_state::{self, ActivityWait, ExpectedExitReason};
use crate::kernel::start_failure::{self, StartFailure, StartFailureCode};
use crate::shell::{instance, paths, process, settings};

/// MiniMax 页面就绪等待的静默窗口：连续这么久没有日志进度、端口也未监听才判超时。
/// 只要仍有进度（日志增长或端口开始监听），等待就顺延，不因总时长超过固定值而杀掉。
const READY_SILENCE_TIMEOUT: Duration = Duration::from_secs(120);
/// 连续有进度时的总等待上限（15 分钟）与最大延长次数。
const READY_TOTAL_LIMIT: Duration = Duration::from_secs(15 * 60);
const READY_MAX_EXTENSIONS: u32 = 12;
const READY_WAIT_POLL: Duration = Duration::from_millis(300);
const MCODE_FAMILY: &str = instance::KERNEL_FAMILY_MCODE;

fn log_activity(path: &Path) -> Option<u64> {
    std::fs::metadata(path).ok().map(|metadata| metadata.len())
}

/// MiniMax 页面就绪等待的计时器：静默窗口 120 秒，总等待上限 15 分钟 / 最大延长 12 次。
/// 抽成函数让测试可以验证与生产完全相同的上限配置。
fn readiness_wait() -> ActivityWait {
    ActivityWait::with_limits(
        READY_SILENCE_TIMEOUT,
        Some(READY_TOTAL_LIMIT),
        READY_MAX_EXTENSIONS,
        0,
    )
}

fn reconcile_previous_launch(config: &Config) {
    // 事故文件与 `get_status` 读取的是同一个壳数据目录（默认 DSH 族目录）。
    let data_dir = lifecycle::data_dir(instance::KERNEL_FAMILY_DSH);
    let _ = crate::diagnostics::guard::reconcile_previous_launch(
        &data_dir,
        MCODE_FAMILY,
        &config.instance_id,
    );
}

/// 启动尚未就绪的同一实例正被启动循环看管时，`status()` 不得抢先对账：
/// 子进程在记录启动凭据后、下次 `try_wait` 前退出时，账本还没有预期退出
/// 标记，对账会把它误报成运行期意外崩溃并清掉账本。
fn should_defer_status_reconcile(
    active: Option<(&str, bool, bool, bool)>,
    instance_id: &str,
) -> bool {
    active.is_some_and(|(active_id, ready, stopped, exited)| {
        active_id == instance_id && !ready && !stopped && !exited
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Config {
    instance_id: String,
    configured_package_path: Option<PathBuf>,
    configured_node_path: Option<PathBuf>,
    /// 配置的 Node 版本：保存时校验过并存下来，状态轮询直接读它，不必再派生
    /// `node --version`。老配置没有这一项，按缺省处理（读取时兜底探测一次）。
    #[serde(default)]
    configured_node_version: Option<String>,
    port: u16,
    miniapp_port: u16,
}

#[derive(Debug, Clone, Serialize)]
pub struct McodeStatus {
    pub installed: bool,
    pub running: bool,
    pub stop_required: bool,
    pub window_open: bool,
    pub instance_id: Option<String>,
    pub configured_package_path: Option<PathBuf>,
    pub configured_node_path: Option<PathBuf>,
    pub package_path: Option<PathBuf>,
    pub node_path: Option<PathBuf>,
    pub package_version: Option<String>,
    #[serde(rename = "nodeVersion")]
    pub node_version: Option<String>,
    pub data_dir: Option<PathBuf>,
    pub port: Option<u16>,
    pub miniapp_port: Option<u16>,
    pub error: Option<String>,
    /// 旧运行记录里的 PID（无法证明它的后代已退出）。
    pub stale_pid: Option<u32>,
    /// 绑定实例、端口和两份记录的确认快照。
    pub recovery_snapshot: Option<String>,
    pub skills_state: Option<String>,
    pub skills_error: Option<String>,
    pub memory_state: Option<String>,
    pub memory_error: Option<String>,
    pub ponytail_enabled: Option<bool>,
    pub ponytail_error: Option<String>,
    /// 已安装的 MiniMax 版本带不带自带的 ChatGPT（Codex）登录。
    ///
    /// 这条能力**在 MiniMax 里默认开着**（0.1.7 起 beta.codexOAuth 默认可见），
    /// 壳不写配置、也不替用户登录；面板只如实说"已内置 / 需升级"，登录入口在
    /// MiniMax 工作台的模型设置里。
    pub openai_oauth_supported: bool,
    /// MiniMax 实例里的「官网对话引用」插件是否接入（壳里的授权意图）。
    pub official_chat_enabled: Option<bool>,
    pub official_chat_error: Option<String>,
    /// 记录与插件不一致，但读取成功，用户可以重新拨动开关恢复。
    pub official_chat_recoverable: bool,
    /// 当前 MiniMax 版本能不能用本地插件 MCP（0.1.7 起）。
    pub official_chat_supported: bool,
    pub memory_profile: String,
}

struct Running {
    process: McodeProcess,
    config: Config,
    ready: bool,
    stopped: bool,
    exited: bool,
    skills_state: String,
    skills_error: Option<String>,
    memory_state: String,
    memory_error: Option<String>,
    memory_bridge: Option<crate::plugins::builtin::mcode_memory::McodeMemoryBridge>,
    skill_token: Option<crate::skills::mcode::StartToken>,
}

fn owns_ports(active: &Running) -> bool {
    match (
        lifecycle::port_listen_pid(active.config.port),
        lifecycle::port_listen_pid(active.config.miniapp_port),
    ) {
        (Some(first), Some(second)) if first == second => active.process.owns_pid(first),
        _ => false,
    }
}

fn running() -> &'static Mutex<Option<Running>> {
    static RUNNING: OnceLock<Mutex<Option<Running>>> = OnceLock::new();
    RUNNING.get_or_init(|| Mutex::new(None))
}

static START_GENERATION: AtomicU64 = AtomicU64::new(0);

struct PendingBuiltinBridge(Option<String>);

impl Drop for PendingBuiltinBridge {
    fn drop(&mut self) {
        if let Some(scope) = self.0.take() {
            crate::plugins::builtin::bridge::shutdown(&scope);
        }
    }
}

// The running lock serializes the final generation check and publication of a
// child with stop(), without holding it during dependency checks or readiness.
fn with_current_start<T>(
    generation: u64,
    f: impl FnOnce(&mut Option<Running>) -> T,
) -> Result<T, String> {
    let mut active = crate::lock(running());
    if START_GENERATION.load(Ordering::SeqCst) != generation {
        return Err("MiniMax 启动已取消".into());
    }
    Ok(f(&mut active))
}

fn start_lock() -> &'static Mutex<()> {
    static START: OnceLock<Mutex<()>> = OnceLock::new();
    START.get_or_init(|| Mutex::new(()))
}

fn finish_skill_reservation(
    config: &Config,
    token: &crate::skills::mcode::StartToken,
    evidence: crate::skills::mcode::StopEvidence,
) -> Result<(), String> {
    let home = paths::instance_dsh_home(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
    let lease = crate::skills::mcode::acquire_lease(&home).map_err(|error| error.to_string())?;
    crate::skills::mcode::finish_start(&lease, token, evidence).map_err(|error| error.to_string())
}

fn stop_memory_bridge(active: &mut Running) -> Result<(), String> {
    if let Some(bridge) = active.memory_bridge.as_mut() {
        bridge
            .stop()
            .map_err(|error| format!("无法确认 MiniMax 记忆桥已停止：{error}"))?;
    }
    drop(active.memory_bridge.take());
    Ok(())
}

fn stop_owned_process(active: &mut Running, acknowledge_forced: bool) -> Result<(), String> {
    match active.process.stop(acknowledge_forced) {
        Ok(()) => {
            active.stopped = true;
            stop_memory_bridge(active)
        }
        Err(error) => {
            if active.process.owned_tree_empty().unwrap_or(false) {
                if let Err(bridge_error) = stop_memory_bridge(active) {
                    return Err(format!("{error}；{bridge_error}"));
                }
            }
            Err(error)
        }
    }
}

fn config_path() -> PathBuf {
    paths::shell_dir(settings::current_mode()).join("mcode.json")
}

#[derive(Deserialize, Serialize)]
struct PonytailPreference {
    version: u32,
    enabled: bool,
}

fn ponytail_path(config: &Config) -> PathBuf {
    paths::instance_dir(instance::KERNEL_FAMILY_MCODE, &config.instance_id)
        .join("runtime/xlink-ponytail.json")
}

fn ponytail_owner_present(home: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(home.join(".xlink-ponytail-owner.json")) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("无法检查 Ponytail 归属：{error}")),
    }
}

fn ponytail_preference(config: &Config) -> Result<Option<bool>, String> {
    match process::read_state_file(&ponytail_path(config)) {
        process::StateRead::Missing => Ok(None),
        process::StateRead::Loaded(value) => {
            let value: PonytailPreference = value;
            if value.version != 1 {
                return Err("MiniMax Ponytail 设置版本不受支持".into());
            }
            Ok(Some(value.enabled))
        }
        process::StateRead::Corrupt { reason } => {
            Err(format!("MiniMax Ponytail 设置损坏：{reason}"))
        }
    }
}

fn save_ponytail_preference(config: &Config, enabled: bool) -> Result<(), String> {
    let path = ponytail_path(config);
    std::fs::create_dir_all(path.parent().ok_or("MiniMax 插件设置目录无效")?)
        .map_err(|error| error.to_string())?;
    let value = serde_json::to_vec(&PonytailPreference {
        version: 1,
        enabled,
    })
    .map_err(|error| error.to_string())?;
    crate::shell::atomic_write::atomic_write_private(&path, &value)
        .map_err(|error| format!("无法保存 MiniMax Ponytail 设置：{error}"))
}

/// 官网对话引用的授权意图（落在实例的 `runtime/` 下）。
fn official_chat_preference(config: &Config) -> Result<Option<bool>, String> {
    let instance_dir = paths::instance_dir(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
    crate::plugins::builtin::mcode_official_chat::read_preference(&instance_dir)
}

fn load_config() -> Result<Option<Config>, String> {
    match process::read_state_file(&config_path()) {
        process::StateRead::Loaded(config) => {
            let config: Config = config;
            paths::validate_id_component(&config.instance_id).map_err(str::to_owned)?;
            if config.port == 0 || config.miniapp_port == 0 || config.port == config.miniapp_port {
                return Err("MiniMax 设置中的端口无效".into());
            }
            Ok(Some(config))
        }
        process::StateRead::Missing => Ok(None),
        process::StateRead::Corrupt { reason } => Err(format!(
            "MiniMax 设置损坏：{reason}。请查看日志并恢复设置文件"
        )),
    }
}

/// Read the current shell's configured and registered MiniMax identity without
/// creating an instance or inspecting the running process.
pub(crate) fn configured_instance_id() -> Result<Option<String>, String> {
    let Some(config) = load_config()? else {
        return Ok(None);
    };
    let _guard = crate::lock(instance::lifecycle_mutex());
    let registry = instance::load_registry().map_err(|error| error.to_string())?;
    let record = registry
        .get(&config.instance_id)
        .ok_or("MiniMax 实例未登记，请检查工作台设置")?;
    let disk = instance::load_record_from_disk(instance::KERNEL_FAMILY_MCODE, &config.instance_id)
        .ok_or("MiniMax 实例记录缺失或损坏，请检查工作台设置")?;
    if record.id != config.instance_id
        || record.kernel_family != instance::KERNEL_FAMILY_MCODE
        || record.port != config.port
        || disk.id != config.instance_id
        || disk.kernel_family != instance::KERNEL_FAMILY_MCODE
        || disk.port != config.port
    {
        return Err("MiniMax 实例记录与设置不一致，请检查工作台设置".into());
    }
    Ok(Some(config.instance_id))
}

fn save_config(config: &Config) -> Result<(), String> {
    let path = config_path();
    std::fs::create_dir_all(path.parent().ok_or("MiniMax 设置目录无效")?)
        .map_err(|error| format!("创建 MiniMax 设置目录失败：{error}"))?;
    let value = serde_json::to_string_pretty(config).map_err(|error| error.to_string())?;
    process::atomic_write(&path, format!("{value}\n").as_bytes())
        .map_err(|error| format!("保存 MiniMax 设置失败：{error}"))
}

/// 端口是否空着。判据与全仓一致：`lifecycle::port_open`（有没有人在监听）。
///
/// 与 DSH 内核自己的启动判据同一条（`lifecycle.rs` 的启动路径也问 `port_open`）：
/// 两套判据分家时，同一个端口在两个内核族里会分别算出「空」与「不空」。
///
/// 不用 bind 判：bind 问的是「我能不能绑上去」，而且会在轮询路径上短暂占住
/// 端口——那本身就是副作用。
fn port_available(port: u16) -> bool {
    port != 0 && !crate::kernel::lifecycle::port_open(port)
}

/// 用户可见的错误里不混 Rust 的 Debug 形态（`Err("...")`）。
fn describe_outcome(result: &Result<(), String>) -> String {
    match result {
        Ok(()) => "已完成".to_string(),
        Err(reason) => reason.clone(),
    }
}

/// MiniMax 实例首次创建时的默认端口（面板可改）。端口被占用时启动会报错并
/// 提示改端口，不再静默换一个随机口。
const DEFAULT_MCODE_PORT: u16 = 2233;
const DEFAULT_MCODE_MINIAPP_PORT: u16 = 3344;

/// 测试专用：拿一个空闲回环端口（多用例并行时避免共用固定端口）。
#[cfg(test)]
fn allocate_port() -> Result<u16, String> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
        .map_err(|error| format!("分配本机端口失败：{error}"))?;
    listener
        .local_addr()
        .map(|address| address.port())
        .map_err(|error| error.to_string())
}

fn new_config() -> Result<Config, String> {
    Ok(Config {
        instance_id: format!(
            "mcode-{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(rand::random::<u128>().to_be_bytes())
        ),
        configured_package_path: None,
        configured_node_path: None,
        configured_node_version: None,
        port: DEFAULT_MCODE_PORT,
        miniapp_port: DEFAULT_MCODE_MINIAPP_PORT,
    })
}

fn ensure_registered(config: &Config, fresh: bool) -> Result<(), String> {
    paths::validate_id_component(&config.instance_id).map_err(str::to_owned)?;
    let _guard = crate::lock(instance::lifecycle_mutex());
    let mut registry = instance::load_registry().map_err(|error| error.to_string())?;
    if let Some(existing) = registry.get(&config.instance_id) {
        if existing.kernel_family != instance::KERNEL_FAMILY_MCODE || existing.port != config.port {
            return Err("MiniMax 实例记录与设置不一致，请查看日志后恢复设置".into());
        }
        return Ok(());
    }
    let mut record = instance::InstanceRecord::new(
        &config.instance_id,
        instance::KERNEL_FAMILY_MCODE,
        config.port,
        process::epoch_millis(),
    );
    record.kernel_version = resolve_package(Some(config))
        .as_deref()
        .and_then(crate::kernel::mcode_install::package_version);
    if fresh {
        crate::skills::mcode::enroll_fresh(&config.instance_id)
            .map_err(|error| error.to_string())?;
    }
    instance::ensure_instance_dirs(&record).map_err(|error| error.to_string())?;
    instance::save_record_to_disk(&record)?;
    registry.add(record).map_err(str::to_owned)?;
    instance::save_registry(&registry).map_err(|error| error.to_string())
}

fn stale_pid(config: &Config) -> Result<Option<u32>, String> {
    let path = paths::instance_pid_file(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
    if read_recovery_file(&path)?.is_none() {
        return Ok(None);
    }
    let record = instance::read_pid(instance::KERNEL_FAMILY_MCODE, &config.instance_id)
        .ok_or_else(|| {
            format!(
                "MiniMax 进程记录损坏，已保留：{}。请检查记录并查看日志",
                path.display()
            )
        })?;
    // The shell no longer holds the Job/Child here. Even a definitely absent
    // launcher PID cannot prove that all descendants have exited.
    Ok(Some(record.pid))
}

/// 删掉进程树证据文件（运行记录已清理、或树已确认退出时调用）。
fn remove_process_tree_evidence(instance_id: &str) {
    let path = paths::instance_process_tree_file(instance::KERNEL_FAMILY_MCODE, instance_id);
    let _ = std::fs::remove_file(path);
}

fn read_recovery_file(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!(
            "无法检查 MiniMax 运行记录 {}：{error}",
            path.display()
        )),
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
            std::fs::read(path)
                .map(Some)
                .map_err(|error| format!("无法读取 MiniMax 运行记录 {}：{error}", path.display()))
        }
        Ok(_) => Err(format!(
            "MiniMax 运行记录不是普通文件，请检查：{}",
            path.display()
        )),
    }
}

fn recovery_snapshot(config: &Config) -> Result<Option<String>, String> {
    let pid = paths::instance_pid_file(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
    let home = paths::instance_dsh_home(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
    let marker = crate::skills::mcode::running_path(&home);
    let pid = read_recovery_file(&pid)?;
    let marker = read_recovery_file(&marker)?;
    if pid.is_none() && marker.is_none() {
        return Ok(None);
    }
    let value = serde_json::to_vec(&(
        &config.instance_id,
        config.port,
        config.miniapp_port,
        pid,
        marker,
    ))
    .map_err(|error| error.to_string())?;
    Ok(Some(crate::shell::digest::hex(Sha256::digest(value))))
}

fn offline_mutation_lease(
    config: &Config,
) -> Result<Option<crate::skills::mcode::InstanceLease>, String> {
    let home = paths::instance_dsh_home(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
    if !crate::skills::mcode::enrolled(&home) {
        return Ok(None);
    }
    let lease = crate::skills::mcode::acquire_lease(&home).map_err(|error| error.to_string())?;
    crate::skills::mcode::offline_home(&lease).map_err(|error| {
        format!("MiniMax 留有运行占位或旧记录，请先重启电脑并在概览页确认清理：{error}")
    })?;
    Ok(Some(lease))
}

/// 用户确认已重启电脑后，只移除确认时看到的旧记录和运行占位。
pub fn discard_run_record(
    instance_id: &str,
    expected_snapshot: &str,
) -> Result<Option<u32>, String> {
    let _start = start_lock()
        .try_lock()
        .map_err(|_| "MiniMax 正在启动或修改配置，请稍后重试".to_string())?;
    let _install = crate::kernel::mcode_install::install_lock()?;
    let active = crate::lock(running());
    if active.is_some() {
        return Err("MiniMax 工作台正在运行，请先停止".into());
    }
    let config = load_config()?.ok_or("MiniMax 实例不存在，请刷新后重试")?;
    if config.instance_id != instance_id {
        return Err("MiniMax 实例已改变，请刷新后重新确认".into());
    }
    let home = paths::instance_dsh_home(instance::KERNEL_FAMILY_MCODE, instance_id);
    let lease = if crate::skills::mcode::enrolled(&home) {
        Some(crate::skills::mcode::acquire_lease(&home).map_err(|error| error.to_string())?)
    } else {
        None
    };
    if recovery_snapshot(&config)?.as_deref() != Some(expected_snapshot) {
        return Err("MiniMax 运行记录已改变，请刷新后重新确认".into());
    }
    if !port_available(config.port) || !port_available(config.miniapp_port) {
        return Err(format!(
            "MiniMax 端口 {} 或 {} 仍被占用，请核查归属后再重试",
            config.port, config.miniapp_port
        ));
    }
    let path = paths::instance_pid_file(instance::KERNEL_FAMILY_MCODE, instance_id);
    let pid = if let Some(bytes) = read_recovery_file(&path)? {
        let record = instance::read_pid(instance::KERNEL_FAMILY_MCODE, instance_id)
            .ok_or_else(|| format!("MiniMax 进程记录损坏，已保留：{}", path.display()))?;
        let known_format = std::str::from_utf8(&bytes)
            .ok()
            .is_some_and(|text| text.split_whitespace().count() == 3);
        if !known_format
            || record.port != Some(config.port)
            || record.shell != Some(settings::current_mode().as_str())
        {
            return Err(format!(
                "MiniMax 进程记录归属无法确认，已保留：{}",
                path.display()
            ));
        }
        if record.pid == 0 || !lifecycle::process_is_definitely_gone(record.pid) {
            return Err(format!(
                "旧 MiniMax 进程 {} 仍在或无法确认，请先检查",
                record.pid
            ));
        }
        Some(record.pid)
    } else {
        None
    };
    // shortcut: 无法验证用户是否真的重启，支持跨平台启动标识时升级为自动核验。
    if let Some(lease) = &lease {
        crate::skills::mcode::discard_stale_running(lease).map_err(|error| error.to_string())?;
    }
    if pid.is_some() {
        std::fs::remove_file(&path)
            .map_err(|error| format!("清理 MiniMax 运行记录失败 {}：{error}", path.display()))?;
    }
    remove_process_tree_evidence(&config.instance_id);
    crate::shell::shell_events::record(
        "mcode-lifecycle",
        "用户确认重启后清理 MiniMax 旧运行记录与占位",
    );
    Ok(pid)
}

/// 自动打扫上一次壳留下的 MiniMax 运行记录。
///
/// 只在有**正面证据**证明旧进程树已全部退出时才动手：
/// - PID 记录属于当前实例 / 端口 / 壳模式，且记录的启动器 PID 确认已不在；
/// - Unix：落盘的进程树证据存在、归属对得上、名册里的每个身份都已不在；
///   名册机制上线前写的旧记录没有证据文件，退回到「启动器所在进程组已空」；
/// - 两个端口都没人监听。
///
/// 任一项不成立就原样保留（概览继续报「需停止」，把判断权留给用户）。
///
/// Windows 没有证据文件是有意的：Job 以 `KILL_ON_JOB_CLOSE` 随壳关闭整棵树，
/// 所以「PID 不在 + 端口空」即可判定；Unix 的脱离进程组后代没有这层保证，
/// 才需要落盘证据——旧记录没有名册可核对，只能按进程组兜底。
fn try_recover_stale_run_record() -> Result<Option<String>, String> {
    let Ok(_start) = start_lock().try_lock() else {
        return Ok(None);
    };
    if crate::lock(running()).is_some() {
        return Ok(None);
    }
    let Some(config) = load_config()? else {
        return Ok(None);
    };
    let home = paths::instance_dsh_home(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
    let pid_path = paths::instance_pid_file(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
    let marker_path = crate::skills::mcode::running_path(&home);
    let pid_file = read_recovery_file(&pid_path)?;
    let has_marker = read_recovery_file(&marker_path)?.is_some();
    if pid_file.is_none() && !has_marker {
        return Ok(None);
    }
    // 记录必须属于当下这个实例 / 端口 / 壳模式。旧格式或别的壳写的记录不认。
    let mut record_pid = None;
    if pid_file.is_some() {
        let Some(record) = instance::read_pid(instance::KERNEL_FAMILY_MCODE, &config.instance_id)
        else {
            // 记录损坏：保持原样，让用户看到「需停止」并查看日志。
            return Ok(None);
        };
        if record.port != Some(config.port)
            || record.shell != Some(settings::current_mode().as_str())
        {
            return Ok(None);
        }
        if record.pid == 0 || !lifecycle::process_is_definitely_gone(record.pid) {
            return Ok(None);
        }
        record_pid = Some(record.pid);
    }
    #[cfg(not(windows))]
    {
        let evidence_path =
            paths::instance_process_tree_file(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
        match crate::kernel::mcode_tree::read_evidence(&evidence_path) {
            Ok(Some(evidence)) => {
                let owner = crate::kernel::mcode_tree::evidence_owner(
                    &config.instance_id,
                    config.port,
                    settings::current_mode().as_str(),
                );
                if evidence.owner() != owner {
                    return Ok(None);
                }
                if record_pid.is_some_and(|pid| evidence.root() != pid) {
                    return Ok(None);
                }
                let Ok(true) = crate::kernel::mcode_tree::evidence_all_gone(&evidence) else {
                    return Ok(None);
                };
            }
            // 名册机制上线前的旧记录没有证据文件：启动器 setsid 当组长、服务
            // 子进程继承同一 pgid，壳被杀后即使子进程被 reparent，pgid 也不变，
            // 所以「记录里的启动器已不在、它那个进程组里也没人」可以当树已退出。
            // shortcut: 看不到自行 setsid 脱离进程组的后代，另有双端口占用兜底；
            // 实机未见过 MiniMax 服务脱离该组（新记录已有名册，不受此限）。
            Ok(None) => {
                if record_pid.is_some_and(|pid| {
                    !matches!(crate::shell::process::group_alive(pid as i32), Ok(false))
                }) {
                    return Ok(None);
                }
            }
            // 证据损坏 / 版本不认识：不能证明树已退出，保持原样。
            Err(_) => return Ok(None),
        }
    }
    if !port_available(config.port) || !port_available(config.miniapp_port) {
        return Ok(None);
    }
    // 核对与动手之间可能被另一个壳改写：删之前再读一次，记录变了就放弃这一轮。
    if let Some(pid) = record_pid {
        if instance::read_pid(instance::KERNEL_FAMILY_MCODE, &config.instance_id)
            .map(|record| record.pid)
            != Some(pid)
        {
            return Ok(None);
        }
    }
    // 不取安装锁：安装 / 切版本 / 删版本都会先检查旧记录并要求先停止，不会在
    // 这条清理并发时写同一批文件；而安装锁的获取预算有 60 秒，不能放进 5 秒
    // 一次的状态轮询里（等锁会让概览卡住）。
    let lease = if crate::skills::mcode::enrolled(&home) {
        match crate::skills::mcode::acquire_lease(&home) {
            Ok(lease) => Some(lease),
            Err(_) => return Ok(None),
        }
    } else {
        None
    };
    if let Some(lease) = &lease {
        if crate::skills::mcode::discard_stale_running(lease).is_err() {
            return Ok(None);
        }
    } else if has_marker {
        // 没有做离线登记的旧实例：占位只是壳自己写的文件，直接收掉。
        let _ = std::fs::remove_file(&marker_path);
    }
    if record_pid.is_some() {
        std::fs::remove_file(&pid_path)
            .map_err(|error| format!("清理 MiniMax 进程记录失败：{error}"))?;
    }
    remove_process_tree_evidence(&config.instance_id);
    let summary = match record_pid {
        Some(pid) => format!(
            "已自动清理上一次壳留下的 MiniMax 运行记录（旧进程 {pid} 已退出，旧进程树核对为空）"
        ),
        None => "已自动清理上一次壳留下的 MiniMax 运行占位（旧进程树核对为空）".to_string(),
    };
    crate::shell::shell_events::record("mcode-lifecycle", &summary);
    Ok(Some(summary))
}

/// 状态轮询用的 Node 解析：**不派生 `node --version`**。
///
/// 概览页每 5 秒轮询一次状态，而 `node::detect::resolve` 与 `version_of` 每次
/// 都要派生进程（全仓同一结论，见 `commands::cached_node` 的 P2-27）。这里缓存
/// 自动探测的结果，键与那条缓存一致：壳设置里的 node 路径变了才重新解析。
///
/// 不用 `commands::cached_node`：它按**壳当前实例的族**解析 data dir，而这条
/// 链路一直按 DSH 族的 data dir 找托管运行时——换过去会在「壳停在 MiniMax
/// 页签启动」时换成用户环境里的 node（可能根本不存在）。
fn resolve_node_cached(config: Option<&Config>) -> (Option<PathBuf>, Option<String>) {
    if let Some(path) = config.and_then(|value| value.configured_node_path.clone()) {
        // 配置里存了版本就直接读，不派生进程。
        if let Some(version) = config.and_then(|value| value.configured_node_version.clone()) {
            return (Some(path), Some(version));
        }
        // 老配置只有路径、没有版本（configured_node_version 是后加的字段）：探测
        // 一次并在进程内记住。否则概览页每 5 秒一次的状态轮询都会派生一次
        // node --version，每分钟十几次。
        let key = format!("configured:{}", path.display());
        return cached_node(key, || {
            let version = crate::node::detect::version_of(&path);
            (Some(path.clone()), version)
        });
    }
    let settings = settings::load_for_shell(settings::current_mode());
    let key = format!(
        "settings:{}",
        settings.node_path.clone().unwrap_or_default()
    );
    let data_dir = lifecycle::data_dir(instance::KERNEL_FAMILY_DSH);
    cached_node(key, || {
        let info = crate::node::detect::resolve(&settings, &data_dir);
        (info.ok.then(|| PathBuf::from(info.path)), info.version)
    })
}

/// 失败结论只缓存 30 秒：系统里随后装好 Node（或换掉同路径的版本）时，
/// 概览页轮询不必等重启壳或改配置就能自愈。
#[cfg(not(test))]
const NODE_CACHE_RETRY: Duration = Duration::from_secs(30);
#[cfg(test)]
const NODE_CACHE_RETRY: Duration = Duration::from_millis(50);

/// 一次解析结果。失败结论带过期时刻，成功结论一直有效到显式 reset。
struct CachedNode {
    path: Option<PathBuf>,
    version: Option<String>,
    retry_at: Option<Instant>,
}

/// 进程内记住一次解析结果：键不变就不重算（失败结论过了 TTL 重算）。
///
/// 探测可能派生 node 进程（上限 30 秒），所以**不持锁探测**——持锁派生会让另一个
/// 轮询线程一直等在这把锁上。
fn cached_node(
    key: String,
    resolve: impl FnOnce() -> (Option<PathBuf>, Option<String>),
) -> (Option<PathBuf>, Option<String>) {
    let now = Instant::now();
    {
        let cache = crate::lock(node_cache());
        if let Some(entry) = cache.get(&key) {
            if entry.retry_at.is_none_or(|retry_at| now < retry_at) {
                return (entry.path.clone(), entry.version.clone());
            }
        }
    }
    let (path, version) = resolve();
    // 不可用的结论（没有 Node / 版本不支持）只记一小段时间，过期后重探。
    let retry_at =
        (!version.as_deref().is_some_and(mcode_node_supported)).then(|| now + NODE_CACHE_RETRY);
    crate::lock(node_cache()).insert(
        key,
        CachedNode {
            path: path.clone(),
            version: version.clone(),
            retry_at,
        },
    );
    (path, version)
}

/// 解析出来的 Node：键 = 来源 + 路径，值 = 可执行路径 / 版本 / 失败结论的过期时刻。
///
/// 按键分开存：自动探测与用户配置的路径各占一格，互不顶掉——顶掉的话，另一种
/// 来源的解析结果就得重算一次，等于把省下的进程又派生回来。
type NodeCache = Mutex<HashMap<String, CachedNode>>;

/// 清掉进程内 Node 解析缓存：概览页「重新检测」在 MiniMax 页签下走这里，
/// 让下一次 `status()` 真去探测一次，而不是复用可能已经过期的结论
/// （用户刚装好 Node、或改了 PATH，缓存里还是上一次的 None）。
pub(crate) fn reset_node_cache() {
    crate::lock(node_cache()).clear();
}

fn node_cache() -> &'static NodeCache {
    static CACHE: OnceLock<NodeCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn resolve_node(config: Option<&Config>) -> Option<PathBuf> {
    if let Some(path) = config.and_then(|value| value.configured_node_path.clone()) {
        return Some(path);
    }
    let settings = settings::load_for_shell(settings::current_mode());
    let data_dir = lifecycle::data_dir(instance::KERNEL_FAMILY_DSH);
    let info = crate::node::detect::resolve(&settings, &data_dir);
    info.ok.then(|| PathBuf::from(info.path))
}

/// 只认壳自己装的那份：全局 npm / Node 前缀下的包不受壳管理，
/// 拿它当"已安装"会让概览和「内核版本」页报出互相矛盾的答案（2026-11-08 用户要求）。
fn resolve_package(config: Option<&Config>) -> Option<PathBuf> {
    if let Some(path) = config.and_then(|value| value.configured_package_path.clone()) {
        return Some(path);
    }
    // 没显式选过就取已装版本里最新的那一份（列表按版本降序）。不能写死 0.1.7：
    // 用户现在可以从官方版本列表装别的版本，写死会让那份安装「看不见」。
    crate::kernel::mcode_install::installed_versions()
        .ok()?
        .into_iter()
        .map(|item| item.package_path)
        .next()
}

/// 退出时 MiniMax 的真实状态。
///
/// 当前壳受管的进程与无法确认的旧记录分开：前者需要停止，后者保留。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum McodeExitState {
    /// 没有在跑，也没有旧记录。
    Idle,
    /// 有进程在跑（或正在启动）。
    Running,
    /// 旧记录或占位仍在，无法确认进程是否退出。
    StaleRecord,
}

/// 退出探针：MiniMax 现在到底有没有在跑。
///
/// 不做 Node / 包探测——退出确认不能等这些慢操作；未知或在途的状态按
/// 「要停」处理。
pub(crate) fn exit_state() -> McodeExitState {
    let Ok(_start) = start_lock().try_lock() else {
        return McodeExitState::Running;
    };
    let Ok(active) = running().try_lock() else {
        return McodeExitState::Running;
    };
    if active.is_some() {
        return McodeExitState::Running;
    }
    drop(active);
    let config = match load_config() {
        Ok(Some(config)) => config,
        Ok(None) => return McodeExitState::Idle,
        Err(_) => return McodeExitState::Running,
    };
    match recovery_snapshot(&config) {
        Ok(None) => McodeExitState::Idle,
        _ => McodeExitState::StaleRecord,
    }
}

/// 已安装的 MiniMax 版本是否达到 `minimum`。
///
/// 版本来自包自己的 package.json；预发布后缀（`-rc.1`）按同一基线比较。
/// 能力到底在哪个版本出现由调用方按实测/静态核对决定，这个函数只做数字比较。
fn version_at_least(version: Option<&str>, minimum: &str) -> bool {
    fn parts(value: &str) -> Option<(u64, u64, u64)> {
        let head = value.trim().trim_start_matches('v');
        let head = head.split(['-', '+']).next()?;
        let mut segments = head.split('.');
        let major = segments.next()?.parse().ok()?;
        let minor = segments.next()?.parse().ok()?;
        let patch = segments.next().unwrap_or("0").parse().ok()?;
        Some((major, minor, patch))
    }
    match (version.and_then(parts), parts(minimum)) {
        (Some(actual), Some(required)) => actual >= required,
        _ => false,
    }
}

pub fn status() -> Result<McodeStatus, String> {
    // 上一次壳被强杀留下的运行记录：先尝试自动打扫。只有落盘证据证明旧进程树
    // 已全部退出才会动手，否则下面照旧报「需停止」——不再让用户为「进程其实都
    // 不在了」去做无意义的重启。
    let _ = try_recover_stale_run_record();
    if let Ok(Some(config)) = load_config() {
        let active = {
            let guard = crate::lock(running());
            guard.as_ref().map(|entry| {
                (
                    entry.config.instance_id.clone(),
                    entry.ready,
                    entry.stopped,
                    entry.exited,
                )
            })
        };
        let active_ref = active
            .as_ref()
            .map(|(id, ready, stopped, exited)| (id.as_str(), *ready, *stopped, *exited));
        if !should_defer_status_reconcile(active_ref, &config.instance_id) {
            reconcile_previous_launch(&config);
        }
    }
    let config = load_config()?;
    let (node_path, node_version) = resolve_node_cached(config.as_ref());
    let package_path = resolve_package(config.as_ref());
    let installed = package_path
        .as_deref()
        .is_some_and(|path| McodeAdapter::validate_package(path).is_ok())
        && node_version.as_deref().is_some_and(mcode_node_supported);
    let active = crate::lock(running());
    let active_config = active
        .as_ref()
        .filter(|entry| entry.ready && !entry.stopped && owns_ports(entry))
        .map(|entry| &entry.config);
    let state_config = active_config.or(config.as_ref());
    let (ponytail_enabled, ponytail_error) =
        match config.as_ref().map(ponytail_preference).transpose() {
            Ok(value) => (value.flatten(), None),
            Err(error) => (None, Some(error)),
        };
    let package_version = package_path
        .as_deref()
        .filter(|path| McodeAdapter::validate_package(path).is_ok())
        .and_then(crate::kernel::mcode_install::package_version);
    let openai_oauth_supported = version_at_least(package_version.as_deref(), "0.1.7");
    let (official_chat_enabled, official_chat_error, official_chat_recoverable) = match config
        .as_ref()
    {
        Some(config) => {
            let home = paths::instance_dsh_home(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
            let instance_dir =
                paths::instance_dir(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
            match (
                crate::plugins::builtin::mcode_official_chat::read_preference(&instance_dir),
                crate::plugins::builtin::mcode_official_chat::installed(&home),
            ) {
                (Err(error), _) => (None, Some(error), false),
                (Ok(preference), Err(error)) => {
                    let can_revoke = preference == Some(true);
                    (preference, Some(error), can_revoke)
                }
                (Ok(Some(true)), Ok(false)) => (
                    Some(true),
                    Some(
                        "官网对话引用插件文件缺失；请关闭后重新开启，或重启 MiniMax 工作台".into(),
                    ),
                    true,
                ),
                (Ok(Some(false)), Ok(true)) => (
                    Some(false),
                    Some("官网对话引用插件仍在实例里；请重试清理".into()),
                    true,
                ),
                (Ok(None), Ok(true)) => (
                    None,
                    Some("官网对话引用接入记录缺失，已保留插件；请重新开启或检查实例".into()),
                    true,
                ),
                (Ok(preference), Ok(_)) => (preference, None, false),
            }
        }
        None => (None, None, false),
    };
    let official_chat_supported = crate::plugins::builtin::mcode_official_chat::MINIMAX_ENABLED
        && version_at_least(
            package_version.as_deref(),
            crate::plugins::builtin::mcode_official_chat::MIN_VERSION,
        );
    let (stale, stale_error) = if active.is_none() {
        match config.as_ref().map(stale_pid).transpose() {
            Ok(value) => (value.flatten(), None),
            Err(error) => (None, Some(error)),
        }
    } else {
        (None, None)
    };
    let recovery = if active.is_none() {
        config
            .as_ref()
            .map(recovery_snapshot)
            .transpose()?
            .flatten()
    } else {
        None
    };
    let error = if let Some(error) = stale_error {
        Some(error)
    } else if let Some(pid) = stale {
        Some(format!(
            "无法确认旧 MiniMax 进程 {pid} 是否已退出；请先重启电脑，再在概览页确认清理"
        ))
    } else if recovery.is_some() {
        Some("MiniMax 留有运行占位；请先重启电脑，再在概览页确认清理".into())
    } else if active_config.is_none() && active.as_ref().is_some_and(|entry| entry.ready) {
        Some("MiniMax 服务已停止或端口归属无法确认，请停止后重试".into())
    } else {
        None
    };
    Ok(McodeStatus {
        installed,
        running: active_config.is_some(),
        stop_required: active.is_some() || error.is_some(),
        window_open: false,
        instance_id: state_config.map(|value| value.instance_id.clone()),
        // 输出前统一成「已装版本列表里同一个形态」：安装返回的路径带着正斜杠
        // （`node_modules/@minimax-webui/minimax-code`），列表里的路径是
        // canonicalize 后的反斜杠；不归一化时前端按字符串比较「当前使用」会失败。
        configured_package_path: config.as_ref().and_then(|value| {
            value.configured_package_path.as_deref().map(|path| {
                std::path::Path::new(path).canonicalize().map_or_else(
                    |_| PathBuf::from(path),
                    |resolved| crate::shell::paths::plain_path(&resolved),
                )
            })
        }),
        configured_node_path: config
            .as_ref()
            .and_then(|value| value.configured_node_path.clone()),
        package_version,
        package_path,
        node_path,
        node_version,
        data_dir: state_config.map(|value| {
            paths::instance_dsh_home(instance::KERNEL_FAMILY_MCODE, &value.instance_id)
        }),
        port: state_config.map(|value| value.port),
        miniapp_port: state_config.map(|value| value.miniapp_port),
        error,
        stale_pid: stale,
        recovery_snapshot: recovery,
        skills_state: active.as_ref().map(|value| value.skills_state.clone()),
        skills_error: active.as_ref().and_then(|value| value.skills_error.clone()),
        memory_state: active.as_ref().map(|value| value.memory_state.clone()),
        memory_error: active.as_ref().and_then(|value| value.memory_error.clone()),
        ponytail_enabled,
        ponytail_error,
        openai_oauth_supported,
        official_chat_enabled,
        official_chat_error,
        official_chat_recoverable,
        official_chat_supported,
        memory_profile: settings::load_for_shell(settings::current_mode()).profile,
    })
}

pub fn save_installation(
    package_path: Option<String>,
    node_path: Option<String>,
) -> Result<(), String> {
    // 不用阻塞锁：启动期间最长持有 start_lock 两分钟，阻塞等它等于让这次调用
    // 静默挂两分钟（面板的「保存」按钮在启动期间仍可点）。
    let _start = match start_lock().try_lock() {
        Ok(guard) => guard,
        Err(_) => return Err("MiniMax 工作台正在启动，请等启动结束后再保存".into()),
    };
    let _install = crate::kernel::mcode_install::install_lock()?;
    if crate::lock(running()).is_some() {
        return Err("请先停止 MiniMax 工作台".into());
    }
    let (mut config, fresh) = match load_config()? {
        Some(config) => (config, false),
        None => (new_config()?, true),
    };
    if let Some(pid) = stale_pid(&config)? {
        return Err(format!("旧 MiniMax 进程 {pid} 状态无法确认，请先检查"));
    }
    let _lease = offline_mutation_lease(&config)?;
    let package = package_path
        .filter(|path| !path.trim().is_empty())
        .map(PathBuf::from);
    let node = node_path
        .filter(|path| !path.trim().is_empty())
        .map(PathBuf::from);
    if let Some(path) = package.as_deref() {
        McodeAdapter::validate_package(path).map_err(|error| error.to_string())?;
    }
    if let Some(path) = node.as_deref() {
        if !path.is_absolute() {
            return Err("所选 Node.js 不可用或版本不受支持".into());
        }
        // 版本在这里校验并存进配置：状态轮询直接读它，不必每次派生 node 进程。
        let version = crate::node::detect::version_of(path)
            .filter(|value| mcode_node_supported(value))
            .ok_or("所选 Node.js 不可用或版本不受支持")?;
        config.configured_node_version = Some(version);
    } else {
        config.configured_node_version = None;
    }
    config.configured_package_path = package;
    config.configured_node_path = node;
    ensure_registered(&config, fresh)?;
    save_config(&config)
}

/// MiniMax 的端口只在没有任何进程可能还占着它时才能改：启动 / 停止过程中
/// 端口归属还没定下来，改设置会让两边记录分叉。
pub fn save_ports(port: u16, miniapp_port: u16) -> Result<(), String> {
    if !(1024..=65535).contains(&port) || !(1024..=65535).contains(&miniapp_port) {
        return Err("MiniMax 端口需为 1024–65535 的整数，请修改后重试".into());
    }
    if port == miniapp_port {
        return Err("工作台端口与 MiniMax App 端口不能相同，请改其中一个后重试".into());
    }
    let _start = match start_lock().try_lock() {
        Ok(guard) => guard,
        Err(_) => return Err("MiniMax 工作台正在启动，请等启动结束后再修改端口".into()),
    };
    match running().try_lock() {
        Ok(active) => {
            if active.is_some() {
                return Err("请先停止 MiniMax 工作台，再修改端口".into());
            }
        }
        Err(_) => return Err("MiniMax 工作台正在启动或停止，请完成后重试".into()),
    }
    let mut config = load_config()?.ok_or("请先安装 MiniMax 工作台，再修改端口")?;
    if let Some(pid) = stale_pid(&config)? {
        return Err(format!(
            "旧 MiniMax 进程 {pid} 状态无法确认，请先停止并检查后再修改端口"
        ));
    }
    let _lease = offline_mutation_lease(&config)?;
    if !port_available(port) {
        return Err(format!(
            "MiniMax 工作台端口 {port} 已被占用，请换个端口或释放后重试"
        ));
    }
    if !port_available(miniapp_port) {
        return Err(format!(
            "MiniMax App 端口 {miniapp_port} 已被占用，请换个端口或释放后重试"
        ));
    }
    config.port = port;
    config.miniapp_port = miniapp_port;
    sync_registered_port(&config)?;
    save_config(&config)
}

/// 改端口时实例记录必须一起改：两处端口不一致会让 configured_instance_id
/// 之后的每条 MiniMax 命令都报「实例记录与设置不一致」。
fn sync_registered_port(config: &Config) -> Result<(), String> {
    let _guard = crate::lock(instance::lifecycle_mutex());
    let mut registry = instance::load_registry().map_err(|error| error.to_string())?;
    let record = {
        let record = registry
            .get_mut(&config.instance_id)
            .ok_or("MiniMax 实例未登记，请先安装或启动一次工作台")?;
        if record.kernel_family != instance::KERNEL_FAMILY_MCODE {
            return Err("MiniMax 实例记录与设置不一致，请查看日志后恢复设置".into());
        }
        record.port = config.port;
        record.clone()
    };
    instance::save_record_to_disk(&record)?;
    instance::save_registry(&registry).map_err(|error| error.to_string())
}

/// Install into this shell's own MiniMax tree, preserving any external package.
pub fn install(version: String, progress: &mut dyn FnMut(&str)) -> Result<(), String> {
    let _start = crate::lock(start_lock());
    let _install = crate::kernel::mcode_install::install_lock()?;
    if crate::lock(running()).is_some() {
        return Err("请先停止 MiniMax 工作台再安装".into());
    }
    let (mut config, fresh) = match load_config()? {
        Some(config) => (config, false),
        None => (new_config()?, true),
    };
    if let Some(pid) = stale_pid(&config)? {
        return Err(format!("旧 MiniMax 进程 {pid} 状态无法确认，请先检查"));
    }
    let _lease = offline_mutation_lease(&config)?;
    let node = resolve_node(Some(&config)).ok_or("没有可用的 Node.js，请选择安装位置")?;
    let node_version = crate::node::detect::version_of(&node).ok_or("无法运行所选 Node.js")?;
    if !mcode_node_supported(&node_version) {
        return Err(format!(
            "Node.js {node_version} 不支持 MiniMax 内核，请选择 22.19+ 的 22.x 或 24.2 至 26.x"
        ));
    }
    let info = crate::node::detect::NodeInfo {
        path: node.to_string_lossy().into_owned(),
        version: Some(node_version),
        ok: true,
        reason: String::new(),
    };
    let _gate = crate::shell::shutdown::spawn_gate();
    if crate::shell::shutdown::is_shutting_down() {
        return Err("壳正在退出，已取消 MiniMax 安装".into());
    }
    let data_dir = lifecycle::data_dir(instance::KERNEL_FAMILY_DSH);
    let (_, pnpm) = crate::commands::promise_pnpm(&data_dir, &info, &mut *progress)?;
    let package = crate::kernel::mcode_install::install(&node, &pnpm, &version, progress)?;
    config.configured_package_path = Some(package);
    ensure_registered(&config, fresh)?;
    save_config(&config)?;
    // 这次安装已经用新鲜解析验证过 Node：清掉概览页可能缓存的旧结论。
    reset_node_cache();
    Ok(())
}

/// 删除一个未在使用的已装版本。与 DSH 内核的「删除」同一条纪律：工作台运行
/// 期间不动内核树；当前选用的版本不许删（否则下次启动就没有包可用了）。
pub fn remove_version(version: &str) -> Result<(), String> {
    let _start = crate::lock(start_lock());
    let _install = crate::kernel::mcode_install::install_lock()?;
    if crate::lock(running()).is_some() {
        return Err("请先停止 MiniMax 工作台再删除版本".into());
    }
    let config = load_config()?;
    let kernels =
        paths::family_runtime_dir(instance::KERNEL_FAMILY_MCODE, settings::current_mode())
            .join("kernels");
    if let Some(configured) = config
        .as_ref()
        .and_then(|value| value.configured_package_path.as_deref())
    {
        if std::path::Path::new(configured).starts_with(kernels.join(version)) {
            return Err(format!(
                "版本 {version} 是当前使用的版本，请先选用其它版本再删除"
            ));
        }
    }
    crate::kernel::mcode_install::remove_version(version)
}

fn page_ready(port: u16) -> bool {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&address, Duration::from_secs(1)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    if write!(
        stream,
        "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )
    .is_err()
    {
        return false;
    }
    let mut bytes = Vec::new();
    if stream.take(65536).read_to_end(&mut bytes).is_err() {
        return false;
    }
    bytes.starts_with(b"HTTP/1.1 200 ")
        && bytes
            .windows(b"__WEBUI_CONFIG__".len())
            .any(|chunk| chunk == b"__WEBUI_CONFIG__")
}

/// MiniMax 数据目录的迁移锁：`<home>.lock`（`proper-lockfile` 建在目标目录旁边）。
fn data_lock_path(home: &Path) -> PathBuf {
    let mut path = home.as_os_str().to_os_string();
    path.push(".lock");
    PathBuf::from(path)
}

/// 清掉上一次**强制停止**服务后留下的迁移锁。
///
/// MiniMax 0.1.7 的 v2 迁移用 `proper-lockfile` 锁数据目录，`stale` 是 30 分钟：
/// 壳等待页面就绪超时（或用户停止）时用 Job 强杀服务树，锁目录不会被释放；下一次
/// 启动的迁移在重试约 60 秒后失败（`agent_name_conflict_migration_failed:lock`），
/// 服务退出 1，而壳只拿得到退出码（2026-11-09 实机：锁残留后每次启动都报「服务
/// 提前退出（exit code: 1），请检查安装和依赖」，装得好好的却被怀疑成安装问题）。
///
/// 调用点在 `stale_pid` 与端口检查之后：那时已确认没有服务在跑，锁只可能是上次
/// 强杀留下的。**只删 `<home>.lock`**，不碰实例内其它状态。
/// shortcut: 锁名与 30 分钟窗口取自 MiniMax 0.1.7，升级内核后复核。
fn clear_stale_data_lock(home: &Path) {
    let lock = data_lock_path(home);
    if !lock.exists() {
        return;
    }
    let removed = std::fs::remove_dir(&lock).or_else(|_| std::fs::remove_file(&lock));
    match removed {
        Ok(()) => crate::shell::shell_events::record(
            "mcode-service",
            "已清理上一次强制停止留下的 MiniMax 迁移锁",
        ),
        Err(error) => crate::shell::shell_events::record(
            "mcode-service",
            &format!(
                "清理 MiniMax 残留迁移锁失败（{}）：{error}；若下次启动仍报迁移锁错误，请删除该目录后重试",
                lock.display()
            ),
        ),
    }
}

fn reconcile_start_skills(
    lease: &crate::skills::mcode::InstanceLease,
    progress: &mut dyn FnMut(&str),
) -> Result<(), String> {
    crate::skills::mcode::reconcile_locked(lease).map_err(|error| {
        let message = format!(
            "MiniMax 共享技能同步失败，已取消启动以避免加载已停用的旧副本：{error}；请修复技能目录或权限后重试，日志目录：{}",
            paths::shell_logs_dir(settings::current_mode()).display()
        );
        crate::shell::shell_events::record("skill-wiring", &message);
        progress(&message);
        message
    })
}

pub fn start(
    memory_source: Option<&Path>,
    ponytail_source: Option<&Path>,
    official_chat_source: Option<&Path>,
    progress: &mut dyn FnMut(&str),
) -> Result<u16, String> {
    // 能自动打扫干净的记录不该用「请先重启电脑」挡住启动。
    let _ = try_recover_stale_run_record();
    let mut instance_id = String::new();
    let result = start_inner(
        memory_source,
        ponytail_source,
        official_chat_source,
        progress,
        &mut instance_id,
    );
    if let Err(error) = &result {
        record_failed_start(error, &instance_id);
    }
    result
}

/// 启动失败的统一落点：结构化日志总是记录，但取消（壳退出 / 启动代次被停止
/// 作废）不是失败事故——不写 `last-incident.json`、不覆盖上一份事故，也不
/// 消费 pending 崩溃摘要（那要留到真正成功启动或真实失败事故展示）。
fn record_failed_start(error: &str, instance_id_hint: &str) {
    let (code, stage) = start_failure::classify_start_error(error);
    let instance_id = if instance_id_hint.trim().is_empty() {
        load_config()
            .ok()
            .flatten()
            .map(|config| config.instance_id)
            .unwrap_or_default()
    } else {
        instance_id_hint.to_string()
    };
    let failure = StartFailure::new(stage, code, error.to_string()).with_context(
        MCODE_FAMILY,
        &instance_id,
        None,
    );
    failure.record();
    if code == StartFailureCode::StartupAborted {
        return;
    }
    if !instance_id.trim().is_empty() {
        let data_dir = lifecycle::data_dir(instance::KERNEL_FAMILY_DSH);
        let log_path = lifecycle::current_kernel_log_path(&data_dir, MCODE_FAMILY, &instance_id);
        let _ = crate::diagnostics::guard::report_start_failure(
            &data_dir,
            MCODE_FAMILY,
            &instance_id,
            &failure,
            &log_path,
        );
    }
}

fn start_inner(
    memory_source: Option<&Path>,
    ponytail_source: Option<&Path>,
    official_chat_source: Option<&Path>,
    progress: &mut dyn FnMut(&str),
    instance_id_out: &mut String,
) -> Result<u16, String> {
    let generation = START_GENERATION.load(Ordering::SeqCst);
    let _start = crate::lock(start_lock());
    let _install = crate::kernel::mcode_install::install_lock()?;
    if START_GENERATION.load(Ordering::SeqCst) != generation {
        return Err("MiniMax 启动已取消".into());
    }
    if crate::shell::shutdown::is_shutting_down() {
        return Err("壳正在退出，已取消 MiniMax 启动".into());
    }
    if let Some(active) = crate::lock(running()).as_ref() {
        return if active.ready && !active.stopped && owns_ports(active) {
            Ok(active.config.port)
        } else {
            Err("MiniMax 工作台正在启动或服务状态无法确认，请先停止".into())
        };
    }
    progress("正在检测 MiniMax 安装和 Node.js…");
    let (config, fresh) = match load_config()? {
        Some(config) => (config, false),
        None => (new_config()?, true),
    };
    // 首次启动的配置要等 Node / 安装包检查通过后才落盘；先把实例 id 交给
    // 失败落点，检查失败时事故记录才拿得到归属与日志路径。
    *instance_id_out = config.instance_id.clone();
    // 启动前先对账上一轮启动凭据：预期退出（主动停止 / 退出应用 / 重启 / 系统
    // 关机）静默清理；没有预期标记且进程已不在时才上报一次真正的意外退出。
    reconcile_previous_launch(&config);
    if let Some(pid) = stale_pid(&config)? {
        return Err(format!("旧 MiniMax 进程 {pid} 状态无法确认，请先检查"));
    }
    let home = paths::instance_dsh_home(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
    if read_recovery_file(&crate::skills::mcode::running_path(&home))?.is_some() {
        return Err("MiniMax 留有运行占位；请先重启电脑，再在概览页确认清理".into());
    }
    if !port_available(config.port) || !port_available(config.miniapp_port) {
        return Err(format!(
            "MiniMax 端口 {} 或 {} 已被占用，请释放端口后重试",
            config.port, config.miniapp_port
        ));
    }
    // 没有运行记录、端口也空着 ⇒ 没有服务在跑；上一条被强杀时留下的迁移锁可以清。
    clear_stale_data_lock(&home);
    let node = resolve_node(Some(&config)).ok_or("没有可用的 Node.js，请选择安装位置")?;
    let package = resolve_package(Some(&config))
        .ok_or("壳内尚未安装 MiniMax 内核，请先在「内核版本」页安装")?;
    ensure_registered(&config, fresh)?;
    if fresh {
        save_config(&config)?;
    }

    let record =
        instance::load_record_from_disk(instance::KERNEL_FAMILY_MCODE, &config.instance_id)
            .ok_or("MiniMax 实例记录不存在，请查看日志")?;
    progress("正在准备 MiniMax 实例并启动服务…");
    let logs_dir = paths::shell_logs_dir(settings::current_mode());
    // 服务的 stdout/stderr 由启动器落进这份日志；没有它，失败时只剩一句 exit code。
    let log_path = lifecycle::kernel_log_spec(instance::KERNEL_FAMILY_MCODE, &config.instance_id)
        .path_for(&logs_dir, &process::current_date_string());
    let adapter = McodeAdapter::new();
    let prepared = adapter
        .prepare_launch(
            &record,
            &McodeLaunchConfig {
                package_dir: package,
                miniapp_port: config.miniapp_port,
            },
            &node,
            &logs_dir,
        )
        .map_err(|error| error.to_string())?;
    let mut pending_bridge =
        PendingBuiltinBridge(Some(crate::plugins::builtin::bridge::scope_key(
            instance::KERNEL_FAMILY_MCODE,
            &config.instance_id,
        )));
    let (skill_token, skills_state, skills_error, memory_bridge, memory_state, memory_error) = {
        let home = paths::instance_dsh_home(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
        if crate::skills::mcode::enrolled(&home) {
            let lease =
                crate::skills::mcode::acquire_lease(&home).map_err(|error| error.to_string())?;
            crate::skills::mcode::offline_home(&lease).map_err(|error| error.to_string())?;
            match ponytail_preference(&config)? {
                Some(true) => {
                    if !crate::plugins::builtin::mcode_ponytail::reuse(&lease, true)? {
                        let source =
                            ponytail_source.ok_or("Ponytail 内置资源不可用，请重新安装应用")?;
                        crate::plugins::builtin::mcode_ponytail_source::with_source(
                            &lease,
                            progress,
                            |upstream| {
                                crate::plugins::builtin::mcode_ponytail::install(
                                    &lease, true, source, upstream,
                                )
                            },
                        )?;
                    }
                }
                Some(false) => crate::plugins::builtin::mcode_ponytail::disable(&lease)?,
                None if ponytail_owner_present(&home)? => {
                    return Err(
                        "MiniMax Ponytail 授权记录缺失，已保留插件；请先检查并恢复授权状态".into(),
                    )
                }
                None => {}
            }
            // 官网对话引用：静态插件包，装/撤都只动实例 plugins/ 下自己那棵树。
            // 官方 MiniMax WebUI 还不支持工作台式 @ 引用，暂时整体停用：不再安装，
            // 旧版本装过的插件在启动时撤掉（撤不掉就取消启动，别让 MiniMax 继续加载）。
            let official_chat = if !crate::plugins::builtin::mcode_official_chat::MINIMAX_ENABLED {
                match crate::plugins::builtin::mcode_official_chat::installed(&home) {
                    Ok(true) => {
                        crate::plugins::builtin::mcode_official_chat::remove(&home).map_err(
                            |error| format!("无法确认官网对话引用已停用，已取消启动：{error}"),
                        )?;
                    }
                    Ok(false) => {}
                    Err(error) => return Err(error),
                }
                let instance_dir =
                    paths::instance_dir(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
                if let Err(error) =
                    crate::plugins::builtin::mcode_official_chat::clear_preference(&instance_dir)
                {
                    progress(&format!(
                        "官网对话引用停用记录清理失败：{error}；下次启动会重试"
                    ));
                }
                Ok(())
            } else {
                match official_chat_preference(&config)? {
                    Some(true) => official_chat_source
                        .ok_or_else(|| {
                            "官网对话引用插件资源不可用，请重新构建或安装应用".to_string()
                        })
                        .and_then(|source| {
                            crate::plugins::builtin::mcode_official_chat::install(source, &home)
                        }),
                    Some(false) => {
                        crate::plugins::builtin::mcode_official_chat::remove(&home).map_err(
                            |error| {
                                format!("无法确认官网对话引用已停用，已保留插件并取消启动：{error}")
                            },
                        )?;
                        Ok(())
                    }
                    None => match crate::plugins::builtin::mcode_official_chat::installed(&home) {
                        Ok(true) => {
                            return Err(
                                "官网对话引用接入记录缺失，已保留插件；请重新开启或检查实例".into(),
                            );
                        }
                        Ok(false) => Ok(()),
                        Err(error) => Err(error),
                    },
                }
            };
            if let Err(error) = official_chat {
                let message = format!("MiniMax 官网对话引用接线失败：{error}；工作台继续启动");
                crate::shell::shell_events::record("mcode-plugin-target", &message);
                progress(&message);
            }
            // 共享技能库对 MiniMax 总是接入：MiniMax 读哪些技能只由每个技能的
            // `mcode_enabled` 决定（2026-11-09 移除独立的「接入」总开关）。
            reconcile_start_skills(&lease, progress)?;
            let namespace = crate::memory::store::Namespace::for_bridge(
                instance::KERNEL_FAMILY_MCODE,
                &config.instance_id,
            );
            let memory = crate::memory::store::load(&namespace)
                .map_err(|error| error.to_string())
                .and_then(|doc| {
                    if !doc.meta.use_approved
                        && !crate::memory::module::enabled_for(&namespace)
                            .map_err(|error| error.to_string())?
                    {
                        return Ok(None);
                    }
                    let source = memory_source.ok_or("记忆插件资源不可用，请重新构建或安装")?;
                    crate::plugins::builtin::mcode_memory::prepare(source, &lease, true)
                });
            let (bridge, memory_state, memory_error) = match memory {
                Ok(Some(bridge)) => (Some(bridge), "pending_verification".to_string(), None),
                Ok(None) => (None, "disabled".to_string(), None),
                Err(error) => {
                    let message = format!("MiniMax 记忆接线失败：{error}；工作台继续启动");
                    crate::shell::shell_events::record("memory-bridge", &message);
                    progress(&message);
                    (None, "failed".to_string(), Some(error))
                }
            };
            let token = Some(
                crate::skills::mcode::arm_start(&lease, generation)
                    .map_err(|error| error.to_string())?,
            );
            (
                token,
                "pending_verification".to_string(),
                None,
                bridge,
                memory_state,
                memory_error,
            )
        } else {
            if ponytail_preference(&config)?.is_some() || ponytail_owner_present(&home)? {
                return Err(
                    "MiniMax 生命周期记录缺失，无法确认 Ponytail 停用状态；请检查实例后重试".into(),
                );
            }
            if official_chat_preference(&config)?.is_some()
                || crate::plugins::builtin::mcode_official_chat::installed(&home)?
            {
                return Err(
                    "MiniMax 生命周期记录缺失，无法确认官网对话引用停用状态；请检查实例后重试"
                        .into(),
                );
            }
            (
                None,
                "legacy_unavailable".to_string(),
                None,
                None,
                "legacy_unavailable".to_string(),
                None,
            )
        }
    };
    let kernel_version = resolve_package(Some(&config))
        .and_then(|path| crate::kernel::mcode_install::package_version(&path));
    let pid = {
        let _gate = crate::shell::shutdown::spawn_gate();
        if crate::shell::shutdown::is_shutting_down() {
            if let Some(token) = &skill_token {
                finish_skill_reservation(
                    &config,
                    token,
                    crate::skills::mcode::StopEvidence::NeverSpawned,
                )
                .map_err(|error| {
                    format!("壳正在退出，MiniMax 启动已取消；技能运行占位清理失败：{error}")
                })?;
            }
            return Err("壳正在退出，已取消 MiniMax 启动".into());
        }
        let result = with_current_start(generation, |active| {
            let _skill_lease = if let Some(token) = &skill_token {
                let home =
                    paths::instance_dsh_home(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
                let lease = crate::skills::mcode::acquire_lease(&home)
                    .map_err(|error| (error.to_string(), false))?;
                crate::skills::mcode::verify_start(&lease, token, generation)
                    .map_err(|error| (error.to_string(), false))?;
                Some(lease)
            } else {
                None
            };
            crate::shell::global_agents::apply_before_start(
                instance::KERNEL_FAMILY_MCODE,
                &config.instance_id,
            )
            .map_err(|e| (format!("全局规则未应用：{e}"), false))?;
            let process = adapter
                .spawn_prepared(&prepared, &log_path)
                .map_err(|error| (error.to_string(), false))?;
            let pid = process.id();
            *active = Some(Running {
                process,
                config: config.clone(),
                ready: false,
                stopped: false,
                exited: false,
                skills_state: skills_state.clone(),
                skills_error: skills_error.clone(),
                memory_state: memory_state.clone(),
                memory_error: memory_error.clone(),
                memory_bridge,
                skill_token: skill_token.clone(),
            });
            pending_bridge.0 = None;
            instance::write_pid(
                instance::KERNEL_FAMILY_MCODE,
                &config.instance_id,
                pid,
                config.port,
            )
            .map_err(|error| (format!("保存 MiniMax 进程记录失败：{error}"), true))?;
            active
                .as_mut()
                .expect("published process")
                .process
                .release()
                .map_err(|error| (format!("启动 MiniMax 服务失败：{error}"), true))?;
            let _nonce = lifecycle_state::record_launch(
                MCODE_FAMILY,
                &config.instance_id,
                pid,
                config.port,
                kernel_version.as_deref(),
            );
            Ok(pid)
        });
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                if let Some(token) = &skill_token {
                    finish_skill_reservation(
                        &config,
                        token,
                        crate::skills::mcode::StopEvidence::NeverSpawned,
                    )
                    .map_err(|cleanup| format!("{error}；技能运行占位清理失败：{cleanup}"))?;
                }
                return Err(error);
            }
        };
        match result {
            Ok(pid) => pid,
            Err((error, true)) => {
                let cleanup = stop_inner(false, ExpectedExitReason::StartupFailure);
                return Err(format!("{error}；停止结果：{}", describe_outcome(&cleanup)));
            }
            Err((error, false)) => {
                if let Some(token) = &skill_token {
                    finish_skill_reservation(
                        &config,
                        token,
                        crate::skills::mcode::StopEvidence::NeverSpawned,
                    )
                    .map_err(|cleanup| format!("{error}；技能运行占位清理失败：{cleanup}"))?;
                }
                return Err(error);
            }
        }
    };
    progress("正在等待 MiniMax 页面就绪…");
    let started = Instant::now();
    let mut wait = readiness_wait();
    let mut last_log = log_activity(&log_path);
    let mut ticks: u64 = 0;
    let mut listened_once = false;
    loop {
        {
            let mut guard = crate::lock(running());
            let active = guard.as_mut().ok_or("MiniMax 启动已取消")?;
            match active.process.child.try_wait() {
                Ok(Some(status)) => {
                    active.exited = true;
                    // 就绪前退出属于一次启动失败（已有错误回报），先写预期退出标记，
                    // 下次启动对账不把它再当成运行期意外崩溃重复上报。
                    let _ = lifecycle_state::mark_expected_exit(
                        MCODE_FAMILY,
                        &config.instance_id,
                        Some(pid),
                        ExpectedExitReason::StartupFailure,
                    );
                    // 根进程退出不等于整棵树退出（Unix 的 hook / 终端会脱离进程组）。
                    // 收不到「树已空」的确认就如实报错，不假装已停止；同时回滚
                    // StartupFailure 标记，避免仍在运行的残留进程后续崩溃被漏报。
                    if let Err(error) = stop_owned_process(active, false) {
                        let _ = lifecycle_state::clear_expected_exit(
                            MCODE_FAMILY,
                            &config.instance_id,
                            Some(pid),
                        );
                        return Err(error);
                    }
                    crate::plugins::builtin::bridge::shutdown(
                        &crate::plugins::builtin::bridge::scope_key(
                            instance::KERNEL_FAMILY_MCODE,
                            &config.instance_id,
                        ),
                    );
                    if port_available(config.port) && port_available(config.miniapp_port) {
                        active.stopped = true;
                        let path = paths::instance_pid_file(
                            instance::KERNEL_FAMILY_MCODE,
                            &config.instance_id,
                        );
                        if path.exists() {
                            std::fs::remove_file(path)
                                .map_err(|error| format!("清理 MiniMax 进程记录失败：{error}"))?;
                        }
                        remove_process_tree_evidence(&config.instance_id);
                        if let Some(token) = &active.skill_token {
                            finish_skill_reservation(
                                &active.config,
                                token,
                                crate::skills::mcode::StopEvidence::TreeStopped,
                            )?;
                        }
                        *guard = None;
                    }
                    return Err(format!(
                        "MiniMax 服务提前退出（{status}），完整输出见 {}；请检查安装和依赖",
                        log_path.display()
                    ));
                }
                Err(error) => return Err(format!("无法检查 MiniMax 进程：{error}")),
                Ok(None) => {}
            }
        }
        // 便宜的判据先跑：owns_ports 要派生 lsof（Unix 上一次一个进程），
        // 每 300ms 核验一次太贵——只在页面已经就绪时才核验端口归属。
        if page_ready(config.port) {
            let owned = crate::lock(running())
                .as_ref()
                .is_some_and(|active| active.process.id() == pid && owns_ports(active));
            if owned {
                let mut guard = crate::lock(running());
                let active = guard.as_mut().ok_or("MiniMax 启动已取消")?;
                if active.process.id() != pid {
                    return Err("MiniMax 启动代次已改变".into());
                }
                active.ready = true;
                // 启动已经用新鲜解析跑通了 Node：清掉概览页可能缓存的旧结论。
                reset_node_cache();
                return Ok(config.port);
            }
        }
        let now_ms = started.elapsed().as_millis() as u64;
        let current = log_activity(&log_path);
        let log_progress = match (last_log, current) {
            (Some(previous), Some(current)) => current != previous,
            (None, Some(_)) => true,
            _ => false,
        };
        if log_progress {
            last_log = current;
        }
        ticks += 1;
        // 端口首次开始监听算一次真实进度（给页面加载一个窗口）；之后不再把
        // 「端口不空闲」当作持续进度重置计时——绑上端口但 page_ready 永远不 200
        // 必须在总上限 / 静默窗口内超时，而不是被错误循环无限续命。
        let listening = !listened_once
            && ticks.is_multiple_of(10)
            && (!port_available(config.port) || !port_available(config.miniapp_port));
        if listening {
            listened_once = true;
        }
        wait.observe(now_ms, log_progress || listening);
        if wait.stalled(now_ms) {
            let _ = lifecycle_state::mark_expected_exit(
                MCODE_FAMILY,
                &config.instance_id,
                Some(pid),
                ExpectedExitReason::StartupFailure,
            );
            let cleanup = stop_inner(false, ExpectedExitReason::StartupFailure);
            return Err(format!(
                "等待 MiniMax 工作台就绪超时（静默窗口 {} 秒或总上限 {} 秒内没有有效页面/握手进度），停止结果：{}。完整输出见 {}",
                READY_SILENCE_TIMEOUT.as_secs(),
                READY_TOTAL_LIMIT.as_secs(),
                describe_outcome(&cleanup),
                log_path.display()
            ));
        }
        std::thread::sleep(READY_WAIT_POLL);
    }
}

pub fn set_ponytail(
    instance_id: &str,
    enabled: bool,
    source: Option<&Path>,
    progress: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let _start = crate::lock(start_lock());
    let _install = crate::kernel::mcode_install::install_lock()?;
    if crate::lock(running()).is_some() {
        return Err("请先停止 MiniMax 工作台，再修改 Ponytail 授权".into());
    }
    let config = load_config()?.ok_or("请先配置 MiniMax 实例")?;
    if config.instance_id != instance_id
        || configured_instance_id()?.as_deref() != Some(instance_id)
    {
        return Err("MiniMax 实例已改变，请刷新页面后重试".into());
    }
    if stale_pid(&config)?.is_some() {
        return Err("无法确认 MiniMax 旧进程已退出，请先检查".into());
    }
    let home = paths::instance_dsh_home(instance::KERNEL_FAMILY_MCODE, instance_id);
    let lease = crate::skills::mcode::acquire_lease(&home).map_err(|error| error.to_string())?;
    // 先验证离线状态，再修改授权；残留占位不应触发授权写入或回退。
    crate::skills::mcode::offline_home(&lease).map_err(|error| {
        format!("MiniMax 留有运行占位，请先重启电脑并在概览页确认清理：{error}")
    })?;
    let previous = ponytail_preference(&config)?;
    if enabled {
        // Persist the disabled intent before publication: a crash must not leave an
        // unrecorded plugin that MiniMax will enable by default on the next start.
        if previous != Some(true) {
            save_ponytail_preference(&config, false)?;
        }
        let install =
            crate::plugins::builtin::mcode_ponytail::reuse(&lease, true).and_then(|reused| {
                if reused {
                    return Ok(());
                }
                let source = source.ok_or("Ponytail 内置资源不可用，请重新安装应用")?;
                crate::plugins::builtin::mcode_ponytail_source::with_source(
                    &lease,
                    progress,
                    |upstream| {
                        crate::plugins::builtin::mcode_ponytail::install(
                            &lease, true, source, upstream,
                        )
                    },
                )
            });
        if let Err(error) = install {
            if previous == Some(true) {
                return Err(error);
            }
            let cleanup = crate::plugins::builtin::mcode_ponytail::disable(&lease);
            if previous.is_none() && cleanup.is_ok() && !ponytail_owner_present(&home)? {
                std::fs::remove_file(ponytail_path(&config)).map_err(|cleanup_error| {
                    format!("{error}；无法恢复此前的授权状态：{cleanup_error}")
                })?;
            }
            return Err(format!(
                "{error}；接线回退结果：{}",
                describe_outcome(&cleanup)
            ));
        }
        if let Err(error) = save_ponytail_preference(&config, true) {
            let cleanup = if previous == Some(true) {
                Ok(())
            } else {
                crate::plugins::builtin::mcode_ponytail::disable(&lease)
            };
            return Err(format!(
                "{error}；撤回插件接线结果：{}",
                describe_outcome(&cleanup)
            ));
        }
    } else if previous.is_some() || ponytail_owner_present(&home)? {
        crate::plugins::builtin::mcode_ponytail::disable(&lease)?;
        save_ponytail_preference(&config, false)?;
    } else {
        return Err("此实例尚未由 dsh-xlink 管理 Ponytail，未修改现有插件".into());
    }
    Ok(())
}

/// 接入 / 撤销 MiniMax 实例里的「官网对话引用」插件。
///
/// 插件是静态包（MCP server + skill），没有上游内容；事务形状与 Ponytail 的
/// 「先写 false 意图、装好再写 true」一致：MiniMax 默认启用目录里的本地插件，
/// 半途崩溃不能留下「插件在跑、壳里查不到授权」的状态。
pub fn set_official_chat(
    instance_id: &str,
    enabled: bool,
    source: Option<&Path>,
) -> Result<(), String> {
    if enabled && !crate::plugins::builtin::mcode_official_chat::MINIMAX_ENABLED {
        return Err(
            "MiniMax 官方 WebUI 还不支持工作台式的 @ 引用，官网对话引用已暂时停用；等上游支持后再接入".into(),
        );
    }
    let _start = crate::lock(start_lock());
    let _install = crate::kernel::mcode_install::install_lock()?;
    if crate::lock(running()).is_some() {
        return Err("请先停止 MiniMax 工作台，再修改内置插件接入".into());
    }
    let config = load_config()?.ok_or("请先配置 MiniMax 实例")?;
    if config.instance_id != instance_id
        || configured_instance_id()?.as_deref() != Some(instance_id)
    {
        return Err("MiniMax 实例已改变，请刷新页面后重试".into());
    }
    if stale_pid(&config)?.is_some() {
        return Err("无法确认 MiniMax 旧进程已退出，请先检查".into());
    }
    if enabled {
        let package = resolve_package(Some(&config))
            .ok_or("壳内尚未安装 MiniMax 内核，请先在内核版本页安装")?;
        if !version_at_least(
            crate::kernel::mcode_install::package_version(&package).as_deref(),
            crate::plugins::builtin::mcode_official_chat::MIN_VERSION,
        ) {
            return Err(format!(
                "当前 MiniMax 版本不支持本地插件 MCP，需要 {} 或更新版本；请先在内核版本页升级",
                crate::plugins::builtin::mcode_official_chat::MIN_VERSION
            ));
        }
    }
    let home = paths::instance_dsh_home(instance::KERNEL_FAMILY_MCODE, instance_id);
    let instance_dir = paths::instance_dir(instance::KERNEL_FAMILY_MCODE, instance_id);
    let lease = crate::skills::mcode::acquire_lease(&home).map_err(|error| error.to_string())?;
    crate::skills::mcode::offline_home(&lease).map_err(|error| {
        format!("MiniMax 留有运行占位，请先重启电脑并在概览页确认清理：{error}")
    })?;
    let previous = crate::plugins::builtin::mcode_official_chat::read_preference(&instance_dir)?;
    if enabled {
        // 先落「未启用」意图：MiniMax 会把目录里的插件默认启用，中途崩溃时
        // 这句能保证下一次启动按意图把它撤掉，而不是悄悄生效。
        if previous != Some(true) {
            crate::plugins::builtin::mcode_official_chat::save_preference(&instance_dir, false)?;
        }
        let source = source.ok_or("官网对话引用插件资源不可用，请重新构建或安装应用")?;
        let install = crate::plugins::builtin::mcode_official_chat::install(source, &home);
        if let Err(error) = install {
            let cleanup = if previous == Some(true) {
                Ok(())
            } else {
                crate::plugins::builtin::mcode_official_chat::remove(&home)
            };
            if previous.is_none()
                && cleanup.is_ok()
                && !crate::plugins::builtin::mcode_official_chat::installed(&home)?
            {
                crate::plugins::builtin::mcode_official_chat::clear_preference(&instance_dir)?;
            }
            return Err(format!(
                "{error}；接线回退结果：{}",
                describe_outcome(&cleanup)
            ));
        }
        if let Err(error) =
            crate::plugins::builtin::mcode_official_chat::save_preference(&instance_dir, true)
        {
            let cleanup = if previous == Some(true) {
                Ok(())
            } else {
                crate::plugins::builtin::mcode_official_chat::remove(&home)
            };
            return Err(format!(
                "{error}；撤回插件接线结果：{}",
                describe_outcome(&cleanup)
            ));
        }
    } else if previous.is_some() || crate::plugins::builtin::mcode_official_chat::installed(&home)?
    {
        crate::plugins::builtin::mcode_official_chat::save_preference(&instance_dir, false)?;
        crate::plugins::builtin::mcode_official_chat::remove(&home)?;
    } else {
        return Err("此实例尚未由 dsh-xlink 管理官网对话引用，未修改现有插件".into());
    }
    Ok(())
}

pub fn upgrade_ponytail(
    instance_id: &str,
    source: Option<&Path>,
    progress: &mut dyn FnMut(&str),
) -> Result<bool, String> {
    let _start = crate::lock(start_lock());
    let _install = crate::kernel::mcode_install::install_lock()?;
    if crate::lock(running()).is_some() {
        return Err("请先停止 MiniMax 工作台，再更新 Ponytail".into());
    }
    let config = load_config()?.ok_or("请先配置 MiniMax 实例")?;
    if config.instance_id != instance_id
        || configured_instance_id()?.as_deref() != Some(instance_id)
    {
        return Err("MiniMax 实例已改变，请刷新页面后重试".into());
    }
    if stale_pid(&config)?.is_some() {
        return Err("无法确认 MiniMax 旧进程已退出，请先检查".into());
    }
    if ponytail_preference(&config)? != Some(true) {
        return Err("请先授权 MiniMax 使用 Ponytail".into());
    }
    let source = source.ok_or("Ponytail 内置资源不可用，请重新安装应用")?;
    let home = paths::instance_dsh_home(instance::KERNEL_FAMILY_MCODE, instance_id);
    let lease = crate::skills::mcode::acquire_lease(&home).map_err(|error| error.to_string())?;
    crate::plugins::builtin::mcode_ponytail_source::with_latest(&lease, progress, |upstream| {
        crate::plugins::builtin::mcode_ponytail::upgrade(&lease, true, source, upstream)
    })
}

pub fn stop() -> Result<(), String> {
    // 退出流程已置位 `shutdown::begin()`；同样的停止调用在退出路径写 `app_exit`，
    // 用户手动停止写 `user_stop`。两者都是预期 teardown，只是归因标签不同。
    let reason = if crate::shell::shutdown::is_shutting_down() {
        ExpectedExitReason::AppExit
    } else {
        ExpectedExitReason::UserStop
    };
    stop_inner(true, reason)
}

fn stop_inner(acknowledge_forced: bool, reason: ExpectedExitReason) -> Result<(), String> {
    START_GENERATION.fetch_add(1, Ordering::SeqCst);
    let mut guard = crate::lock(running());
    if let Some(active) = guard.as_mut() {
        #[cfg(not(windows))]
        if active.exited && !active.stopped {
            let pid = active.process.id();
            // 根进程没了不代表整棵树没了：脱离进程组的 hook / 终端还在时不能算已停止。
            // 收不到确认就走下面的统一收尾（stop_owned_process），由它如实上报。
            if active.process.owned_tree_empty().unwrap_or(false)
                && lifecycle::process_is_definitely_gone(pid)
                && port_available(active.config.port)
                && port_available(active.config.miniapp_port)
            {
                active.stopped = true;
            }
        }
        if !active.stopped {
            // 主动停止 / 退出应用是预期 teardown：优先用自有 Child try_wait
            // 确认根进程仍在跑，只有查询失败才回退 pid 存活探测；Unknown 不写。
            let active_pid = active.process.id();
            let instance_id = active.config.instance_id.clone();
            let alive = lifecycle_state::stop_target_alive(&mut active.process.child, || {
                lifecycle::process_liveness(active_pid, 0)
            });
            let marked = alive
                && lifecycle_state::mark_expected_exit(
                    MCODE_FAMILY,
                    &instance_id,
                    Some(active_pid),
                    reason,
                );
            // helper 已在停止失败（StillAlive / Unknown）时回滚预期标记，
            // 仍在跑的内核随后若真的崩溃仍按意外退出上报。
            lifecycle::stop_with_expected_exit(
                MCODE_FAMILY,
                &instance_id,
                active_pid,
                marked,
                || stop_owned_process(active, acknowledge_forced),
            )?;
        }
        crate::plugins::builtin::bridge::shutdown(&crate::plugins::builtin::bridge::scope_key(
            instance::KERNEL_FAMILY_MCODE,
            &active.config.instance_id,
        ));
        stop_memory_bridge(active)?;
        if !port_available(active.config.port) || !port_available(active.config.miniapp_port) {
            return Err("MiniMax 进程已停止，但工作台或应用端口仍被占用；保留进程记录，请检查残留进程后重试".into());
        }
        let path =
            paths::instance_pid_file(instance::KERNEL_FAMILY_MCODE, &active.config.instance_id);
        if path.exists() {
            std::fs::remove_file(path)
                .map_err(|error| format!("清理 MiniMax 进程记录失败：{error}"))?;
        }
        remove_process_tree_evidence(&active.config.instance_id);
        if let Some(token) = &active.skill_token {
            finish_skill_reservation(
                &active.config,
                token,
                crate::skills::mcode::StopEvidence::TreeStopped,
            )?;
        }
        *guard = None;
    } else if let Some(config) = load_config()? {
        let path = paths::instance_pid_file(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
        if path.exists() && (!port_available(config.port) || !port_available(config.miniapp_port)) {
            return Err(format!(
                "旧 MiniMax 进程可能仍占用端口 {} 或 {}；请检查端口归属，确认停止后重试",
                config.port, config.miniapp_port
            ));
        }
    }
    // 工作台停止后收回插件回环桥（令牌随之作废）。留到下次启动换代也行，
    // 但那意味着「停止」之后本机仍有一个可被旧令牌访问的监听。
    let instance_id = guard
        .as_ref()
        .map(|active| active.config.instance_id.clone())
        .or_else(|| {
            load_config()
                .ok()
                .flatten()
                .map(|config| config.instance_id)
        });
    if let Some(id) = instance_id {
        crate::plugins::builtin::bridge::shutdown(&crate::plugins::builtin::bridge::scope_key(
            instance::KERNEL_FAMILY_MCODE,
            &id,
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn revoked_skill_copy_conflict_aborts_start_preparation() {
        let root = std::env::temp_dir().join(format!(
            "xlink-mcode-skill-revoke-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let guard = crate::tests::scoped_xlink_home(&root);
        crate::skills::mcode::enroll_fresh("skill-revoke").unwrap();
        let home = paths::instance_dsh_home("mcode", "skill-revoke");
        let store = paths::skills_store_root();
        std::fs::create_dir_all(store.join("package")).unwrap();
        std::fs::write(
            store.join("package/skill.md"),
            "---\nname: sample\ndescription: fixture\n---\noriginal\n",
        )
        .unwrap();
        let mut document = serde_json::json!({"schemaVersion":1,"items":[{
            "id":"package","name":"package","origin":"local","source":"fixture",
            "installed_version":"1","mode":"copy","actual_mode":"copy","pinned":true,
            "installed_at":"1","updated_at":"1","skills":[{"name":"sample","description":"fixture","path":"skill.md","enabled":true,"mcode_enabled":true}]
        }]});
        std::fs::write(
            store.join("store.json"),
            serde_json::to_vec(&document).unwrap(),
        )
        .unwrap();
        let lease = crate::skills::mcode::acquire_lease(&home).unwrap();
        reconcile_start_skills(&lease, &mut |_| {}).unwrap();
        let target = home.join("skills/sample/SKILL.md");
        // 用户修改过副本：撤销时不能覆盖/删除它，也不能继续加载它。
        std::fs::write(&target, "user modified old skill").unwrap();
        document["items"][0]["skills"][0]["mcode_enabled"] = false.into();
        std::fs::write(
            store.join("store.json"),
            serde_json::to_vec(&document).unwrap(),
        )
        .unwrap();
        let mut progress = Vec::new();
        let error = reconcile_start_skills(&lease, &mut |line| progress.push(line.to_string()))
            .unwrap_err();
        assert!(
            error.contains("已取消启动") && error.contains("日志目录"),
            "{error}"
        );
        assert_eq!(progress, vec![error]);
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "user modified old skill"
        );
        assert!(!crate::skills::mcode::running_path(&home).exists());
        // 同时钉生产接线：不能只测试 helper 而让 start 吞掉错误。
        let source = include_str!("mcode_service.rs");
        assert!(source.contains(&["reconcile_start_skills(&lease, progress)", "?;"].concat()));
        drop(lease);
        drop(guard);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn pending_builtin_bridge_is_revoked_on_failed_preparation() {
        let home = std::env::temp_dir().join(format!(
            "xlink-mcode-pending-bridge-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&home).unwrap();
        let guard = crate::tests::scoped_xlink_home(&home);
        let scope = crate::plugins::builtin::bridge::scope_key(
            instance::KERNEL_FAMILY_MCODE,
            "pending-test",
        );
        crate::plugins::builtin::bridge::launch(&home, &scope).unwrap();
        {
            let _pending = PendingBuiltinBridge(Some(scope.clone()));
        }
        assert!(!crate::plugins::builtin::bridge::shutdown(&scope));
        drop(guard);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn official_chat_cannot_be_enabled_while_minimax_side_is_paused() {
        let root = std::env::temp_dir().join(format!(
            "xlink-mcode-chat-paused-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let guard = crate::tests::scoped_xlink_home(&root);
        let config = new_test_config();
        ensure_registered(&config, true).unwrap();
        save_config(&config).unwrap();

        let error = set_official_chat(&config.instance_id, true, None).unwrap_err();
        assert!(error.contains("暂时停用"), "{error}");
        let instance_dir = paths::instance_dir(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
        assert_eq!(
            crate::plugins::builtin::mcode_official_chat::read_preference(&instance_dir).unwrap(),
            None,
            "暂停期间不能留下新的接入意图"
        );
        // 钉生产接线：启动路径必须按停用开关走，而不是只在命令层拒绝。
        let source = include_str!("mcode_service.rs");
        assert!(source.contains(
            "let official_chat = if !crate::plugins::builtin::mcode_official_chat::MINIMAX_ENABLED"
        ));
        drop(guard);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn official_chat_revocation_does_not_require_installed_kernel() {
        let root = std::env::temp_dir().join(format!(
            "xlink-mcode-chat-revoke-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let guard = crate::tests::scoped_xlink_home(&root);
        let config = new_test_config();
        ensure_registered(&config, true).unwrap();
        save_config(&config).unwrap();
        let instance_dir = paths::instance_dir(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
        let home = paths::instance_dsh_home(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
        let source = root.join("source");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("test.txt"), "original").unwrap();
        crate::plugins::builtin::mcode_official_chat::install(&source, &home).unwrap();
        crate::plugins::builtin::mcode_official_chat::save_preference(&instance_dir, true).unwrap();

        let plugin = home.join("plugins/xlink-official-chat/test.txt");
        std::fs::write(&plugin, "user edit").unwrap();
        let view = status().unwrap();
        assert_eq!(view.official_chat_enabled, Some(true));
        assert!(view.official_chat_recoverable);
        assert!(set_official_chat(&config.instance_id, false, None).is_err());
        assert_eq!(
            crate::plugins::builtin::mcode_official_chat::read_preference(&instance_dir).unwrap(),
            Some(false)
        );
        assert_eq!(std::fs::read_to_string(&plugin).unwrap(), "user edit");
        let view = status().unwrap();
        assert_eq!(view.official_chat_enabled, Some(false));
        assert!(view.official_chat_error.unwrap().contains("已修改"));
        std::fs::write(&plugin, "original").unwrap();
        set_official_chat(&config.instance_id, false, None).unwrap();
        assert!(!plugin.exists());
        drop(guard);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn version_gate_is_numeric_and_tolerates_v_and_prerelease_suffixes() {
        assert!(version_at_least(Some("0.1.7"), "0.1.7"));
        assert!(version_at_least(Some("v0.1.8"), "0.1.7"));
        assert!(
            version_at_least(Some("0.1.10"), "0.1.7"),
            "按数字段比，不是字符串比"
        );
        assert!(version_at_least(Some("0.1.7-rc.1"), "0.1.7"));
        assert!(!version_at_least(Some("0.1.6"), "0.1.7"));
        assert!(!version_at_least(None, "0.1.7"));
        assert!(!version_at_least(Some("garbage"), "0.1.7"));
    }

    fn exited_test_pid() -> u32 {
        let mut child = if cfg!(windows) {
            std::process::Command::new("cmd")
                .args(["/C", "exit", "0"])
                .spawn()
                .unwrap()
        } else {
            std::process::Command::new("true").spawn().unwrap()
        };
        let pid = child.id();
        child.wait().unwrap();
        pid
    }

    #[test]
    fn clears_a_residual_migration_lock_and_touches_nothing_else() {
        let home = std::env::temp_dir().join(format!(
            "xlink-mcode-lock-test-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("config.yaml"), "provider: {}").unwrap();
        std::fs::create_dir_all(data_lock_path(&home)).unwrap();

        clear_stale_data_lock(&home);

        assert!(
            !data_lock_path(&home).exists(),
            "上一次强制停止留下的 home.lock 必须被清掉，否则下一次启动的迁移会 ELOCKED"
        );
        assert!(
            home.join("config.yaml").exists(),
            "清理只许动锁，不许碰实例内其它状态"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn recovery_rejects_changed_or_uncertain_records_and_busy_ports() {
        let root = std::env::temp_dir().join(format!(
            "xlink-recovery-scope-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let guard = crate::tests::scoped_xlink_home(&root);
        let config = new_test_config();
        ensure_registered(&config, true).unwrap();
        save_config(&config).unwrap();
        let home = paths::instance_dsh_home(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
        let marker = crate::skills::mcode::running_path(&home);
        let pid_path = paths::instance_pid_file(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
        let old_pid = exited_test_pid();
        let marker_data = |nonce: &str, owner| {
            format!(r#"{{"nonce":"{nonce}","generation":1,"owner_pid":{owner}}}"#)
        };
        std::fs::write(&marker, marker_data(&"a".repeat(32), old_pid)).unwrap();
        instance::write_pid(
            instance::KERNEL_FAMILY_MCODE,
            &config.instance_id,
            old_pid,
            config.port,
        )
        .unwrap();
        std::fs::write(home.join("keep"), b"user data").unwrap();
        let snapshot = recovery_snapshot(&config).unwrap().unwrap();

        assert!(discard_run_record("other-instance", &snapshot).is_err());
        let lock = crate::lock(start_lock());
        assert!(discard_run_record(&config.instance_id, &snapshot).is_err());
        drop(lock);
        std::fs::write(&marker, marker_data(&"b".repeat(32), old_pid)).unwrap();
        assert!(discard_run_record(&config.instance_id, &snapshot).is_err());
        assert!(pid_path.exists() && marker.exists());
        std::fs::write(&marker, marker_data(&"a".repeat(32), old_pid)).unwrap();

        let listener = TcpListener::bind(("127.0.0.1", config.miniapp_port)).unwrap();
        assert!(discard_run_record(&config.instance_id, &snapshot).is_err());
        assert!(pid_path.exists() && marker.exists());
        drop(listener);

        std::fs::write(&marker, marker_data(&"a".repeat(32), std::process::id())).unwrap();
        let live_snapshot = recovery_snapshot(&config).unwrap().unwrap();
        assert!(discard_run_record(&config.instance_id, &live_snapshot).is_err());
        assert!(pid_path.exists() && marker.exists());
        std::fs::write(&marker, b"broken").unwrap();
        let corrupt_snapshot = recovery_snapshot(&config).unwrap().unwrap();
        assert!(discard_run_record(&config.instance_id, &corrupt_snapshot).is_err());
        assert_eq!(std::fs::read(&marker).unwrap(), b"broken");
        assert!(pid_path.exists());
        std::fs::write(&marker, marker_data(&"a".repeat(32), old_pid)).unwrap();
        std::fs::write(&pid_path, b"broken pid").unwrap();
        let view = status().unwrap();
        assert!(view.stop_required && view.recovery_snapshot.is_some());
        assert!(view.error.unwrap().contains("损坏"));
        assert!(discard_run_record(&config.instance_id, &view.recovery_snapshot.unwrap()).is_err());
        assert_eq!(std::fs::read(&pid_path).unwrap(), b"broken pid");
        assert!(marker.exists());

        instance::write_pid(
            instance::KERNEL_FAMILY_MCODE,
            &config.instance_id,
            std::process::id(),
            config.port,
        )
        .unwrap();
        let live_snapshot = recovery_snapshot(&config).unwrap().unwrap();
        assert!(discard_run_record(&config.instance_id, &live_snapshot).is_err());
        assert!(pid_path.exists() && marker.exists());
        std::fs::write(
            &pid_path,
            format!("{old_pid} {} unknown-shell\n", config.port),
        )
        .unwrap();
        let unknown_snapshot = recovery_snapshot(&config).unwrap().unwrap();
        assert!(discard_run_record(&config.instance_id, &unknown_snapshot).is_err());
        assert!(pid_path.exists() && marker.exists());
        let extended = format!(
            "{old_pid} {} {} extra\n",
            config.port,
            settings::current_mode().as_str()
        );
        std::fs::write(&pid_path, &extended).unwrap();
        let unknown_snapshot = recovery_snapshot(&config).unwrap().unwrap();
        assert!(discard_run_record(&config.instance_id, &unknown_snapshot).is_err());
        assert_eq!(std::fs::read_to_string(&pid_path).unwrap(), extended);
        assert!(marker.exists());
        instance::write_pid(
            instance::KERNEL_FAMILY_MCODE,
            &config.instance_id,
            old_pid,
            config.port,
        )
        .unwrap();

        assert_eq!(
            discard_run_record(&config.instance_id, &snapshot).unwrap(),
            Some(old_pid)
        );
        assert!(!pid_path.exists() && !marker.exists());
        assert_eq!(std::fs::read(home.join("keep")).unwrap(), b"user data");
        drop(guard);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn start_rejects_stale_reservation_before_node_and_package_preparation() {
        let root = std::env::temp_dir().join(format!(
            "xlink-mcode-start-reservation-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let guard = crate::tests::scoped_xlink_home(&root);
        let mut config = new_test_config();
        ensure_registered(&config, true).unwrap();
        config.configured_node_path = Some(root.join("missing-node"));
        config.configured_package_path = Some(root.join("missing-package"));
        save_config(&config).unwrap();
        let home = paths::instance_dsh_home(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
        let lease = crate::skills::mcode::acquire_lease(&home).unwrap();
        crate::skills::mcode::arm_start(&lease, 1).unwrap();
        drop(lease);
        let marker = home.join(".xlink-mcode-lifecycle/running");
        let saved = std::fs::read(&marker).unwrap();
        let mut messages = Vec::new();
        let error = start(None, None, None, &mut |message| {
            messages.push(message.to_string())
        })
        .unwrap_err();
        assert!(
            error.contains("概览页") && error.contains("重启电脑"),
            "{error}"
        );
        assert!(!messages.iter().any(|message| message.contains("正在准备")));
        assert_eq!(std::fs::read(&marker).unwrap(), saved);
        assert!(
            !paths::instance_pid_file(instance::KERNEL_FAMILY_MCODE, &config.instance_id).exists()
        );
        drop(guard);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stale_reservation_keeps_ponytail_authorization_unchanged() {
        let root = std::env::temp_dir().join(format!(
            "xlink-mcode-ponytail-reservation-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let guard = crate::tests::scoped_xlink_home(&root);
        let config = new_test_config();
        ensure_registered(&config, true).unwrap();
        save_config(&config).unwrap();
        let home = paths::instance_dsh_home(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
        let lease = crate::skills::mcode::acquire_lease(&home).unwrap();
        crate::skills::mcode::arm_start(&lease, 1).unwrap();
        drop(lease);
        let marker = crate::skills::mcode::running_path(&home);
        let saved = std::fs::read(&marker).unwrap();
        let view = status().unwrap();
        assert!(view.recovery_snapshot.is_some() && view.stop_required);
        assert_eq!(view.stale_pid, None);
        for previous in [None, Some(false), Some(true)] {
            if let Some(enabled) = previous {
                save_ponytail_preference(&config, enabled).unwrap();
            }
            for enabled in [true, false] {
                let error =
                    set_ponytail(&config.instance_id, enabled, None, &mut |_| {}).unwrap_err();
                assert!(
                    error.contains("概览页") && error.contains("重启电脑"),
                    "{error}"
                );
                assert!(!error.contains("回退"));
                assert_eq!(ponytail_preference(&config).unwrap(), previous);
                assert_eq!(std::fs::read(&marker).unwrap(), saved);
            }
        }
        drop(guard);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_ponytail_enable_keeps_disabled_intent_when_owned_or_rollback_fails() {
        let root = std::env::temp_dir().join(format!(
            "xlink-mcode-ponytail-intent-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let guard = crate::tests::scoped_xlink_home(&root);
        let config = new_test_config();
        ensure_registered(&config, true).unwrap();
        save_config(&config).unwrap();
        let home = paths::instance_dsh_home(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
        let owner = home.join(".xlink-ponytail-owner.json");
        let owner_bytes = format!(
            "{{\"nonce\":\"{}\",\"digest\":\"{}\"}}",
            "a".repeat(32),
            "b".repeat(64)
        );
        std::fs::write(&owner, owner_bytes.as_bytes()).unwrap();
        assert!(set_ponytail(&config.instance_id, true, None, &mut |_| {}).is_err());
        assert_eq!(ponytail_preference(&config).unwrap(), Some(false));
        assert_eq!(std::fs::read(&owner).unwrap(), owner_bytes.as_bytes());

        std::fs::remove_file(&owner).unwrap();
        std::fs::remove_file(ponytail_path(&config)).unwrap();
        let existing = home.join("plugins/xlink-ponytail");
        std::fs::create_dir_all(&existing).unwrap();
        std::fs::write(existing.join("keep"), b"user content").unwrap();
        assert!(set_ponytail(&config.instance_id, true, None, &mut |_| {}).is_err());
        assert_eq!(ponytail_preference(&config).unwrap(), Some(false));
        assert_eq!(
            std::fs::read(existing.join("keep")).unwrap(),
            b"user content"
        );
        drop(guard);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn configured_instance_is_read_only_and_requires_consistent_registry_and_record() {
        let home = std::env::temp_dir().join(format!(
            "xlink-mcode-identity-test-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&home).unwrap();
        let guard = crate::tests::scoped_xlink_home(&home);
        assert_eq!(configured_instance_id().unwrap(), None);
        let config = new_test_config();
        save_config(&config).unwrap();
        assert!(
            configured_instance_id().is_err(),
            "unregistered config must not be adopted"
        );
        ensure_registered(&config, false).unwrap();
        assert_eq!(
            configured_instance_id().unwrap(),
            Some(config.instance_id.clone())
        );
        let path = paths::instance_record_file(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
        let mut record =
            instance::load_record_from_disk(instance::KERNEL_FAMILY_MCODE, &config.instance_id)
                .unwrap();
        record.port = if config.port == u16::MAX {
            config.port - 1
        } else {
            config.port + 1
        };
        std::fs::write(path, serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(
            configured_instance_id().is_err(),
            "mismatched record must not be accepted"
        );
        drop(guard);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn shorter_ids_preserve_old_configured_instance_ids() {
        let home = std::env::temp_dir().join(format!(
            "xlink-mcode-id-test-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&home).expect("temporary home");
        let guard = crate::tests::scoped_xlink_home(&home);
        let mut config = new_test_config();
        assert_eq!(config.instance_id.len(), 28);
        assert!(config.instance_id.starts_with("mcode-"));
        assert!(config.instance_id[6..]
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'));
        config.instance_id = "mcode-0123456789abcdef0123456789abcdef".into();
        save_config(&config).expect("save legacy config");
        assert_eq!(
            load_config()
                .expect("read config")
                .expect("present")
                .instance_id,
            config.instance_id
        );
        drop(guard);
        std::fs::remove_dir_all(home).expect("remove temporary home");
    }

    #[test]
    fn mcode_readiness_wait_extends_on_progress_but_caps_total_wait() {
        let mut wait = readiness_wait();
        assert!(!wait.stalled(119_999));
        assert!(wait.stalled(120_000));
        // 每 100 秒都有日志进度：超过 120 秒仍保留，但到 15 分钟总上限必须超时。
        for now in (100_000..=900_000).step_by(100_000) {
            wait.observe(now, true);
            if now < 900_000 {
                assert!(
                    !wait.stalled(now),
                    "持续有进度时不应在总上限前超时 now={now}"
                );
            }
        }
        assert!(
            wait.stalled(900_000),
            "日志一直增长的内核到 15 分钟总上限也必须结束等待，不能无限续命"
        );
    }

    #[test]
    fn cancelled_start_keeps_last_incident_and_pending_crash_untouched() {
        let root = std::env::temp_dir().join(format!(
            "xlink-mcode-cancel-incident-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&root).expect("temp home");
        let guard = crate::tests::scoped_xlink_home(&root);
        let _config = test_config();
        let data_dir = lifecycle::data_dir(instance::KERNEL_FAMILY_DSH);
        std::fs::create_dir_all(&data_dir).expect("data dir");
        let incident = |message: &str, cause: &str| crate::diagnostics::guard::Incident {
            recovered: false,
            safe_mode: false,
            message: message.to_string(),
            suspects: Vec::new(),
            attempts: Vec::new(),
            log_tail: String::new(),
            log_path: String::new(),
            hint: None,
            at: 1,
            cause: cause.to_string(),
            health: None,
            run_id: None,
            reason_code: None,
            failure_stage: None,
            prior_crash: None,
            crash_notified: false,
        };
        crate::diagnostics::startup_run::save_incident(
            &data_dir,
            &incident("原本的失败事故", "env"),
        );
        crate::diagnostics::startup_run::save_pending_crash(
            &data_dir,
            &incident("上一轮内核崩溃", "crash"),
        );
        for error in [
            "MiniMax 启动已取消",
            "壳正在退出，已取消 MiniMax 启动",
            "MiniMax 启动代次已改变",
            "壳正在退出，MiniMax 启动已取消；技能运行占位清理失败：busy",
        ] {
            record_failed_start(error, "");
            let loaded =
                crate::diagnostics::startup_run::load_incident(&data_dir).expect("原事故必须保留");
            assert_eq!(
                loaded.message, "原本的失败事故",
                "取消不是失败事故，不得覆盖 last-incident：{error}"
            );
            assert_eq!(loaded.cause, "env", "{error}");
            assert_eq!(
                crate::diagnostics::startup_run::load_pending_crash(&data_dir)
                    .as_ref()
                    .map(|item| item.message.as_str()),
                Some("上一轮内核崩溃"),
                "取消不得消费 pending 崩溃摘要：{error}"
            );
        }
        // 真实失败仍然落事故并挂上 pending 摘要（只 peek、不消费）。
        record_failed_start("端口 3090 已被其它进程占用，无法启动工作台", "");
        let loaded =
            crate::diagnostics::startup_run::load_incident(&data_dir).expect("真实失败必须写事故");
        assert_eq!(loaded.reason_code.as_deref(), Some("port_busy"));
        assert_eq!(
            loaded
                .prior_crash
                .as_ref()
                .map(|prior| prior.message.as_str()),
            Some("上一轮内核崩溃")
        );
        assert!(
            crate::diagnostics::startup_run::load_pending_crash(&data_dir).is_some(),
            "失败事故只读取 pending，成功启动才消费"
        );
        drop(guard);
        std::fs::remove_dir_all(root).expect("remove temp home");
    }

    #[test]
    fn status_reconcile_defers_while_same_instance_is_still_starting() {
        assert!(should_defer_status_reconcile(
            Some(("mcode-a", false, false, false)),
            "mcode-a"
        ));
        assert!(!should_defer_status_reconcile(
            Some(("mcode-a", true, false, false)),
            "mcode-a"
        ));
        assert!(!should_defer_status_reconcile(
            Some(("mcode-a", false, true, false)),
            "mcode-a"
        ));
        assert!(!should_defer_status_reconcile(
            Some(("mcode-b", false, false, false)),
            "mcode-a"
        ));
        assert!(
            !should_defer_status_reconcile(Some(("mcode-a", false, false, true)), "mcode-a"),
            "根进程已退出（清理残留失败）后不再豁免：残留进程随后崩溃仍要能上报"
        );
        assert!(!should_defer_status_reconcile(None, "mcode-a"));
    }

    #[test]
    fn first_run_failure_uses_generated_instance_id_before_config_is_saved() {
        let root = std::env::temp_dir().join(format!(
            "xlink-mcode-first-run-incident-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&root).expect("temp home");
        let guard = crate::tests::scoped_xlink_home(&root);
        let data_dir = lifecycle::data_dir(instance::KERNEL_FAMILY_DSH);
        std::fs::create_dir_all(&data_dir).expect("data dir");
        assert!(
            load_config().expect("load config").is_none(),
            "首次启动前配置尚未保存"
        );
        record_failed_start("没有可用的 Node.js，请选择安装位置", "mcode-first-run");
        let loaded = crate::diagnostics::startup_run::load_incident(&data_dir)
            .expect("首次启动失败也必须写事故");
        assert_eq!(loaded.cause, "env");
        assert_eq!(loaded.reason_code.as_deref(), Some("node_missing"));
        assert_eq!(loaded.failure_stage.as_deref(), Some("detect-node"));
        assert!(loaded
            .attempts
            .iter()
            .any(|item| item.contains("mcode-first-run")));
        drop(guard);
        std::fs::remove_dir_all(root).expect("remove temp home");
    }

    #[test]
    fn stop_cancels_preparation_and_serializes_with_spawn() {
        use std::sync::mpsc;

        let home = std::env::temp_dir().join(format!(
            "xlink-mcode-cancel-test-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&home).expect("temporary home");
        let guard = crate::tests::scoped_xlink_home(&home);
        let generation = START_GENERATION.load(Ordering::SeqCst);
        let (prepared_tx, prepared_rx) = mpsc::channel();
        let (continue_tx, continue_rx) = mpsc::channel();
        let starter = std::thread::spawn(move || {
            prepared_tx.send(()).unwrap();
            continue_rx.recv().unwrap();
            with_current_start(generation, |_| ()).is_err()
        });
        prepared_rx.recv().unwrap();
        stop().expect("stop while preparing");
        continue_tx.send(()).unwrap();
        assert!(
            starter.join().unwrap(),
            "cancelled preparation must not spawn"
        );

        let generation = START_GENERATION.load(Ordering::SeqCst);
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let starter = std::thread::spawn(move || {
            with_current_start(generation, |_| {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            })
            .unwrap();
        });
        entered_rx.recv().unwrap();
        let (stopped_tx, stopped_rx) = mpsc::channel();
        let stopper = std::thread::spawn(move || stopped_tx.send(stop()).unwrap());
        assert!(
            stopped_rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "stop must wait for in-flight spawn publication"
        );
        release_tx.send(()).unwrap();
        starter.join().unwrap();
        stopped_rx
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        stopper.join().unwrap();
        drop(guard);
        std::fs::remove_dir_all(home).expect("remove temporary home");
    }

    #[test]
    fn exit_probe_treats_busy_corrupt_and_recorded_state_conservatively() {
        let home = std::env::temp_dir().join(format!(
            "xlink-mcode-exit-test-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&home).unwrap();
        let guard = crate::tests::scoped_xlink_home(&home);
        assert_eq!(exit_state(), McodeExitState::Idle);

        let start = crate::lock(start_lock());
        assert_eq!(
            exit_state(),
            McodeExitState::Running,
            "a start in progress must be treated as active"
        );
        drop(start);
        let active = crate::lock(running());
        assert_eq!(
            exit_state(),
            McodeExitState::Running,
            "a busy runtime must be treated as active"
        );
        drop(active);

        let config = new_test_config();
        save_config(&config).unwrap();
        assert_eq!(exit_state(), McodeExitState::Idle);
        let pid = paths::instance_pid_file(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
        std::fs::create_dir_all(pid.parent().unwrap()).unwrap();
        std::fs::write(&pid, b"unrecognized record").unwrap();
        assert_eq!(
            exit_state(),
            McodeExitState::StaleRecord,
            "even a corrupt PID record must be reported as a stale record"
        );
        std::fs::remove_file(pid).unwrap();
        std::fs::write(config_path(), b"invalid").unwrap();
        assert_eq!(
            exit_state(),
            McodeExitState::Running,
            "corrupt configuration must not be ignored"
        );
        drop(guard);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn stop_preserves_a_stale_record_even_when_the_ports_are_free() {
        let home = std::env::temp_dir().join(format!(
            "xlink-mcode-stale-exit-test-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&home).unwrap();
        let guard = crate::tests::scoped_xlink_home(&home);
        let config = test_config();
        let pid_path = paths::instance_pid_file(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
        instance::write_pid(
            instance::KERNEL_FAMILY_MCODE,
            &config.instance_id,
            u32::MAX,
            config.port,
        )
        .expect("stale pid record");

        assert_eq!(exit_state(), McodeExitState::StaleRecord);
        stop().expect("无受管进程时允许退出");
        assert!(pid_path.exists(), "空端口不能证明进程树已退出");
        assert_eq!(exit_state(), McodeExitState::StaleRecord);

        // 端口仍被占：如实报错，记录保留（不能替用户认领端口）。
        instance::write_pid(
            instance::KERNEL_FAMILY_MCODE,
            &config.instance_id,
            u32::MAX,
            config.port,
        )
        .expect("stale pid record");
        let listener = TcpListener::bind(("127.0.0.1", config.port)).expect("hold port");
        let err = stop().expect_err("端口被占时必须如实报错");
        assert!(err.contains("仍占用端口"), "{err}");
        assert!(pid_path.exists(), "报错时记录必须保留");
        drop(listener);
        drop(guard);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn port_available_treats_a_listening_port_as_occupied() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        assert!(
            !port_available(port),
            "被监听的端口不能算空闲——否则停止后会把残留进程当成还在跑"
        );
        drop(listener);
        // 释放后端口算空闲（Windows 的 TCP 表可能滞后一拍，给它一点时间）。
        let deadline = Instant::now() + Duration::from_secs(2);
        while !port_available(port) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(port_available(port), "释放后的端口应算空闲");
    }

    #[cfg(windows)]
    #[test]
    fn exit_probe_does_not_invoke_slow_node_detection() {
        let home = std::env::temp_dir().join(format!(
            "xlink-mcode-exit-node-test-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&home).unwrap();
        let guard = crate::tests::scoped_xlink_home(&home);
        let node = home.join("slow-node.cmd");
        let marker = home.join("node-invoked");
        std::fs::write(
            &node,
            b"@echo off\r\n>\"%~dp0node-invoked\" echo invoked\r\nping -n 3 127.0.0.1 >nul\r\necho v26.12.0\r\n",
        )
        .unwrap();
        let mut config = new_test_config();
        config.configured_node_path = Some(node.clone());
        config.configured_package_path = Some(home.join("no-package"));
        save_config(&config).unwrap();

        assert_eq!(exit_state(), McodeExitState::Idle);
        assert!(!marker.exists(), "exit confirmation must not run Node");
        assert_eq!(
            crate::node::detect::version_of(&node).as_deref(),
            Some("v26.12.0")
        );
        assert!(
            marker.exists(),
            "the slow Node fixture must actually be executable"
        );
        drop(guard);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn unknown_live_pid_is_kept_and_never_adopted() {
        let home = std::env::temp_dir().join(format!(
            "xlink-mcode-pid-test-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&home).expect("temporary home");
        let guard = crate::tests::scoped_xlink_home(&home);
        let mut config = new_test_config();
        config.configured_package_path = Some(home.join("no-package"));
        config.configured_node_path = Some(home.join("no-node"));
        save_config(&config).unwrap();
        assert!(!status().unwrap().stop_required);
        instance::ensure_instance_dirs(&instance::InstanceRecord::new(
            &config.instance_id,
            instance::KERNEL_FAMILY_MCODE,
            config.port,
            process::epoch_millis(),
        ))
        .expect("instance dirs");
        let pid = std::process::id();
        instance::write_pid(
            instance::KERNEL_FAMILY_MCODE,
            &config.instance_id,
            pid,
            config.port,
        )
        .expect("pid record");
        let view = status().unwrap();
        assert!(!view.running);
        assert!(
            view.stop_required,
            "unknown ownership must keep the stop action available"
        );
        assert_eq!(stale_pid(&config).expect("pid state"), Some(pid));
        assert!(
            paths::instance_pid_file(instance::KERNEL_FAMILY_MCODE, &config.instance_id).exists()
        );
        instance::write_pid(
            instance::KERNEL_FAMILY_MCODE,
            &config.instance_id,
            u32::MAX,
            config.port,
        )
        .expect("stale pid record");
        assert_eq!(stale_pid(&config).expect("stale pid state"), Some(u32::MAX));
        assert!(
            paths::instance_pid_file(instance::KERNEL_FAMILY_MCODE, &config.instance_id).exists()
        );
        drop(guard);
        std::fs::remove_dir_all(home).expect("remove temporary home");
    }

    #[cfg(unix)]
    #[test]
    fn broken_pid_symlink_cannot_be_treated_as_absent() {
        use std::os::unix::fs::symlink;

        let root = std::env::temp_dir().join(format!(
            "xlink-mcode-pid-link-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let guard = crate::tests::scoped_xlink_home(&root);
        let mut config = test_config();
        config.configured_package_path = Some(root.join("no-package"));
        config.configured_node_path = Some(root.join("no-node"));
        save_config(&config).unwrap();
        let pid = paths::instance_pid_file(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
        symlink(root.join("missing-target"), &pid).unwrap();

        assert!(start(None, None, None, &mut |_| {})
            .unwrap_err()
            .contains("不是普通文件"));
        let (port, miniapp_port) = free_ports();
        assert!(save_ports(port, miniapp_port)
            .unwrap_err()
            .contains("不是普通文件"));
        assert!(std::fs::symlink_metadata(&pid)
            .unwrap()
            .file_type()
            .is_symlink());
        drop(guard);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn disabled_skills_still_reserve_instance_in_real_launcher() {
        use std::os::unix::fs::PermissionsExt;

        let root = std::env::temp_dir().join(format!(
            "xlink-real-launcher-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let home_guard = crate::tests::scoped_xlink_home(&root);
        let (found, node) = process::run_capture("which", &["node"]).unwrap();
        assert!(found, "测试需要 Node.js");
        let node = node.trim().replace(char::from(39), "'\\''");
        let wrapper = root.join("node-wrapper");
        std::fs::write(&wrapper, format!("#!/bin/sh\nunset NODE_OPTIONS DSH_XLINK_MCODE_NODE_OPTIONS\nexec '{node}' \"$@\"\n")).unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();

        // 外部安装的上级项目即使与内核清单同名前缀，也不归外壳管理。
        let parent_manifest = root.join("package.json");
        let original = r#"{"name":"dsh-kernel-tools","packageManager":"pnpm@9.0.0"}"#;
        std::fs::write(&parent_manifest, original).unwrap();
        let package = root.join("fake-mcode");
        for dir in [
            "bin",
            "node_modules/better-sqlite3",
            "node_modules/node-pty",
        ] {
            std::fs::create_dir_all(package.join(dir)).unwrap();
        }
        std::fs::write(package.join("package.json"), r#"{"name":"@minimax-webui/minimax-code","version":"0.1.7","bin":{"mcode-webui":"bin/mcode-webui.mjs"}}"#).unwrap();
        std::fs::write(
            package.join("node_modules/better-sqlite3/index.js"),
            "module.exports = class { close() {} };\n",
        )
        .unwrap();
        std::fs::write(
            package.join("node_modules/node-pty/index.js"),
            "module.exports = {};\n",
        )
        .unwrap();
        std::fs::write(
            package.join("bin/mcode-webui.mjs"),
            r#"
import http from 'node:http';
const serve = () => http.createServer((_req, res) => res.end('__WEBUI_CONFIG__'));
serve().listen(Number(process.env.WEBUI_SERVER_PORT), '127.0.0.1');
serve().listen(Number(process.env.WEBUI_MINIAPP_PORT), '127.0.0.1');
"#,
        )
        .unwrap();
        let mut config = new_test_config();
        config.configured_package_path = Some(package);
        config.configured_node_path = Some(wrapper);
        ensure_registered(&config, true).unwrap();
        save_config(&config).unwrap();
        let home = paths::instance_dsh_home(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
        let marker = crate::skills::mcode::running_path(&home);
        let pid = paths::instance_pid_file(instance::KERNEL_FAMILY_MCODE, &config.instance_id);

        struct StopOnDrop(PathBuf);
        impl Drop for StopOnDrop {
            fn drop(&mut self) {
                if stop().is_ok() {
                    let _ = std::fs::remove_dir_all(&self.0);
                }
            }
        }
        let cleanup = StopOnDrop(root.clone());
        assert_eq!(start(None, None, None, &mut |_| {}).unwrap(), config.port);
        assert_eq!(std::fs::read_to_string(parent_manifest).unwrap(), original);
        assert!(marker.exists(), "启动必须留下运行占位");
        assert!(pid.exists());
        let lease = crate::skills::mcode::acquire_lease(&home).unwrap();
        assert!(crate::skills::mcode::offline_home(&lease).is_err());
        drop(lease);
        stop().unwrap();
        assert!(!marker.exists() && !pid.exists());
        drop(cleanup);
        assert!(!root.exists());
        drop(home_guard);
    }

    #[test]
    fn orphaned_reservation_is_visible_and_blocks_start_without_skills() {
        let root = std::env::temp_dir().join(format!(
            "xlink-mcode-orphan-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let guard = crate::tests::scoped_xlink_home(&root);
        let config = new_test_config();
        ensure_registered(&config, true).unwrap();
        save_config(&config).unwrap();
        let home = paths::instance_dsh_home(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
        let marker = home.join(".xlink-mcode-lifecycle/running");
        let old_owner = exited_test_pid();
        std::fs::write(
            &marker,
            format!(
                r#"{{"nonce":"{}","generation":1,"owner_pid":{old_owner}}}"#,
                "a".repeat(32)
            ),
        )
        .unwrap();
        // 占住两个端口：自动打扫只在能证明旧进程树已退出、端口也空着时才动手，
        // 端口被占正是「证明不了」的那条路，占位必须继续可见并挡住启动。
        let _held_ports = [
            std::net::TcpListener::bind(("127.0.0.1", config.port)).unwrap(),
            std::net::TcpListener::bind(("127.0.0.1", config.miniapp_port)).unwrap(),
        ];

        assert!(
            status().unwrap().stop_required,
            "没有 PID 也必须显示运行占位"
        );
        assert_eq!(exit_state(), McodeExitState::StaleRecord);
        assert!(start(None, None, None, &mut |_| {})
            .unwrap_err()
            .contains("运行占位"));
        assert!(marker.exists());
        let (new_port, new_miniapp_port) = free_ports();
        assert!(
            save_ports(new_port, new_miniapp_port).is_err(),
            "旧占位存在时不能更改端口"
        );
        assert!(
            save_installation(None, None).is_err(),
            "旧占位存在时不能更改运行环境"
        );
        assert!(install(
            crate::kernel::mcode_install::default_version().to_string(),
            &mut |_| {}
        )
        .unwrap_err()
        .contains("运行占位"));
        let saved = load_config().unwrap().unwrap();
        assert_eq!(
            (saved.port, saved.miniapp_port),
            (config.port, config.miniapp_port)
        );
        let snapshot = status().unwrap().recovery_snapshot.unwrap();
        // 确认按钮同样只在端口空着时才允许清记录。
        drop(_held_ports);
        assert_eq!(
            discard_run_record(&config.instance_id, &snapshot).unwrap(),
            None
        );
        assert!(!marker.exists());
        assert!(!status().unwrap().stop_required);
        drop(guard);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn discard_run_record_needs_owner_action_and_released_ports() {
        let home = std::env::temp_dir().join(format!(
            "xlink-mcode-discard-test-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&home).expect("temporary home");
        let guard = crate::tests::scoped_xlink_home(&home);
        let config = test_config();
        instance::write_pid(
            instance::KERNEL_FAMILY_MCODE,
            &config.instance_id,
            u32::MAX,
            config.port,
        )
        .expect("stale pid record");
        let pid_path = paths::instance_pid_file(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
        // 先占住端口：自动打扫只在端口空闲时才清记录，否则这条用例在 Windows 上
        // 会在第一次 status() 就把 pid 记录打扫掉。
        let listener = TcpListener::bind(("127.0.0.1", config.port)).expect("hold port");
        assert_eq!(status().unwrap().stale_pid, Some(u32::MAX));
        let snapshot = status().unwrap().recovery_snapshot.unwrap();
        assert!(discard_run_record(&config.instance_id, &snapshot).is_err());
        assert!(pid_path.exists(), "refused cleanup must keep the record");
        drop(listener);

        assert_eq!(
            discard_run_record(&config.instance_id, &snapshot).unwrap(),
            Some(u32::MAX)
        );
        assert!(!pid_path.exists());
        let view = status().unwrap();
        assert_eq!(view.stale_pid, None);
        assert!(!view.stop_required);
        assert!(
            discard_run_record(&config.instance_id, &snapshot).is_err(),
            "a second cleanup has nothing left to remove"
        );
        drop(guard);
        std::fs::remove_dir_all(home).expect("remove temporary home");
    }

    fn free_ports() -> (u16, u16) {
        let port = allocate_port().expect("free port");
        let mut miniapp_port = allocate_port().expect("free app port");
        while miniapp_port == port {
            miniapp_port = allocate_port().expect("free app port");
        }
        (port, miniapp_port)
    }

    /// `new_config` 的测试版：端口换成随机空闲口。用例不能依赖默认端口在本机
    /// 空闲——用户自己可能正跑着 MiniMax 工作台（默认端口就是它的端口）。
    fn new_test_config() -> Config {
        let (port, miniapp_port) = free_ports();
        let mut config = super::new_config().expect("configuration");
        config.port = port;
        config.miniapp_port = miniapp_port;
        config
    }

    /// 每个用例都在自己的临时 home 里先落一份「已登记 + 已保存」的配置，
    /// 拒绝类用例才能断言配置文件一个字节都没动。
    fn test_config() -> Config {
        let config = new_test_config();
        ensure_registered(&config, false).expect("registry");
        save_config(&config).expect("saved config");
        config
    }

    #[test]
    fn new_config_uses_the_default_ports() {
        let config = super::new_config().expect("configuration");
        assert_eq!(config.port, DEFAULT_MCODE_PORT);
        assert_eq!(config.miniapp_port, DEFAULT_MCODE_MINIAPP_PORT);
        assert_ne!(config.port, config.miniapp_port, "两个端口不能相同");
    }

    /// 状态轮询不能派生 node 进程：配置的 Node 版本在保存时就校验并存进配置，
    /// 状态直接读它。这里配一个**不存在的**路径——还能报出版本就说明没去探测它。
    #[test]
    fn status_reports_the_configured_node_version_without_probing() {
        let home = std::env::temp_dir().join(format!(
            "xlink-mcode-node-version-test-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&home).unwrap();
        let guard = crate::tests::scoped_xlink_home(&home);
        let node = home.join("no-such-node");
        let mut config = test_config();
        config.configured_node_path = Some(node.clone());
        config.configured_node_version = Some("24.2.0".into());
        save_config(&config).unwrap();
        let view = status().unwrap();
        assert_eq!(view.node_version.as_deref(), Some("24.2.0"));
        assert_eq!(view.node_path.as_deref(), Some(node.as_path()));
        drop(guard);
        std::fs::remove_dir_all(home).unwrap();
    }

    /// 假 node：每被叫一次就往标记文件追加一行，并报一个版本号。
    #[cfg(windows)]
    fn fake_node(home: &Path, marker: &Path) -> PathBuf {
        let path = home.join("fake-node.cmd");
        std::fs::write(
            &path,
            format!(
                "@echo off\r\n>>\"{}\" echo invoked\r\necho v26.12.0\r\n",
                marker.display()
            ),
        )
        .unwrap();
        path
    }

    #[cfg(not(windows))]
    fn fake_node(home: &Path, marker: &Path) -> PathBuf {
        let path = home.join("fake-node.sh");
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\necho invoked >> \"{}\"\necho v26.12.0\n",
                marker.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// 假 node 被叫过几次。
    fn invocations(marker: &Path) -> usize {
        std::fs::read_to_string(marker)
            .map(|body| body.lines().filter(|line| !line.trim().is_empty()).count())
            .unwrap_or(0)
    }

    /// 老配置只有 Node 路径、没有版本时，状态轮询**只能探测一次**。
    ///
    /// 概览页每 5 秒轮询一次状态；每次都派生 `node --version` 的话，一分钟就是
    /// 十几次进程派生（node 探测有 30 秒超时上限，机器上 node 半卡时整片轮询跟着
    /// 卡住）。这里用一个会被记数的假 node：两次状态查询之后，它只该被叫过一次。
    #[test]
    fn an_old_config_probes_the_node_version_only_once() {
        let home = std::env::temp_dir().join(format!(
            "xlink-mcode-node-probe-once-test-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&home).unwrap();
        let guard = crate::tests::scoped_xlink_home(&home);
        let marker = home.join("node-invoked");
        let node = fake_node(&home, &marker);
        let mut config = test_config();
        config.configured_node_path = Some(node);
        // 老配置：没有 configured_node_version 这一项（它是后加的字段）。
        config.configured_node_version = None;
        save_config(&config).unwrap();

        let first = status().unwrap();
        assert_eq!(first.node_version.as_deref(), Some("v26.12.0"));
        assert_eq!(invocations(&marker), 1, "第一次状态查询应当探测一次");
        let second = status().unwrap();
        assert_eq!(second.node_version.as_deref(), Some("v26.12.0"));
        assert_eq!(
            invocations(&marker),
            1,
            "第二次状态查询必须走缓存，不得再派生 node"
        );
        drop(guard);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn save_ports_rejects_while_running_or_starting_and_keeps_config() {
        let home = std::env::temp_dir().join(format!(
            "xlink-mcode-ports-guard-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&home).unwrap();
        let guard = crate::tests::scoped_xlink_home(&home);
        let config = test_config();
        let (port, miniapp_port) = free_ports();

        // 启动期间端口归属还没定下来：start 锁被占时直接拒绝。
        let start = crate::lock(start_lock());
        assert!(save_ports(port, miniapp_port).is_err());
        drop(start);

        // 运行期由 running 锁保护；「锁被占即视为运行中」与退出探测用例同一判法。
        let active = crate::lock(running());
        assert!(save_ports(port, miniapp_port).is_err());
        drop(active);

        // 无法确认归属的旧进程记录同样拒绝。
        instance::write_pid(
            instance::KERNEL_FAMILY_MCODE,
            &config.instance_id,
            u32::MAX,
            config.port,
        )
        .expect("stale pid record");
        assert!(save_ports(port, miniapp_port).is_err());

        let saved = load_config().expect("config").expect("present");
        assert_eq!(saved.port, config.port);
        assert_eq!(saved.miniapp_port, config.miniapp_port);
        drop(guard);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn save_ports_rejects_invalid_or_duplicate_ports() {
        let home = std::env::temp_dir().join(format!(
            "xlink-mcode-ports-invalid-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&home).unwrap();
        let guard = crate::tests::scoped_xlink_home(&home);
        let config = test_config();
        let (port, miniapp_port) = free_ports();

        assert!(save_ports(0, miniapp_port).is_err(), "0 is not usable");
        assert!(save_ports(1023, miniapp_port).is_err(), "privileged port");
        assert!(save_ports(port, port).is_err(), "the two ports collide");

        let saved = load_config().expect("config").expect("present");
        assert_eq!(saved.port, config.port);
        assert_eq!(saved.miniapp_port, config.miniapp_port);
        drop(guard);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn save_ports_persists_config_and_instance_record_together() {
        let home = std::env::temp_dir().join(format!(
            "xlink-mcode-ports-save-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&home).unwrap();
        let guard = crate::tests::scoped_xlink_home(&home);
        let config = test_config();
        let (port, miniapp_port) = free_ports();

        save_ports(port, miniapp_port).expect("save ports");

        let saved = load_config().expect("config").expect("present");
        assert_eq!((saved.port, saved.miniapp_port), (port, miniapp_port));
        let record =
            instance::load_record_from_disk(instance::KERNEL_FAMILY_MCODE, &config.instance_id)
                .expect("instance record");
        assert_eq!(record.port, port);
        let registry = instance::load_registry().expect("registry");
        assert_eq!(
            registry
                .get(&config.instance_id)
                .expect("registered instance")
                .port,
            port
        );
        assert_eq!(
            configured_instance_id().expect("consistent identity"),
            Some(config.instance_id)
        );
        drop(guard);
        std::fs::remove_dir_all(home).unwrap();
    }

    /// 删除版本与 DSH 内核同一套纪律：当前选用的版本拒绝，其它已装版本删得掉，
    /// 而且只删自己那一层。
    #[test]
    fn remove_version_refuses_the_configured_package_and_deletes_the_rest() {
        let home = std::env::temp_dir().join(format!(
            "xlink-mcode-remove-version-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&home).unwrap();
        let guard = crate::tests::scoped_xlink_home(&home);
        let mut config = test_config();
        let kernels =
            paths::family_runtime_dir(instance::KERNEL_FAMILY_MCODE, settings::current_mode())
                .join("kernels");
        for version in ["0.1.7", "0.1.6"] {
            let package = kernels
                .join(version)
                .join("node_modules/@minimax-webui/minimax-code");
            std::fs::create_dir_all(&package).unwrap();
            std::fs::write(
                package.join("package.json"),
                format!(r#"{{"name":"@minimax-webui/minimax-code","version":"{version}"}}"#),
            )
            .unwrap();
        }
        config.configured_package_path =
            Some(kernels.join("0.1.7/node_modules/@minimax-webui/minimax-code"));
        save_config(&config).unwrap();

        assert!(
            remove_version("0.1.7").unwrap_err().contains("当前使用"),
            "当前选用的版本不许删"
        );
        assert!(remove_version("9.9.9").unwrap_err().contains("未安装"));
        remove_version("0.1.6").expect("未使用的版本应能删除");
        assert!(!kernels.join("0.1.6").exists());
        assert!(kernels.join("0.1.7").exists(), "只许删自己那一层");
        drop(guard);
        std::fs::remove_dir_all(home).unwrap();
    }

    /// R05：MiniMax 的 Node 解析缓存——成功结论命中；失败结论只在短 TTL 内缓存
    /// （系统随后装好 Node 时必须自愈）；reset 让下一次真去探测。
    ///
    /// 合成一个用例：reset 清的是全局缓存，拆成两个并行用例会互相清掉对方刚写
    /// 的条目，失败结论那条就不再是确定性的红。
    #[test]
    fn node_resolution_cache_hits_successes_retries_failures_and_resets() {
        let key = format!("test-node-cache-{:032x}", rand::random::<u128>());
        let mut probes = 0;
        let resolve = |probes: &mut usize, usable: bool| {
            *probes += 1;
            if usable {
                (
                    Some(PathBuf::from("/usr/bin/node")),
                    Some("v24.2.0".to_string()),
                )
            } else {
                (None, None)
            }
        };

        // 成功结论命中缓存。
        for _ in 0..2 {
            let _ = cached_node(key.clone(), || resolve(&mut probes, true));
        }
        assert_eq!(probes, 1, "成功结论应命中缓存");

        // reset 之后下一次必须重新探测。
        reset_node_cache();
        let _ = cached_node(key.clone(), || resolve(&mut probes, true));
        assert_eq!(probes, 2, "reset 之后下一次必须重新探测");

        // 失败结论只缓存一小段时间：TTL 过期后重新探测拿到可用 Node。
        // 测试期 TTL 被压到毫秒级，这里等它过期即可，不用真的等 30 秒。
        let key = format!("test-node-cache-negative-{:032x}", rand::random::<u128>());
        let (path, version) = cached_node(key.clone(), || resolve(&mut probes, false));
        assert_eq!((path, version, probes), (None, None, 3));
        std::thread::sleep(Duration::from_millis(200));
        let (path, version) = cached_node(key.clone(), || resolve(&mut probes, true));
        assert_eq!(probes, 4, "失败的解析结论必须在 TTL 后重新探测");
        assert_eq!(path, Some(PathBuf::from("/usr/bin/node")));
        assert_eq!(version.as_deref(), Some("v24.2.0"));
    }

    /// 上一次壳被强杀留下的运行记录：落盘证据证明进程树已全部退出时，壳自己
    /// 打扫干净，不再让用户为「进程其实都不在了」去做无意义的重启（2026-11-09
    /// 用户要求）。
    ///
    /// 证据名册只有 Unix 有；Windows 依赖 Job 的 `KILL_ON_JOB_CLOSE`，对应路径
    /// 由下面那条没有证据文件的用例覆盖。
    #[cfg(not(windows))]
    #[test]
    fn stale_run_record_with_gone_tree_evidence_is_cleaned_automatically() {
        let root = std::env::temp_dir().join(format!(
            "xlink-mcode-auto-recover-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let _home = crate::tests::scoped_xlink_home(&root);
        let config = new_test_config();
        ensure_registered(&config, true).unwrap();
        save_config(&config).unwrap();
        let pid_file = paths::instance_pid_file(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
        let tree_file =
            paths::instance_process_tree_file(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
        let old_pid = exited_test_pid();
        instance::write_pid(
            instance::KERNEL_FAMILY_MCODE,
            &config.instance_id,
            old_pid,
            config.port,
        )
        .unwrap();
        let owner = crate::kernel::mcode_tree::evidence_owner(
            &config.instance_id,
            config.port,
            settings::current_mode().as_str(),
        );
        std::fs::write(
            &tree_file,
            serde_json::to_vec(&serde_json::json!({
                "version": 1,
                "owner": owner,
                "root": old_pid,
                "procs": [[old_pid, "native", "0.0"]],
            }))
            .unwrap(),
        )
        .unwrap();

        // 全局启动锁可能被并行的其它用例短暂持有：重试到本用例能拿到为止。
        let deadline = Instant::now() + Duration::from_secs(5);
        let summary = loop {
            match try_recover_stale_run_record() {
                Ok(Some(summary)) => break summary,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Ok(None) => panic!("进程树证据核对为空时必须自动清理运行记录"),
                Err(error) => panic!("自动清理运行记录失败：{error}"),
            }
        };
        assert!(summary.contains("自动清理"), "{summary}");
        assert!(!pid_file.exists(), "自动清理后 PID 记录必须删除");
        assert!(!tree_file.exists(), "自动清理后进程树证据必须删除");
        assert!(
            !status().unwrap().stop_required,
            "清理后不应再显示「需停止」"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 名册机制上线前的旧记录没有证据文件：启动器已不在、它那个进程组也已空、
    /// 双端口空闲时自动清理——升级后不必再手动清一次（2026-11-09 用户反馈：
    /// 重启后仍提示「请先重启电脑」，其实没有任何进程在跑）。
    #[test]
    fn stale_run_record_without_evidence_is_cleaned_when_group_is_empty() {
        let root = std::env::temp_dir().join(format!(
            "xlink-mcode-no-evidence-{:032x}",
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let _home = crate::tests::scoped_xlink_home(&root);
        let config = new_test_config();
        ensure_registered(&config, true).unwrap();
        save_config(&config).unwrap();
        let pid_file = paths::instance_pid_file(instance::KERNEL_FAMILY_MCODE, &config.instance_id);
        instance::write_pid(
            instance::KERNEL_FAMILY_MCODE,
            &config.instance_id,
            exited_test_pid(),
            config.port,
        )
        .unwrap();
        // 全局启动锁可能被并行的其它用例短暂持有：重试到本用例能拿到为止。
        let deadline = Instant::now() + Duration::from_secs(5);
        let summary = loop {
            match try_recover_stale_run_record() {
                Ok(Some(summary)) => break summary,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Ok(None) => panic!("旧版记录在进程组已空、端口空闲时必须自动清理"),
                Err(error) => panic!("自动清理旧版记录失败：{error}"),
            }
        };
        assert!(summary.contains("自动清理"), "{summary}");
        assert!(!pid_file.exists(), "自动清理后 PID 记录必须删除");
        assert!(
            !status().unwrap().stop_required,
            "清理后不应再显示「需停止」"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
