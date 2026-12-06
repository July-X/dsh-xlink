use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Search {
    directory: Option<RelativeFile>,
    query: String,
}

impl Search {
    pub(super) fn parse(directory: &str, query: &str) -> Option<Self> {
        if query.is_empty() || query.len() > 128 || query.chars().any(char::is_control) {
            return None;
        }
        let directory = if directory == "." {
            None
        } else {
            let path = RelativeFile::parse(directory)?;
            let mut parts = path.as_str().split('/');
            if parts.clone().count() > 8 || parts.any(|part| part.starts_with('.')) {
                return None;
            }
            Some(path)
        };
        Some(Self {
            directory,
            query: query.to_owned(),
        })
    }

    pub(super) fn directory(&self) -> &str {
        self.directory.as_ref().map_or(".", RelativeFile::as_str)
    }

    pub(super) fn query(&self) -> &str {
        &self.query
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RelativeFile(String);

impl RelativeFile {
    pub(super) fn parse(input: &str) -> Option<Self> {
        if input.len() > 1024 {
            return None;
        }
        let path = input.replace('\\', "/");
        for part in path.split('/') {
            if part.is_empty()
                || part.ends_with(['.', ' '])
                || part.contains([':', '<', '>', '"', '|', '?', '*'])
                || part.chars().any(char::is_control)
                || part.encode_utf16().count() > 255
            {
                return None;
            }
        }
        Some(Self(path))
    }

    pub(super) fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(windows)]
pub(super) use windows::Workspace;
#[cfg(windows)]
mod windows_search;

// shortcut: keep the Darwin reader test-only until its APFS boundary is exercised on Intel macOS.
#[cfg(all(test, target_os = "macos", target_arch = "x86_64"))]
mod macos_read;

#[cfg(any(windows, all(test, target_os = "macos", target_arch = "x86_64")))]
fn read_small_text(file: &std::fs::File) -> Option<String> {
    use std::io::Read;

    const MAX_TEXT: usize = 8192;
    let mut bytes = Vec::new();
    file.take((MAX_TEXT + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_TEXT {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    text.chars()
        .all(|ch| !ch.is_control() || matches!(ch, '\r' | '\n' | '\t'))
        .then_some(text)
}

#[cfg(not(windows))]
pub(super) struct Workspace;

#[cfg(not(windows))]
impl Workspace {
    pub(super) fn pin(_: &Path, _: &str) -> Option<Self> {
        // shortcut: deny on platforms without a verified handle-relative opener.
        None
    }

    pub(super) fn pin_for_search(_: &Path, _: &str) -> Option<Self> {
        None
    }

    pub(super) fn read(&self, _: &RelativeFile) -> Option<String> {
        None
    }

    pub(super) fn supports_search(&self) -> bool {
        false
    }

    pub(super) fn search(&self, _: &Search) -> Option<String> {
        None
    }
}

#[cfg(windows)]
mod windows {
    use super::{Path, RelativeFile};
    use std::ffi::OsStr;
    use std::fs::{File, OpenOptions};
    use std::os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    };
    use std::path::{Component, Prefix};
    use std::ptr::null_mut;
    use std::sync::Mutex;
    use windows_sys::Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            NtOpenFile, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN_REPARSE_POINT,
            FILE_SYNCHRONOUS_IO_NONALERT,
        },
    };
    use windows_sys::Win32::{
        Foundation::{OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, UNICODE_STRING},
        Storage::FileSystem::{
            GetDriveTypeW, GetFileInformationByHandle, GetFileType, GetVolumeInformationByHandleW,
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY,
            FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
            FILE_TYPE_DISK, SYNCHRONIZE,
        },
        System::{WindowsProgramming::DRIVE_FIXED, IO::IO_STATUS_BLOCK},
    };

    pub(super) const DIRECTORY_ACCESS: u32 = FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
    pub(super) const DIRECTORY_SHARING: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE;

    // Omitting FILE_SHARE_DELETE keeps each directory in its validated parent until the read ends.
    pub(in crate::acp) struct Workspace {
        pub(super) directories: Vec<File>,
        pub(super) listing: Option<Mutex<()>>,
    }

    impl Workspace {
        pub(in crate::acp) fn pin(project: &Path, cwd: &str) -> Option<Self> {
            Self::pin_directory(project, cwd, false)
        }

        pub(in crate::acp) fn pin_for_search(project: &Path, cwd: &str) -> Option<Self> {
            Self::pin_directory(project, cwd, true)
        }

        fn pin_directory(project: &Path, cwd: &str, listing: bool) -> Option<Self> {
            let cwd = Path::new(cwd);
            let original = super::super::native::display_path(cwd).replace('/', "\\");
            let canonical = super::super::native::display_path(project);
            let original = original.trim_end_matches('\\');
            let canonical = canonical.trim_end_matches('\\');
            let workspace = Self::pin_path(project, listing)?;
            // A spelling difference (8.3 short name, case, a trailing `.`) is no evidence of a
            // different directory, so only the handle identity below may reject it.
            if original != canonical {
                let current = Self::pin_path(cwd, false)?;
                // Confirm both safe handles identify the same directory, including on case-sensitive NTFS.
                if identity(current.directories.last()?)?
                    != identity(workspace.directories.last()?)?
                    || cwd.canonicalize().ok()?.as_path() != project
                {
                    return None;
                }
            }
            Some(workspace)
        }

        fn pin_path(project: &Path, listing: bool) -> Option<Self> {
            let mut parts = project.components().peekable();
            let Some(Component::Prefix(prefix)) = parts.next() else {
                return None;
            };
            let (Prefix::Disk(_) | Prefix::VerbatimDisk(_)) = prefix.kind() else {
                return None;
            };
            if parts.next()? != Component::RootDir {
                return None;
            }
            let mut volume = prefix.as_os_str().to_os_string();
            volume.push("\\");
            let drive: Vec<_> = volume.encode_wide().chain([0]).collect();
            // SAFETY: drive is a NUL-terminated UTF-16 root.
            if unsafe { GetDriveTypeW(drive.as_ptr()) } != DRIVE_FIXED {
                return None;
            }
            let root = OpenOptions::new()
                .access_mode(
                    DIRECTORY_ACCESS
                        | if listing && parts.peek().is_none() {
                            FILE_LIST_DIRECTORY
                        } else {
                            0
                        },
                )
                .share_mode(DIRECTORY_SHARING)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(volume)
                .ok()?;
            file_info(&root, true)?;
            let mut fs = [0u16; 8];
            // SAFETY: the live root handle and writable filesystem-name buffer last through the call.
            if unsafe {
                GetVolumeInformationByHandleW(
                    root.as_raw_handle(),
                    null_mut(),
                    0,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    fs.as_mut_ptr(),
                    fs.len() as u32,
                )
            } == 0
                || fs[..5] != [78, 84, 70, 83, 0]
            {
                return None;
            }
            let mut pinned = vec![root];
            while let Some(part) = parts.next() {
                let Component::Normal(name) = part else {
                    return None;
                };
                let parent = pinned.last()?;
                let child = if listing && parts.peek().is_none() {
                    open_listing_directory(parent, name)?
                } else {
                    open_child(parent, name, true)?
                };
                pinned.push(child);
            }
            Some(Self {
                directories: pinned,
                listing: listing.then(|| Mutex::new(())),
            })
        }

        pub(in crate::acp) fn read(&self, path: &RelativeFile) -> Option<String> {
            let mut parents = Vec::new();
            let mut parts = path.as_str().split('/').peekable();
            while let Some(part) = parts.next() {
                let parent = parents.last().or_else(|| self.directories.last())?;
                let directory = parts.peek().is_some();
                let file = open_child(parent, OsStr::new(part), directory)?;
                if directory {
                    parents.push(file);
                    continue;
                }
                return read_text(&file);
            }
            None
        }
    }

    pub(super) fn open_listing_directory(parent: &File, name: &OsStr) -> Option<File> {
        let directory = open_relative(
            parent,
            name,
            DIRECTORY_ACCESS | FILE_LIST_DIRECTORY,
            DIRECTORY_SHARING,
            FILE_DIRECTORY_FILE,
        )
        .ok()?;
        file_info(&directory, true)?;
        Some(directory)
    }

    pub(super) fn read_text(file: &File) -> Option<String> {
        let text = super::read_small_text(file)?;
        file_info(file, false)?;
        Some(text)
    }

    pub(super) fn file_info(file: &File, directory: bool) -> Option<BY_HANDLE_FILE_INFORMATION> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: both calls use the open file handle and the writable info buffer.
        if unsafe {
            GetFileType(file.as_raw_handle()) != FILE_TYPE_DISK
                || GetFileInformationByHandle(file.as_raw_handle(), &mut info) == 0
        } || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
            || (!directory && info.nNumberOfLinks != 1)
        {
            return None;
        }
        Some(info)
    }

    fn identity(directory: &File) -> Option<(u32, u32, u32)> {
        let info = file_info(directory, true)?;
        Some((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    }

    pub(super) fn open_child(parent: &File, name: &OsStr, directory: bool) -> Option<File> {
        let (access, sharing, kind) = if directory {
            (DIRECTORY_ACCESS, DIRECTORY_SHARING, FILE_DIRECTORY_FILE)
        } else {
            (
                FILE_READ_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                FILE_SHARE_READ,
                FILE_NON_DIRECTORY_FILE,
            )
        };
        let file = open_relative(parent, name, access, sharing, kind).ok()?;
        file_info(&file, directory)?;
        Some(file)
    }

    pub(super) fn open_relative(
        parent: &File,
        name: &OsStr,
        access: u32,
        sharing: u32,
        kind: u32,
    ) -> Result<File, i32> {
        use windows_sys::Win32::Foundation::STATUS_INVALID_PARAMETER;
        let mut wide: Vec<u16> = name.encode_wide().collect();
        if wide.is_empty() || wide.iter().any(|&ch| matches!(ch, 0 | 47 | 58 | 92)) {
            return Err(STATUS_INVALID_PARAMETER);
        }
        let length = u16::try_from(wide.len().checked_mul(2).ok_or(STATUS_INVALID_PARAMETER)?)
            .map_err(|_| STATUS_INVALID_PARAMETER)?;
        let mut name = UNICODE_STRING {
            Length: length,
            MaximumLength: length,
            Buffer: wide.as_mut_ptr(),
        };
        let object = OBJECT_ATTRIBUTES {
            Length: std::mem::size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: parent.as_raw_handle(),
            ObjectName: &mut name,
            Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
            ..Default::default()
        };
        let mut handle = null_mut();
        let mut status = IO_STATUS_BLOCK::default();
        // SAFETY: the parent handle, name and output allocations are valid for this synchronous open.
        let result = unsafe {
            NtOpenFile(
                &mut handle,
                access,
                &object,
                &mut status,
                sharing,
                kind | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            )
        };
        if result != 0 || handle.is_null() {
            return Err(result);
        }
        // SAFETY: NtOpenFile returned a fresh owned disk handle, transferred to File once.
        Ok(unsafe { File::from_raw_handle(handle) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_requires_a_literal_and_a_visible_relative_directory() {
        for path in [
            "",
            "..",
            "name/../other",
            ".git",
            "src/.private",
            "Z:\\work",
            "\\outside",
            "a/b/c/d/e/f/g/h/i",
        ] {
            assert!(Search::parse(path, "sample").is_none(), "{path}");
        }
        for query in ["", "a\nb", "\0", &"文".repeat(43)] {
            assert!(Search::parse(".", query).is_none());
        }
        assert_eq!(
            Search::parse(r"src\doc", ".[sample]").unwrap().directory(),
            "src/doc"
        );
        assert_eq!(
            Search::parse(".", ".[sample]").unwrap().query(),
            ".[sample]"
        );
    }

    #[cfg(windows)]
    #[test]
    fn workspace_search_uses_handle_listing_and_bounded_text_reads() {
        use serde_json::{json, Value};
        use std::ffi::OsString;
        use std::fs;
        use std::os::windows::ffi::OsStringExt;
        use std::os::windows::fs::OpenOptionsExt;

        let temp = std::env::temp_dir().join(format!("acp-search-{:016x}", rand::random::<u64>()));
        let root = temp.join("workspace");
        let other = temp.join("other");
        fs::create_dir_all(root.join("nested")).unwrap();
        fs::create_dir(&other).unwrap();
        let project = root.canonicalize().unwrap();
        let workspace = Workspace::pin_for_search(&project, root.to_str().unwrap()).unwrap();
        assert!(!workspace.supports_search());
        assert!(workspace
            .search(&Search::parse(".", "marker").unwrap())
            .is_none());
        fs::create_dir_all(root.join(".git/objects")).unwrap();
        fs::write(root.join(".git/HEAD"), "ref: refs/heads/lab\n").unwrap();
        fs::write(root.join(".git/secret.md"), "marker out of scope").unwrap();
        fs::write(
            root.join("inside.MD"),
            "line one\nmarker inside\nMarker only",
        )
        .unwrap();
        fs::write(root.join(".hidden.md"), "marker hidden").unwrap();
        fs::write(root.join("excluded.json"), "marker unsupported").unwrap();
        fs::write(root.join("binary.txt"), b"marker\0").unwrap();
        fs::write(
            root.join("large.txt"),
            format!("marker{}", "a".repeat(8192)),
        )
        .unwrap();
        fs::write(root.join("nested/child.txt"), "marker child").unwrap();
        let foreign = other.join("foreign.txt");
        fs::write(&foreign, "marker outside").unwrap();
        fs::hard_link(&foreign, root.join("linked.txt")).unwrap();
        crate::shell::link::make_junction(&other, &root.join("junction")).unwrap();
        fs::create_dir_all(root.join("subrepo/.git")).unwrap();
        fs::write(root.join("subrepo/file.txt"), "marker nested repo").unwrap();
        assert!(workspace.supports_search());

        let search = |directory| -> Option<Value> {
            let response = workspace.search(&Search::parse(directory, "marker")?)?;
            serde_json::from_str(&response).ok()
        };
        let result = search(".").unwrap();
        assert_eq!(
            result["matches"],
            json!([{"file":"inside.MD","line":2,"snippet":"marker inside"}])
        );
        assert_eq!(result["truncated"], true);
        assert_eq!(search(".").unwrap(), result);
        fs::write(root.join("nested/ignored.bin"), "marker excluded").unwrap();
        let complete = search("nested").unwrap();
        assert_eq!(
            complete["matches"],
            json!([{"file":"child.txt","line":1,"snippet":"marker child"}])
        );
        assert_eq!(complete["truncated"], false);

        let bad_name =
            OsString::from_wide(&[0xd800, b'.' as u16, b't' as u16, b'x' as u16, b't' as u16]);
        let undecodable = root.join("nested").join(bad_name);
        fs::write(&undecodable, "marker undecodable").unwrap();
        let incomplete = search("nested").unwrap();
        assert_eq!(incomplete["matches"], complete["matches"]);
        assert_eq!(incomplete["truncated"], true);
        fs::remove_file(undecodable).unwrap();
        for directory in ["junction", "subrepo", "missing", ".git", ".."] {
            assert!(search(directory).is_none(), "{directory}");
        }

        fs::create_dir(root.join("oversize")).unwrap();
        fs::write(
            root.join("oversize/only.txt"),
            format!("marker {}", "x".repeat(8192)),
        )
        .unwrap();
        let only_large = search("oversize").unwrap();
        assert_eq!(only_large["matches"], json!([]));
        assert_eq!(only_large["truncated"], true);

        let exclusive = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(root.join("nested/child.txt"))
            .unwrap();
        let unreadable = search("nested").unwrap();
        assert_eq!(unreadable["matches"], json!([]));
        assert_eq!(unreadable["truncated"], true);
        drop(exclusive);

        for (dir, count, ext) in [("entries", 140, "bin"), ("files", 35, "txt")] {
            fs::create_dir(root.join(dir)).unwrap();
            for number in 0..count {
                fs::write(
                    root.join(dir).join(format!("{number:03}.{ext}")),
                    "no result",
                )
                .unwrap();
            }
            let bounded = search(dir).unwrap();
            assert_eq!(bounded["matches"], json!([]));
            assert_eq!(bounded["truncated"], true);
        }
        fs::write(
            root.join("nested/child.txt"),
            format!(
                "marker{}\n{}",
                "界".repeat(300),
                "marker short\n".repeat(19)
            ),
        )
        .unwrap();
        let bounded = search("nested").unwrap();
        assert_eq!(bounded["matches"].as_array().unwrap().len(), 12);
        assert_eq!(
            bounded["matches"][0]["snippet"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            160
        );
        assert_eq!(bounded["truncated"], true);
        drop(workspace);
        fs::remove_dir_all(temp).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn workspace_search_keeps_a_git_linked_worktree_inside_its_approved_root() {
        use serde_json::{json, Value};
        use std::{fs, process::Command};

        let temp =
            std::env::temp_dir().join(format!("acp-worktree-{:016x}", rand::random::<u64>()));
        let main = temp.join("main");
        let root = temp.join("linked tree");
        let outside = temp.join("outside");
        fs::create_dir_all(&main).unwrap();
        fs::create_dir(&outside).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .current_dir(&main)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", temp.join("no-user-config"))
                .env("GIT_CONFIG_COUNT", "0")
                .env_remove("GIT_CONFIG_PARAMETERS")
                .env_remove("GIT_DIR")
                .env_remove("GIT_COMMON_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .env_remove("GIT_OBJECT_DIRECTORY")
                .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "--quiet", "--template="]);
        git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "initial",
        ]);
        git(&[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            root.to_str().unwrap(),
            "HEAD",
        ]);
        let marker_path = root.join(".git");
        let marker = fs::read_to_string(&marker_path).unwrap();
        let workspace =
            Workspace::pin_for_search(&root.canonicalize().unwrap(), root.to_str().unwrap())
                .unwrap();
        fs::write(root.join("inside.txt"), "marker in worktree").unwrap();
        fs::write(main.join("outside.txt"), "marker in main checkout").unwrap();
        fs::write(outside.join("secret.txt"), "marker out of scope").unwrap();
        fs::hard_link(outside.join("secret.txt"), root.join("hardlink.txt")).unwrap();
        crate::shell::link::make_junction(&outside, &root.join("junction")).unwrap();
        fs::create_dir(root.join("nested")).unwrap();
        fs::write(root.join("nested/.git"), &marker).unwrap();
        fs::write(root.join("nested/file.txt"), "marker in nested worktree").unwrap();
        let search = |directory| -> Option<Value> {
            serde_json::from_str(&workspace.search(&Search::parse(directory, "marker")?)?).ok()
        };
        assert!(workspace.supports_search());
        let expected = json!([{"file":"inside.txt","line":1,"snippet":"marker in worktree"}]);
        assert_eq!(search(".").unwrap()["matches"], expected);
        for directory in ["nested", "junction", "..", outside.to_str().unwrap()] {
            assert!(search(directory).is_none(), "{directory}");
        }
        fs::rename(&main, temp.join("offline-main")).unwrap();
        assert_eq!(search(".").unwrap()["matches"], expected);
        fs::write(
            &marker_path,
            "gitdir: ../main/.git/worktrees/linked-tree\r\n",
        )
        .unwrap();
        assert_eq!(search(".").unwrap()["matches"], expected);
        for fake in [
            "ordinary text\n",
            "gitdir: ../main/.git/modules/submodule\n",
            "gitdir: ../elsewhere\n",
            "gitdir: .git/worktrees/impossible\n",
            "gitdir: F:relative/.git/worktrees/linked\n",
            "gitdir: //server/share/.git/worktrees/linked\n",
            "gitdir: ../main/.git/worktrees/linked\nsecond line\n",
            "gitdir: ../main/.git/worktrees/../\n",
        ] {
            fs::write(&marker_path, fake).unwrap();
            assert!(!workspace.supports_search(), "{fake}");
            assert!(search(".").is_none(), "{fake}");
        }
        fs::write(&marker_path, format!("{}{}", "x".repeat(4096), marker)).unwrap();
        assert!(search(".").is_none());
        fs::remove_file(&marker_path).unwrap();
        let external_marker = outside.join("marker");
        fs::write(&external_marker, &marker).unwrap();
        fs::hard_link(&external_marker, &marker_path).unwrap();
        assert!(search(".").is_none());
        fs::remove_file(&marker_path).unwrap();
        fs::create_dir(outside.join("objects")).unwrap();
        fs::write(outside.join("HEAD"), "ref: refs/heads/lab\n").unwrap();
        crate::shell::link::make_junction(&outside, &marker_path).unwrap();
        assert!(search(".").is_none());
        drop(workspace);
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn workspace_paths_reject_absolute_paths_traversal_and_streams() {
        for path in [
            "",
            ".",
            "../file",
            "a/../file",
            "a/./file",
            "a//b",
            "a/b/",
            "/a",
            "\\a",
            "C:a",
            "C:\\outside",
            r"\\server\share",
            r"\\?\C:\outside",
            "a:stream",
            "a/b.",
            "a/b ",
            "name\0.txt",
        ] {
            assert!(RelativeFile::parse(path).is_none(), "{path:?}");
        }
        assert_eq!(
            RelativeFile::parse(r"dir\文件.txt").unwrap().as_str(),
            "dir/文件.txt"
        );
    }

    #[cfg(windows)]
    #[test]
    fn pinned_workspace_reads_only_plain_regular_local_files() {
        use std::fs;
        let temp = std::env::temp_dir().join(format!("acp-read-{:016x}", rand::random::<u64>()));
        let root = temp.join("workspace");
        let outside = temp.join("outside");
        fs::create_dir_all(root.join("nested")).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(root.join("nested/inside.txt"), "inside fixture").unwrap();
        fs::write(root.join("binary"), [0, 0]).unwrap();
        fs::write(root.join("large"), vec![b'a'; 8193]).unwrap();
        let foreign = outside.join("outside.txt");
        fs::write(&foreign, "outside fixture").unwrap();
        fs::hard_link(&foreign, root.join("hardlink.txt")).unwrap();
        crate::shell::link::make_junction(&outside, &root.join("junction")).unwrap();
        let project = root.canonicalize().unwrap();
        let workspace = Workspace::pin(&project, root.to_str().unwrap()).unwrap();
        let same_working_directory = temp.join("WORKSPACE");
        let case_variant =
            Workspace::pin(&project, same_working_directory.to_str().unwrap()).unwrap();
        assert_eq!(
            case_variant
                .read(&RelativeFile::parse("nested/inside.txt").unwrap())
                .as_deref(),
            Some("inside fixture")
        );
        drop(case_variant);
        let read = |path| workspace.read(&RelativeFile::parse(path).unwrap());
        assert_eq!(
            read(r"nested\inside.txt").as_deref(),
            Some("inside fixture")
        );
        for path in [
            "nested",
            "missing",
            "binary",
            "large",
            "hardlink.txt",
            "junction/outside.txt",
        ] {
            assert!(read(path).is_none(), "{path}");
        }
        assert!(Workspace::pin(&project, outside.to_str().unwrap()).is_none());
        assert!(Workspace::pin(
            &outside.canonicalize().unwrap(),
            root.join("junction").to_str().unwrap()
        )
        .is_none());
        assert!(fs::rename(root.join("nested"), outside.join("moved")).is_ok());
        assert!(read("nested/inside.txt").is_none());
        assert!(fs::rename(&root, outside.join("moved-workspace")).is_err());
        drop(workspace);
        fs::remove_dir_all(temp).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn pinned_workspace_accepts_a_differently_spelled_working_directory() {
        use std::ffi::OsString;
        use std::fs;
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use std::path::PathBuf;
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

        let temp = std::env::temp_dir().join(format!("acp-alias-{:016x}", rand::random::<u64>()));
        let root = temp.join("workspace");
        let outside = temp.join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(root.join("inside.txt"), "inside fixture").unwrap();
        let project = root.canonicalize().unwrap();

        // Every volume resolves a trailing `.` to the same directory.
        let dotted = root.join(".");
        {
            let workspace = Workspace::pin(&project, dotted.to_str().unwrap()).unwrap();
            assert_eq!(
                workspace
                    .read(&RelativeFile::parse("inside.txt").unwrap())
                    .as_deref(),
                Some("inside fixture")
            );
        }
        assert!(Workspace::pin_for_search(&project, dotted.to_str().unwrap()).is_some());

        // The CI runner's TEMP is an 8.3 short name, so the working directory can arrive
        // spelled differently than the canonical project path.
        let wide: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
        let mut buffer = [0u16; 260];
        // SAFETY: both buffers are NUL-terminated UTF-16 and match the lengths passed in.
        let written =
            unsafe { GetShortPathNameW(wide.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) };
        if written > 0 && written as usize <= buffer.len() {
            let short = PathBuf::from(OsString::from_wide(&buffer[..written as usize]));
            if short != root {
                {
                    let workspace = Workspace::pin(&project, short.to_str().unwrap()).unwrap();
                    assert_eq!(
                        workspace
                            .read(&RelativeFile::parse("inside.txt").unwrap())
                            .as_deref(),
                        Some("inside fixture")
                    );
                }
                assert!(Workspace::pin_for_search(&project, short.to_str().unwrap()).is_some());
            }
        }

        // A different directory stays rejected.
        assert!(Workspace::pin(&project, outside.to_str().unwrap()).is_none());
        fs::remove_dir_all(temp).unwrap();
    }
}
