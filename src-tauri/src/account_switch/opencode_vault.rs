//! OpenCode API Key 加密凭据库：`shell/<mode>/account-switch/opencode-keys.bin`。
//! 复用 `openai::vault` 的 XOV1 AES-256-GCM 封装与系统钥匙串文件密钥。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rand::Rng;
use serde::{Deserialize, Serialize};

use crate::openai::vault::{self, GetResult};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OpencodeAccount {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) api_key: String,
    #[serde(default)]
    pub(crate) added_at: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OpencodeAccounts {
    #[serde(default)]
    pub(crate) entries: HashMap<String, OpencodeAccount>,
}

pub(crate) fn vault_file() -> PathBuf {
    super::state::state_dir().join("opencode-keys.bin")
}

pub(crate) fn new_account_id() -> String {
    let mut bytes = [0u8; 8];
    rand::rng().fill_bytes(&mut bytes);
    let mut id = String::from("oc-");
    for b in bytes {
        id.push_str(&format!("{b:02x}"));
    }
    id
}

/// API Key 脱敏：仅保留前缀（若有 `sk-`）与最后 4 位，永不回传或记入日志。
pub(crate) fn mask_api_key(key: &str) -> String {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return "****".to_string();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        let tail: String = chars.iter().rev().take(2).rev().collect();
        return format!("…{tail}");
    }
    let tail: String = chars[chars.len() - 4..].iter().collect();
    if trimmed.starts_with("sk-") {
        format!("sk-…{tail}")
    } else {
        format!("…{tail}")
    }
}

pub(crate) fn load_accounts_with(
    path: &Path,
    mode: &str,
    xlink_home: &Path,
    get: impl Fn(&str, &str) -> GetResult,
) -> Result<OpencodeAccounts, String> {
    if !path.is_file() {
        return Ok(OpencodeAccounts::default());
    }
    let key = vault::load_file_key_with(mode, xlink_home, get, |_, _, _| {
        Err("读取 OpenCode 凭据库不会创建密钥".to_string())
    })?;
    load_accounts(path, &key)
}

pub(crate) fn load_accounts(path: &Path, key_bytes: &[u8; 32]) -> Result<OpencodeAccounts, String> {
    let sealed = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(OpencodeAccounts::default())
        }
        Err(error) => {
            return Err(format!(
                "读 OpenCode 凭据库失败（{}）：{error}",
                path.display()
            ))
        }
    };
    let plain = vault::open(&vault::key_from(key_bytes), &sealed)?;
    serde_json::from_slice(&plain).map_err(|error| format!("OpenCode 凭据库内容损坏：{error}"))
}

pub(crate) fn save_accounts(
    path: &Path,
    key_bytes: &[u8; 32],
    accounts: &OpencodeAccounts,
) -> Result<(), String> {
    let plaintext = serde_json::to_vec(accounts)
        .map_err(|error| format!("序列化 OpenCode 账号失败：{error}"))?;
    let sealed = vault::seal(&vault::key_from(key_bytes), &plaintext);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            format!(
                "创建 OpenCode 凭据目录失败（{}）：{error}",
                parent.display()
            )
        })?;
    }
    crate::shell::atomic_write::atomic_write_private(path, &sealed)
        .map_err(|error| format!("写 OpenCode 凭据库失败（{}）：{error}", path.display()))
}

pub(crate) fn add_account_with(
    path: &Path,
    mode: &str,
    xlink_home: &Path,
    label: &str,
    api_key: &str,
    get: impl Fn(&str, &str) -> GetResult,
    put: impl Fn(&str, &str, &str) -> Result<(), String>,
) -> Result<OpencodeAccount, String> {
    let key_trimmed = api_key.trim();
    if key_trimmed.is_empty() {
        return Err("API Key 不能为空".into());
    }
    let normalized = super::cmd::normalized_alias(label)?;
    let clean_label = if normalized.is_empty() {
        mask_api_key(key_trimmed)
    } else {
        normalized
    };
    let file_key = vault::load_file_key_with(mode, xlink_home, get, put)?;
    let mut accounts = load_accounts(path, &file_key)?;
    let entry = OpencodeAccount {
        id: new_account_id(),
        label: clean_label,
        api_key: key_trimmed.to_string(),
        added_at: super::state::now_ms(),
    };
    accounts.entries.insert(entry.id.clone(), entry.clone());
    save_accounts(path, &file_key, &accounts)?;
    Ok(entry)
}

pub(crate) fn remove_account_with(
    path: &Path,
    mode: &str,
    xlink_home: &Path,
    id: &str,
    get: impl Fn(&str, &str) -> GetResult,
) -> Result<(OpencodeAccount, OpencodeAccounts), String> {
    if !path.is_file() {
        return Err("OpenCode 账号不存在".into());
    }
    let file_key = vault::load_file_key_with(mode, xlink_home, get, |_, _, _| {
        Err("移除 OpenCode 账号不会创建密钥".to_string())
    })?;
    let mut accounts = load_accounts(path, &file_key)?;
    let Some(removed) = accounts.entries.remove(id) else {
        return Err("目标 OpenCode 账号不存在或已被移除".into());
    };
    save_accounts(path, &file_key, &accounts)?;
    Ok((removed, accounts))
}

/// 修改账号显示名；空别名恢复默认脱敏 Key。与其他 vault 操作共用同一文件密钥与读改写。
pub(crate) fn set_label_with(
    path: &Path,
    mode: &str,
    xlink_home: &Path,
    id: &str,
    label: &str,
    get: impl Fn(&str, &str) -> GetResult,
) -> Result<OpencodeAccount, String> {
    if !path.is_file() {
        return Err("OpenCode 账号不存在".into());
    }
    let file_key = vault::load_file_key_with(mode, xlink_home, get, |_, _, _| {
        Err("修改 OpenCode 账号别名不会创建密钥".to_string())
    })?;
    let mut accounts = load_accounts(path, &file_key)?;
    let Some(entry) = accounts.entries.get_mut(id) else {
        return Err("目标 OpenCode 账号不存在或已被移除".into());
    };
    let trimmed = label.trim();
    entry.label = if trimmed.is_empty() {
        mask_api_key(&entry.api_key)
    } else {
        trimmed.to_string()
    };
    let updated = entry.clone();
    save_accounts(path, &file_key, &accounts)?;
    Ok(updated)
}

/// 把已移除的账号写回 vault（state 保存失败时的补偿）。
pub(crate) fn restore_account_with(
    path: &Path,
    mode: &str,
    xlink_home: &Path,
    entry: &OpencodeAccount,
    get: impl Fn(&str, &str) -> GetResult,
) -> Result<(), String> {
    let file_key = vault::load_file_key_with(mode, xlink_home, get, |_, _, _| {
        Err("恢复 OpenCode 账号不会创建密钥".to_string())
    })?;
    let mut accounts = load_accounts(path, &file_key)?;
    accounts.entries.insert(entry.id.clone(), entry.clone());
    save_accounts(path, &file_key, &accounts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn mask_api_key_never_exposes_full_secret() {
        assert_eq!(mask_api_key("sk-1234567890abcd"), "sk-…abcd");
        assert_eq!(mask_api_key("tok_1234567890xyz9"), "…xyz9");
        assert_eq!(mask_api_key("short"), "…rt");
        assert_eq!(mask_api_key(""), "****");
    }

    #[test]
    fn opencode_vault_roundtrip_add_and_remove() {
        let dir =
            std::env::temp_dir().join(format!("xlink-oc-vault-{}", super::super::state::now_ms()));
        let path = dir.join("opencode-keys.bin");
        let store: RefCell<Option<String>> = RefCell::new(None);
        let get = |_: &str, _: &str| Ok(store.borrow().clone());
        let put = |_: &str, _: &str, val: &str| {
            *store.borrow_mut() = Some(val.to_string());
            Ok(())
        };

        let empty = load_accounts_with(&path, "dev", &dir, get).unwrap();
        assert!(empty.entries.is_empty());

        let added =
            add_account_with(&path, "dev", &dir, "主号", "sk-secret-1111", get, put).unwrap();
        assert!(added.id.starts_with("oc-"));
        let loaded = load_accounts_with(&path, "dev", &dir, get).unwrap();
        assert_eq!(loaded.entries[&added.id].api_key, "sk-secret-1111");

        let (removed, remaining) = remove_account_with(&path, "dev", &dir, &added.id, get).unwrap();
        assert_eq!(removed.id, added.id);
        assert!(remaining.entries.is_empty());
        let after = load_accounts_with(&path, "dev", &dir, get).unwrap();
        assert!(after.entries.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_account_puts_removed_entry_back() {
        let dir = std::env::temp_dir().join(format!(
            "xlink-oc-restore-{}",
            super::super::state::now_ms()
        ));
        let path = dir.join("opencode-keys.bin");
        let store: RefCell<Option<String>> = RefCell::new(None);
        let get = |_: &str, _: &str| Ok(store.borrow().clone());
        let put = |_: &str, _: &str, val: &str| {
            *store.borrow_mut() = Some(val.to_string());
            Ok(())
        };

        let first =
            add_account_with(&path, "dev", &dir, "主号", "sk-secret-1111", get, put).unwrap();
        let second =
            add_account_with(&path, "dev", &dir, "备用", "sk-secret-2222", get, put).unwrap();
        let (removed, remaining) =
            remove_account_with(&path, "dev", &dir, &second.id, get).unwrap();
        assert_eq!(remaining.entries.len(), 1);
        assert!(!remaining.entries.contains_key(&second.id));
        restore_account_with(&path, "dev", &dir, &removed, get).unwrap();
        let after = load_accounts_with(&path, "dev", &dir, get).unwrap();
        assert_eq!(after.entries.len(), 2);
        assert_eq!(after.entries[&second.id].api_key, "sk-secret-2222");
        assert!(after.entries.contains_key(&first.id));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn add_account_reuses_alias_length_limit_and_trims_label() {
        let dir = std::env::temp_dir().join(format!(
            "xlink-oc-label-limit-{}-{}",
            std::process::id(),
            super::super::state::now_ms()
        ));
        let path = dir.join("opencode-keys.bin");
        let store: RefCell<Option<String>> = RefCell::new(None);
        let get = |_: &str, _: &str| Ok(store.borrow().clone());
        let put = |_: &str, _: &str, val: &str| {
            *store.borrow_mut() = Some(val.to_string());
            Ok(())
        };

        let trimmed =
            add_account_with(&path, "dev", &dir, "  主号  ", "sk-secret-1111", get, put).unwrap();
        assert_eq!(trimmed.label, "主号");

        let too_long = "界".repeat(41);
        let error = add_account_with(&path, "dev", &dir, &too_long, "sk-secret-2222", get, put)
            .unwrap_err();
        assert!(error.contains("40"), "{error}");
        let loaded = load_accounts_with(&path, "dev", &dir, get).unwrap();
        assert_eq!(loaded.entries.len(), 1);
        assert_eq!(loaded.entries[&trimmed.id].api_key, "sk-secret-1111");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn set_label_persists_trimmed_alias_and_empty_restores_masked_key() {
        let dir = std::env::temp_dir().join(format!(
            "xlink-oc-label-{}-{}",
            std::process::id(),
            super::super::state::now_ms()
        ));
        let path = dir.join("opencode-keys.bin");
        let store: RefCell<Option<String>> = RefCell::new(None);
        let get = |_: &str, _: &str| Ok(store.borrow().clone());
        let put = |_: &str, _: &str, val: &str| {
            *store.borrow_mut() = Some(val.to_string());
            Ok(())
        };
        let added =
            add_account_with(&path, "dev", &dir, "主号", "sk-secret-1111", get, put).unwrap();

        let renamed = set_label_with(&path, "dev", &dir, &added.id, "  备用  ", get).unwrap();
        assert_eq!(renamed.label, "备用");
        let loaded = load_accounts_with(&path, "dev", &dir, get).unwrap();
        assert_eq!(loaded.entries[&added.id].label, "备用");
        assert_eq!(loaded.entries[&added.id].api_key, "sk-secret-1111");

        let reset = set_label_with(&path, "dev", &dir, &added.id, "   ", get).unwrap();
        assert_eq!(reset.label, mask_api_key("sk-secret-1111"));
        let loaded = load_accounts_with(&path, "dev", &dir, get).unwrap();
        assert_eq!(loaded.entries[&added.id].label, "sk-…1111");
        assert!(set_label_with(&path, "dev", &dir, "missing", "x", get).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
