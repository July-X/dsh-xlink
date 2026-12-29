//! Single user-owned authority, projected only before a managed native kernel starts.
//! Do not edit the kernel install tree or a live instance's instruction file.
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{atomic_write, digest, instance, link::retry_transient_io, paths};

const GLOBAL_MAX: usize = 16 * 1024;
const EFFECTIVE_MAX: usize = 32 * 1024;
/// 读取中央文件算摘要的上限；超过它就不再尝试应用内修复。
const CENTRAL_READ_MAX: usize = 1024 * 1024;
const BEGIN: &str = "<!-- dsh-xlink:global-agents:v1 sha256=";
const END: &str = "<!-- dsh-xlink:global-agents:end -->\n";
const RESERVED: &str = "<!-- dsh-xlink:global-agents:";
const INSTRUCTIONS: &str = "instructions";
const FILE_NAME: &str = "AGENTS.md";

fn hash(text: &str) -> String {
    digest::hex(&Sha256::digest(text.as_bytes())[..])
}

fn is_link(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        // Junctions must not redirect writes; cloud placeholders stay ordinary files.
        meta.is_dir() && meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// The configured Xlink root is the trust anchor, but each descendant directory is inspected.
fn safe_dir(root: &Path, dir: &Path, create: bool) -> Result<bool, String> {
    let relative = dir
        .strip_prefix(root)
        .map_err(|_| "规则目录不在 XLink 数据目录内")?;
    if create {
        fs::create_dir_all(root).map_err(|e| format!("无法创建 XLink 数据目录：{e}"))?;
    }
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let std::path::Component::Normal(name) = component else {
            return Err("规则目录非法".into());
        };
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(meta) if meta.is_dir() && !is_link(&meta) => {}
            Ok(_) => return Err("规则目录不是普通目录，已保留原数据".into()),
            Err(e) if e.kind() == ErrorKind::NotFound && !create => return Ok(false),
            Err(e) if e.kind() == ErrorKind::NotFound => match fs::create_dir(&current) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    let meta = fs::symlink_metadata(&current).map_err(|e| e.to_string())?;
                    if !meta.is_dir() || is_link(&meta) {
                        return Err("规则目录不是普通目录".into());
                    }
                }
                Err(e) => return Err(format!("无法创建规则目录：{e}")),
            },
            Err(e) => return Err(format!("无法检查规则目录：{e}")),
        }
    }
    Ok(true)
}

fn read_text(root: &Path, path: &Path, max: usize) -> Result<Option<String>, String> {
    if !safe_dir(root, path.parent().ok_or("规则路径缺少父目录")?, false)? {
        return Ok(None);
    }
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !is_link(&meta) => {}
        Ok(_) => return Err("规则文件不是普通文件，已保留原数据".into()),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("无法检查规则文件：{e}")),
    }
    let file = retry_transient_io(&mut || File::open(path))
        .map_err(|e| format!("无法读取规则文件：{e}"))?;
    let mut bytes = Vec::new();
    file.take((max + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("无法读取规则文件：{e}"))?;
    if bytes.len() > max {
        return Err(format!("规则文件超过 {} KiB，已保留原数据", max / 1024));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| "规则文件不是有效 UTF-8，已保留原数据".into())
}

fn write_text(root: &Path, path: &Path, text: &str) -> Result<(), String> {
    safe_dir(root, path.parent().ok_or("规则路径缺少父目录")?, true)?;
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !is_link(&meta) => {
            if meta.permissions().readonly() {
                return Err("规则文件为只读，已保留原数据".into());
            }
            // shortcut: macOS 上替换只保留 rwx 位，ACL/xattr 会丢；出现多用户共享规则文件时再补。
            retry_transient_io(&mut || {
                atomic_write::atomic_write_preserving_permissions(path, text.as_bytes())
            })
        }
        Ok(_) => return Err("规则文件不是普通文件，已保留原数据".into()),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            retry_transient_io(&mut || atomic_write::atomic_write_private(path, text.as_bytes()))
        }
        Err(e) => return Err(format!("无法检查规则文件：{e}")),
    }
    .map_err(|e| format!("保存规则失败：{e}"))
}

fn authority_path(root: &Path) -> PathBuf {
    root.join(INSTRUCTIONS).join(FILE_NAME)
}
fn lock_authority(root: &Path) -> Result<File, String> {
    let dir = root.join(INSTRUCTIONS);
    safe_dir(root, &dir, true)?;
    let path = dir.join(".write.lock");
    match fs::symlink_metadata(&path) {
        Ok(meta) if !meta.is_file() || is_link(&meta) => return Err("规则写锁不是普通文件".into()),
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .map_err(|e| format!("无法打开规则写锁：{e}"))?;
    // 持锁方只做几毫秒的文件读写：短暂重试，避免一次撞锁就中止内核启动。
    for attempt in 0..3 {
        if lock.try_lock().is_ok() {
            return Ok(lock);
        }
        if attempt < 2 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    Err("另一个窗口正在保存或同步全局规则，请稍后重试".to_string())
}

fn validate_global(text: &str) -> Result<(), String> {
    if text.len() > GLOBAL_MAX {
        return Err("全局规则超过 16 KiB".into());
    }
    if text.contains(RESERVED) {
        return Err("全局规则包含 XLink 保留标记，请删除该标记".into());
    }
    Ok(())
}

/// 中央文件的三种状态：缺失、可读（内容可能不合规）、不可读。
enum Central {
    Missing,
    Text {
        text: String,
        revision: String,
        problem: Option<String>,
    },
    Unreadable(String),
}

/// 与 [`read_text`] 同一套安全检查，但把「内容不合规」降级成 `problem`，
/// 让设置页仍能加载、用户改好再存；只有读不出来才拒绝。
fn read_central(root: &Path) -> Result<Central, String> {
    let path = authority_path(root);
    if !safe_dir(root, path.parent().ok_or("规则路径缺少父目录")?, false)? {
        return Ok(Central::Missing);
    }
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() && !is_link(&meta) => {}
        Ok(_) => {
            return Ok(Central::Unreadable(
                "全局规则文件不是普通文件，已保留原数据".into(),
            ))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Central::Missing),
        Err(e) => return Err(format!("无法检查规则文件：{e}")),
    }
    let file = retry_transient_io(&mut || File::open(&path))
        .map_err(|e| format!("无法读取规则文件：{e}"))?;
    let mut bytes = Vec::new();
    file.take((CENTRAL_READ_MAX + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("无法读取规则文件：{e}"))?;
    if bytes.len() > CENTRAL_READ_MAX {
        return Ok(Central::Unreadable(format!(
            "全局规则文件超过 {} MiB，请手动删除或清空后重新保存",
            CENTRAL_READ_MAX / 1024 / 1024
        )));
    }
    let revision = digest::hex(&Sha256::digest(&bytes)[..]);
    let Ok(text) = String::from_utf8(bytes) else {
        return Ok(Central::Text {
            text: String::new(),
            revision,
            problem: Some("全局规则文件不是有效 UTF-8，已保留原数据".into()),
        });
    };
    let problem = validate_global(&text).err();
    Ok(Central::Text {
        text,
        revision,
        problem,
    })
}

/// Parse the leading block. `check_hash=false` is allowed only after explicit conflict resolution.
fn split_block(current: &str, check_hash: bool) -> Result<(&str, &str, Option<String>), String> {
    let (bom, mut local) = if let Some(local) = current.strip_prefix('\u{feff}') {
        ("\u{feff}", local)
    } else {
        ("", current)
    };
    let mut applied = None;
    if local.starts_with(BEGIN) {
        let (header, rest) = local.split_once('\n').ok_or("全局规则区块标记不完整")?;
        // 编辑器整份存成 CRLF 后头行与结束标记都带 \r，解析必须容忍。
        let header = header.strip_suffix('\r').unwrap_or(header);
        let value = header
            .strip_prefix(BEGIN)
            .and_then(|s| s.strip_suffix(" -->"))
            .ok_or("全局规则区块标记不完整")?;
        if value.len() != 64
            || !value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("全局规则区块摘要无效".into());
        }
        let (body, tail) = rest
            .split_once(END.trim_end_matches('\n'))
            .ok_or("全局规则区块结束标记缺失")?;
        let tail = tail
            .strip_prefix("\r\n")
            .or_else(|| tail.strip_prefix('\n'))
            .unwrap_or(tail);
        if body.contains(RESERVED) || (check_hash && hash(body) != value) {
            return Err("全局规则区块被修改，需确认后重新应用".into());
        }
        applied = Some(value.to_owned());
        local = tail;
    }
    if local.contains(RESERVED) {
        return Err("全局规则区块重复或损坏，请修复标记".into());
    }
    Ok((bom, local, applied))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Projection {
    content: String,
    managed: Option<String>,
}
fn project(
    current: &str,
    global: &str,
    was_managed: bool,
    resolution: Option<ResolutionMode>,
) -> Result<Projection, String> {
    validate_global(global)?;
    let (bom, local, applied) =
        split_block(current, resolution != Some(ResolutionMode::ReplaceBlock))?;
    if applied.is_none() && was_managed && resolution != Some(ResolutionMode::KeepLocal) {
        return Err("原生规则编辑器已移除管理区块，需确认保留本地规则后重新应用".into());
    }
    let mut content = bom.to_owned();
    let managed = if global.trim().is_empty() {
        None
    } else {
        let body = if global.ends_with('\n') {
            global.to_owned()
        } else {
            format!("{global}\n")
        };
        let revision = hash(&body);
        content.push_str(BEGIN);
        content.push_str(&revision);
        content.push_str(" -->\n");
        content.push_str(&body);
        content.push_str(END);
        Some(revision)
    };
    if resolution == Some(ResolutionMode::PromoteIdentical) {
        if applied.is_some() || local != global {
            return Err("本地规则与全局内容不完全相同，不能自动去重".into());
        }
    } else {
        content.push_str(local);
    }
    if content.len() > EFFECTIVE_MAX {
        return Err("合成规则超过 32 KiB，请先精简共用或本地规则".into());
    }
    Ok(Projection { content, managed })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Receipt {
    global_revision: String,
    managed: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ResolutionMode {
    KeepLocal,
    ReplaceBlock,
    PromoteIdentical,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Resolution {
    global_revision: String,
    file_digest: String,
    mode: ResolutionMode,
}

struct NativePaths {
    file: PathBuf,
    receipt: PathBuf,
    resolution: PathBuf,
}
fn native_paths(family: &str, id: &str) -> Result<NativePaths, String> {
    paths::validate_id_component(family).map_err(str::to_owned)?;
    paths::validate_id_component(id).map_err(str::to_owned)?;
    if !matches!(
        family,
        instance::KERNEL_FAMILY_DSH | instance::KERNEL_FAMILY_MCODE
    ) {
        return Err("此内核不支持原生规则投影".into());
    }
    let runtime = paths::instance_runtime_dir(family, id);
    Ok(NativePaths {
        file: paths::instance_dsh_home(family, id).join(FILE_NAME),
        receipt: runtime.join("global-agents.json"),
        resolution: runtime.join("global-agents-resolution.json"),
    })
}
fn read_json<T: for<'a> Deserialize<'a>>(root: &Path, path: &Path) -> Result<Option<T>, String> {
    read_text(root, path, 4096)?
        .map(|s| serde_json::from_str(&s).map_err(|_| "全局规则同步记录损坏，已保留原数据".into()))
        .transpose()
}
fn put_json<T: Serialize>(root: &Path, path: &Path, value: &T) -> Result<(), String> {
    write_text(
        root,
        path,
        &serde_json::to_string_pretty(value).map_err(|e| e.to_string())?,
    )
}

/// Called only by the guarded native launch paths, after the target is confirmed offline.
/// An absent authority does nothing for an unconfigured user.
pub(crate) fn apply_before_start(family: &str, id: &str) -> Result<(), String> {
    let root = paths::xlink_home();
    let target = native_paths(family, id)?;
    if read_text(&root, &authority_path(&root), GLOBAL_MAX)?.is_none() {
        if read_json::<Receipt>(&root, &target.receipt)?.is_some() {
            return Err("全局规则文件已缺失；请在设置中恢复或明确保存空规则".into());
        }
        return Ok(());
    }
    project_before_start(&root, &target).map_err(|problem| {
        format!(
            "{problem}（{}）；可在设置 → 全局规则查看详情，无法自动处理时请手动修复该文件",
            target.file.display()
        )
    })
}

/// 投影、备份、回读校验与回执；错误信息由调用方补上目标文件路径。
fn project_before_start(root: &Path, target: &NativePaths) -> Result<(), String> {
    let _guard = lock_authority(root)?;
    let global = read_text(root, &authority_path(root), GLOBAL_MAX)?.ok_or("全局规则文件已缺失")?;
    let current = read_text(root, &target.file, EFFECTIVE_MAX)?.unwrap_or_default();
    let receipt = read_json::<Receipt>(root, &target.receipt)?;
    let revision = hash(&global);
    let file_digest = hash(&current);
    let pending = read_json::<Resolution>(root, &target.resolution)?;
    // Intent is compare-and-apply, not standing permission to discard later edits.
    let mode = pending
        .as_ref()
        .filter(|r| r.global_revision == revision && r.file_digest == file_digest)
        .map(|r| r.mode);
    let next = project(
        &current,
        &global,
        receipt.as_ref().is_some_and(|r| r.managed.is_some()),
        mode,
    )?;
    if mode.is_some() && current != next.content {
        let backup = target
            .receipt
            .with_file_name(format!("global-agents-backup-{file_digest}.md"));
        match read_text(root, &backup, EFFECTIVE_MAX)? {
            Some(existing) if existing != current => {
                return Err("规则备份内容不一致，已取消应用".into())
            }
            Some(_) => {}
            None => write_text(root, &backup, &current)?,
        }
    }
    if next.content != current {
        write_text(root, &target.file, &next.content)?;
    }
    let actual = read_text(root, &target.file, EFFECTIVE_MAX)?.unwrap_or_default();
    if actual != next.content {
        return Err("全局规则写入后复查不一致，请重试".into());
    }
    let confirmed = Receipt {
        global_revision: revision,
        managed: next.managed,
    };
    if receipt.as_ref().is_none_or(|old| {
        old.global_revision != confirmed.global_revision || old.managed != confirmed.managed
    }) {
        put_json(root, &target.receipt, &confirmed)?;
    }
    // Stale intent is harmless (digest-gated); a failed removal must not undo a confirmed projection.
    if pending.is_some() {
        if let Err(error) = retry_transient_io(&mut || fs::remove_file(&target.resolution)) {
            crate::shell::shell_events::record(
                "global-agents",
                &format!("规则确认记录未能清理：{error}"),
            );
        }
    }
    Ok(())
}

#[derive(Serialize)]
pub(crate) struct InstanceView {
    family: String,
    id: String,
    status: &'static str,
    message: String,
    path: String,
    revision: Option<String>,
}
#[derive(Serialize)]
pub(crate) struct GlobalView {
    text: String,
    revision: Option<String>,
    exists: bool,
    path: String,
    max_bytes: usize,
    instances: Vec<InstanceView>,
    instances_error: Option<String>,
    problem: Option<String>,
}
#[derive(Serialize)]
pub(crate) struct Preview {
    text: String,
    file_digest: String,
    revision: Option<String>,
    choices: Vec<ResolutionMode>,
    path: String,
}
fn records() -> Result<Vec<instance::InstanceRecord>, String> {
    let mut records = BTreeMap::new();
    for mode in [paths::ShellMode::Release, paths::ShellMode::Dev] {
        let registry =
            instance::load_registry_for(mode).map_err(|e| format!("无法读取实例注册表：{e}"))?;
        for record in registry.instances {
            if native_paths(&record.kernel_family, &record.id).is_ok() {
                records.insert((record.kernel_family.clone(), record.id.clone()), record);
            }
        }
    }
    Ok(records.into_values().collect())
}
fn registered(family: &str, id: &str) -> Result<NativePaths, String> {
    if !records()?
        .iter()
        .any(|r| r.kernel_family == family && r.id == id)
    {
        return Err("实例不存在或不支持规则投影".into());
    }
    native_paths(family, id)
}

pub(crate) fn get() -> Result<GlobalView, String> {
    let root = paths::xlink_home();
    let path = authority_path(&root);
    let (global, revision, problem, exists) = match read_central(&root)? {
        Central::Missing => (None, None, None, false),
        Central::Unreadable(problem) => (None, None, Some(problem), true),
        Central::Text {
            text,
            revision,
            problem,
        } => (Some(text), Some(revision), problem, true),
    };
    let mut instances = Vec::new();
    let (registered, instances_error) = match records() {
        Ok(r) => (r, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    for record in registered {
        let target = native_paths(&record.kernel_family, &record.id)?;
        let result = (|| -> Result<(&'static str, String, Option<String>), String> {
            let receipt = read_json::<Receipt>(&root, &target.receipt)?;
            let applied = receipt.as_ref().map(|r| r.global_revision.clone());
            let Some(global) = &global else {
                return if receipt.is_some() {
                    Err("中央规则文件缺失或不可用；未删除原生规则".into())
                } else {
                    Ok(("unconfigured", "尚未启用全局规则".into(), None))
                };
            };
            let current = read_text(&root, &target.file, EFFECTIVE_MAX)?.unwrap_or_default();
            let pending = read_json::<Resolution>(&root, &target.resolution)?;
            let mode = pending
                .as_ref()
                .filter(|r| {
                    Some(r.global_revision.as_str()) == revision.as_deref()
                        && r.file_digest == hash(&current)
                })
                .map(|r| r.mode);
            let next = project(
                &current,
                global,
                receipt.as_ref().is_some_and(|r| r.managed.is_some()),
                mode,
            )?;
            if next.content == current && applied == revision {
                Ok((
                    "applied",
                    "原生文件已同步；已运行会话可能仍使用旧规则".into(),
                    applied,
                ))
            } else {
                Ok((
                    "pending",
                    "下次安全启动时应用，不中断当前任务".into(),
                    applied,
                ))
            }
        })();
        let (status, message, applied) = result.unwrap_or_else(|error| ("conflict", error, None));
        instances.push(InstanceView {
            family: record.kernel_family,
            id: record.id,
            status,
            message,
            path: target.file.to_string_lossy().into_owned(),
            revision: applied,
        });
    }
    Ok(GlobalView {
        exists,
        text: global.unwrap_or_default(),
        revision,
        path: path.to_string_lossy().into_owned(),
        max_bytes: GLOBAL_MAX,
        instances,
        instances_error,
        problem,
    })
}

pub(crate) fn save(text: String, expected_revision: Option<String>) -> Result<GlobalView, String> {
    validate_global(&text)?;
    let root = paths::xlink_home();
    {
        let _guard = lock_authority(&root)?;
        let path = authority_path(&root);
        let (current, unchanged) = match read_central(&root)? {
            Central::Missing => (None, false),
            Central::Text {
                text: old,
                revision,
                ..
            } => (Some(revision), old == text),
            Central::Unreadable(problem) => {
                return Err(format!("{problem}；请手动删除或修复该文件后重试"))
            }
        };
        if current.as_deref() != expected_revision.as_deref() {
            return Err("全局规则已被其他窗口或本地编辑修改，请重新读取后比较".into());
        }
        if !unchanged {
            write_text(&root, &path, &text)?;
        }
    }
    get()
}

pub(crate) fn preview(family: &str, id: &str) -> Result<Preview, String> {
    let root = paths::xlink_home();
    let target = registered(family, id)?;
    let text = read_text(&root, &target.file, EFFECTIVE_MAX)?.unwrap_or_default();
    let global = read_text(&root, &authority_path(&root), GLOBAL_MAX)?;
    let receipt = read_json::<Receipt>(&root, &target.receipt)?;
    let mut choices = Vec::new();
    if let Some(global) = &global {
        for mode in [
            ResolutionMode::KeepLocal,
            ResolutionMode::ReplaceBlock,
            ResolutionMode::PromoteIdentical,
        ] {
            let relevant = match mode {
                ResolutionMode::KeepLocal => {
                    !text.contains(RESERVED)
                        && receipt.as_ref().is_some_and(|r| r.managed.is_some())
                }
                ResolutionMode::ReplaceBlock => {
                    split_block(&text, true).is_err() && text.contains(RESERVED)
                }
                ResolutionMode::PromoteIdentical => {
                    !global.trim().is_empty()
                        && text.strip_prefix('\u{feff}').unwrap_or(&text) == global
                }
            };
            if relevant
                && project(
                    &text,
                    global,
                    receipt.as_ref().is_some_and(|r| r.managed.is_some()),
                    Some(mode),
                )
                .is_ok()
            {
                choices.push(mode);
            }
        }
    }
    Ok(Preview {
        file_digest: hash(&text),
        text,
        revision: global.as_deref().map(hash),
        path: target.file.to_string_lossy().into_owned(),
        choices,
    })
}

/// Store only the confirmed compare-and-apply intent; never modify a live native file.
pub(crate) fn resolve_conflict(
    family: &str,
    id: &str,
    mode: ResolutionMode,
    expected_revision: String,
    expected_file_digest: String,
) -> Result<GlobalView, String> {
    let root = paths::xlink_home();
    {
        let _guard = lock_authority(&root)?;
        let current = preview(family, id)?;
        // preview 已校验实例已注册；这里只需要它的解析路径。
        let target = native_paths(family, id)?;
        if current.revision.as_deref() != Some(&expected_revision)
            || current.file_digest != expected_file_digest
            || !current.choices.contains(&mode)
        {
            return Err("规则内容或冲突状态已变化，请重新查看详情".into());
        }
        put_json(
            &root,
            &target.resolution,
            &Resolution {
                global_revision: expected_revision,
                file_digest: expected_file_digest,
                mode,
            },
        )?;
    }
    get()
}

/// ACP consumes only the explicitly saved common text, never an instance-local or project file.
pub(crate) fn acp_snapshot() -> Result<Option<String>, String> {
    let root = paths::xlink_home();
    let Some(text) = read_text(&root, &authority_path(&root), GLOBAL_MAX)? else {
        return Ok(None);
    };
    validate_global(&text)?;
    if text.trim().is_empty() {
        return Ok(None);
    }
    Ok(Some(text))
}

pub(crate) fn open_dir() -> Result<PathBuf, String> {
    let root = paths::xlink_home();
    let dir = root.join(INSTRUCTIONS);
    safe_dir(&root, &dir, true)?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_projection_is_idempotent_and_preserves_local_bytes() {
        let local = "\u{feff}# 本地\r\n保留\r\n";
        let first = project(local, "A\n", false, None).unwrap();
        assert!(first.content.starts_with('\u{feff}'));
        assert!(first.content.ends_with("# 本地\r\n保留\r\n"));
        assert_eq!(project(&first.content, "A\n", true, None).unwrap(), first);
        let next = project(&first.content, "B", true, None).unwrap();
        assert!(next.content.contains("B\n"));
        assert!(!next.content.contains("A\n"));
        assert_eq!(
            project(&next.content, "", true, None).unwrap().content,
            local
        );
    }
    #[test]
    fn manual_native_edits_require_explicit_choice_and_preserve_local() {
        let current = project("local", "A", false, None).unwrap().content;
        let changed = current.replace("A\n", "edit\n");
        assert!(project(&changed, "B", true, None).is_err());
        assert!(project("new local", "B", true, None).is_err());
        let restored = project(&changed, "B", true, Some(ResolutionMode::ReplaceBlock)).unwrap();
        assert!(restored.content.ends_with("local"));
        assert!(
            project("new local", "B", true, Some(ResolutionMode::KeepLocal))
                .unwrap()
                .content
                .ends_with("new local")
        );
        assert!(project(
            &format!("{current}{END}"),
            "B",
            true,
            Some(ResolutionMode::ReplaceBlock)
        )
        .is_err());
    }
    #[test]
    fn explicit_promote_and_limits() {
        let p = project(
            "shared",
            "shared",
            false,
            Some(ResolutionMode::PromoteIdentical),
        )
        .unwrap();
        assert_eq!(p.content.matches("shared").count(), 1);
        assert!(project(
            "different",
            "shared",
            false,
            Some(ResolutionMode::PromoteIdentical)
        )
        .is_err());
        assert!(project("", &"中".repeat(6000), false, None).is_err());
        assert!(project(&"x".repeat(EFFECTIVE_MAX), "A", false, None).is_err());
        assert!(project("", RESERVED, false, None).is_err());
    }
    struct TempGuard(PathBuf);
    impl Drop for TempGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    /// 隔离的 XLink 根目录；`EnvGuard` 同时持住按 `paths::*` 解析路径的测试锁。
    fn scratch(label: &str) -> (crate::tests::EnvGuard, TempGuard) {
        let dir = TempGuard(std::env::temp_dir().join(format!(
            "xlink-global-agents-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
        fs::create_dir(&dir.0).unwrap();
        let env = crate::tests::scoped_xlink_home(&dir.0);
        (env, dir)
    }

    #[test]
    fn isolated_file_roundtrip_rejects_stale_revision_and_cross_instance_conflict() {
        let (_env, _dir) = scratch("roundtrip");
        let root = paths::xlink_home();
        let a = native_paths(instance::KERNEL_FAMILY_DSH, "test-a").unwrap();
        let b = native_paths(instance::KERNEL_FAMILY_MCODE, "test-b").unwrap();
        write_text(&root, &a.file, "DSH-local").unwrap();
        write_text(&root, &b.file, "Mini-local").unwrap();
        apply_before_start(instance::KERNEL_FAMILY_DSH, "test-a").unwrap();
        assert_eq!(
            read_text(&root, &a.file, EFFECTIVE_MAX).unwrap().unwrap(),
            "DSH-local"
        );
        let lock = lock_authority(&root).unwrap();
        assert!(lock_authority(&root).is_err());
        drop(lock);
        let first = save("A".into(), None).unwrap();
        assert!(save("overwrite".into(), None).is_err());
        apply_before_start(instance::KERNEL_FAMILY_DSH, "test-a").unwrap();
        let a0 = read_text(&root, &a.file, EFFECTIVE_MAX).unwrap().unwrap();
        let next = save("B".into(), first.revision).unwrap();
        apply_before_start(instance::KERNEL_FAMILY_MCODE, "test-b").unwrap();
        assert_eq!(
            read_text(&root, &a.file, EFFECTIVE_MAX).unwrap().unwrap(),
            a0
        );
        apply_before_start(instance::KERNEL_FAMILY_DSH, "test-a").unwrap();
        let a1 = read_text(&root, &a.file, EFFECTIVE_MAX).unwrap().unwrap();
        assert!(a1.contains("B\n") && a1.ends_with("DSH-local"));
        write_text(&root, &a.file, "native edit").unwrap();
        assert!(apply_before_start(instance::KERNEL_FAMILY_DSH, "test-a").is_err());
        assert_eq!(
            read_text(&root, &a.file, EFFECTIVE_MAX).unwrap().unwrap(),
            "native edit"
        );
        let revision = next.revision.clone().unwrap();
        // A confirmed choice must not discard subsequent native edits.
        put_json(
            &root,
            &a.resolution,
            &Resolution {
                global_revision: revision.clone(),
                file_digest: hash("native edit"),
                mode: ResolutionMode::KeepLocal,
            },
        )
        .unwrap();
        write_text(&root, &a.file, "later edit").unwrap();
        assert!(apply_before_start(instance::KERNEL_FAMILY_DSH, "test-a").is_err());
        assert_eq!(
            read_text(&root, &a.file, EFFECTIVE_MAX).unwrap().unwrap(),
            "later edit"
        );
        put_json(
            &root,
            &a.resolution,
            &Resolution {
                global_revision: revision,
                file_digest: hash("later edit"),
                mode: ResolutionMode::KeepLocal,
            },
        )
        .unwrap();
        apply_before_start(instance::KERNEL_FAMILY_DSH, "test-a").unwrap();
        assert!(!a.resolution.exists());
        assert_eq!(
            read_text(
                &root,
                &a.receipt
                    .with_file_name(format!("global-agents-backup-{}.md", hash("later edit"))),
                EFFECTIVE_MAX
            )
            .unwrap()
            .unwrap(),
            "later edit"
        );
        assert!(read_text(&root, &a.file, EFFECTIVE_MAX)
            .unwrap()
            .unwrap()
            .ends_with("later edit"));
        save("".into(), next.revision).unwrap();
        apply_before_start(instance::KERNEL_FAMILY_MCODE, "test-b").unwrap();
        assert_eq!(
            read_text(&root, &b.file, EFFECTIVE_MAX).unwrap().unwrap(),
            "Mini-local"
        );
    }

    #[test]
    fn crlf_saved_block_still_parses_and_can_be_restored() {
        let current = project("local", "A", false, None).unwrap().content;
        let crlf = current.replace('\n', "\r\n");
        // 整份存成 CRLF 后区块正文变了，摘要不再匹配，但标记本身必须能解析。
        assert!(project(&crlf, "B", true, None).is_err());
        let restored = project(&crlf, "B", true, Some(ResolutionMode::ReplaceBlock)).unwrap();
        assert!(restored.content.contains("B\n"));
        assert!(restored.content.ends_with("local"));
        // 只有头行与结束标记变成 CRLF、正文未变时不该判冲突。
        let mixed = current.replace(" -->\n", " -->\r\n");
        assert_eq!(
            project(&mixed, "B", true, None).unwrap().content,
            restored.content
        );
    }

    #[test]
    fn conflict_resolution_requires_matching_digests_and_a_listed_choice() {
        let (_env, _dir) = scratch("resolve");
        let root = paths::xlink_home();
        let mut registry = instance::InstanceRegistry::default();
        registry.instances.push(instance::InstanceRecord::new(
            "test-c",
            instance::KERNEL_FAMILY_DSH,
            4321,
            0,
        ));
        instance::save_registry(&registry).unwrap();
        let target = native_paths(instance::KERNEL_FAMILY_DSH, "test-c").unwrap();
        write_text(&root, &target.file, "local").unwrap();
        save("A".into(), None).unwrap();
        apply_before_start(instance::KERNEL_FAMILY_DSH, "test-c").unwrap();
        let projected = read_text(&root, &target.file, EFFECTIVE_MAX)
            .unwrap()
            .unwrap();
        write_text(&root, &target.file, &projected.replace("A\n", "edit\n")).unwrap();
        assert!(apply_before_start(instance::KERNEL_FAMILY_DSH, "test-c").is_err());
        let view = preview(instance::KERNEL_FAMILY_DSH, "test-c").unwrap();
        assert_eq!(view.choices, vec![ResolutionMode::ReplaceBlock]);
        let revision = view.revision.clone().unwrap();
        // 过期摘要与未列出的模式都必须被拒，且不留下决定文件。
        assert!(resolve_conflict(
            instance::KERNEL_FAMILY_DSH,
            "test-c",
            ResolutionMode::ReplaceBlock,
            revision.clone(),
            "0".repeat(64),
        )
        .is_err());
        assert!(resolve_conflict(
            instance::KERNEL_FAMILY_DSH,
            "test-c",
            ResolutionMode::PromoteIdentical,
            revision.clone(),
            view.file_digest.clone(),
        )
        .is_err());
        assert!(!target.resolution.exists());
        resolve_conflict(
            instance::KERNEL_FAMILY_DSH,
            "test-c",
            ResolutionMode::ReplaceBlock,
            revision,
            view.file_digest.clone(),
        )
        .unwrap();
        assert!(target.resolution.exists());
        apply_before_start(instance::KERNEL_FAMILY_DSH, "test-c").unwrap();
        assert!(!target.resolution.exists());
        let restored = read_text(&root, &target.file, EFFECTIVE_MAX)
            .unwrap()
            .unwrap();
        assert!(restored.contains("A\n") && restored.ends_with("local"));
    }

    // Windows 只能通过 set_readonly(false) 清除只读属性；Unix 分支已改用 PermissionsExt。
    #[allow(clippy::permissions_set_readonly_false)]
    #[test]
    fn refuses_non_utf8_readonly_and_linked_targets() {
        let (_env, _dir) = scratch("refusals");
        let root = paths::xlink_home();
        let target = native_paths(instance::KERNEL_FAMILY_DSH, "test-d").unwrap();
        fs::create_dir_all(target.file.parent().unwrap()).unwrap();
        // 非 UTF-8：报错且原字节保留。
        fs::write(&target.file, [0xff, 0xfe, b'x']).unwrap();
        assert!(read_text(&root, &target.file, EFFECTIVE_MAX).is_err());
        assert_eq!(fs::read(&target.file).unwrap(), [0xff, 0xfe, b'x']);
        // 只读：拒绝写入且内容不变。
        write_text(&root, &target.file, "local").unwrap();
        let mut permissions = fs::metadata(&target.file).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&target.file, permissions).unwrap();
        assert!(write_text(&root, &target.file, "changed").is_err());
        assert_eq!(fs::read_to_string(&target.file).unwrap(), "local");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&target.file).unwrap().permissions();
            permissions.set_mode(permissions.mode() | 0o200);
            fs::set_permissions(&target.file, permissions).unwrap();
        }
        #[cfg(not(unix))]
        {
            let mut permissions = fs::metadata(&target.file).unwrap().permissions();
            permissions.set_readonly(false);
            fs::set_permissions(&target.file, permissions).unwrap();
        }
        // 目录链接指向外部：拒绝写入，外部文件不变。
        let outside = std::env::temp_dir().join(format!(
            "xlink-global-agents-outside-{}",
            std::process::id()
        ));
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join(FILE_NAME), "outside").unwrap();
        let home = paths::instance_dsh_home(instance::KERNEL_FAMILY_DSH, "test-e");
        fs::create_dir_all(home.parent().unwrap()).unwrap();
        #[cfg(windows)]
        crate::shell::link::make_junction(&outside, &home).unwrap();
        #[cfg(not(windows))]
        crate::shell::link::make_dir_link(&outside, &home).unwrap();
        assert!(write_text(&root, &home.join(FILE_NAME), "changed").is_err());
        assert_eq!(
            fs::read_to_string(outside.join(FILE_NAME)).unwrap(),
            "outside"
        );
        crate::shell::link::remove_dir_link(&home).unwrap();
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn a_broken_central_file_still_loads_and_can_be_repaired() {
        let (_env, _dir) = scratch("repair");
        let root = paths::xlink_home();
        let path = authority_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // 记事本 / Windows PowerShell 5.1 写出的非 UTF-8 中央文件。
        fs::write(&path, [0xff, 0xfe, b'x']).unwrap();
        assert!(apply_before_start(instance::KERNEL_FAMILY_DSH, "test-f").is_err());
        let view = get().unwrap();
        assert!(view.text.is_empty() && view.revision.is_some() && view.problem.is_some());
        assert!(save("fixed".into(), Some("0".repeat(64))).is_err());
        let fixed = save("fixed".into(), view.revision.clone()).unwrap();
        assert_eq!(fixed.text, "fixed");
        assert!(fixed.problem.is_none());
        // 超过 16 KiB 的 UTF-8 中央文件照样能加载并改好。
        let big = "中".repeat(6000);
        write_text(&root, &path, &big).unwrap();
        let view = get().unwrap();
        assert!(view.problem.is_some() && view.text.len() == big.len());
        assert!(save("trimmed".into(), view.revision.clone())
            .unwrap()
            .problem
            .is_none());
        apply_before_start(instance::KERNEL_FAMILY_DSH, "test-f").unwrap();
    }
}
