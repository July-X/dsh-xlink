//! CLI 来源校验与 ACP 握手探针。
//!
//! 设计稿 §2.1：只启动用户从官方渠道安装、**用户显式确认的绝对路径**，参数仅为
//! 已核验的 ACP 参数；不接受项目配置、项目目录或前端消息指定可执行程序。版本号
//! 不能证明来源，这里只把它作为显示与排障信息。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde_json::{json, Value};

use super::rpc::{AgentChild, Frame, Reply, RpcError};

const VERSION_TIMEOUT: Duration = Duration::from_secs(10);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);
const PROCESS_PER_SESSION: &str = "--process-per-session";

pub(super) fn session_args(full_access: bool, isolated: bool) -> Vec<&'static str> {
    let mut args = if full_access {
        super::FULL_ACCESS_ARGS.to_vec()
    } else {
        super::CLI_ARGS.to_vec()
    };
    if isolated {
        args.push(PROCESS_PER_SESSION);
    }
    args
}

fn help_advertises_isolation(help: &str) -> bool {
    help.lines()
        .any(|line| line.split_whitespace().next() == Some(PROCESS_PER_SESSION))
}

pub(super) fn process_per_session(program: &Path) -> bool {
    type CliHelp = (PathBuf, std::time::SystemTime, u64, bool);
    static HELP: OnceLock<Mutex<Option<CliHelp>>> = OnceLock::new();
    let cache = HELP.get_or_init(Mutex::default);
    let Ok(metadata) = program.metadata() else {
        return false;
    };
    let Ok(modified) = metadata.modified() else {
        return false;
    };
    let size = metadata.len();
    if let Some((path, time, len, supported)) = crate::lock(cache).as_ref() {
        if path == program && *time == modified && *len == size {
            return *supported;
        }
    }
    let mut command = crate::shell::process::command_with_path(program);
    command.args(["acp", "--help"]);
    let Ok((true, stdout, stderr)) = crate::shell::process::run_command_capture_with_timeout(
        command,
        "agy acp --help",
        VERSION_TIMEOUT,
    ) else {
        return false;
    };
    let supported = help_advertises_isolation(&stdout) || help_advertises_isolation(&stderr);
    *crate::lock(cache) = Some((program.to_owned(), modified, size, supported));
    supported
}

/// 用户选择的 CLI 路径校验结果。只做「能否安全启动」的判断，不判断来源。
pub(crate) fn check_program(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("尚未选择 CLI 路径".to_string());
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute() {
        return Err("只能使用绝对路径；不接受相对路径、项目配置或消息里指定的程序".to_string());
    }
    let metadata =
        std::fs::metadata(&path).map_err(|_| format!("路径不存在或不可读：{}", path.display()))?;
    if !metadata.is_file() {
        return Err(format!("不是可执行文件：{}", path.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err(format!("没有执行权限：{}", path.display()));
        }
    }
    Ok(path)
}

/// 先查官方安装目录，再查 GUI 壳的 PATH 与常见目录。确认前不执行。
pub(crate) fn discover_program() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let default = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("agy/bin"))
    } else {
        home.as_ref().map(|dir| dir.join(".local/bin"))
    };
    let mut dirs: Vec<_> = default
        .into_iter()
        .chain(std::env::split_paths(crate::shell::env::merged_path()))
        .collect();
    if let Some(home) = home {
        if cfg!(windows) {
            dirs.push(home.join(".local/bin"));
        }
        dirs.push(home.join("bin"));
    }
    #[cfg(unix)]
    dirs.extend([
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/opt/homebrew/bin"),
    ]);
    find_program_in(dirs.into_iter())
}

fn find_program_in(dirs: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    let name = if cfg!(windows) { "agy.exe" } else { "agy" };
    dirs.filter(|dir| dir.is_absolute()).find_map(|dir| {
        let path = dir.join(name);
        check_program(path.to_str()?).ok()
    })
}

/// `--version` 首行，截断到 120 字符。取不到就返回 `None`——版本号只是显示信息，
/// 不能拿来判断来源，也不该因为探测失败把可用路径判死。
pub(crate) fn version(program: &Path) -> Option<String> {
    let mut command = crate::shell::process::command_with_path(program);
    command.arg("--version");
    let (ok, stdout, stderr) = crate::shell::process::run_command_capture_with_timeout(
        command,
        "agy --version",
        VERSION_TIMEOUT,
    )
    .ok()?;
    if !ok {
        return None;
    }
    let line = stdout
        .lines()
        .chain(stderr.lines())
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    Some(line.chars().take(120).collect())
}

/// `initialize` 握手结果。`compatible == false` 表示协议版本不是 1：显式标为不兼容，
/// 不缩能力、不换私有接口（设计稿 §5、§7-P0）。
#[derive(Debug, Clone)]
pub(crate) struct AgentHandshake {
    pub(crate) compatible: bool,
    pub(crate) protocol_version: i64,
    pub(crate) agent_name: Option<String>,
    pub(crate) agent_version: Option<String>,
    pub(crate) load_session: bool,
    pub(crate) resume: bool,
    pub(crate) close: bool,
    pub(crate) fork: bool,
    pub(crate) system_prompt: bool,
}

/// 起一条短连接做 `initialize`，校验协议与能力后立刻回收。
pub(crate) fn handshake(program: &Path, cwd: &Path) -> Result<AgentHandshake, String> {
    let handler = Arc::new(|frame: &Frame| match frame {
        Frame::Request { method, .. } => Reply::Now(Err(RpcError::unsupported(method))),
        _ => Reply::Later,
    });
    let args = session_args(false, process_per_session(program));
    let agent = AgentChild::spawn(program, &args, cwd, handler, Arc::new(|_| {}))?;
    let response = match initialize(&agent) {
        Ok(response) => response,
        Err(error) => {
            agent.close();
            return Err(error);
        }
    };
    let handshake = parse_handshake(&response);
    agent.close();
    Ok(handshake)
}

/// 发送 `initialize`。会话连接与探针共用同一份参数：只声明只读文件系统能力
/// （`fs/read_text_file` / `fs/write_text_file` 由壳按会话项目边界实现），不声明终端。
pub(crate) fn initialize(agent: &AgentChild) -> Result<Value, String> {
    agent
        .request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": { "readTextFile": true, "writeTextFile": true },
                    "terminal": false
                },
                "clientInfo": {
                    "name": "dsh-xlink",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
            Some(HANDSHAKE_TIMEOUT),
        )
        .map_err(|error| format!("initialize 失败：{}", error.message))
}

pub(crate) fn parse_handshake(response: &Value) -> AgentHandshake {
    let capabilities = response
        .get("agentCapabilities")
        .cloned()
        .unwrap_or(Value::Null);
    let session_capabilities = capabilities
        .get("sessionCapabilities")
        .cloned()
        .unwrap_or(Value::Null);
    let supported = |key: &str| {
        session_capabilities
            .get(key)
            .map(|value| !value.is_null())
            .unwrap_or(false)
    };
    AgentHandshake {
        compatible: response.get("protocolVersion").and_then(Value::as_i64) == Some(1),
        protocol_version: response
            .get("protocolVersion")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        agent_name: response
            .get("agentInfo")
            .and_then(|info| info.get("name"))
            .and_then(Value::as_str)
            .map(str::to_string),
        agent_version: response
            .get("agentInfo")
            .and_then(|info| info.get("version"))
            .and_then(Value::as_str)
            .map(str::to_string),
        load_session: capabilities
            .get("loadSession")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        resume: supported("resume"),
        close: supported("close"),
        fork: session_capabilities
            .get("fork")
            .is_some_and(Value::is_object),
        system_prompt: session_capabilities
            .get("systemPrompt")
            .is_some_and(Value::is_object),
    }
}

/// ACP 的「需要认证」错误码（-32000）。登录由官方 CLI 自己完成，这里只把它翻译成
/// 一个用户能照着做的状态，绝不接管 OAuth 回调（设计稿 §2.2）。
pub(crate) fn is_auth_required(error: &RpcError) -> bool {
    error.code == -32000
}

pub(super) fn resume_failure(error: &RpcError, session_id: &str) -> Option<&'static str> {
    match error.code {
        -32002 => Some("binding_missing"),
        -32601 | -32602 => Some("resume_failed"),
        // Older agy used a generic internal error for this specific missing session.
        -32603
            if error
                .message
                .strip_prefix("Failed to read session ")
                .and_then(|message| message.strip_prefix(session_id))
                == Some("; retry, or load it with session/load") =>
        {
            Some("binding_missing")
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_per_session_requires_an_advertised_flag_and_preserves_launch_permissions() {
        assert!(help_advertises_isolation(
            "  --process-per-session  description"
        ));
        for help in [
            "  --worker  Use --process-per-session internally",
            "  --process-per-session-extra  description",
            "  --sandbox  description",
        ] {
            assert!(!help_advertises_isolation(help));
        }
        assert_eq!(session_args(false, false), super::super::CLI_ARGS);
        assert_eq!(
            session_args(false, true),
            ["acp", "--sandbox", PROCESS_PER_SESSION]
        );
        assert_eq!(
            session_args(true, true),
            ["acp", "--dangerously-skip-permissions", PROCESS_PER_SESSION,]
        );
    }

    #[test]
    fn fork_requires_session_capability_object() {
        for capability in [Value::Null, json!(false), json!(true), json!({})] {
            let handshake = parse_handshake(&json!({
                "protocolVersion":1, "agentCapabilities":{"sessionCapabilities":{"fork":capability}}
            }));
            assert_eq!(handshake.fork, capability.is_object());
        }
    }

    #[test]
    fn resume_distinguishes_missing_and_rejected_from_transient_errors() {
        let mut error = RpcError {
            code: -32603,
            message: "Failed to read session old-id; retry, or load it with session/load".into(),
        };
        assert_eq!(resume_failure(&error, "old-id"), Some("binding_missing"));
        assert_eq!(resume_failure(&error, "different-id"), None);
        error.message = "backend unavailable".into();
        assert_eq!(resume_failure(&error, "old-id"), None);
        for (code, expected) in [
            (-32002, Some("binding_missing")),
            (-32601, Some("resume_failed")),
            (-32602, Some("resume_failed")),
            (0, None),
            (-32000, None),
            (-32800, None),
        ] {
            error.code = code;
            assert_eq!(resume_failure(&error, "old-id"), expected);
        }
    }

    #[test]
    fn handshake_reads_capabilities() {
        let response = json!({
            "protocolVersion": 1,
            "agentCapabilities": {
                "loadSession": true,
                "sessionCapabilities": { "resume": {}, "close": {} }
            },
            "agentInfo": { "name": "Antigravity", "version": "1.2.3" }
        });
        let handshake = parse_handshake(&response);
        assert!(handshake.compatible);
        assert!(handshake.load_session && handshake.resume && handshake.close);
        assert_eq!(handshake.agent_name.as_deref(), Some("Antigravity"));
    }

    #[test]
    fn unsupported_version_is_not_compatible() {
        let handshake = parse_handshake(&json!({ "protocolVersion": 2 }));
        assert!(!handshake.compatible);
        assert!(!handshake.load_session && !handshake.resume && !handshake.close);
    }

    #[test]
    fn relative_or_missing_programs_are_rejected() {
        assert!(check_program("agy").is_err());
        assert!(check_program("/definitely/not/here").is_err());
        #[cfg(unix)]
        assert!(check_program("/bin/sh").is_ok());
    }

    #[test]
    fn discovery_uses_the_first_executable_in_absolute_directories() {
        let root = std::env::temp_dir().join(format!("acp-discovery-{}", rand::random::<u64>()));
        let bin = root.join("CLI 安装目录");
        std::fs::create_dir_all(&bin).unwrap();
        let name = if cfg!(windows) { "agy.exe" } else { "agy" };
        let program = bin.join(name);
        std::fs::write(&program, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(find_program_in([bin.clone()].into_iter()).is_none());
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let fallback = root.join(name);
        std::fs::copy(&program, &fallback).unwrap();
        let dirs = || [PathBuf::from("."), bin.clone(), root.clone()].into_iter();
        assert_eq!(find_program_in(dirs()), Some(program.clone()));
        std::fs::remove_file(&program).unwrap();
        std::fs::create_dir(program).unwrap();
        assert_eq!(find_program_in(dirs()), Some(fallback));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn auth_error_detection_is_by_code_only() {
        assert!(is_auth_required(&RpcError {
            code: -32000,
            message: "whatever".to_string(),
        }));
        assert!(!is_auth_required(&RpcError {
            code: -32603,
            message: "please log in".to_string(),
        }));
    }
}
