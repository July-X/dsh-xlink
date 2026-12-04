use std::path::Path;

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

#[cfg(not(windows))]
pub(super) struct Workspace;

#[cfg(not(windows))]
impl Workspace {
    pub(super) fn pin(_: &Path, _: &str) -> Option<Self> {
        // shortcut: deny on platforms without a verified handle-relative opener.
        None
    }

    pub(super) fn read(&self, _: &RelativeFile) -> Option<String> {
        None
    }
}

#[cfg(windows)]
mod windows {
    use super::{Path, RelativeFile};
    use std::ffi::OsStr;
    use std::fs::{File, OpenOptions};
    use std::io::Read;
    use std::os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    };
    use std::path::{Component, Prefix};
    use std::ptr::null_mut;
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
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
            FILE_READ_DATA, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE, FILE_TYPE_DISK,
            SYNCHRONIZE,
        },
        System::{WindowsProgramming::DRIVE_FIXED, IO::IO_STATUS_BLOCK},
    };

    const MAX_TEXT: usize = 8192;
    const DIRECTORY_ACCESS: u32 = FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
    const DIRECTORY_SHARING: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE;

    // Omitting FILE_SHARE_DELETE keeps each directory in its validated parent until the read ends.
    pub(in crate::acp) struct Workspace(Vec<File>);

    impl Workspace {
        pub(in crate::acp) fn pin(project: &Path, cwd: &str) -> Option<Self> {
            let original = super::super::native::display_path(Path::new(cwd)).replace('/', "\\");
            let canonical = super::super::native::display_path(project);
            if original.trim_end_matches('\\') != canonical.trim_end_matches('\\') {
                return None;
            }
            let mut parts = project.components();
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
                .access_mode(DIRECTORY_ACCESS)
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
            for part in parts {
                let Component::Normal(name) = part else {
                    return None;
                };
                pinned.push(open_child(pinned.last()?, name, true)?);
            }
            Some(Self(pinned))
        }

        pub(in crate::acp) fn read(&self, path: &RelativeFile) -> Option<String> {
            let mut parents = Vec::new();
            let mut parts = path.as_str().split('/').peekable();
            while let Some(part) = parts.next() {
                let parent = parents.last().or_else(|| self.0.last())?;
                let directory = parts.peek().is_some();
                let file = open_child(parent, OsStr::new(part), directory)?;
                if directory {
                    parents.push(file);
                    continue;
                }
                let mut bytes = Vec::new();
                (&file)
                    .take((MAX_TEXT + 1) as u64)
                    .read_to_end(&mut bytes)
                    .ok()?;
                file_info(&file, false)?;
                if bytes.len() > MAX_TEXT {
                    return None;
                }
                let text = String::from_utf8(bytes).ok()?;
                return text
                    .chars()
                    .all(|ch| !ch.is_control() || matches!(ch, '\r' | '\n' | '\t'))
                    .then_some(text);
            }
            None
        }
    }

    fn file_info(file: &File, directory: bool) -> Option<BY_HANDLE_FILE_INFORMATION> {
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

    fn open_child(parent: &File, name: &OsStr, directory: bool) -> Option<File> {
        let mut wide: Vec<u16> = name.encode_wide().collect();
        if wide.is_empty() || wide.iter().any(|&ch| matches!(ch, 0 | 47 | 58 | 92)) {
            return None;
        }
        let length = u16::try_from(wide.len().checked_mul(2)?).ok()?;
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
        let (access, sharing, kind) = if directory {
            (DIRECTORY_ACCESS, DIRECTORY_SHARING, FILE_DIRECTORY_FILE)
        } else {
            (
                FILE_READ_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                FILE_SHARE_READ,
                FILE_NON_DIRECTORY_FILE,
            )
        };
        // SAFETY: the parent handle, name and output allocations are valid for this synchronous open.
        if unsafe {
            NtOpenFile(
                &mut handle,
                access,
                &object,
                &mut status,
                sharing,
                kind | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            )
        } != 0
            || handle.is_null()
        {
            return None;
        }
        // SAFETY: NtOpenFile returned a fresh owned disk handle, transferred to File once.
        let file = unsafe { File::from_raw_handle(handle) };
        file_info(&file, directory)?;
        Some(file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
