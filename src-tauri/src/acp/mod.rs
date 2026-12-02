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
pub(crate) mod native;
pub(crate) mod rpc;
pub(crate) mod store;
pub(crate) mod verify;

pub(crate) const DSH_VERSION: &str = "0.2.3-alpha.3";

/// 启动官方 CLI 的固定参数。`--sandbox` 是设计稿 §6 要求的文档化沙箱开关：
/// 不提供 `auto` / `accept-edits` / `--dangerously-skip-permissions` 这类放宽项。
pub(crate) const CLI_ARGS: [&str; 2] = ["acp", "--sandbox"];

#[cfg(test)]
mod live_tests;
#[cfg(test)]
mod stub_tests;
