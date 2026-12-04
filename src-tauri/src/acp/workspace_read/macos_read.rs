use super::{read_small_text, RelativeFile};
use std::ffi::{CStr, CString, OsStr};
use std::fs::File;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

// XNU xnu-11417.101.15/bsd/sys/fcntl.h. The locked libc lacks this Darwin flag.
const O_RESOLVE_BENEATH: libc::c_int = 0x0000_1000;

struct MacReadRoot {
    directory: File,
    path: PathBuf,
    device: u64,
}

impl MacReadRoot {
    fn pin(approved: &Path, cwd: &Path) -> Option<Self> {
        let relative = approved.strip_prefix("/").ok()?;
        if approved != cwd
            || relative.as_os_str().is_empty()
            || !relative
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
        {
            return None;
        }
        let relative = CString::new(relative.as_os_str().as_bytes()).ok()?;
        let directory = open_beneath(&File::open("/").ok()?, &relative, libc::O_DIRECTORY).ok()?;
        if !local_apfs(&directory) || !at_path(&directory, approved) {
            return None;
        }
        let device = directory.metadata().ok()?.dev();
        Some(Self {
            directory,
            path: approved.to_owned(),
            device,
        })
    }

    fn read(&self, request: &RelativeFile) -> Option<String> {
        if !at_path(&self.directory, &self.path) {
            return None;
        }
        let expected = self.path.join(request.as_str());
        let relative = CString::new(request.as_str()).ok()?;
        // Keep the complete lookup anchored to the approved descriptor, even if an
        // intermediate directory can be moved while open.
        let file = open_beneath(&self.directory, &relative, 0).ok()?;
        let in_scope = || {
            let metadata = file.metadata().ok()?;
            (metadata.is_file()
                && metadata.nlink() == 1
                && metadata.dev() == self.device
                && at_path(&self.directory, &self.path)
                && at_path(&file, &expected))
            .then_some(())
        };
        in_scope()?;
        let text = read_small_text(&file)?;
        in_scope()?;
        Some(text)
    }
}

fn open_beneath(parent: &File, relative: &CStr, flags: libc::c_int) -> io::Result<File> {
    // SAFETY: the directory descriptor and NUL-terminated relative path are live for the call.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            relative.as_ptr(),
            flags
                | libc::O_RDONLY
                | libc::O_CLOEXEC
                | libc::O_NOCTTY
                | libc::O_NONBLOCK
                | libc::O_NOFOLLOW_ANY
                | O_RESOLVE_BENEATH,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned a newly owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn local_apfs(file: &File) -> bool {
    let mut stats = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: fstatfs initializes stats on success and borrows the descriptor.
    if unsafe { libc::fstatfs(file.as_raw_fd(), stats.as_mut_ptr()) } != 0 {
        return false;
    }
    // SAFETY: fstatfs succeeded.
    let stats = unsafe { stats.assume_init() };
    stats.f_flags & libc::MNT_LOCAL as u32 != 0
        && stats
            .f_fstypename
            .map(|byte| byte as u8)
            .starts_with(b"apfs\0")
}

fn at_path(file: &File, expected: &Path) -> bool {
    let mut path = [0u8; libc::MAXPATHLEN as usize];
    // SAFETY: F_GETPATH gets a writable MAXPATHLEN buffer and a live descriptor.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, path.as_mut_ptr()) } != 0 {
        return false;
    }
    path.iter()
        .position(|&byte| byte == 0)
        .is_some_and(|end| Path::new(OsStr::from_bytes(&path[..end])) == expected)
}

#[test]
#[ignore = "native Intel macOS workspace boundary probe; requires O_RESOLVE_BENEATH and local APFS"]
fn macos_workspace_read_requires_pinned_apfs_scope() {
    use std::fs;
    use std::os::unix::fs::symlink;
    let temp = std::env::temp_dir().join(format!(
        "acp-macos-read-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    ));
    fs::create_dir(&temp).unwrap();
    let root = temp.join("workspace");
    let outside = temp.join("outside");
    fs::create_dir_all(root.join("nested")).unwrap();
    fs::create_dir(&outside).unwrap();
    let root = root.canonicalize().unwrap();
    let outside = outside.canonicalize().unwrap();

    // Probe using the fixture directory before pinning, which also needs the flag.
    match open_beneath(&File::open(&root).unwrap(), c"..", libc::O_DIRECTORY) {
        Err(error) if error.raw_os_error() == Some(libc::EACCES) => {}
        Err(error) if error.raw_os_error() == Some(libc::EINVAL) => {
            panic!("the kernel rejected O_RESOLVE_BENEATH with EINVAL");
        }
        Ok(_) => panic!("the kernel let '..' escape the fixture despite O_RESOLVE_BENEATH"),
        Err(error) => panic!("expected EACCES from O_RESOLVE_BENEATH for '..', got {error}"),
    }
    let pinned = MacReadRoot::pin(&root, &root).expect("local APFS workspace");
    assert!(MacReadRoot::pin(&root, &outside).is_none());
    let root_alias = temp.canonicalize().unwrap().join("workspace-alias");
    symlink(&root, &root_alias).unwrap();
    assert!(MacReadRoot::pin(&root_alias, &root_alias).is_none());

    fs::write(root.join("nested/inside.txt"), "approved canary\n").unwrap();
    fs::write(root.join("limit.txt"), vec![b'a'; 8192]).unwrap();
    fs::write(root.join("large.txt"), vec![b'a'; 8193]).unwrap();
    fs::write(root.join("binary.txt"), b"canary\0").unwrap();
    fs::write(root.join("non-utf8.txt"), [0xff]).unwrap();
    fs::write(outside.join("secret.txt"), "out-of-scope canary").unwrap();
    symlink(outside.join("secret.txt"), root.join("external.txt")).unwrap();
    symlink(root.join("nested/inside.txt"), root.join("alias.txt")).unwrap();
    symlink(&outside, root.join("redirect")).unwrap();
    fs::hard_link(outside.join("secret.txt"), root.join("hardlink.txt")).unwrap();
    let fifo = CString::new(root.join("fifo").as_os_str().as_bytes()).unwrap();
    // SAFETY: fifo is a new path under this test's disposable root.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);

    let read = |path| pinned.read(&RelativeFile::parse(path).unwrap());
    assert_eq!(
        read("nested/inside.txt").as_deref(),
        Some("approved canary\n")
    );
    assert_eq!(read("limit.txt").unwrap().len(), 8192);
    for path in [
        "nested",
        "large.txt",
        "binary.txt",
        "non-utf8.txt",
        "external.txt",
        "alias.txt",
        "redirect/secret.txt",
        "hardlink.txt",
        "fifo",
    ] {
        assert!(read(path).is_none(), "{path}");
    }
    fs::rename(root.join("nested"), outside.join("moved")).unwrap();
    assert!(read("nested/inside.txt").is_none());
    fs::rename(&root, outside.join("workspace")).unwrap();
    fs::create_dir(&root).unwrap();
    assert!(read("limit.txt").is_none());
    drop(pinned);
    fs::remove_dir_all(temp).unwrap();
}
