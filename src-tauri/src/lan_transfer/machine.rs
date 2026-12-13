//! 本机电脑名：面板与对端显示的设备名。
//!
//! 设备名要跟用户在系统里看到的电脑名一致（macOS「系统设置 → 通用 → 名称」，
//! Windows 的 DNS 主机名），不要用密钥指纹派生的 `XL-XXXX`：那个串只能说明
//! 「是哪把钥匙」，看不出「是哪台机器」，两台机器上都叫「XL-3F2A」没法分。
//!
//! **名字走已认证的 TLS 通道**传给对端：UDP 发现按约定不带姓名（见
//! `docs/features/xlink-lan-transfer.md`），所以名字只在探测回应和邀请中出现。
//! 名字由对端自报，不代表联系人或受信设备。实际发送锁定完成 TLS 的密钥指纹。

/// 对外展示的设备名：去掉控制字符、限长。
///
/// 名字来自对端，属于不可信输入——别的机器可以起任何名字，面板要照原样显示
/// 别人的名字，就不能让它带控制字符或撑爆布局。
pub(super) fn sanitize(name: &str) -> String {
    name.chars()
        .filter(|ch| !ch.is_control() && !invisible(*ch))
        .collect::<String>()
        .trim()
        .chars()
        .take(64)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// 不可见 / 双向控制字符：对端可以拿它们伪装设备名——U+202E 反向覆盖能把
/// "evil" 显示成 "live"，零宽字符能把两段文字粘成一个看着正常的名字。
///
/// `char::is_control()` 只覆盖 Unicode 的 Cc 类，抓不到这些 Cf 类字符
/// （实测 U+202E / U+200B / U+FEFF / U+00AD 的 is_control() 都是 false），
/// 所以必须单独列出来。
fn invisible(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{2800}'
            | '\u{3164}'
            | '\u{FEFF}'
            | '\u{FFA0}'
    )
}

/// 本机电脑名。读不到时返回 None，调用方退回指纹名（`XL-XXXX`）。
pub(super) fn computer_name() -> Option<String> {
    platform_name()
        .map(|name| sanitize(&name))
        .filter(|name| !name.is_empty())
}

/// Windows：DNS 主机名（设置里的「计算机名」）。
#[cfg(windows)]
fn platform_name() -> Option<String> {
    use windows_sys::Win32::System::SystemInformation::{
        ComputerNameDnsHostname, GetComputerNameExW,
    };
    let mut size: u32 = 0;
    // SAFETY: 两次调用都是纯查询：第一次只取长度，第二次写进自己分配的缓冲。
    unsafe {
        GetComputerNameExW(ComputerNameDnsHostname, std::ptr::null_mut(), &mut size);
        if size == 0 {
            return None;
        }
        let mut buffer = vec![0u16; size as usize];
        if GetComputerNameExW(ComputerNameDnsHostname, buffer.as_mut_ptr(), &mut size) == 0 {
            return None;
        }
        buffer.truncate(size as usize);
        Some(String::from_utf16_lossy(&buffer))
    }
}

/// macOS：用户在「系统设置 → 通用 → 名称」里看到的那个名字。
#[cfg(target_os = "macos")]
fn platform_name() -> Option<String> {
    scutil_name("ComputerName")
        .or_else(|| scutil_name("LocalHostName"))
        .or_else(hostname)
}

/// `scutil --get <key>`：读系统那几个名字字段的标准入口。
#[cfg(target_os = "macos")]
fn scutil_name(key: &str) -> Option<String> {
    let output = std::process::Command::new("/usr/sbin/scutil")
        .args(["--get", key])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

/// 最后的兜底：内核里的主机名（一般是「机器名.local」）。
#[cfg(target_os = "macos")]
fn hostname() -> Option<String> {
    let mut buffer = [0u8; 256];
    // SAFETY: 缓冲是本次调用内的数组；成功后按 NUL 截断。
    let code = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) };
    if code != 0 {
        return None;
    }
    let end = buffer
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(buffer.len());
    let text = String::from_utf8_lossy(&buffer[..end]).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_stripped_of_control_characters_and_capped() {
        assert_eq!(sanitize("  MacBook\u{0} Pro  "), "MacBook Pro");
        assert_eq!(sanitize("a\n b"), "a b");
        assert_eq!(sanitize(&"x".repeat(200)).len(), 64);
        assert_eq!(sanitize("\u{1}\u{2}"), "");
    }

    /// 不可见字符能伪装设备名：U+202E 反向覆盖把 "evil" 显示成 "live"，
    /// 零宽字符把两段文字粘成一个看着正常的名字。`is_control()` 抓不到它们
    /// （Cc 类 vs Cf 类），所以必须单独判。
    #[test]
    fn a_name_cannot_hide_behind_invisible_characters() {
        assert_eq!(sanitize("Mac\u{202E}Book"), "MacBook");
        assert_eq!(sanitize("Mac\u{200B}Book"), "MacBook");
        assert_eq!(sanitize("Mac\u{FEFF}Book"), "MacBook");
        assert_eq!(sanitize("Mac\u{00AD}Book"), "MacBook");
        assert_eq!(sanitize("\u{202E}\u{200B}"), "");
    }
}
