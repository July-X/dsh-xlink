//! 内置 pstack 技能正文的简体中文覆盖层。
//!
//! 和 ponytail 的 `i18n/zh-CN/` 同一个做法：上游镜像内容不改，中文副本放在
//! 应用资源 `resources/pstack-i18n/zh-CN/`，启动和技能命令结束后按指纹覆盖中央库
//! 里已安装的 pstack 包。每个文件记着译文依据的上游 sha256：
//!
//! - 当前文件等于译文 → 不动（幂等）；
//! - 当前文件等于上次写下的译文（中文层更新）→ 重写；
//! - 当前文件等于 manifest 记的上游原件指纹 → 覆盖成中文；
//! - 都不是 → 上游变了（或用户改过/目录被重物化），仍用现有中文译文覆盖并
//!   标记陈旧，保证技能更新后中文不丢；之后中文层补上新的上游指纹。
//!
//! 不备份英文原件：上游更新会整包替换中央库目录，此时已是新的英文原文，
//! 还原旧英文只会把更新的内容写回去。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::shell::paths;
use crate::skills::builtin;
use crate::skills::manage;
use crate::skills::store_lock::{self, StealPolicy};

pub(crate) const LOCALE: &str = "zh-CN";
/// Tauri 资源目录名（`tauri.conf.json` 的 `resources/pstack-i18n` 映射）。
const RESOURCE_DIR: &str = "pstack-i18n";
const MANIFEST_FILE: &str = "manifest.json";
const STATE_DIR: &str = "pstack-i18n";

/// `manifest.json`：`files` 的值是译文依据的那一版**上游原文**的 sha256。
#[derive(Debug, Deserialize)]
pub(crate) struct LocaleManifest {
    #[serde(default)]
    locale: String,
    #[serde(default)]
    files: BTreeMap<String, String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
struct AppliedState {
    #[serde(default)]
    locale: String,
    #[serde(default)]
    files: BTreeMap<String, String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct LocaleOutcome {
    /// 本次写入中文的技能正文数。
    pub(crate) applied: usize,
    /// 已经是当前译文、无需写入的文件数。
    pub(crate) skipped: usize,
    /// 上游指纹对不上、保持原样的文件数。
    pub(crate) stale: usize,
    /// 本次是否真的改写了任何文件（调用方据此决定是否对账）。
    pub(crate) changed: bool,
}

/// 解析中文层根目录：优先 dev 环境变量 `PSTACK_I18N_ROOT`（指向含
/// `manifest.json` 的 zh-CN 目录），其次 Tauri 资源目录，最后 debug 构建的
/// 仓库资源目录（dev 壳没打包资源时也能用）。
pub(crate) fn resolve_locale_root(app: &tauri::AppHandle) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("PSTACK_I18N_ROOT")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
    {
        return is_locale_root(&path).then_some(path);
    }
    let resource_dir = tauri::Manager::path(app).resource_dir().ok();
    if let Some(dir) = resource_dir {
        let candidate = dir.join(RESOURCE_DIR).join(LOCALE);
        if is_locale_root(&candidate) {
            return Some(candidate);
        }
    }
    #[cfg(debug_assertions)]
    {
        let candidate = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join(RESOURCE_DIR)
            .join(LOCALE);
        if is_locale_root(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_locale_root(path: &Path) -> bool {
    path.join(MANIFEST_FILE).is_file() && path.join("skills").is_dir()
}

/// 读取并校验 `manifest.json`。路径清单必须是普通相对路径且只指向技能正文。
pub(crate) fn load_manifest(locale_root: &Path) -> Result<LocaleManifest, String> {
    let text = fs::read_to_string(locale_root.join(MANIFEST_FILE)).map_err(|e| {
        format!(
            "读不到中文层清单 {}：{e}",
            locale_root.join(MANIFEST_FILE).display()
        )
    })?;
    let manifest: LocaleManifest =
        serde_json::from_str(&text).map_err(|e| format!("中文层清单不是合法 JSON：{e}"))?;
    if manifest.locale != LOCALE {
        return Err(format!(
            "中文层清单 locale 是 {:?}，应为 {LOCALE}",
            manifest.locale
        ));
    }
    if manifest.files.is_empty() {
        return Err("中文层清单没有文件".into());
    }
    for (rel, sha) in &manifest.files {
        if !is_safe_rel(rel) {
            return Err(format!("中文层清单含非法路径：{rel}"));
        }
        if !is_sha256(sha) {
            return Err(format!("中文层清单里 {rel} 的 sha256 形状不对"));
        }
        if !locale_root.join(rel).is_file() {
            return Err(format!("中文层缺译文文件：{rel}"));
        }
    }
    Ok(manifest)
}

fn is_safe_rel(rel: &str) -> bool {
    (rel.starts_with("skills/") || rel.starts_with("agents/"))
        && rel.ends_with(".md")
        && !rel.contains('\\')
        && !rel.contains("//")
        && rel
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn hex_sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    crate::shell::digest::hex(&hasher.finalize()[..])
}

fn state_file() -> PathBuf {
    paths::state_root()
        .join(STATE_DIR)
        .join(LOCALE)
        .join("applied.json")
}

fn read_applied(path: &Path) -> AppliedState {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// 对已经安装的 pstack 镜像包应用中文覆盖层。没有安装、包目录不存在或拿不到
/// 跨进程锁时安静返回，不影响启动与其它技能命令。
pub(crate) fn apply_installed(locale_root: &Path) -> LocaleOutcome {
    let Ok(spec) = manage::parse_spec(builtin::MIRROR_URL) else {
        return LocaleOutcome::default();
    };
    let store = paths::skills_store_root();
    let package_dir = store.join(&spec.id);
    if !package_dir.is_dir() {
        return LocaleOutcome::default();
    }
    let Ok(_lock) = store_lock::acquire(&store, StealPolicy::Fail) else {
        return LocaleOutcome::default();
    };
    let outcome = apply_package(&package_dir, locale_root, &state_file());
    if outcome.changed {
        eprintln!(
            "dsh-xlink: pstack 中文覆盖层已写入 {} 个提示文件（{} 个已是中文，{} 个上游有变更仍保留中文译文）",
            outcome.applied, outcome.skipped, outcome.stale
        );
    }
    outcome
}

/// 纯文件操作，测试直接调它。`manifest.json` 不可读/损坏时原样返回不写盘。
pub(crate) fn apply_package(
    package_dir: &Path,
    locale_root: &Path,
    applied_path: &Path,
) -> LocaleOutcome {
    let mut outcome = LocaleOutcome::default();
    let Ok(manifest) = load_manifest(locale_root) else {
        return outcome;
    };
    let previous = read_applied(applied_path);
    let mut next = AppliedState {
        locale: LOCALE.to_string(),
        files: BTreeMap::new(),
    };
    for (rel, upstream_sha) in &manifest.files {
        let target = package_dir.join(rel);
        let Ok(current) = fs::read(&target) else {
            continue;
        };
        let Ok(translated) = fs::read(locale_root.join(rel)) else {
            continue;
        };
        let translated_sha = hex_sha256(&translated);
        let current_sha = hex_sha256(&current);
        if current == translated {
            next.files.insert(rel.clone(), translated_sha);
            outcome.skipped += 1;
            continue;
        }
        let last_written = previous.files.get(rel).map(String::as_str);
        // 上游原件，或上一次由本层写下的译文（中文层更新）→ 可以覆盖。
        if current_sha == upstream_sha.as_str() || last_written == Some(current_sha.as_str()) {
            if crate::shell::atomic_write::atomic_write(&target, &translated).is_ok() {
                next.files.insert(rel.clone(), translated_sha);
                outcome.applied += 1;
                outcome.changed = true;
            }
        } else {
            // 上游更新或用户改过：仍用现有中文覆盖，保住更新后的中文提示，
            // 同时记 stale 让维护者知道译文可能落后于上游。
            outcome.stale += 1;
            if crate::shell::atomic_write::atomic_write(&target, &translated).is_ok() {
                next.files.insert(rel.clone(), translated_sha);
                outcome.applied += 1;
                outcome.changed = true;
            }
        }
    }
    if !next.files.is_empty() && (outcome.changed || previous.files != next.files) {
        if let Some(parent) = applied_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let json = format!(
            "{}\n",
            serde_json::to_string_pretty(&next).unwrap_or_default()
        );
        let _ = crate::shell::atomic_write::atomic_write(applied_path, json.as_bytes());
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicUsize = AtomicUsize::new(0);

    struct Fixture {
        root: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let nano = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "dsh-pstack-i18n-{}-{nano}-{seq}",
                std::process::id()
            ));
            fs::create_dir_all(root.join("bundle/skills/demo")).expect("bundle");
            fs::create_dir_all(root.join("locale/skills/demo")).expect("locale");
            fs::create_dir_all(root.join("state")).expect("state");
            fs::write(
                root.join("bundle/skills/demo/SKILL.md"),
                "---\nname: demo\ndescription: English.\n---\n# Demo\nEnglish body.\n",
            )
            .expect("write upstream");
            fs::write(
                root.join("locale/skills/demo/SKILL.md"),
                "---\nname: demo\ndescription: 中文说明。\n---\n# 演示\n中文正文。\n",
            )
            .expect("write translation");
            let upstream = hex_sha256(&fs::read(root.join("bundle/skills/demo/SKILL.md")).unwrap());
            fs::write(
                root.join("locale/manifest.json"),
                serde_json::json!({
                    "locale": "zh-CN",
                    "files": { "skills/demo/SKILL.md": upstream },
                })
                .to_string(),
            )
            .expect("manifest");
            Self { root }
        }

        fn package(&self) -> PathBuf {
            self.root.join("bundle")
        }
        fn locale(&self) -> PathBuf {
            self.root.join("locale")
        }
        fn state(&self) -> PathBuf {
            self.root.join("state/applied.json")
        }
        fn skill(&self) -> String {
            fs::read_to_string(self.package().join("skills/demo/SKILL.md")).unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn overlay_replaces_upstream_once_and_is_idempotent() {
        let fx = Fixture::new();
        let first = apply_package(&fx.package(), &fx.locale(), &fx.state());
        assert_eq!(
            first,
            LocaleOutcome {
                applied: 1,
                skipped: 0,
                stale: 0,
                changed: true
            }
        );
        assert!(fx.skill().contains("中文正文"));
        let second = apply_package(&fx.package(), &fx.locale(), &fx.state());
        assert_eq!(
            second,
            LocaleOutcome {
                applied: 0,
                skipped: 1,
                stale: 0,
                changed: false
            }
        );
        assert!(fx.skill().contains("中文正文"));
    }

    #[test]
    fn overlay_rewrites_its_previous_translation_when_locale_file_changes() {
        let fx = Fixture::new();
        apply_package(&fx.package(), &fx.locale(), &fx.state());
        fs::write(
            fx.locale().join("skills/demo/SKILL.md"),
            "---\nname: demo\ndescription: 新版。\n---\n新版正文。\n",
        )
        .unwrap();
        let outcome = apply_package(&fx.package(), &fx.locale(), &fx.state());
        assert_eq!(outcome.applied, 1);
        assert!(fx.skill().contains("新版正文"));
    }

    #[test]
    fn overlay_keeps_chinese_when_upstream_changes() {
        let fx = Fixture::new();
        fs::write(
            fx.package().join("skills/demo/SKILL.md"),
            "---\nname: demo\ndescription: New upstream.\n---\nNew body.\n",
        )
        .unwrap();
        let outcome = apply_package(&fx.package(), &fx.locale(), &fx.state());
        assert_eq!(
            outcome,
            LocaleOutcome {
                applied: 1,
                skipped: 0,
                stale: 1,
                changed: true
            }
        );
        assert!(fx.skill().contains("中文正文"));
    }

    #[test]
    fn manifest_rejects_path_escape_and_missing_translation() {
        let fx = Fixture::new();
        let manifest = fx.locale().join("manifest.json");
        let mut raw: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&manifest).unwrap()).unwrap();
        raw["files"]["../escape/SKILL.md"] = raw["files"]["skills/demo/SKILL.md"].clone();
        fs::write(&manifest, raw.to_string()).unwrap();
        assert!(load_manifest(&fx.locale())
            .unwrap_err()
            .contains("非法路径"));
        fs::remove_file(fx.locale().join("skills/demo/SKILL.md")).unwrap();
        fs::write(
            &manifest,
            serde_json::json!({
                "locale": "zh-CN",
                "files": { "skills/demo/SKILL.md": "a".repeat(64) },
            })
            .to_string(),
        )
        .unwrap();
        assert!(load_manifest(&fx.locale())
            .unwrap_err()
            .contains("缺译文文件"));
    }

    #[test]
    fn bundled_locale_covers_every_translated_skill_and_names_match() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let locale = root.join("resources/pstack-i18n/zh-CN");
        let manifest = load_manifest(&locale).expect("资源里的中文层清单可读");
        assert_eq!(manifest.locale, "zh-CN");
        assert!(
            manifest.files.len() >= 90,
            "覆盖 60 个技能正文与配套提示文件"
        );
        for rel in manifest.files.keys() {
            let text = fs::read_to_string(locale.join(rel)).unwrap();
            if rel.ends_with("/SKILL.md") {
                let parsed = crate::skills::skill_frontmatter::parse(&text).expect("frontmatter");
                let dir_name = rel.split('/').nth(1).unwrap();
                assert_eq!(parsed.name.as_deref(), Some(dir_name), "{rel}");
                assert!(
                    parsed.description.is_some_and(|d| !d.trim().is_empty()),
                    "{rel} 缺中文 description"
                );
            }
            assert!(
                text.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
                "{rel} 没有中文"
            );
            // 本地开发时有上游快照就顺手核对清单里的上游指纹；干净 checkout 的
            // cargo test 若没先生成快照，不因为资源目录缺失而失败。
            let upstream = root.join("resources/pstack").join(rel);
            if let Ok(bytes) = fs::read(&upstream) {
                assert_eq!(
                    manifest.files[rel],
                    hex_sha256(&bytes),
                    "{rel} 的 manifest 上游指纹过期：运行 node scripts/prepare-pstack-i18n.mjs"
                );
            }
        }
        fn collect_md(root: &Path, dir: &Path, out: &mut Vec<String>) {
            for entry in fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                if path.is_dir() {
                    collect_md(root, &path, out);
                } else if path.extension().and_then(|e| e.to_str()) == Some("md") {
                    out.push(
                        path.strip_prefix(root)
                            .unwrap()
                            .to_string_lossy()
                            .replace('\\', "/"),
                    );
                }
            }
        }
        let mut on_disk = Vec::new();
        for sub in ["skills", "agents"] {
            let dir = locale.join(sub);
            if dir.is_dir() {
                collect_md(&locale, &dir, &mut on_disk);
            }
        }
        on_disk.sort();
        let mut listed: Vec<String> = manifest.files.keys().cloned().collect();
        listed.sort();
        assert_eq!(listed, on_disk, "译文目录与清单文件集合必须一致");
    }

    #[test]
    fn apply_installed_targets_the_installed_mirror_package() {
        let fx = Fixture::new();
        let spec = manage::parse_spec(builtin::MIRROR_URL).expect("mirror spec");
        let home = fx.root.join("xlink-home");
        let package = home.join("skills/packages").join(&spec.id);
        fs::create_dir_all(package.join("skills/demo")).unwrap();
        fs::copy(
            fx.package().join("skills/demo/SKILL.md"),
            package.join("skills/demo/SKILL.md"),
        )
        .unwrap();
        let _guard = crate::tests::scoped_xlink_home(&home);
        let outcome = apply_installed(&fx.locale());
        assert_eq!(outcome.applied, 1);
        assert!(fs::read_to_string(package.join("skills/demo/SKILL.md"))
            .unwrap()
            .contains("中文正文"));
        let again = apply_installed(&fx.locale());
        assert_eq!(again.skipped, 1);
        assert!(!again.changed);
    }
}
