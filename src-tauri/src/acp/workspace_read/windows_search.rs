use std::ffi::OsStr;
use std::fs::File;
use std::mem::offset_of;
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use serde::Serialize;
use windows_sys::Win32::{
    Foundation::{GetLastError, ERROR_NO_MORE_FILES, STATUS_OBJECT_NAME_NOT_FOUND},
    Storage::FileSystem::{
        FileIdBothDirectoryInfo, FileIdBothDirectoryRestartInfo, GetFileInformationByHandleEx,
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_ATTRIBUTE_SYSTEM, FILE_ID_BOTH_DIR_INFO,
    },
};

use super::windows::{
    file_info, open_child, open_listing_directory, open_relative, read_text, Workspace,
    DIRECTORY_ACCESS, DIRECTORY_SHARING,
};
use super::{RelativeFile, Search};

const MAX_ENTRIES: usize = 128;
const MAX_FILES: usize = 32;
const MAX_MATCHES: usize = 12;
const MAX_SNIPPET: usize = 160;
const MAX_GITFILE_BYTES: u32 = 4096;
const HEADER: usize = offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
const SKIP_ATTRIBUTES: u32 = FILE_ATTRIBUTE_DIRECTORY
    | FILE_ATTRIBUTE_HIDDEN
    | FILE_ATTRIBUTE_REPARSE_POINT
    | FILE_ATTRIBUTE_SYSTEM;

#[derive(Serialize)]
struct Match {
    file: String,
    line: usize,
    snippet: String,
}

#[derive(Serialize)]
struct Results<'a> {
    directory: &'a str,
    matches: Vec<Match>,
    truncated: bool,
}

impl Workspace {
    pub(in crate::acp) fn supports_search(&self) -> bool {
        self.listing.is_some() && self.repository().is_some()
    }

    fn repository(&self) -> Option<File> {
        let root = self.directories.last()?;
        let name = OsStr::new(".git");
        if let Some(metadata) = open_child(root, name, true) {
            open_child(&metadata, OsStr::new("HEAD"), false)?;
            open_child(&metadata, OsStr::new("objects"), true)?;
            return Some(metadata);
        }
        let gitfile = open_child(root, name, false)?;
        let info = file_info(&gitfile, false)?;
        if info.nFileSizeHigh != 0 || info.nFileSizeLow > MAX_GITFILE_BYTES {
            return None;
        }
        linked_worktree_marker(&read_text(&gitfile)?).then_some(gitfile)
    }

    pub(in crate::acp) fn search(&self, search: &Search) -> Option<String> {
        // Windows stores the enumeration position on the listing handle.
        let _listing = self.listing.as_ref()?.lock().ok()?;
        let _metadata = self.repository()?;
        let mut parents = Vec::new();
        if let Some(path) = &search.directory {
            let mut parts = path.as_str().split('/').peekable();
            while let Some(part) = parts.next() {
                let parent = parents.last().or_else(|| self.directories.last())?;
                let directory = if parts.peek().is_none() {
                    open_listing_directory(parent, OsStr::new(part))?
                } else {
                    open_child(parent, OsStr::new(part), true)?
                };
                // A found .git entry or any failure to verify its absence blocks nested repositories.
                match open_relative(
                    &directory,
                    OsStr::new(".git"),
                    DIRECTORY_ACCESS,
                    DIRECTORY_SHARING,
                    0,
                ) {
                    Err(STATUS_OBJECT_NAME_NOT_FOUND) => {}
                    _ => return None,
                }
                parents.push(directory);
            }
        }
        let parent = parents.last().or_else(|| self.directories.last())?;
        let mut result = Results {
            directory: search.directory(),
            matches: Vec::new(),
            truncated: false,
        };
        let mut files = 0;
        let incomplete_listing = enumerate(parent, |name| {
            if !searchable(name) {
                return true;
            }
            files += 1;
            let text = open_child(parent, OsStr::new(name), false).and_then(|file| {
                (file_info(&file, false)?.dwFileAttributes & SKIP_ATTRIBUTES == 0).then_some(())?;
                read_text(&file)
            });
            if let Some(text) = text {
                for (number, line) in text.lines().enumerate() {
                    if let Some(start) = line.find(search.query()) {
                        result.matches.push(Match {
                            file: name.to_owned(),
                            line: number + 1,
                            snippet: line[start..].chars().take(MAX_SNIPPET).collect(),
                        });
                        if result.matches.len() == MAX_MATCHES {
                            return false;
                        }
                    }
                }
            } else {
                result.truncated = true;
            }
            files < MAX_FILES
        })?;
        result.truncated |= incomplete_listing;
        serde_json::to_string(&result).ok()
    }
}

fn linked_worktree_marker(text: &str) -> bool {
    let mut lines = text.lines();
    let Some(target) = lines.next().and_then(|line| line.strip_prefix("gitdir: ")) else {
        return false;
    };
    if lines.next().is_some() {
        return false;
    }
    // The gitfile is a layout marker only. The approved workspace handle grants all access.
    let target = target.replace('\\', "/");
    let absolute =
        matches!(target.as_bytes(), [drive, b':', b'/', ..] if drive.is_ascii_alphabetic());
    let path = if absolute { &target[3..] } else { &target };
    let mut parts = path.rsplit('/').peekable();
    let Some(id) = parts.next() else {
        return false;
    };
    RelativeFile::parse(id).is_some()
        && parts.next() == Some("worktrees")
        && parts.next() == Some(".git")
        && (absolute || parts.peek().is_some())
        && parts.all(|part| matches!(part, "." | "..") || RelativeFile::parse(part).is_some())
}

fn searchable(name: &str) -> bool {
    if name.starts_with('.') || name.contains(['/', '\\']) || RelativeFile::parse(name).is_none() {
        return false;
    }
    Path::new(name)
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "txt" | "md" | "rs" | "js" | "mjs" | "ts" | "vue"
            )
        })
}

#[repr(align(8))]
struct Batch([u8; 8192]);

/// Returns true if an entry could not be decoded or a budget stopped the search.
fn enumerate(listing: &File, mut visit: impl FnMut(&str) -> bool) -> Option<bool> {
    let mut class = FileIdBothDirectoryRestartInfo;
    let mut entries = 0;
    let mut incomplete = false;
    loop {
        let mut batch = Batch([0; 8192]);
        // SAFETY: the live directory handle and aligned writable buffer cover the entire call.
        if unsafe {
            GetFileInformationByHandleEx(
                listing.as_raw_handle(),
                class,
                batch.0.as_mut_ptr().cast(),
                batch.0.len() as u32,
            )
        } == 0
        {
            // SAFETY: reading this thread's Win32 error immediately after the failing call.
            return (unsafe { GetLastError() } == ERROR_NO_MORE_FILES).then_some(incomplete);
        }
        class = FileIdBothDirectoryInfo;
        let mut remaining = batch.0.as_slice();
        loop {
            let next = read_u32(remaining, 0)? as usize;
            let length =
                read_u32(remaining, offset_of!(FILE_ID_BOTH_DIR_INFO, FileNameLength))? as usize;
            let end = HEADER.checked_add(length)?;
            if length == 0
                || length > 510
                || length % 2 != 0
                || (next != 0 && (next < end || next % 8 != 0 || next >= remaining.len()))
            {
                return None;
            }
            let wide: Vec<u16> = remaining
                .get(HEADER..end)?
                .chunks_exact(2)
                .map(|pair| u16::from_ne_bytes([pair[0], pair[1]]))
                .collect();
            let attributes =
                read_u32(remaining, offset_of!(FILE_ID_BOTH_DIR_INFO, FileAttributes))?;
            entries += 1;
            if attributes & SKIP_ATTRIBUTES == 0 {
                match String::from_utf16(&wide) {
                    Ok(name) if !visit(&name) => return Some(true),
                    Ok(_) => {}
                    Err(_) => incomplete = true,
                }
            }
            if entries == MAX_ENTRIES {
                return Some(true);
            }
            if next == 0 {
                break;
            }
            remaining = remaining.get(next..)?;
        }
    }
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}
