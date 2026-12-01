//! CLI 来源校验与 ACP 握手探针。
//!
//! 设计稿 §2.1：只启动用户从官方渠道安装、**用户显式确认的绝对路径**，参数仅为
//! 已核验的 ACP 参数；不接受项目配置、项目目录或前端消息指定可执行程序。版本号
//! 不能证明来源，这里只把它作为显示与排障信息。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::rpc::{AgentChild, Frame, Reply, RpcError};

const VERSION_TIMEOUT: Duration = Duration::from_secs(10);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);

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

/// 在一组目录里找可执行的 CLI。只做文件校验：不执行，也不判断来源。
pub(crate) fn find_in(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    dirs.iter()
        .map(|dir| dir.join(name))
        .find(|path| check_program(&path.to_string_lossy()).is_ok())
}

/// 「重新检测」找不到已保存的路径时做一次发现：先查合并后的 PATH，再查常见安装位。
/// 返回的只是候选——启动官方 CLI 仍然要用户点一下确认（设计稿 §2.1）。
pub(crate) fn locate() -> Option<PathBuf> {
    use std::ffi::OsStr;

    let name = if cfg!(windows) { "agy.exe" } else { "agy" };
    let mut dirs: Vec<PathBuf> =
        std::env::split_paths(OsStr::new(crate::shell::env::merged_path())).collect();
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let home = PathBuf::from(home);
        // GUI 壳从 launchd 拿 PATH，`~/.local/bin` 通常不在里面。
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join("bin"));
    }
    dirs.push(PathBuf::from("/usr/local/bin"));
    dirs.push(PathBuf::from("/opt/homebrew/bin"));
    find_in(&dirs, name)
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
}

/// 起一条短连接做 `initialize`，校验协议与能力后立刻回收。
pub(crate) fn handshake(program: &Path, cwd: &Path) -> Result<AgentHandshake, String> {
    let handler = Arc::new(|frame: &Frame| match frame {
        Frame::Request { method, .. } => Reply::Now(Err(RpcError::unsupported(method))),
        _ => Reply::Later,
    });
    let agent = AgentChild::spawn(program, &super::CLI_ARGS, cwd, handler, Arc::new(|_| {}))?;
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

/// 发送 `initialize`。会话连接与探针共用同一份参数：只声明实际支持的客户端能力
/// （不声明文件系统与终端），服务端据此不会派发 `fs/*` / `terminal/*` 请求。
pub(crate) fn initialize(agent: &AgentChild) -> Result<Value, String> {
    agent
        .request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": { "readTextFile": false, "writeTextFile": false },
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
    }
}

/// ACP 的「需要认证」错误码（-32000）。登录由官方 CLI 自己完成，这里只把它翻译成
/// 一个用户能照着做的状态，绝不接管 OAuth 回调（设计稿 §2.2）。
pub(crate) fn is_auth_required(error: &RpcError) -> bool {
    error.code == -32000
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// 发现只认「可执行文件」：没有执行权限的同名文件、目录都不算候选。
    #[test]
    fn discovery_skips_non_executable_files_and_directories() {
        let root =
            std::env::temp_dir().join(format!("dsh-xlink-acp-locate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).expect("temp dir");
        std::fs::create_dir_all(bin.join("agy")).expect("decoy dir");
        let program = bin.join("agy-real");
        std::fs::write(&program, "#!/bin/sh\nexit 0\n").expect("write");
        let dirs = [bin.clone()];
        assert!(find_in(&dirs, "agy").is_none(), "目录不算候选");
        assert!(
            find_in(&dirs, "agy-real").is_none(),
            "没有执行权限的文件不算候选"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
                .expect("chmod");
            assert_eq!(
                find_in(&dirs, "agy-real").as_deref(),
                Some(program.as_path())
            );
        }
        assert!(find_in(&[root.join("missing")], "agy-real").is_none());
        let _ = std::fs::remove_dir_all(&root);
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
