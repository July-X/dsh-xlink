//! 两端共用的落盘基础：文件名校验与流式摘要。
//!
//! 这两段在 Windows 与 macOS 上语义完全一致——收件端可能再把文件交给另一端，
//! 两端必须用同一套名字规则——所以只写一份，两个平台文件都从这里取
//! （仓门的重复代码判据也要求「按相同语义提取共享实现」）。

use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};

/// 名字长度上限（按 UTF-16 码元算，NTFS 的口径）。macOS 的 NAME_MAX 是 255
/// **字节**，由 macOS 那侧另外再卡一次。
pub(super) const MAX_NAME: usize = 255;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// 单文件名校验：拒绝路径分隔符、目录穿越、控制字符与 Windows 保留设备名。
///
/// **两端用同一套规则**，哪怕这些名字在 macOS 上本来合法：收件端要把文件交给
/// 对端，对端可能是 Windows。
pub(super) fn validate_name(name: &str) -> io::Result<()> {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    let numbered_device = upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"))
        .is_some_and(|tail| {
            matches!(
                tail,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        });
    if name.is_empty()
        || name.encode_utf16().count() > MAX_NAME
        || name.ends_with([' ', '.'])
        || name
            .chars()
            .any(|ch| ch <= '\u{001f}' || "<>:\"/\\|?*".contains(ch))
        || matches!(
            upper.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
        )
        || numbered_device
    {
        return Err(invalid("invalid file name"));
    }
    Ok(())
}

/// 读满 len 字节，边写边算 SHA-256。
pub(super) fn read_exact_digest(
    reader: &mut impl Read,
    writer: &mut impl Write,
    mut len: u64,
) -> io::Result<[u8; 32]> {
    let mut digest = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    while len > 0 {
        let n = len.min(buffer.len() as u64) as usize;
        let chunk = &mut buffer[..n];
        reader.read_exact(chunk)?;
        writer.write_all(chunk)?;
        digest.update(chunk);
        len -= n as u64;
    }
    Ok(digest.finalize().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 共享规则锁死：Windows 侧原有的拒绝清单在这里再跑一遍。
    /// 搬移共享实现时漏掉一个字符（比如少了 '/'）会被这条用例当场抓住——
    /// Windows 那份清单只在 Windows CI 上跑，macOS 这条是提前一步的哨兵。
    #[test]
    fn the_shared_rules_match_the_windows_list() {
        for name in [
            "",
            ".",
            "..",
            "a/../b",
            "foo\\bar",
            "a:b",
            "a. ",
            "name.",
            "COn .txt",
            "LPT\u{b2}",
            "COM\u{b9}.txt",
            "CONOUT$",
            "tab\t.txt",
        ] {
            assert!(validate_name(name).is_err(), "{name}");
        }
        for name in ["中文.txt", ".env", "x.com1", "normal-name_1.pdf"] {
            assert!(validate_name(name).is_ok(), "{name}");
        }
        // UTF-16 码元 256 > 255。
        assert!(validate_name(&"👋".repeat(128)).is_err());
    }
}
