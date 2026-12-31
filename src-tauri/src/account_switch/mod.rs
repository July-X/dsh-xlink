//! AI 账号自动切换（壳侧 broker、状态、OpenCode 加密库与 Tauri 命令）。

pub(crate) mod broker;
pub(crate) mod catalogs;
pub(crate) mod cmd;
pub(crate) mod opencode_vault;
pub(crate) mod opendesign;
pub(crate) mod state;

pub(crate) const MAX_ACCOUNTS_PER_PROVIDER: usize = 2;

pub(crate) fn max_accounts_error(provider_label: &str) -> String {
    format!(
        "每个厂商最多配置 {} 个账号，请先移除现有 {} 账号后再添加",
        MAX_ACCOUNTS_PER_PROVIDER, provider_label
    )
}
