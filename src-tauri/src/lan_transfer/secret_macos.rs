//! macOS 版设备密钥保护：登录钥匙串。
//!
//! Windows 侧用 DPAPI（`secret.rs`），私钥不落明文文件、换用户或换机器拿不到。
//! macOS 没有 DPAPI，对应物是登录钥匙串：条目由系统按用户身份保护。
//!
//! 读写走 `crate::openai::vault` 里已有的 `security` CLI 薄壳——本仓唯一的
//! macOS 钥匙串通道，不再新增依赖。
//!
//! **测试纪律**（同 `openai/vault.rs`）：单测绝不触碰真实系统凭据库，
//! 测试构建下走内存条目；真正读写的代码保持薄、不进测试，可测逻辑
//! （「库里没有就生成、读失败不当成没有」）走注入的 get/put 闭包。

use super::wire::Identity;
#[cfg(all(target_os = "macos", not(test)))]
use crate::openai::vault::{keyring_get, keyring_put};
use std::path::Path;

/// 钥匙串条目的 service 与 account。**固定值**：改了名字等于换一把设备身份，
/// 已配对的设备要重新配对。
const SERVICE: &str = "dsh-xlink.lan-transfer";
const ACCOUNT: &str = "device-identity";

/// 读出本机设备密钥；钥匙串里没有就生成一把并存进去。
///
/// `path` 在 macOS 上不用：私钥进的是钥匙串，不落文件（Windows 侧那个
/// `identity.dpapi` 是 DPAPI 密文，macOS 没有对应物）。
pub(super) fn open(_path: &Path) -> Result<Identity, String> {
    open_with(load, save)
}

/// 取出设备密钥；库里确实没有就生成一把并存进去。
///
/// **纪律同 `openai/vault.rs`**：`Ok(None)` 是「库里确实没有这条」（首次），
/// `Err` 是「读取动作本身失败」（钥匙串锁着、用户拒绝授权）。两者混为一谈会
/// 生成新密钥、覆盖用户原有那把——已配对的设备当场失效。
fn open_with(
    get: impl Fn(&str, &str) -> Result<Option<String>, String>,
    put: impl Fn(&str, &str, &str) -> Result<(), String>,
) -> Result<Identity, String> {
    match get(SERVICE, ACCOUNT)? {
        Some(text) => decode(&text),
        None => {
            let identity = Identity::new()?;
            put(SERVICE, ACCOUNT, &encode(&identity)?)
                .map_err(|error| format!("无法保护本机设备密钥：{error}"))?;
            Ok(identity)
        }
    }
}

#[cfg(not(test))]
fn load(service: &str, account: &str) -> Result<Option<String>, String> {
    keyring_get(service, account)
}

#[cfg(not(test))]
fn save(service: &str, account: &str, secret: &str) -> Result<(), String> {
    keyring_put(service, account, secret)
}

/// 测试构建用的内存条目：**不碰真实系统钥匙串**。
#[cfg(test)]
fn load(_service: &str, _account: &str) -> Result<Option<String>, String> {
    Ok(memory()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone())
}

#[cfg(test)]
fn save(_service: &str, _account: &str, secret: &str) -> Result<(), String> {
    *memory().lock().unwrap_or_else(|error| error.into_inner()) = Some(secret.to_owned());
    Ok(())
}

#[cfg(test)]
fn memory() -> &'static std::sync::Mutex<Option<String>> {
    static MEMORY: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    &MEMORY
}

fn encode(identity: &Identity) -> Result<String, String> {
    let bytes = serde_json::to_vec(identity).map_err(|_| "无法生成设备密钥")?;
    Ok(base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        bytes,
    ))
}

fn decode(text: &str) -> Result<Identity, String> {
    let bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, text.trim())
        .map_err(|_| "本机设备密钥已损坏")?;
    serde_json::from_slice(&bytes).map_err(|_| "本机设备密钥已损坏".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_call_creates_the_key_and_the_second_one_reuses_it() {
        let cell = std::sync::Mutex::new(None::<String>);
        let identity = open_with(
            |_, _| Ok(cell.lock().unwrap().clone()),
            |_, _, secret| {
                *cell.lock().unwrap() = Some(secret.to_owned());
                Ok(())
            },
        )
        .unwrap();
        let again = open_with(
            |_, _| Ok(cell.lock().unwrap().clone()),
            |_, _, secret| {
                *cell.lock().unwrap() = Some(secret.to_owned());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(identity.id().unwrap(), again.id().unwrap());
    }

    #[test]
    fn read_failure_is_not_treated_as_missing() {
        let error = open_with(
            |_, _| Err("钥匙串锁着".to_owned()),
            |_, _, _| panic!("读失败时不得写库"),
        )
        .err()
        .expect("读失败必须上抛");
        assert!(error.contains("钥匙串锁着"), "{error}");
    }

    #[test]
    fn corrupt_entry_is_reported_not_replaced() {
        let error = open_with(
            |_, _| Ok(Some("not-base64!!".to_owned())),
            |_, _, _| {
                panic!("损坏的条目不得被覆盖");
            },
        )
        .err()
        .expect("损坏的条目必须报错");
        assert!(error.contains("已损坏"), "{error}");
    }
}
