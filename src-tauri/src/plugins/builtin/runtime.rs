//! 每次启动内核前，把已启用插件刷新到当前壳携带的版本；停用意图不被覆盖。
//!
//! **遍历全部内置插件**（2026-10-12）：过去这里只管 openai-oauth 一个。第二个
//! 内置插件接进来时若忘了改这一处，它在应用升级后拿不到新版本——症状是
//! 「开关显示已启用，工作台里却是旧行为」，没有任何报错。
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::builtins::BuiltinSpec;

/// 各内置插件的资源目录（app handle 只能取一次，见 `configure`）。
static SOURCES: OnceLock<HashMap<&'static str, PathBuf>> = OnceLock::new();

pub(crate) fn configure(app: &tauri::AppHandle) {
    let map = super::builtins::BUILTINS
        .iter()
        .chain(std::iter::once(&super::builtins::SHELL_NAVIGATION))
        .chain(std::iter::once(&super::builtins::HOOK_ANALYSIS))
        .chain(std::iter::once(&super::builtins::ACCOUNT_SWITCH))
        .chain(std::iter::once(&super::builtins::SIDE_CHAT_PRESET))
        .chain(std::iter::once(&super::builtins::ANTIGRAVITY_NATIVE))
        .filter_map(|spec| super::cmd::resolve_plugin_source(app, spec).map(|path| (spec.id, path)))
        .collect();
    let _ = SOURCES.set(map);
}

/// 每个插件各记一条事件：一次启动要能分清是谁刷新了、谁被跳过。事件名带
/// 插件 id，查日志时不必从文案里认。
fn record(id: &str, message: String) {
    crate::shell::shell_events::record(&format!("builtin-{id}-refresh"), &message);
}

/// 内部模块的可用性接线：内核缺所需包时摘线（工作台照常可用，只是该
/// 壳侧功能失效并在日志里说清），资源缺失同样只记不阻断。
fn wire_internal(
    spec: &'static BuiltinSpec,
    required: &[&str],
    sources: Option<&HashMap<&'static str, PathBuf>>,
    home: &Path,
    profile: &str,
    kernel: &Path,
) -> Result<(), String> {
    let available = required.iter().all(|package| {
        kernel
            .join("node_modules/@deepseek-ai")
            .join(package)
            .join("package.json")
            .is_file()
    });
    if !available {
        super::ensure_unwired(spec, home, profile)?;
        record(
            spec.id,
            "当前内核缺少该内部模块所需包，已摘除接线；工作台仍可使用".into(),
        );
    } else if let Some(source) = sources.and_then(|map| map.get(spec.id)) {
        if let Err(error) = super::ensure_wired(spec, source, home, profile, kernel) {
            record(spec.id, format!("内部模块 {} 接入失败：{error}", spec.id));
        }
    } else {
        record(
            spec.id,
            format!(
                "缺少内部模块 {} 的资源，请重新构建或安装 dsh-xlink",
                spec.id
            ),
        );
    }
    Ok(())
}

pub(crate) fn refresh_enabled(home: &Path, profile: &str, kernel: &Path) -> Result<(), String> {
    refresh_with_sources(SOURCES.get(), home, profile, kernel)
}

fn refresh_with_sources(
    sources: Option<&HashMap<&'static str, PathBuf>>,
    home: &Path,
    profile: &str,
    kernel: &Path,
) -> Result<(), String> {
    let navigation = &super::builtins::SHELL_NAVIGATION;
    let navigation_available = ["dsh-client-ui-workspace", "dsh-api-session-controller"]
        .iter()
        .all(|package| {
            kernel
                .join("node_modules/@deepseek-ai")
                .join(package)
                .join("package.json")
                .is_file()
        });
    if !navigation_available {
        super::ensure_unwired(navigation, home, profile)?;
        record(
            navigation.id,
            "当前内核缺少通知导航所需客户端模块，已摘除内部接线；工作台仍可使用".into(),
        );
    } else if let Some(source) = sources.and_then(|map| map.get(navigation.id)) {
        if let Err(error) = super::ensure_wired(navigation, source, home, profile, kernel) {
            record(navigation.id, format!("通知导航接入失败：{error}"));
        }
    } else {
        record(
            navigation.id,
            "缺少内部通知导航资源，请重新构建或安装 dsh-xlink".into(),
        );
    }
    wire_internal(
        &super::builtins::HOOK_ANALYSIS,
        &[
            "dsh-client-ui-workspace",
            "dsh-client-ui-conversation",
            "dsh-api-session-controller",
        ],
        sources,
        home,
        profile,
        kernel,
    )?;
    wire_internal(
        &super::builtins::ACCOUNT_SWITCH,
        &[],
        sources,
        home,
        profile,
        kernel,
    )?;
    // 旧版自动接入的概览引导已移除，升级时只摘掉壳写入的行。
    super::unwire_row(super::wiring::MODEL_SETUP, home, profile)?;
    refresh_side_chat_preset(sources, home, profile, kernel)?;
    let native = &super::builtins::ANTIGRAVITY_NATIVE;
    // 即使预设默认关闭也要走 `ensure_wired`：`antigravity_preset::wire` 负责读取
    // 旧插件行 / 旧偏好并迁移，再把关闭时的接线摘掉；物化只是同一路径上的幂等
    // 副产物。若在这里按 enabled 短路，旧版本配置迁移与旧行摘除都会被跳过。
    let native_wiring = crate::acp::kernel_compat::probe(kernel)
        .map_err(|reason| format!("当前 DSH 内核不兼容：{reason}"))
        .and_then(|()| {
            let source = sources
                .and_then(|map| map.get(native.id))
                .ok_or("缺少 Gemini 插件资源，请重新构建或安装 dsh-xlink")?;
            super::ensure_wired(native, source, home, profile, kernel)
        });
    if let Err(reason) = native_wiring {
        record(native.id, format!("跳过 Gemini 接线：{reason}"));
        if let Err(error) = super::ensure_unwired(native, home, profile) {
            record(
                native.id,
                format!("已保留原 Gemini 接线，请检查配置：{error}"),
            );
        }
    }
    for spec in super::builtins::BUILTINS {
        let started = std::time::Instant::now();
        // 稳态每次启动也做两遍全树摘要 + 接线读取，此前只有真变更才落一行，这
        // 笔每启动一次的固定耗时在日志里完全不可见。启动是用户触发的低频动作，
        // 一行/次可忽略；插件包膨胀或物化变慢时有据可查。失败原样上抛不阻断记。
        let outcome = refresh_from_source(
            spec,
            sources
                .and_then(|map| map.get(spec.id))
                .map(PathBuf::as_path),
            home,
            profile,
            kernel,
        );
        let ms = started.elapsed().as_millis();
        record(
            spec.id,
            match &outcome {
                Ok(()) => format!("启动前内嵌插件 {} 检查完成，耗时 {ms}ms", spec.id),
                Err(error) => {
                    format!(
                        "启动前内嵌插件 {} 刷新失败（耗时 {ms}ms）：{error}",
                        spec.id
                    )
                }
            },
        );
        outcome?;
    }
    Ok(())
}

fn refresh_side_chat_preset(
    sources: Option<&HashMap<&'static str, PathBuf>>,
    home: &Path,
    profile: &str,
    kernel: &Path,
) -> Result<(), String> {
    let side_chat = super::builtins::find(super::builtins::SIDE_CHAT).expect("side-chat builtin");
    let key = super::state::state_key(crate::shell::settings::current_mode().as_str(), profile);
    // 停用后的意图条目仍存在，曾经创建的会话仍依赖这个预设。
    if super::state::load(home, side_chat)?.contains_key(&key) {
        wire_internal(
            &super::builtins::SIDE_CHAT_PRESET,
            &["dsh-agent-preset-registry"],
            sources,
            home,
            profile,
            kernel,
        )?;
    }
    Ok(())
}

fn refresh_from_source(
    spec: &'static BuiltinSpec,
    source: Option<&Path>,
    home: &Path,
    profile: &str,
    kernel: &Path,
) -> Result<(), String> {
    let mut entries = super::state::load(home, spec)?;
    let key = super::state::state_key(crate::shell::settings::current_mode().as_str(), profile);
    let Some(entry) = entries
        .get_mut(&key)
        .filter(|entry| entry.requested_enabled)
    else {
        return Ok(());
    };
    let source = source.ok_or_else(|| {
        format!(
            "找不到已启用的内嵌插件 {} 的资源；请重新构建或安装 dsh-xlink 后启动工作台",
            spec.id
        )
    })?;
    let wired = super::ensure_wired(spec, source, home, profile, kernel)?;
    if entry.plugin_version.as_ref() != Some(&wired.plugin_version)
        || entry.fingerprint.as_ref() != Some(&wired.fingerprint)
    {
        entry.plugin_version = Some(wired.plugin_version);
        entry.fingerprint = Some(wired.fingerprint);
        entry.updated_at_ms = crate::shell::process::epoch_millis();
        super::state::save(home, spec, &entries)?;
        record(spec.id, format!("启动前已刷新内嵌插件 {} 与接线", spec.id));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::builtin::builtins;
    use std::fs;

    fn spec() -> &'static BuiltinSpec {
        builtins::find(builtins::OPENAI_OAUTH).expect("openai-oauth 必须在登记表里")
    }

    /// 按 spec 的文件集摆一个源目录（不再写死 `host/client/locales`）。
    fn write_source(source: &Path, spec: &BuiltinSpec, version: &str) {
        for entry in spec.entries {
            if *entry == "package.json" {
                fs::create_dir_all(source).unwrap();
                fs::write(
                    source.join("package.json"),
                    format!("{{\"version\":\"{version}\"}}"),
                )
                .unwrap();
            } else {
                fs::create_dir_all(source.join(entry)).unwrap();
            }
        }
        fs::write(source.join("host/index.js"), "export {}").unwrap();
    }

    /// 按**全部内置插件**的 peer 摆内核包：夹具不该因为登记表多了一个插件
    /// 就失败——那会让「加第二个内置插件」先撞上一个无关的红。**不含
    /// `ANTIGRAVITY_NATIVE`**：它的 `dsh-session-store` 是 alpha.4 才有的本地
    /// 可选 peer，默认夹具要保持 alpha.3 的真实形状（树里没有这个包）。
    fn write_kernel(kernel: &Path) {
        for package in ["dsh", "cordis"] {
            let dir = kernel.join("node_modules/@deepseek-ai").join(package);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("package.json"), r#"{"version":"1.0.0"}"#).unwrap();
        }
        for builtin in builtins::BUILTINS {
            for peer in builtin.peers {
                let dir = kernel.join("node_modules/@deepseek-ai").join(peer.package);
                fs::create_dir_all(&dir).unwrap();
                if !dir.join("package.json").exists() {
                    fs::write(dir.join("package.json"), r#"{"version":"1.0.0"}"#).unwrap();
                }
            }
        }
    }

    #[test]
    fn shell_navigation_source_is_materialized_byte_for_byte_without_user_enablement() {
        let root = std::env::temp_dir().join(format!(
            "builtin-navigation-{}-{}",
            std::process::id(),
            crate::shell::process::epoch_millis()
        ));
        let home = root.join("home");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let kernel = root.join("kernel");
        write_kernel(&kernel);
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("plugins/shell-navigation");
        let spec = &builtins::SHELL_NAVIGATION;
        let wired =
            crate::plugins::builtin::ensure_wired(spec, &source, &home, "web", &kernel).unwrap();
        for entry in ["package.json", "host/index.js", "client/client.js"] {
            assert_eq!(
                fs::read(wired.dir.join(entry)).unwrap(),
                fs::read(source.join(entry)).unwrap(),
                "{entry}"
            );
        }
        let patch = fs::read_to_string(home.join("profiles/web/cordis.patch.yml")).unwrap();
        assert!(patch.contains(spec.row_id));
        assert!(
            !builtins::BUILTINS.iter().any(|item| item.id == spec.id),
            "内部模块不能增加用户插件开关"
        );
        let path = home.join("profiles/web/cordis.patch.yml");
        let entry = "../../extensions/builtin/model-setup/0.1.0/dsh-0.2.2-cordis-4.2.0-alpha.3/compat-a/host/index.js";
        let upgraded = super::super::wiring::ensure_row(&patch, "xlink-model-setup", entry)
            .unwrap()
            .unwrap();
        fs::write(&path, upgraded).unwrap();
        // 切回不含公开客户端模块的内核时，必须摘掉旧接线而非破坏工作台模块图。
        refresh_enabled(&home, "web", &kernel).unwrap();
        let patch = fs::read_to_string(&path).unwrap();
        assert!(!patch.contains(spec.row_id));
        assert!(!patch.contains("xlink-model-setup"));
        for user in [
            "# removed xlink-model-setup\n",
            "- insert:\n    - id: xlink-model-setup-helper\n      name: other\n",
            "- insert:\n    - id: xlink-model-setup # legacy\n      name: old.js\n",
            "- insert:\n    - id: xlink-model-setup\n      name: user-plugin\n      config: {k: v}\n",
        ] {
            fs::write(&path, user).unwrap();
            refresh_enabled(&home, "web", &kernel).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), user);
        }
    }

    /// 正式入口依赖能力预检与预设启用位，也不出现在用户插件列表。
    #[test]
    fn antigravity_native_wires_newer_compatible_kernels_and_unwires_on_capability_loss() {
        let root = std::env::temp_dir().join(format!(
            "builtin-native-{}-{}",
            std::process::id(),
            crate::shell::process::epoch_millis()
        ));
        let home = root.join("home");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let kernel = root.join("kernel");
        write_kernel(&kernel);
        let dsh = kernel.join("node_modules/@deepseek-ai/dsh/package.json");
        fs::write(&dsh, r#"{"version":"0.2.3-alpha.3"}"#).unwrap();
        crate::acp::kernel_compat::write_capability_fixture(&kernel);
        let spec = &builtins::ANTIGRAVITY_NATIVE;
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("plugins/antigravity-native");
        let sources = HashMap::from([(spec.id, source.clone())]);
        let patch_path = home.join("profiles/web/cordis.patch.yml");
        fs::create_dir_all(patch_path.parent().unwrap()).unwrap();
        let header = "# Your patch layer for this dsh profile.\n";
        fs::write(&patch_path, format!("{header}[]\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&patch_path, fs::Permissions::from_mode(0o640)).unwrap();
        }
        refresh_with_sources(Some(&sources), &home, "web", &kernel).unwrap();
        let patch = fs::read_to_string(&patch_path).unwrap();
        assert!(patch.starts_with(header), "{patch}");
        assert!(
            !patch.contains(spec.row_id),
            "新装默认关闭，兼容内核也不应接线"
        );

        // 显式启用后的接线与旧配置迁移：旧行里的记忆迁进预设文件，旧角色只
        // 作为历史值保留在偏好文件里；接线行本身不再携带角色。
        let preferences = patch_path.with_file_name("xlink-gemini-preset.json");
        let has_migrated_config = |text: &str| {
            let patches: Vec<serde_yaml::Value> = serde_yaml::from_str(text).unwrap();
            patches
                .iter()
                .filter_map(|patch| patch["insert"].as_sequence())
                .flatten()
                .find(|row| row["id"].as_str() == Some(spec.row_id))
                .is_some_and(|row| {
                    row["config"]["role"].is_null()
                        && row["config"]["recallMemory"].as_bool() == Some(true)
                })
        };
        let legacy = format!(
            "{header}- insert:\n    - id: {}\n      name: old.js\n      config:\n        role: |\n          旧角色\n          第二行\n        recallMemory: true\n",
            spec.row_id
        );
        fs::write(&patch_path, &legacy).unwrap();
        fs::write(&dsh, r#"{"version":"1.0.0-alpha.1"}"#).unwrap();
        refresh_with_sources(Some(&sources), &home, "web", &kernel).unwrap();
        let patch = fs::read_to_string(&patch_path).unwrap();
        assert_eq!(patch.matches(spec.row_id).count(), 1);
        assert!(patch.contains("dsh-1.0.0-alpha.1"));
        assert!(has_migrated_config(&patch));
        let saved: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&preferences).unwrap()).unwrap();
        assert_eq!(saved["enabled"], serde_json::Value::Bool(true));
        assert_eq!(
            saved["role"],
            serde_json::Value::String("旧角色\n第二行".into()),
            "旧角色必须保留在偏好文件中供卡片提示"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&patch_path).unwrap().permissions().mode() & 0o777,
                0o640
            );
        }
        refresh_with_sources(Some(&sources), &home, "web", &kernel).unwrap();
        assert_eq!(fs::read_to_string(&patch_path).unwrap(), patch);
        assert!(patch.contains(spec.row_id));
        assert!(
            !builtins::BUILTINS.iter().any(|item| item.id == spec.id),
            "原生入口不能增加用户插件开关"
        );
        let materialized =
            super::super::materialize::find_materialized(&home.join(spec.instance_base_segment()));
        let entry = materialized.first().expect("内嵌插件应已物化");
        for file in [
            "host/index.js",
            "host/context-prefix.js",
            "host/persona.js",
            "host/skill-context.js",
        ] {
            assert_eq!(
                fs::read(entry.dir.join(file)).unwrap(),
                fs::read(source.join(file)).unwrap(),
                "{file}"
            );
        }

        let corrupt = b"{damaged";
        fs::write(&preferences, corrupt).unwrap();
        let deps = kernel.join("node_modules/@deepseek-ai");
        let skill = deps.join("dsh-skill-filesystem/host.js");
        fs::remove_file(&skill).unwrap();
        let error = crate::acp::kernel_compat::probe(&kernel).unwrap_err();
        assert_eq!(error.code(), "capability_missing");
        assert!(error.to_string().contains("dsh-skill-filesystem"));
        refresh_with_sources(Some(&sources), &home, "web", &kernel).unwrap();
        let patch = fs::read_to_string(&patch_path).unwrap();
        assert!(!patch.contains(spec.row_id));
        assert_eq!(fs::read(&preferences).unwrap(), corrupt);

        crate::acp::kernel_compat::write_capability_fixture(&kernel);
        refresh_with_sources(Some(&sources), &home, "web", &kernel).unwrap();
        let restored = fs::read_to_string(&patch_path).unwrap();
        assert!(has_migrated_config(&restored));
        assert_eq!(fs::read(&preferences).unwrap(), corrupt);
        refresh_with_sources(Some(&sources), &home, "web", &kernel).unwrap();
        assert_eq!(fs::read_to_string(&patch_path).unwrap(), restored);
        refresh_with_sources(None, &home, "web", &kernel).unwrap();
        assert!(!fs::read_to_string(&patch_path)
            .unwrap()
            .contains(spec.row_id));
        refresh_with_sources(Some(&sources), &home, "web", &kernel).unwrap();
        assert_eq!(fs::read_to_string(&patch_path).unwrap(), restored);
        let session = deps.join("dsh-session/host.js");
        fs::write(&session, "function appendPluginRecord() {} export {}").unwrap();
        let error = crate::acp::kernel_compat::probe(&kernel).unwrap_err();
        assert_eq!(error.code(), "capability_missing");
        assert!(error.to_string().contains("缺少导出 appendPluginRecord"));
        refresh_with_sources(Some(&sources), &home, "web", &kernel).unwrap();
        let patch = fs::read_to_string(home.join("profiles/web/cordis.patch.yml")).unwrap();
        assert!(!patch.contains(spec.row_id));

        crate::acp::kernel_compat::write_capability_fixture(&kernel);
        fs::remove_file(deps.join("dsh-client-ui-model-selection/client.js")).unwrap();
        assert!(crate::acp::kernel_compat::probe(&kernel)
            .unwrap_err()
            .to_string()
            .contains("dsh-client-ui-model-selection 的入口导出 ./client 不可读取"));
        fs::remove_dir_all(&root).unwrap();
    }

    /// alpha.3 的真实形状：树里没有 `dsh-session-store`。走生产同一条
    /// `ensure_wired` 时不能联网补包（不落 `.attempt-*` 标记），不能报缺能力，
    /// 物化仍要把旧的 `dsh-session` 链上。刻意**不**在夹具里补 store 目录，
    /// 否则这条会重演上一版被掩盖的行为。
    #[test]
    fn antigravity_alpha3_wiring_neither_supplies_nor_reports_the_store_peer() {
        let root = std::env::temp_dir().join(format!(
            "builtin-native-alpha3-{}-{}",
            std::process::id(),
            crate::shell::process::epoch_millis()
        ));
        let home = root.join("home");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let kernel = root.join("kernel");
        write_kernel(&kernel);
        let dsh = kernel.join("node_modules/@deepseek-ai/dsh/package.json");
        fs::write(&dsh, r#"{"version":"0.2.3-alpha.3"}"#).unwrap();
        crate::acp::kernel_compat::write_capability_fixture(&kernel);
        let spec = &builtins::ANTIGRAVITY_NATIVE;
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("plugins/antigravity-native");
        let wired =
            crate::plugins::builtin::ensure_wired(spec, &source, &home, "web", &kernel).unwrap();

        let mut peers: Vec<String> = fs::read_dir(wired.dir.join("node_modules/@deepseek-ai"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        peers.sort();
        assert_eq!(
            peers,
            vec!["dsh-llm", "dsh-session"],
            "缺的可选 peer 跳过、旧的 dsh-session 照链"
        );
        assert!(
            !home
                .join("plugins/builtin/antigravity-native/peers")
                .exists(),
            "local_optional 不该发起 npm 供货：失败会落 attempt 标记并拖慢启动"
        );
        assert!(
            crate::plugins::builtin::peers::missing_optional_peers(spec, &kernel, &home).is_empty(),
            "旧内核把接口留在 dsh-session，缺的是包不是能力"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn side_chat_preset_is_restored_on_startup_after_legacy_disablement() {
        let root = std::env::temp_dir().join(format!(
            "builtin-side-chat-preset-{}-{}",
            std::process::id(),
            crate::shell::process::epoch_millis()
        ));
        let home = root.join("home");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let kernel = root.join("kernel");
        write_kernel(&kernel);
        let peer = kernel.join("node_modules/@deepseek-ai/dsh-agent-preset-registry");
        fs::create_dir_all(&peer).unwrap();
        fs::write(peer.join("package.json"), r#"{"version":"1.0.0"}"#).unwrap();

        let side_chat = builtins::find(builtins::SIDE_CHAT).unwrap();
        let preset = &builtins::SIDE_CHAT_PRESET;
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("resources/builtin-plugins")
            .join(preset.id);
        let sources = HashMap::from([(preset.id, source.clone())]);
        let patch_path = home.join("profiles/web/cordis.patch.yml");
        refresh_with_sources(Some(&sources), &home, "web", &kernel).unwrap();
        assert!(!patch_path.exists(), "从未启用的 profile 不应接线");

        let key =
            super::super::state::state_key(crate::shell::settings::current_mode().as_str(), "web");
        super::super::state::save(
            &home,
            side_chat,
            &HashMap::from([(
                key,
                super::super::state::StateEntry {
                    requested_enabled: false,
                    updated_at_ms: 1,
                    plugin_version: Some("0.1.0".into()),
                    fingerprint: None,
                },
            )]),
        )
        .unwrap();
        refresh_with_sources(Some(&sources), &home, "web", &kernel).unwrap();
        let patch = fs::read_to_string(patch_path).unwrap();
        assert!(patch
            .lines()
            .any(|line| line.trim_end().ends_with(preset.row_id)));
        assert!(!patch
            .lines()
            .any(|line| line.trim_end().ends_with(side_chat.row_id)));
        let materialized = home.join(preset.instance_base_segment());
        let host_path = materialized
            .join("0.1.0")
            .join(super::super::materialize::kernel_fingerprint(&kernel).unwrap())
            .join("compat-a")
            .join(preset.entry);
        assert_eq!(
            fs::read(host_path).unwrap(),
            fs::read(source.join(preset.entry)).unwrap()
        );
    }

    #[test]
    fn enabled_launch_updates_wiring_state_and_same_version_bytes() {
        let root = std::env::temp_dir().join(format!(
            "builtin-runtime-{}-{}",
            std::process::id(),
            crate::shell::process::epoch_millis()
        ));
        let home = root.join("home");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let spec = spec();
        let source = root.join("source");
        let kernel = root.join("kernel");
        write_source(&source, spec, "0.1.10");
        write_kernel(&kernel);
        let key =
            super::super::state::state_key(crate::shell::settings::current_mode().as_str(), "web");
        let mut entries = std::collections::HashMap::new();
        entries.insert(
            key.clone(),
            super::super::state::StateEntry {
                requested_enabled: true,
                updated_at_ms: 0,
                plugin_version: Some("0.1.9".into()),
                fingerprint: None,
            },
        );
        super::super::state::save(&home, spec, &entries).unwrap();
        assert!(refresh_from_source(spec, None, &home, "web", &kernel).is_err());
        refresh_from_source(spec, Some(&source), &home, "web", &kernel).unwrap();
        let updated = super::super::state::load(&home, spec).unwrap();
        assert_eq!(updated[&key].plugin_version.as_deref(), Some("0.1.10"));
        let patch = fs::read_to_string(home.join("profiles/web/cordis.patch.yml")).unwrap();
        assert!(patch.contains("openai-oauth/0.1.10/"));
        let target = home
            .join(spec.instance_base_segment())
            .join("0.1.10/dsh-1.0.0-cordis-1.0.0/compat-a/host/index.js");
        fs::write(source.join("host/index.js"), "export const images = true").unwrap();
        refresh_from_source(spec, Some(&source), &home, "web", &kernel).unwrap();
        assert_eq!(
            fs::read_to_string(target).unwrap(),
            "export const images = true"
        );
        entries.get_mut(&key).unwrap().requested_enabled = false;
        super::super::state::save(&home, spec, &entries).unwrap();
        refresh_from_source(spec, None, &home, "web", &kernel).unwrap();
        assert_eq!(
            fs::read_to_string(home.join("profiles/web/cordis.patch.yml")).unwrap(),
            patch
        );
        fs::remove_dir_all(&root).unwrap();
    }

    /// 第二个内置插件的启停意图也必须在启动前被刷新。
    ///
    /// 这是「`refresh_enabled` 遍历全部内置插件」的反向验：把循环改回只处理
    /// openai-oauth 时，本条立刻转红——而症状在真机上只是「Ponytail 升级后
    /// 没生效」，没有任何一行日志说它被跳过了（`refresh_enabled` 不落
    /// 「未启用」的日志，那种行会把日志灌满）。
    #[test]
    fn a_second_builtin_is_also_refreshed_on_launch() {
        let root = std::env::temp_dir().join(format!(
            "builtin-runtime-two-{}-{}",
            std::process::id(),
            crate::shell::process::epoch_millis()
        ));
        let home = root.join("home");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let ponytail = builtins::find(builtins::PONYTAIL).unwrap();
        let source = root.join("source-ponytail");
        let kernel = root.join("kernel");
        write_source(&source, ponytail, "2.0.0");
        write_kernel(&kernel);
        // 上游内容：有上游的插件没有它就不许物化（空壳在界面上看不出异常）。
        super::super::upstream::seed_fixture(&home, ponytail);

        let key =
            super::super::state::state_key(crate::shell::settings::current_mode().as_str(), "web");
        let mut entries = std::collections::HashMap::new();
        entries.insert(
            key.clone(),
            super::super::state::StateEntry {
                requested_enabled: true,
                updated_at_ms: 0,
                plugin_version: Some("1.9.0".into()),
                fingerprint: None,
            },
        );
        super::super::state::save(&home, ponytail, &entries).unwrap();

        refresh_from_source(ponytail, Some(&source), &home, "web", &kernel).unwrap();
        let updated = super::super::state::load(&home, ponytail).unwrap();
        assert_eq!(updated[&key].plugin_version.as_deref(), Some("2.0.0"));
        let patch = fs::read_to_string(home.join("profiles/web/cordis.patch.yml")).unwrap();
        assert!(patch.contains("id: xlink-ponytail"), "{patch}");
        assert!(patch.contains("ponytail/2.0.0/"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn disabled_does_not_require_or_materialize_resources() {
        let home =
            std::env::temp_dir().join(format!("builtin-runtime-disabled-{}", std::process::id()));
        let _guard = crate::tests::scoped_xlink_home(&home);
        refresh_from_source(spec(), None, &home, "web", Path::new("missing-kernel")).unwrap();
        assert!(!home.exists());
    }
}
