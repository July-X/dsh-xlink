//! macOS 版的安全落盘原语（对应 Windows 侧 `files.rs` 的 NT 实现）。
//!
//! Windows 用 NtCreateFile + OBJ_DONT_REPARSE、NtSetInformationFile 改名、
//! 卷 GUID 校验与 Zone.Identifier ADS；macOS 没有这些 API，改用 POSIX 原语
//! 达成同一组性质：
//!
//! - **钉住每一级祖先目录**：`openat` 逐级打开并持有 fd。目录随后被改名，
//!   后续相对操作仍落在同一个 inode 上——与 Windows 侧「祖先句柄不带
//!   FILE_SHARE_DELETE」达到同一目的：路径被换掉也写不到别处。
//! - **不跟随符号链接**：打开一律带 `O_NOFOLLOW`（SDK 的 `sys/fcntl.h` 有定义，
//!   libc 的 apple 段没导出，值在下面自己写），软链接在 open 那一刻就报 ELOOP，
//!   不会被跟随；再用 `fstatat(AT_SYMLINK_NOFOLLOW)` 与 `fstat` 比对 dev/ino，
//!   挡住「检查之后、打开之前」被换成另一个文件的竞态。
//! - **拒硬链接**：dev/ino 比对挡不住硬链接（硬链接和被指向的文件是同一个
//!   inode）。macOS 没有 Linux 那样的硬链接保护，所以普通文件的硬链接数
//!   多于 1 一律拒。Windows 侧的 `OBJ_DONT_REPARSE` 同样检测不到硬链接，
//!   那是既有已知限制，这里不作同类承诺。
//! - **不覆盖落地**：`renameatx_np(RENAME_EXCL)`，目标已存在就换名。
//! - **标记来件**：`com.apple.quarantine` 扩展属性（macOS 对应 Zone.Identifier
//!   的机制）。
//! - **只从本地卷读、只往可落盘的本地卷写**：读侧白名单是 APFS/HFS+/FAT32/
//!   exFAT/UFS；写侧只收 APFS/HFS+——exFAT/FAT32 不支持不覆盖改名
//!   （`RENAME_EXCL`），落不了盘。黑名单会漏掉新出现的网络文件系统。
//!
//! **与 Windows 侧的已知差异**：macOS 没有「句柄关闭即删除」，落盘中途进程
//! 被杀可能留下暂存文件；只在应用的私有暂存目录按 pid 清理，不扫描收件目录。

use super::files_common::read_exact_digest;
#[cfg(test)]
use sha2::{Digest, Sha256};
use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

/// 名字长度上限。NTFS 按 UTF-16 码元算 255；macOS 的 NAME_MAX 是 255 **字节**，
/// 两个口径都要卡，否则「校验通过、open 时 ENAMETOOLONG」。
const MAX_NAME_BYTES: usize = 255;
/// `O_NOFOLLOW`：**SDK 的 `sys/fcntl.h:123` 有定义（0x00000100）**，libc 的
/// apple 段只导出了 `O_NOFOLLOW_ANY`，没导出它，这里按 SDK 的值自己写。
/// 带上它打开软链接会失败（ELOOP），不会先跟随再判断。
const O_NOFOLLOW: libc::c_int = 0x00000100;
/// 落盘临时文件名前缀。带 pid 是为了认出「主人已经没了」的残留。
const STAGE_PREFIX: &str = ".xlink-lan-";
const STAGE_SUFFIX: &str = ".part";
const STAGE_DIRECTORY: &str = ".received-staging";

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn last_error() -> io::Error {
    io::Error::last_os_error()
}

// ── 名称校验 ────────────────────────────────────────────────────────────

pub(super) fn validate_name(name: &str) -> io::Result<()> {
    super::files_common::validate_name(name)?;
    // macOS 的 NAME_MAX 是 255 **字节**，UTF-16 码元口径卡不住它。
    if name.len() > MAX_NAME_BYTES {
        return Err(invalid("invalid file name"));
    }
    Ok(())
}

/// 撞名时的后缀名。预算按**字节**算（macOS 的 NAME_MAX 是字节数），
/// 与 Windows 侧按 UTF-16 码元算的口径不同，但各自都是对的。
fn suffixed_name(name: &str, index: u32) -> String {
    let suffix = format!(" ({index})");
    let (stem, ext) = name
        .rfind('.')
        .filter(|&i| i > 0)
        .map(|i| name.split_at(i))
        .filter(|(_, ext)| ext.len() + suffix.len() < MAX_NAME_BYTES)
        .unwrap_or((name, ""));
    let mut units = suffix.len() + ext.len();
    let truncated: String = stem
        .chars()
        .take_while(|ch| {
            units += ch.len_utf8();
            units <= MAX_NAME_BYTES
        })
        .collect();
    format!("{truncated}{suffix}{ext}")
}

// ── POSIX 原语 ──────────────────────────────────────────────────────────

fn cstr(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes()).map_err(|_| invalid("invalid path component"))
}

fn stat(file: &File) -> io::Result<libc::stat> {
    let mut value: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(file.as_raw_fd(), &mut value) } != 0 {
        return Err(last_error());
    }
    Ok(value)
}

/// 不跟随符号链接地看一个目录项。
fn stat_at(dir: &File, name: &OsStr) -> io::Result<libc::stat> {
    let path = cstr(name)?;
    let mut value: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            path.as_ptr(),
            &mut value,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(last_error());
    }
    Ok(value)
}

/// 打开一个目录项，并确认它不是符号链接。
///
/// 带 `O_NOFOLLOW` 打开：软链接在 open 这一步就失败，根本不会被跟随。
/// 失败码在 macOS 上分两种：不带 `O_DIRECTORY` 是 ELOOP，带 `O_DIRECTORY`
/// 是 ENOTDIR（`O_DIRECTORY` 先判，链接本身不是目录）——两种都是「不是普通
/// 目录/文件」，一律拒。
/// 之后再比对 lstat 与 fstat 的 dev/ino，挡住「检查之后、打开之前」被换成另一个
/// 文件的竞态——软链接的 lstat 指向链接自身，与它指向的目标不是同一个 inode，
/// 比对不上就拒。
///
/// **dev/ino 比对挡不住硬链接**：硬链接和被指向的文件本来就是同一个 inode，
/// 比对必然通过。macOS 没有 Linux 的 `kern.protected_hardlinks`（本机 sysctl
/// 读不到这个 oid），「在别处硬链接一个机密文件、再让它以普通文件的名义被
/// 选中发出去」这条路是通的。普通文件的硬链接数是 1，多于 1 一律拒；目录的
/// nlink 本来就大于 1，所以只对普通文件判。
fn open_no_follow(dir: &File, name: &OsStr, flags: libc::c_int) -> io::Result<File> {
    let path = cstr(name)?;
    // SAFETY: fd 与路径都在本次调用内有效；成功时返回的 fd 由 File 接管。
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            path.as_ptr(),
            flags | libc::O_CLOEXEC | O_NOFOLLOW,
            0 as libc::c_int,
        )
    };
    if fd < 0 {
        return Err(last_error());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let opened = stat(&file)?;
    let listed = stat_at(dir, name)?;
    if opened.st_dev != listed.st_dev || opened.st_ino != listed.st_ino {
        return Err(invalid("not an ordinary file or directory"));
    }
    // 硬链接：与被指向的文件是同一个 inode，dev/ino 比对抓不到，只能看链接数。
    if opened.st_mode & libc::S_IFMT == libc::S_IFREG && opened.st_nlink > 1 {
        return Err(invalid("file has multiple hard links"));
    }
    Ok(file)
}

fn open_dir(parent: &File, name: &OsStr) -> io::Result<File> {
    let file = open_no_follow(parent, name, libc::O_RDONLY | libc::O_DIRECTORY)?;
    let value = stat(&file)?;
    if value.st_mode & libc::S_IFMT != libc::S_IFDIR {
        return Err(invalid("not an ordinary directory"));
    }
    Ok(file)
}

fn ensure_child_dir(parent: &File, name: &OsStr) -> io::Result<File> {
    if unsafe { libc::mkdirat(parent.as_raw_fd(), cstr(name)?.as_ptr(), 0o700) } != 0 {
        let error = last_error();
        if error.raw_os_error() != Some(libc::EEXIST) {
            return Err(error);
        }
    }
    open_dir(parent, name)
}

/// 打开根目录的一个直接子项。
///
/// macOS 的 `/var`、`/tmp`、`/etc` 都是指向 `/private/…` 的系统链接
/// （firmlink），不跟随就等于 `/tmp` 下的任何路径都不能用。但这条豁免必须
/// 收紧到**系统自己的 firmlink**：根目录普通用户写不了，能放在那里的软链接是
/// 系统装的，而系统的 firmlink 一律指向 `/private/` 之下。因此这里只放行
/// 「规范化之后确实落在 `/private/` 之下」的软链接，其余（含被塞进来的假链接）
/// 一律拒。
fn open_root_child(root: &File, name: &OsStr) -> io::Result<File> {
    match open_dir(root, name) {
        Ok(file) => Ok(file),
        Err(error) => {
            // 打开失败，可能是软链接。**不按 errno 猜**：macOS 上 openat 带
            // O_NOFOLLOW 打开软链接，不带 O_DIRECTORY 给 ELOOP、带 O_DIRECTORY
            // 给 ENOTDIR；直接问 readlinkat——它是链接才往下走，不是链接就把
            // 原来的错误原样抛回去。
            let Ok(target) = read_link(root, name) else {
                return Err(error);
            };
            let relative = root_child_from_symlink(&target)?;
            open_dir(root, OsStr::new(&relative))
        }
    }
}

/// 把根目录下的软链接目标解析成「根目录内」的相对路径。
///
/// **前缀判断必须对规范化后的路径做**：目标串里的 `..` 会被内核解析掉
/// （`"/private/../System"` 实际落在 `"/System"`），只比原串的前缀会被绕过。
/// `canonicalize` 走的是内核的 realpath，出来的路径没有 `.`/`..` 分量，
/// 也不会残留中间软链接——规范化之后再比前缀，豁免的语义才真的成立。
fn root_child_from_symlink(target: &str) -> io::Result<String> {
    let absolute = if target.starts_with('/') {
        target.to_owned()
    } else {
        format!("/{target}")
    };
    let canonical = std::fs::canonicalize(&absolute)
        .map_err(|_| invalid("unexpected symlink in the root directory"))?
        .to_string_lossy()
        .into_owned();
    if !canonical.starts_with("/private/") {
        return Err(invalid("unexpected symlink in the root directory"));
    }
    Ok(canonical.trim_start_matches('/').to_owned())
}

/// 读一个目录项的软链接目标。
fn read_link(dir: &File, name: &OsStr) -> io::Result<String> {
    let path = cstr(name)?;
    let mut buffer = vec![0u8; 1024];
    // SAFETY: fd、路径与缓冲区都在本次调用内有效。
    let size = unsafe {
        libc::readlinkat(
            dir.as_raw_fd(),
            path.as_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
        )
    };
    if size < 0 {
        return Err(last_error());
    }
    buffer.truncate(size as usize);
    Ok(String::from_utf8_lossy(&buffer).into_owned())
}

/// 新建一个只属于自己的文件。O_EXCL 保证名字没被占，也不跟随符号链接。
fn create_child(dir: &File, name: &OsStr) -> io::Result<File> {
    let path = cstr(name)?;
    // SAFETY: fd 与路径都在本次调用内有效；成功时返回的 fd 由 File 接管。
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            path.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC,
            0o600 as libc::c_int,
        )
    };
    if fd < 0 {
        return Err(last_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn remove_child(dir: &File, name: &OsStr) -> io::Result<()> {
    let path = cstr(name)?;
    if unsafe { libc::unlinkat(dir.as_raw_fd(), path.as_ptr(), 0) } != 0 {
        return Err(last_error());
    }
    Ok(())
}

/// 原子改名，且**不覆盖**已存在的目标。
fn rename_exclusive(
    source_dir: &File,
    from: &OsStr,
    dest_dir: &File,
    to: &OsStr,
) -> io::Result<()> {
    let source = cstr(from)?;
    let target = cstr(to)?;
    if unsafe {
        libc::renameatx_np(
            source_dir.as_raw_fd(),
            source.as_ptr(),
            dest_dir.as_raw_fd(),
            target.as_ptr(),
            libc::RENAME_EXCL,
        )
    } != 0
    {
        return Err(last_error());
    }
    Ok(())
}

fn free_space(dir: &File) -> io::Result<u64> {
    let mut value: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatvfs(dir.as_raw_fd(), &mut value) } != 0 {
        return Err(last_error());
    }
    let bytes = u128::from(value.f_bavail).saturating_mul(u128::from(value.f_frsize));
    Ok(bytes.min(u64::MAX as u128) as u64)
}

/// 只收本地卷（读侧）。
///
/// **白名单**，不是黑名单：Windows 侧判的是 `DRIVE_FIXED`（固定盘），等价语义在
/// macOS 上就是「本地文件系统」。`autofs`（网络家目录的自动挂载）、`devfs`
/// （`/dev`）、`nfs`/`smbfs`（网络盘）都不是本地卷——黑名单会漏掉新出现的
/// 网络文件系统，白名单不会。
///
/// 读侧允许 exFAT/FAT32/UFS：读取文件不需要原子改名；写侧另由
/// `ensure_landing_volume` 收紧到 APFS/HFS+。
fn ensure_local_volume(dir: &File) -> io::Result<()> {
    let kind = volume_kind(dir)?;
    if !readable_volume(&kind) {
        return Err(invalid("expected a local volume"));
    }
    Ok(())
}

/// 只收能做不覆盖改名的本地卷（写侧）。
///
/// exFAT/FAT32 的 `renameatx_np(RENAME_EXCL)` 返回 ENOTSUP，`publish` 无法不覆盖
/// 落地；宁可选目录时就拒绝，也不让每个文件收完再失败。
fn ensure_landing_volume(dir: &File) -> io::Result<()> {
    let kind = volume_kind(dir)?;
    if !landing_volume(&kind) {
        return Err(invalid("expected a writable local volume"));
    }
    Ok(())
}

fn volume_kind(dir: &File) -> io::Result<String> {
    let mut value: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatfs(dir.as_raw_fd(), &mut value) } != 0 {
        return Err(last_error());
    }
    Ok(value
        .f_fstypename
        .iter()
        .take_while(|byte| **byte != 0)
        .map(|byte| *byte as u8 as char)
        .collect())
}

fn readable_volume(kind: &str) -> bool {
    matches!(kind, "apfs" | "hfs" | "hfs+" | "msdos" | "exfat" | "ufs")
}

fn landing_volume(kind: &str) -> bool {
    matches!(kind, "apfs" | "hfs" | "hfs+")
}

/// 标记来件：macOS 的「来自外部」标记是 `com.apple.quarantine` 扩展属性
/// （Windows 侧对应 Zone.Identifier ADS）。
///
/// 取值格式是 `flags;时间戳;写入方;UUID`，其中 flags 是 4 位十六进制、
/// 时间戳是十六进制 Unix 秒、UUID 对应 LaunchServices 的隔离事件表。
/// 来源：<https://www.macforensics.app/en/blog/quarantine-events-and-gatekeeper>
/// （Apple 未公开 flags 的位含义，`0083` 是下载态的常见取值。）
fn mark_downloaded(file: &File) -> io::Result<()> {
    let value = format!(
        "0083;{:x};dsh-xlink;{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.as_secs())
            .unwrap_or_default(),
        random_uuid()
    );
    let name = cstr(OsStr::new("com.apple.quarantine"))?;
    // SAFETY: fd、名字与缓冲区都在本次调用内有效。
    if unsafe {
        libc::fsetxattr(
            file.as_raw_fd(),
            name.as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
            0,
        )
    } != 0
    {
        return Err(last_error());
    }
    Ok(())
}

fn random_uuid() -> String {
    let mut bytes = rand::random::<[u8; 16]>();
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = crate::shell::digest::hex(bytes);
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// 逐级打开并持有祖先目录的 fd。
fn pin_directories(path: &Path) -> io::Result<Vec<File>> {
    let mut parts = path.components().peekable();
    if parts.next() != Some(Component::RootDir) {
        return Err(invalid("expected an absolute local path"));
    }
    // SAFETY: 路径是常量字符串。
    let fd = unsafe {
        libc::open(
            c"/".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(last_error());
    }
    // SAFETY: 成功的 open 返回一个自有 fd，由 File 接管。
    let mut pinned = vec![unsafe { File::from_raw_fd(fd) }];
    for (depth, part) in parts.enumerate() {
        let Component::Normal(name) = part else {
            return Err(invalid("invalid directory component"));
        };
        let parent = pinned.last().unwrap();
        let child = if depth == 0 {
            open_root_child(parent, name)?
        } else {
            open_dir(parent, name)?
        };
        pinned.push(child);
    }
    ensure_local_volume(pinned.last().unwrap())?;
    Ok(pinned)
}

/// 读一遍目录项的名字（用于清理无主的落盘残留）。
fn read_dir_names(dir: &File) -> io::Result<Vec<String>> {
    // SAFETY: fd 在本次调用内有效；dup 出来的 fd 由 fdopendir 接管。
    let fd = unsafe { libc::dup(dir.as_raw_fd()) };
    if fd < 0 {
        return Err(last_error());
    }
    // SAFETY: 成功的 fdopendir 接管 fd，之后由 closedir 关闭。
    let handle = unsafe { libc::fdopendir(fd) };
    if handle.is_null() {
        unsafe { libc::close(fd) };
        return Err(last_error());
    }
    let mut names = Vec::new();
    loop {
        // SAFETY: handle 是有效的目录流。
        let entry = unsafe { libc::readdir(handle) };
        if entry.is_null() {
            break;
        }
        // SAFETY: readdir 返回的条目在下次 readdir 前有效，d_name 以 NUL 结尾。
        let name = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) };
        names.push(name.to_string_lossy().into_owned());
    }
    // SAFETY: handle 是本次调用自己打开的。
    unsafe { libc::closedir(handle) };
    Ok(names)
}

/// 清掉主人已经不在的落盘残留。
///
/// macOS 没有「关句柄即删除」，进程被杀会留下 `.part`。这里按名字里的 pid
/// 判断主人是否还活着（`kill(pid, 0)` 只查存在性、不发信号），只删死掉的那几个
/// —— 活着的实例正在写的文件不能碰。
///
/// 只扫描应用的私有暂存目录；正式文件和用户自选目录都不扫描。
fn sweep_stale(dir: &File) {
    let Ok(names) = read_dir_names(dir) else {
        return;
    };
    for name in names {
        let Some(pid) = stage_owner(&name) else {
            continue;
        };
        if process_alive(pid) {
            continue;
        }
        let _ = remove_child(dir, OsStr::new(&name));
    }
}

/// 从 `.xlink-lan-<pid>-<随机>.part` 里取出 pid。
fn stage_owner(name: &str) -> Option<i32> {
    let rest = name
        .strip_prefix(STAGE_PREFIX)?
        .strip_suffix(STAGE_SUFFIX)?;
    rest.split('-').next()?.parse().ok()
}

fn process_alive(pid: i32) -> bool {
    // SAFETY: 信号 0 只做存在性检查，不会真的发信号。
    if unsafe { libc::kill(pid, 0) } == 0 {
        return true;
    }
    // EPERM 说明进程在、只是我们没权限发信号——当作还活着。
    io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

// ── 发送侧 ──────────────────────────────────────────────────────────────

pub(super) struct Source {
    file: File,
    name: String,
    len: u64,
    times: Stamp,
    _directories: Vec<File>,
}

/// 源文件的时间戳。**必须带纳秒**：macOS 的 `st_mtime` 只有秒级，同一秒里的
/// 改动（比如等长改写）看不出来——「传输期间源被改就拒绝发送」会整秒失效。
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    modified: (i64, i64),
    changed: (i64, i64),
}

fn stamp(value: &libc::stat) -> Stamp {
    Stamp {
        modified: (value.st_mtime, value.st_mtime_nsec),
        changed: (value.st_ctime, value.st_ctime_nsec),
    }
}

impl Source {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        let name = path
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or_else(|| invalid("invalid source name"))?;
        validate_name(name)?;
        let directories = pin_directories(
            path.parent()
                .ok_or_else(|| invalid("missing source parent"))?,
        )?;
        let parent = directories.last().unwrap();
        // 打开之前先判类型：FIFO、字符设备之类不是普通文件，直接拒。不先判就
        // open 的话，FIFO 会一直等到有写者才返回——用户的传输任务就永久挂死。
        let listed = stat_at(parent, OsStr::new(name))?;
        if listed.st_mode & libc::S_IFMT != libc::S_IFREG {
            return Err(invalid("not an ordinary file"));
        }
        // O_NONBLOCK 在普通文件上是 no-op，但能让「判完类型之后被换成 FIFO」
        // 这种竞态不会卡住；打开后再判一次类型。两道都要，单独一道都留口子。
        let file = open_no_follow(parent, OsStr::new(name), libc::O_RDONLY | libc::O_NONBLOCK)?;
        let value = stat(&file)?;
        if value.st_mode & libc::S_IFMT != libc::S_IFREG {
            return Err(invalid("not an ordinary file"));
        }
        Ok(Self {
            len: value.st_size as u64,
            times: stamp(&value),
            file,
            name: name.to_owned(),
            _directories: directories,
        })
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }
    pub(super) fn len(&self) -> u64 {
        self.len
    }

    pub(super) fn send(mut self, writer: &mut impl Write) -> io::Result<[u8; 32]> {
        let digest = read_exact_digest(&mut self.file, writer, self.len)?;
        let value = stat(&self.file)?;
        if value.st_size as u64 != self.len || stamp(&value) != self.times {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "source changed"));
        }
        Ok(digest)
    }
}

// ── 接收侧 ──────────────────────────────────────────────────────────────

pub(super) struct FrozenDirectory {
    path: PathBuf,
    directories: Vec<File>,
    staging: Option<File>,
}

impl FrozenDirectory {
    /// 用户自选的接收目录。**不扫描、不删除**：这个目录是用户的地方，我们只往
    /// 里写自己命名的文件，不去清理别的（哪怕名字看着像我们的暂存文件）。
    pub(super) fn open(path: &Path, total: u64) -> io::Result<Self> {
        let directories = pin_directories(path)?;
        Self::check(path.to_owned(), directories, None, total)
    }

    pub(super) fn open_custom(root: &Path, path: &Path, total: u64) -> io::Result<Self> {
        let directories = pin_directories(path)?;
        let root = pin_directories(root)?;
        match stat_at(root.last().unwrap(), OsStr::new(STAGE_DIRECTORY)) {
            Ok(staging) => {
                for dir in &directories {
                    let dir = stat(dir)?;
                    if dir.st_dev == staging.st_dev && dir.st_ino == staging.st_ino {
                        return Err(invalid("cannot receive into the private staging directory"));
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        Self::check(path.to_owned(), directories, None, total)
    }

    /// 正式文件与自动清扫的暂存文件必须位于不同的目录。
    pub(super) fn open_default(data_root: &Path, total: u64) -> io::Result<Self> {
        let mut directories = pin_directories(data_root)?;
        let parent = directories.last().unwrap();
        let received = ensure_child_dir(parent, OsStr::new("received"))?;
        let staging = ensure_child_dir(parent, OsStr::new(STAGE_DIRECTORY))?;
        let dest = stat(&received)?;
        let stage = stat(&staging)?;
        if stage.st_dev != dest.st_dev
            || stage.st_ino == dest.st_ino
            || stage.st_uid != unsafe { libc::geteuid() }
            || stage.st_mode & 0o077 != 0
        {
            return Err(invalid(
                "staging must be private and on the destination volume",
            ));
        }
        directories.push(received);
        Self::check(
            data_root.join("received"),
            directories,
            Some(staging),
            total,
        )
    }

    fn check(
        path: PathBuf,
        directories: Vec<File>,
        staging: Option<File>,
        total: u64,
    ) -> io::Result<Self> {
        let directory = directories.last().unwrap();
        ensure_landing_volume(directory)?;
        if let Some(staging) = &staging {
            sweep_stale(staging);
        }
        if total > free_space(directory)? {
            return Err(io::Error::from_raw_os_error(libc::ENOSPC));
        }
        let frozen = Self {
            path,
            directories,
            staging,
        };
        drop(frozen.stage("probe")?);
        Ok(frozen)
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    fn directory(&self) -> &File {
        self.directories.last().unwrap()
    }

    fn staging_directory(&self) -> &File {
        self.staging.as_ref().unwrap_or_else(|| self.directory())
    }

    fn verify_pinned(&self) -> io::Result<()> {
        self.directories
            .iter()
            .chain(self.staging.iter())
            .try_for_each(|file| {
                let value = stat(file)?;
                if value.st_mode & libc::S_IFMT != libc::S_IFDIR {
                    return Err(invalid("not an ordinary directory"));
                }
                Ok(())
            })
    }

    pub(super) fn stage(&self, name: &str) -> io::Result<StagedFile<'_>> {
        validate_name(name)?;
        self.verify_pinned()?;
        let temporary = format!(
            "{STAGE_PREFIX}{}-{:032x}{STAGE_SUFFIX}",
            std::process::id(),
            rand::random::<u128>()
        );
        let file = create_child(self.staging_directory(), OsStr::new(&temporary))?;
        self.verify_pinned()?;
        Ok(StagedFile {
            directory: self,
            file: Some(file),
            temporary,
            name: name.to_owned(),
            digest: None,
            published: false,
        })
    }
}

pub(super) struct StagedFile<'a> {
    directory: &'a FrozenDirectory,
    file: Option<File>,
    temporary: String,
    name: String,
    digest: Option<[u8; 32]>,
    published: bool,
}

impl<'a> StagedFile<'a> {
    pub(super) fn receive(&mut self, reader: &mut impl Read, len: u64) -> io::Result<()> {
        if self.digest.is_some() {
            return Err(invalid("body already received"));
        }
        let mut file = self
            .file
            .take()
            .ok_or_else(|| invalid("body already failed"))?;
        match read_exact_digest(reader, &mut file, len) {
            Ok(digest) => {
                self.digest = Some(digest);
                self.file = Some(file);
                Ok(())
            }
            Err(error) => {
                // 收了一半就失败：句柄在这里关掉、半截文件在这里删掉，不给目录
                // 留残骸（Windows 侧靠 delete-on-close 达到同一效果）。
                drop(file);
                let _ = remove_child(
                    self.directory.staging_directory(),
                    OsStr::new(&self.temporary),
                );
                Err(error)
            }
        }
    }

    #[cfg(test)]
    pub(super) fn commit(self, sha256: [u8; 32]) -> io::Result<String> {
        self.prepare_commit(sha256)?.publish()
    }

    pub(super) fn prepare_commit(self, sha256: [u8; 32]) -> io::Result<PreparedFile<'a>> {
        if self.digest != Some(sha256) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "body digest mismatch",
            ));
        }
        let file = self.file.as_ref().unwrap();
        file.sync_all()?;
        // 钉住名字挡不住「另开一个句柄改内容」，所以发布前再核一遍祖先目录。
        self.directory.verify_pinned()?;
        mark_downloaded(file)?;
        Ok(PreparedFile(self))
    }
}

impl Drop for StagedFile<'_> {
    fn drop(&mut self) {
        if self.published {
            return;
        }
        // 句柄先关，再删名字：macOS 允许删掉已打开的文件，但先关更干净。
        drop(self.file.take());
        let _ = remove_child(
            self.directory.staging_directory(),
            OsStr::new(&self.temporary),
        );
    }
}

pub(super) struct PreparedFile<'a>(StagedFile<'a>);

impl<'a> PreparedFile<'a> {
    pub(super) fn publish(mut self) -> io::Result<String> {
        let directory = self.0.directory;
        directory.verify_pinned()?;
        for index in 0..1000 {
            let name = if index == 0 {
                self.0.name.clone()
            } else {
                suffixed_name(&self.0.name, index)
            };
            match rename_exclusive(
                directory.staging_directory(),
                OsStr::new(&self.0.temporary),
                directory.directory(),
                OsStr::new(&name),
            ) {
                Ok(()) => {
                    // 名字已经落到最终形态，别再删临时文件。
                    self.0.published = true;
                    return Ok(name);
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "no available destination name",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::fs;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let dir =
                std::env::temp_dir().join(format!("xlink-lan-mac-{:032x}", rand::random::<u128>()));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// 读回来件标记（`com.apple.quarantine` 扩展属性）。
    fn quarantine_value(path: &Path) -> io::Result<String> {
        let path = CString::new(path.as_os_str().as_bytes()).unwrap();
        let name = CString::new("com.apple.quarantine").unwrap();
        let mut buffer = vec![0u8; 512];
        // SAFETY: 路径、名字与缓冲区都在本次调用内有效。
        let size = unsafe {
            libc::getxattr(
                path.as_ptr(),
                name.as_ptr(),
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                0,
                0,
            )
        };
        if size < 0 {
            return Err(io::Error::last_os_error());
        }
        buffer.truncate(size as usize);
        Ok(String::from_utf8_lossy(&buffer).into_owned())
    }

    #[test]
    fn rejects_windows_reserved_names_and_keeps_byte_budget() {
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
        // macOS 的 NAME_MAX 是 255 **字节**：255 个汉字（753 字节）必须被拒。
        let long = format!("{}.txt", "吃".repeat(251));
        assert!(validate_name(&long).is_err());
        assert!(validate_name(&format!("{}.txt", "吃".repeat(80))).is_ok());
        assert!(validate_name("中文.txt").is_ok());
        // 后缀预算按字节算，截断后仍然落在 255 字节内。
        let suffix = suffixed_name(&long, 999);
        assert!(suffix.len() <= 255, "{} 字节", suffix.len());
        assert!(suffix.ends_with(" (999).txt"));
    }

    #[test]
    fn streams_one_body_and_commits_marked_file_without_overwrite() {
        let temp = TestDir::new();
        let directory = FrozenDirectory::open_default(&temp.0, 3).unwrap();
        std::fs::write(directory.path().join("a.txt"), b"old").unwrap();
        std::fs::create_dir(directory.path().join("A (1).txt")).unwrap();
        let mut stage = directory.stage("A.txt").unwrap();
        let mut reader = &b"newfollowing-frame"[..];
        stage.receive(&mut reader, 3).unwrap();
        assert_eq!(reader, b"following-frame");
        let name = stage.commit(Sha256::digest(b"new").into()).unwrap();
        assert_eq!(name, "A (2).txt");
        assert_eq!(
            std::fs::read(directory.path().join("a.txt")).unwrap(),
            b"old"
        );
        assert!(directory.path().join("A (1).txt").is_dir());
        assert_eq!(std::fs::read(directory.path().join(&name)).unwrap(), b"new");
        // 来件标记：macOS 对应 Zone.Identifier 的隔离属性
        assert!(quarantine_value(&directory.path().join(&name))
            .unwrap()
            .starts_with("0083;"));
        // 临时文件不留痕
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 3);
    }

    #[test]
    fn rejects_symlinks_in_selected_and_default_paths() {
        let temp = TestDir::new();
        let outside = temp.0.join("outside");
        let link = temp.0.join("received");
        std::fs::create_dir_all(outside.join("child")).unwrap();
        std::fs::write(outside.join("secret.txt"), b"not selected").unwrap();
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert!(FrozenDirectory::open(&link, 0).is_err());
        assert!(FrozenDirectory::open(&link.join("child"), 0).is_err());
        assert!(FrozenDirectory::open_default(&temp.0, 0).is_err());
        assert!(Source::open(&link.join("secret.txt")).is_err());
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 2);
        std::fs::remove_file(&link).unwrap();
    }

    #[test]
    fn pins_ancestors_so_rename_does_not_redirect_writes() {
        let temp = TestDir::new();
        let parent = temp.0.join("parent");
        let child = parent.join("child");
        std::fs::create_dir_all(&child).unwrap();
        let frozen = FrozenDirectory::open(&child, 0).unwrap();
        // 目录被改名后，钉住的 fd 仍指向同一个 inode：写入不会落到别处。
        std::fs::rename(&child, parent.join("other")).unwrap();
        let mut stage = frozen.stage("kept.txt").unwrap();
        stage.receive(&mut &b"data"[..], 4).unwrap();
        let name = stage.commit(Sha256::digest(b"data").into()).unwrap();
        assert_eq!(name, "kept.txt");
        assert_eq!(
            std::fs::read(parent.join("other").join(&name)).unwrap(),
            b"data"
        );
        drop(frozen);
        assert!(std::fs::rename(parent.join("other"), temp.0.join("moved")).is_ok());
    }

    #[test]
    fn rejects_relative_and_parent_paths() {
        assert!(FrozenDirectory::open(Path::new("relative/dir"), 0).is_err());
        assert!(FrozenDirectory::open(Path::new("../escape"), 0).is_err());
    }

    #[test]
    fn receives_empty_body_and_cleans_only_its_rejected_staging() {
        let temp = TestDir::new();
        let directory = FrozenDirectory::open(&temp.0, 0).unwrap();
        std::fs::write(directory.path().join(".xlink-lan-user.part"), b"keep").unwrap();
        let mut short = directory.stage("short").unwrap();
        assert_eq!(
            short.receive(&mut &b"short"[..], 6).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        let mut corrupt = directory.stage("corrupt").unwrap();
        corrupt.receive(&mut &b"bad"[..], 3).unwrap();
        assert!(corrupt.commit([0; 32]).is_err());
        let mut empty = directory.stage("empty").unwrap();
        empty.receive(&mut &b""[..], 0).unwrap();
        let name = empty.commit(Sha256::digest(b"").into()).unwrap();
        assert_eq!(std::fs::read(directory.path().join(name)).unwrap(), b"");
        assert_eq!(
            std::fs::read(directory.path().join(".xlink-lan-user.part")).unwrap(),
            b"keep"
        );
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 2);
    }

    #[test]
    fn default_staging_does_not_share_the_published_directory() {
        let temp = TestDir::new();
        let frozen = FrozenDirectory::open_default(&temp.0, 4).unwrap();
        let mut first = frozen.stage("saved.txt").unwrap();
        first.receive(&mut &b"data"[..], 4).unwrap();
        first.commit(Sha256::digest(b"data").into()).unwrap();
        let second = frozen.stage("next.txt").unwrap();
        assert_eq!(fs::read_dir(frozen.path()).unwrap().count(), 1);
        drop(second);
        let reopened = FrozenDirectory::open_default(&temp.0, 0).unwrap();
        assert_eq!(
            fs::read(reopened.path().join("saved.txt")).unwrap(),
            b"data"
        );
        assert!(FrozenDirectory::open_custom(&temp.0, &temp.0.join(STAGE_DIRECTORY), 0).is_err());
    }

    #[test]
    fn abandoned_process_leaves_no_staging_file_after_sweep() {
        const CHILD_DIR: &str = "XLINK_TEST_LAN_MAC_ABANDONED_STAGE";
        if let Some(home) = std::env::var_os(CHILD_DIR) {
            let frozen = FrozenDirectory::open_default(Path::new(&home), 7).unwrap();
            let mut stage = frozen.stage("should-not-exist").unwrap();
            stage.receive(&mut &b"partial"[..], 7).unwrap();
            // 不走析构直接退出：模拟进程被杀。
            std::process::exit(41);
        }
        let temp = TestDir::new();
        let frozen = FrozenDirectory::open_default(&temp.0, 0).unwrap();
        let (_, module) = module_path!().split_once("::").unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg(format!(
                "{module}::abandoned_process_leaves_no_staging_file_after_sweep"
            ))
            .env(CHILD_DIR, &temp.0)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(41));
        let staging = temp.0.join(STAGE_DIRECTORY);
        assert_eq!(fs::read_dir(&staging).unwrap().count(), 1);
        // 主人已死（pid 不在了），下一次打开默认接收目录时清掉残留。
        drop(frozen);
        let again = FrozenDirectory::open_default(&temp.0, 0).unwrap();
        assert_eq!(std::fs::read_dir(again.path()).unwrap().count(), 0);
        assert_eq!(fs::read_dir(staging).unwrap().count(), 0);
    }

    /// 选中的源是 FIFO/字符设备时必须立刻拒，不能把传输任务永久挂住。
    #[test]
    fn a_fifo_source_is_rejected_without_blocking() {
        let temp = TestDir::new();
        let fifo = temp.0.join("pipe");
        let path = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: 路径是本次调用内有效的 NUL 结尾字符串。
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        let started = std::time::Instant::now();
        assert!(Source::open(&fifo).is_err());
        assert!(
            started.elapsed() < std::time::Duration::from_secs(1),
            "FIFO 不该把传输任务挂住"
        );
        // 即便绕过类型预判真的去 open，O_NONBLOCK 也保证不阻塞。
        let directories = pin_directories(&temp.0).unwrap();
        let started = std::time::Instant::now();
        let handle = open_no_follow(
            directories.last().unwrap(),
            OsStr::new("pipe"),
            libc::O_RDONLY | libc::O_NONBLOCK,
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(1),
            "O_NONBLOCK 打开 FIFO 不该阻塞"
        );
        assert!(handle.is_ok(), "{:?}", handle.err());
    }

    /// 源文件是软链接必须拒：打开时带 O_NOFOLLOW，软链接直接 ELOOP。
    #[test]
    fn a_symlinked_source_file_is_rejected() {
        let temp = TestDir::new();
        let real = temp.0.join("real.txt");
        let link = temp.0.join("link.txt");
        std::fs::write(&real, b"secret").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(Source::open(&link).is_err());
    }

    /// 源文件是硬链接必须拒：dev/ino 比对抓不到——硬链接和被指向的文件**就是
    /// 同一个 inode**，比对必然通过。macOS 没有 Linux 那样的硬链接保护，只能靠
    /// 链接数：普通文件的 nlink 正常是 1。
    #[test]
    fn a_hard_linked_source_file_is_rejected() {
        let temp = TestDir::new();
        let secret = temp.0.join("secret.txt");
        let alias = temp.0.join("harmless.txt");
        std::fs::write(&secret, b"TOP-SECRET-CONTENT").unwrap();
        std::fs::hard_link(&secret, &alias).unwrap();
        assert!(Source::open(&alias).is_err());
    }

    /// 根目录下的软链接不能用 `..` 逃出 `/private/`：内核会解析掉 `..`
    /// （"/private/../System" 实际落在 "/System"），只比目标串前缀会被绕过。
    #[test]
    fn a_root_symlink_cannot_escape_the_private_prefix() {
        // 规范化之后真的不在 /private 之下的，一律拒。
        assert!(root_child_from_symlink("/private/../System").is_err());
        assert!(root_child_from_symlink("/private/../../System").is_err());
        assert!(root_child_from_symlink("/usr").is_err());
        assert!(root_child_from_symlink("/System/Volumes/Data/home").is_err());
        // 目标不存在也拒（canonicalize 失败）。
        assert!(root_child_from_symlink("/private/../no-such-dir-xyz").is_err());
        // 系统自己的 firmlink 放行：规范化之后仍在 /private 之下。
        assert_eq!(
            root_child_from_symlink("/private/var").unwrap(),
            "private/var"
        );
        // "/etc" 本身是 /private/etc 的 firmlink，规范化后仍落在 /private 之下。
        assert_eq!(
            root_child_from_symlink("/private/../etc").unwrap(),
            "private/etc"
        );
    }

    /// 同一秒内的改动（等长改写）必须被发现：秒级时间戳看不出，纳秒能看出。
    #[test]
    fn a_change_within_the_same_second_is_detected() {
        let temp = TestDir::new();
        let path = temp.0.join("src.txt");
        std::fs::write(&path, b"hello").unwrap();
        let mut handle = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        // 把 mtime 钉成一个已知的秒 + 纳秒，之后只改纳秒。
        let fixed = std::time::UNIX_EPOCH + std::time::Duration::new(1_700_000_000, 123_456_789);
        handle
            .set_times(std::fs::FileTimes::new().set_modified(fixed))
            .unwrap();
        let source = Source::open(&path).unwrap();
        handle.set_len(0).unwrap();
        handle.write_all(b"world").unwrap();
        handle
            .set_times(
                std::fs::FileTimes::new().set_modified(fixed + std::time::Duration::new(0, 1)),
            )
            .unwrap();
        let after = stamp(&stat(&handle).unwrap());
        // 秒相同、纳秒不同：只比秒的话这次改动根本看不出来。
        assert_eq!(source.times.modified.0, after.modified.0);
        assert_ne!(source.times.modified.1, after.modified.1);
        assert_eq!(
            source.send(&mut io::sink()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn sources_are_regular_and_stream_exactly_once() {
        let temp = TestDir::new();
        let path = temp.0.join("测试.txt");
        std::fs::write(&path, b"hello").unwrap();
        assert!(Source::open(&temp.0).is_err());
        let source = Source::open(&path).unwrap();
        assert_eq!((source.name(), source.len()), ("测试.txt", 5));
        let mut body = Vec::new();
        let hash = source.send(&mut body).unwrap();
        assert_eq!(body, b"hello");
        assert_eq!(hash, <[u8; 32]>::from(Sha256::digest(b"hello")));
        // 源被另一个句柄改了时间戳就算源已变：macOS 没有 Windows 的独占共享
        // 模式，靠 mtime/ctime 比对兜住这一类改动。
        let source = Source::open(&path).unwrap();
        let handle = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        handle
            .set_times(std::fs::FileTimes::new().set_modified(std::time::SystemTime::UNIX_EPOCH))
            .unwrap();
        assert_eq!(
            source.send(&mut io::sink()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn landing_whitelist_is_stricter_than_read_whitelist() {
        for kind in ["apfs", "hfs", "hfs+", "msdos", "exfat", "ufs"] {
            assert!(readable_volume(kind), "{kind}");
        }
        for kind in ["apfs", "hfs", "hfs+"] {
            assert!(landing_volume(kind), "{kind}");
        }
        for kind in ["msdos", "exfat", "ufs", "nfs", "smbfs", "autofs", "devfs"] {
            assert!(!landing_volume(kind), "{kind}");
        }
        for kind in ["nfs", "smbfs", "autofs", "devfs"] {
            assert!(!readable_volume(kind), "{kind}");
        }
    }
}
