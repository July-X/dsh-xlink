use super::*;
use std::fs;

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("xlink-lan-{:032x}", rand::random::<u128>()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn validates_windows_names_and_preserves_suffix_budget() {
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
        "LPT²",
        "COM¹.txt",
        "CONOUT$",
        "tab\t.txt",
    ] {
        assert!(validate_name(name).is_err(), "{name}");
    }
    let long = format!("{}.txt", "吃".repeat(251));
    for name in [
        "中文.txt",
        ".env",
        "x.com1",
        &long,
        &suffixed_name(&long, 999),
    ] {
        validate_name(name).unwrap();
    }
    assert!(validate_name(&"👋".repeat(128)).is_err());
}

#[test]
fn streams_one_body_and_commits_marked_file_without_overwrite() {
    let temp = TestDir::new();
    let directory = FrozenDirectory::open_default(&temp.0, 3).unwrap();
    fs::write(directory.path().join("a.txt"), b"old").unwrap();
    fs::create_dir(directory.path().join("A (1).txt")).unwrap();
    let mut stage = directory.stage("A.txt").unwrap();
    let mut reader = &b"newfollowing-frame"[..];
    stage.receive(&mut reader, 3).unwrap();
    assert_eq!(reader, b"following-frame");
    let name = stage.commit(Sha256::digest(b"new").into()).unwrap();
    assert_eq!(name, "A (2).txt");
    assert_eq!(fs::read(directory.path().join("a.txt")).unwrap(), b"old");
    assert!(directory.path().join("A (1).txt").is_dir());
    assert_eq!(fs::read(directory.path().join(&name)).unwrap(), b"new");
    assert_eq!(
        fs::read(directory.path().join(format!("{name}:Zone.Identifier"))).unwrap(),
        b"[ZoneTransfer]\r\nZoneId=3\r\n"
    );
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 3);
}

#[test]
fn rejects_reparse_points_in_selected_and_default_paths() {
    let temp = TestDir::new();
    let outside = temp.0.join("outside");
    let link = temp.0.join("received");
    fs::create_dir_all(outside.join("child")).unwrap();
    fs::write(outside.join("secret.txt"), b"not selected").unwrap();
    crate::shell::link::make_junction(&outside, &link).unwrap();
    assert!(FrozenDirectory::open(&link, 0).is_err());
    assert!(FrozenDirectory::open(&link.join("child"), 0).is_err());
    assert!(FrozenDirectory::open_default(&temp.0, 0).is_err());
    assert!(Source::open(&link.join("secret.txt")).is_err());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 2);
    fs::remove_dir(&link).unwrap();
}

#[test]
fn abandoned_process_releases_only_its_partial_file() {
    const CHILD_DIR: &str = "XLINK_TEST_LAN_ABANDONED_STAGE";
    if let Some(home) = std::env::var_os(CHILD_DIR) {
        let frozen = FrozenDirectory::open(Path::new(&home), 7).unwrap();
        let mut stage = frozen.stage("should-not-exist").unwrap();
        stage.receive(&mut &b"partial"[..], 7).unwrap();
        assert_eq!(fs::read_dir(frozen.path()).unwrap().count(), 2);
        // Skip Rust destructors; verify the OS handles cleanup even when the shell does not unwind.
        std::process::exit(41);
    }
    let temp = TestDir::new();
    fs::write(temp.0.join("untouched.txt"), b"keep").unwrap();
    let (_, module) = module_path!().split_once("::").unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg(format!(
            "{module}::abandoned_process_releases_only_its_partial_file"
        ))
        .env(CHILD_DIR, &temp.0)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(41));
    assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 1);
    assert_eq!(fs::read(temp.0.join("untouched.txt")).unwrap(), b"keep");
}

#[test]
fn receives_empty_body_and_cleans_only_its_rejected_staging() {
    let temp = TestDir::new();
    let directory = FrozenDirectory::open(&temp.0, 0).unwrap();
    fs::write(directory.path().join(".xlink-lan-user.part"), b"keep").unwrap();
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
    assert_eq!(fs::read(directory.path().join(name)).unwrap(), b"");
    assert_eq!(
        fs::read(directory.path().join(".xlink-lan-user.part")).unwrap(),
        b"keep"
    );
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);
}

#[test]
fn rejects_remote_syntax_and_pins_every_ancestor_against_rename() {
    assert!(FrozenDirectory::open(Path::new(r"\\server\share"), 0).is_err());
    assert!(FrozenDirectory::open(Path::new(r"\\?\UNC\server\share"), 0).is_err());
    assert!(FrozenDirectory::open(Path::new(r"\\.\C:\"), 0).is_err());
    let temp = TestDir::new();
    let parent = temp.0.join("parent");
    let child = parent.join("child");
    fs::create_dir_all(&child).unwrap();
    let frozen = FrozenDirectory::open(&child, 0).unwrap();
    assert!(fs::rename(&child, parent.join("other")).is_err());
    assert!(fs::rename(&parent, temp.0.join("other")).is_err());
    drop(frozen);
    fs::rename(&parent, temp.0.join("other")).unwrap();
}

#[test]
fn sources_are_regular_shared_for_read_only_and_stream_exactly_once() {
    let temp = TestDir::new();
    let path = temp.0.join("测试.txt");
    fs::write(&path, b"hello").unwrap();
    assert!(Source::open(&temp.0).is_err());
    let source = Source::open(&path).unwrap();
    assert!(OpenOptions::new().write(true).open(&path).is_err());
    assert!(fs::rename(&path, temp.0.join("other")).is_err());
    assert_eq!((source.name(), source.len()), ("测试.txt", 5));
    let mut body = Vec::new();
    let hash = source.send(&mut body).unwrap();
    assert_eq!(body, b"hello");
    assert_eq!(hash, <[u8; 32]>::from(Sha256::digest(b"hello")));
    let writer = OpenOptions::new().write(true).open(&path).unwrap();
    assert!(Source::open(&path).is_err());
    drop(writer);

    let source = Source::open(&path).unwrap();
    let attributes = OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .open(&path)
        .unwrap();
    attributes
        .set_modified(std::time::SystemTime::UNIX_EPOCH)
        .unwrap();
    assert_eq!(
        source.send(&mut io::sink()).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}
