use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::mem::{offset_of, size_of};
use std::os::windows::{
    ffi::OsStrExt,
    fs::{MetadataExt, OpenOptionsExt},
    io::{AsRawHandle, FromRawHandle},
};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::{null, null_mut};
use windows_sys::Wdk::{Foundation::OBJECT_ATTRIBUTES, Storage::FileSystem::*};
use windows_sys::Win32::{
    Foundation::{
        RtlNtStatusToDosError, ERROR_DISK_FULL, HANDLE, OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE,
        UNICODE_STRING,
    },
    Storage::FileSystem::*,
    System::{WindowsProgramming::DRIVE_FIXED, IO::IO_STATUS_BLOCK},
};

const DIR_ACCESS: u32 = FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
const DIR_SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE;
const MAX_NAME: usize = 255;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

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
        return Err(invalid("invalid Windows file name"));
    }
    Ok(())
}

fn checked_status(status: i32) -> io::Result<()> {
    if status == 0 {
        Ok(())
    } else {
        // SAFETY: this function accepts an NTSTATUS value and does not dereference pointers.
        Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        ))
    }
}

fn open_relative(
    parent: &File,
    name: &OsStr,
    access: u32,
    sharing: u32,
    disposition: u32,
    options: u32,
) -> io::Result<File> {
    // The only colon admitted here is the internally constructed security zone stream.
    let mut wide: Vec<u16> = name.encode_wide().collect();
    let length = u16::try_from(wide.len() * 2).map_err(|_| invalid("path component too long"))?;
    let mut name = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: wide.as_mut_ptr(),
    };
    let attrs = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &mut name,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        ..Default::default()
    };
    let mut handle = null_mut();
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: all pointers and the parent handle are live until this synchronous open returns.
    checked_status(unsafe {
        NtCreateFile(
            &mut handle,
            access | SYNCHRONIZE,
            &attrs,
            &mut status,
            null(),
            FILE_ATTRIBUTE_NORMAL,
            sharing,
            disposition,
            options | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            null(),
            0,
        )
    })?;
    // SAFETY: successful NtCreateFile returns an owned handle; File closes it once.
    Ok(unsafe { File::from_raw_handle(handle) })
}

fn verify_kind(file: &File, directory: bool) -> io::Result<()> {
    // SAFETY: the handle is valid for the duration of the call.
    if unsafe { GetFileType(file.as_raw_handle()) } != FILE_TYPE_DISK {
        return Err(invalid("not a disk file"));
    }
    let metadata = file.metadata()?;
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || if directory {
            !metadata.is_dir()
        } else {
            !metadata.is_file()
        }
    {
        return Err(invalid("not an ordinary file or directory"));
    }
    Ok(())
}

// Hold each ancestor without FILE_SHARE_DELETE until its last relative operation ends.
fn pin_directories(path: &Path, leaf_access: u32) -> io::Result<(Vec<File>, Vec<u16>)> {
    let mut parts = path.components().peekable();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(invalid("expected a local absolute disk path"));
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return Err(invalid("expected a local absolute disk path"));
    };
    if parts.next() != Some(Component::RootDir) {
        return Err(invalid("expected a local absolute disk path"));
    }
    let mut drive = prefix.as_os_str().to_os_string();
    drive.push("\\");
    let drive_wide = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
    // SAFETY: the drive input is a NUL-terminated UTF-16 string.
    if unsafe { GetDriveTypeW(drive_wide.as_ptr()) } != DRIVE_FIXED {
        return Err(invalid("expected a fixed local disk"));
    }
    let root = OpenOptions::new()
        .access_mode(
            DIR_ACCESS
                | if parts.peek().is_none() {
                    leaf_access
                } else {
                    0
                },
        )
        .share_mode(DIR_SHARE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(drive)?;
    verify_kind(&root, true)?;
    let mut volume = [0u16; 64];
    let mut fs = [0u16; 8];
    let handle = root.as_raw_handle();
    // SAFETY: handle and both output buffers remain live; optional outputs are null.
    let volume_len = unsafe {
        if GetVolumeInformationByHandleW(
            handle,
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            fs.as_mut_ptr(),
            fs.len() as u32,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        GetFinalPathNameByHandleW(
            handle,
            volume.as_mut_ptr(),
            volume.len() as u32,
            VOLUME_NAME_GUID,
        ) as usize
    };
    // The actual handle must name a volume root, not a mapped device or a substituted subdirectory.
    const GUID_ROOT_LEN: usize = "\\\\?\\Volume{00000000-0000-0000-0000-000000000000}\\".len();
    if fs[..5] != [78, 84, 70, 83, 0] || volume_len != GUID_ROOT_LEN {
        return Err(invalid("expected a local NTFS volume root"));
    }
    let mut pinned = vec![root];
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return Err(invalid("invalid directory component"));
        };
        if name.encode_wide().any(|ch| matches!(ch, 0 | 47 | 58 | 92))
            || name
                .encode_wide()
                .last()
                .is_some_and(|ch| matches!(ch, 32 | 46))
        {
            return Err(invalid("invalid directory component"));
        }
        let child = open_directory(
            pinned.last().unwrap(),
            name,
            FILE_OPEN,
            if parts.peek().is_none() {
                leaf_access
            } else {
                0
            },
        )?;
        pinned.push(child);
    }
    Ok((pinned, volume[..=volume_len].to_vec()))
}

fn open_directory(parent: &File, name: &OsStr, disposition: u32, access: u32) -> io::Result<File> {
    let child = open_relative(
        parent,
        name,
        DIR_ACCESS | access,
        DIR_SHARE,
        disposition,
        FILE_DIRECTORY_FILE,
    )?;
    verify_kind(&child, true)?;
    Ok(child)
}

fn read_exact_digest(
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

pub(super) struct Source {
    file: File,
    name: String,
    len: u64,
    times: (i64, i64),
    _directories: Vec<File>,
}

fn source_times(file: &File) -> io::Result<(i64, i64)> {
    let mut info = FILE_BASIC_INFO::default();
    // SAFETY: info is the writable structure for FileBasicInfo; file stays open.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileBasicInfo,
            (&mut info as *mut FILE_BASIC_INFO).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok((info.LastWriteTime, info.ChangeTime))
}

impl Source {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        let name = path
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or_else(|| invalid("invalid source name"))?;
        validate_name(name)?;
        let (directories, _) = pin_directories(
            path.parent()
                .ok_or_else(|| invalid("missing source parent"))?,
            0,
        )?;
        let file = open_relative(
            directories.last().unwrap(),
            OsStr::new(name),
            FILE_READ_DATA | FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE,
        )?;
        verify_kind(&file, false)?;
        let len = file.metadata()?.len();
        let times = source_times(&file)?;
        Ok(Self {
            file,
            name: name.to_owned(),
            len,
            times,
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
        verify_kind(&self.file, false)?;
        if self.file.metadata()?.len() != self.len || source_times(&self.file)? != self.times {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "source changed"));
        }
        Ok(digest)
    }
}

pub(super) struct FrozenDirectory {
    path: PathBuf,
    directories: Vec<File>,
}

impl FrozenDirectory {
    pub(super) fn open(path: &Path, total: u64) -> io::Result<Self> {
        let (directories, volume) = pin_directories(path, FILE_ADD_FILE)?;
        Self::check(path.to_owned(), directories, &volume, total)
    }

    pub(super) fn open_default(data_root: &Path, total: u64) -> io::Result<Self> {
        let (mut directories, volume) = pin_directories(data_root, FILE_ADD_SUBDIRECTORY)?;
        directories.push(open_directory(
            directories.last().unwrap(),
            OsStr::new("received"),
            FILE_OPEN_IF,
            FILE_ADD_FILE,
        )?);
        Self::check(data_root.join("received"), directories, &volume, total)
    }

    fn check(
        path: PathBuf,
        directories: Vec<File>,
        volume: &[u16],
        total: u64,
    ) -> io::Result<Self> {
        let mut available = 0;
        // SAFETY: volume is the NUL-terminated GUID root; available is a writable u64.
        if unsafe { GetDiskFreeSpaceExW(volume.as_ptr(), &mut available, null_mut(), null_mut()) }
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        if total > available {
            return Err(io::Error::from_raw_os_error(ERROR_DISK_FULL as i32));
        }
        let frozen = Self { path, directories };
        drop(frozen.stage("probe")?);
        Ok(frozen)
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    fn directory(&self) -> &File {
        self.directories.last().unwrap()
    }

    fn verify_pinned(&self) -> io::Result<()> {
        self.directories
            .iter()
            .try_for_each(|file| verify_kind(file, true))
    }

    pub(super) fn stage(&self, name: &str) -> io::Result<StagedFile<'_>> {
        validate_name(name)?;
        self.verify_pinned()?;
        let temporary = format!(".xlink-lan-{:032x}.part", rand::random::<u128>());
        let file = open_relative(
            self.directory(),
            OsStr::new(&temporary),
            FILE_GENERIC_WRITE | DELETE,
            0,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE | FILE_DELETE_ON_CLOSE,
        )?;
        self.verify_pinned()?;
        Ok(StagedFile {
            directory: self,
            file: Some(file),
            temporary,
            name: name.to_owned(),
            digest: None,
        })
    }
}

pub(super) struct StagedFile<'a> {
    directory: &'a FrozenDirectory,
    file: Option<File>,
    temporary: String,
    name: String,
    digest: Option<[u8; 32]>,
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
        self.digest = Some(read_exact_digest(reader, &mut file, len)?);
        self.file = Some(file);
        Ok(())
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
        // Pinning names does not preclude a metadata-only change through a separate handle.
        self.directory.verify_pinned()?;
        let mut zone = open_relative(
            self.directory.directory(),
            OsStr::new(&format!("{}:Zone.Identifier", self.temporary)),
            FILE_GENERIC_WRITE,
            FILE_SHARE_DELETE,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE,
        )?;
        zone.write_all(b"[ZoneTransfer]\r\nZoneId=3\r\n")?;
        zone.sync_all()?;
        Ok(PreparedFile(self))
    }
}

pub(super) struct PreparedFile<'a>(StagedFile<'a>);

impl PreparedFile<'_> {
    pub(super) fn publish(self) -> io::Result<String> {
        let staged = &self.0;
        let file = staged.file.as_ref().unwrap();
        staged.directory.verify_pinned()?;
        for index in 0..1000 {
            let name = if index == 0 {
                staged.name.clone()
            } else {
                suffixed_name(&staged.name, index)
            };
            match rename_in_place(file, &name) {
                Ok(()) => {
                    // Keep delete-on-close armed until the verified file is under its final name.
                    let info = FILE_DISPOSITION_INFO_EX {
                        Flags: FILE_DISPOSITION_FLAG_ON_CLOSE,
                    };
                    // SAFETY: info is the correct input structure and the handle has DELETE access.
                    if unsafe {
                        SetFileInformationByHandle(
                            file.as_raw_handle(),
                            FileDispositionInfoEx,
                            (&info as *const FILE_DISPOSITION_INFO_EX).cast(),
                            size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
                        )
                    } == 0
                    {
                        return Err(io::Error::last_os_error());
                    }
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

fn suffixed_name(name: &str, index: u32) -> String {
    let suffix = format!(" ({index})");
    let (stem, ext) = name
        .rfind('.')
        .filter(|&i| i > 0)
        .map(|i| name.split_at(i))
        .filter(|(_, ext)| ext.encode_utf16().count() + suffix.len() < MAX_NAME)
        .unwrap_or((name, ""));
    let mut units = suffix.len() + ext.encode_utf16().count();
    let truncated: String = stem
        .chars()
        .take_while(|ch| {
            units += ch.len_utf16();
            units <= MAX_NAME
        })
        .collect();
    format!("{truncated}{suffix}{ext}")
}

fn rename_in_place(file: &File, name: &str) -> io::Result<()> {
    // FILE_RENAME_INFORMATION has a variable-length UTF-16 tail. A null root means the same directory.
    #[repr(C)]
    struct Rename {
        flags: u32,
        root: HANDLE,
        length: u32,
        name: [u16; MAX_NAME],
    }
    let mut info = Rename {
        flags: 0,
        root: null_mut(),
        length: 0,
        name: [0; MAX_NAME],
    };
    for unit in name.encode_utf16() {
        info.name[(info.length / 2) as usize] = unit;
        info.length += 2;
    }
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: the input has the native structure layout, includes the stated tail, and uses a live file handle.
    checked_status(unsafe {
        NtSetInformationFile(
            file.as_raw_handle(),
            &mut status,
            (&info as *const Rename).cast(),
            (offset_of!(Rename, name) as u32 + info.length)
                .max(size_of::<FILE_RENAME_INFORMATION>() as u32),
            FileRenameInformation,
        )
    })
}

#[cfg(test)]
#[path = "files_tests.rs"]
mod tests;
