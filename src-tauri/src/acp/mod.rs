//! Gemini · Antigravity ACP 客户端（实验，默认关闭）。
//!
//! 壳扮演 ACP 客户端：托管用户从官方渠道安装的 `agy` CLI，经 stdio 走 ACP v1
//! JSON-RPC，把流式回复、工具进度与一次性权限请求呈现到「会话」页。设计、账号边界与
//! 验收表见 docs/features/gemini-acp/design.md。
//!
//! 三个子模块按职责分开：
//! - rpc：行分隔 JSON-RPC 与子进程 stdio（坏帧、超时、进程组回收）。
//! - verify：CLI 绝对路径校验、版本探测与 initialize 握手。
//! - store / broker / cmd：会话缓存、会话状态机与 Tauri 命令面。

pub(crate) mod broker;
pub(crate) mod cmd;
pub(crate) mod kernel_compat;
pub(crate) mod mcp;
pub(crate) mod native;
mod pool;
pub(crate) mod rpc;
pub(crate) mod store;
pub(crate) mod verify;
mod workspace_read;

/// 常规启动和环境探测均使用沙箱；完全访问只用于已明确授权的工作台绑定。
pub(crate) const CLI_ARGS: [&str; 2] = ["acp", "--sandbox"];
const FULL_ACCESS_ARGS: [&str; 2] = ["acp", "--dangerously-skip-permissions"];

#[cfg(test)]
mod live_tests;
#[cfg(test)]
mod stub_tests;
