use serde_json::Value;
use tauri::{AppHandle, Webview};

// 局域网传输的协议层（ipc/pairing/runner/session/state/wire）跨平台；
// 三处平台原语分文件实现：Windows 走 NT API（files.rs / network.rs / secret.rs），
// macOS 走 POSIX 原语（*_macos.rs）。其余平台整棵子树不编译，命令返回
// supported:false 的空壳。
#[cfg(any(windows, target_os = "macos"))]
mod files_common;
#[cfg(any(windows, target_os = "macos"))]
mod ipc;
#[cfg(any(windows, target_os = "macos"))]
mod machine;
#[cfg(any(windows, target_os = "macos"))]
mod network_common;
#[cfg(any(windows, target_os = "macos"))]
mod runner;
#[cfg(any(windows, target_os = "macos"))]
mod session;
#[cfg(any(windows, target_os = "macos"))]
mod state;
#[cfg(any(windows, target_os = "macos"))]
mod wire;

#[cfg(windows)]
#[path = "files.rs"]
mod files;
#[cfg(target_os = "macos")]
#[path = "files_macos.rs"]
mod files;

#[cfg(windows)]
#[path = "network.rs"]
mod network;
#[cfg(target_os = "macos")]
#[path = "network_macos.rs"]
mod network;

/// 过滤出系统报告的物理网卡（Windows HardwareInterface / macOS SystemConfiguration）。
/// Hook 设置页复用这套判定，把物理网卡排在候选列表前面。
pub(crate) fn physical_interfaces(
    candidates: Vec<crate::hooks::network::LanInterface>,
) -> Vec<crate::hooks::network::LanInterface> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        network::physical_interfaces(candidates)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        candidates
    }
}

#[cfg(windows)]
#[path = "secret.rs"]
mod secret;
#[cfg(target_os = "macos")]
#[path = "secret_macos.rs"]
mod secret;

#[tauri::command]
pub(crate) async fn lan_transfer(
    app: AppHandle,
    window: Webview,
    request: Value,
) -> Result<Value, String> {
    if !is_local_panel(&window) {
        return Err("仅本机 dsh-xlink 管理面板可以访问文件传输".into());
    }
    #[cfg(any(windows, target_os = "macos"))]
    {
        tauri::async_runtime::spawn_blocking(move || ipc::invoke(&app, request))
            .await
            .map_err(|_| "文件传输操作未能完成".to_owned())?
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (app, request);
        Ok(unsupported_snapshot())
    }
}

/// 非 Windows/macOS 构建回这份空壳：面板靠 `supported === false` 显示
/// 「此构建未启用局域网传输」。
#[cfg(not(any(windows, target_os = "macos")))]
fn unsupported_snapshot() -> Value {
    serde_json::json!({ "supported": false, "device": "", "device_id": "", "interfaces": [], "selected": null, "network_error": null, "network_warning": null, "receiving": false, "direct_address": null, "peers": [], "invitation": null, "transfers": [], "folder": "", "history": [] })
}
fn is_local_panel(window: &Webview) -> bool {
    window.label() == "main"
        && window
            .url()
            .is_ok_and(|url| local(url.scheme(), url.host_str(), url.port()))
}

fn local(scheme: &str, host: Option<&str>, port: Option<u16>) -> bool {
    matches!(
        (scheme, host, port),
        ("tauri", Some("localhost"), None) | ("http" | "https", Some("tauri.localhost"), None)
    ) || (cfg!(debug_assertions) && (scheme, host, port) == ("http", Some("localhost"), Some(5174)))
}
pub(crate) fn on_webview_event(window: &Webview, event: &tauri::WebviewEvent) {
    #[cfg(any(windows, target_os = "macos"))]
    if is_local_panel(window) {
        match event {
            tauri::WebviewEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) => {
                ipc::record_drop(paths)
            }
            tauri::WebviewEvent::DragDrop(tauri::DragDropEvent::Enter { .. }) => {
                ipc::record_drop(&[])
            }
            _ => {}
        }
    }
    let _ = (window, event);
}
pub(crate) fn clear_drop_on_navigation(window: &Webview) {
    #[cfg(any(windows, target_os = "macos"))]
    if window.label() == "main" {
        ipc::record_drop(&[]);
    }
    let _ = window;
}

pub(crate) fn stop() {
    #[cfg(any(windows, target_os = "macos"))]
    ipc::stop();
}
#[cfg(any(windows, target_os = "macos"))]
fn notify_invitation(app: &AppHandle, body: &str) {
    use crate::notify::{notify_gate, task::NotifyConfig};
    use crate::shell::settings;
    use tauri::Manager;
    let config = NotifyConfig::resolve(&settings::load_for_shell(settings::current_mode()));
    if !config.enabled
        || notify_gate::blocked(app)
        || app.get_webview_window("main").is_some_and(|main| {
            main.is_visible().unwrap_or_default() && !main.is_minimized().unwrap_or_default()
        })
    {
        return;
    }
    let _ = crate::notify::platform::show_lan_invitation(app, body);
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_shell_origin_is_local() {
        assert!(super::local("http", Some("tauri.localhost"), None));
        assert!(!super::local("http", Some("127.0.0.1"), Some(5090)));
        assert!(!super::local(
            "https",
            Some("tauri.localhost.example"),
            None
        ));
    }

    /// 非 Windows/macOS 构建的面板拿到的是 `supported === false`——面板据此显示
    /// 那句「此构建未启用局域网传输」。这条分支不能被改没了。
    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn other_platforms_get_the_unsupported_snapshot() {
        let value = super::unsupported_snapshot();
        assert_eq!(value["supported"], serde_json::json!(false));
        for key in [
            "device",
            "device_id",
            "interfaces",
            "selected",
            "network_error",
            "network_warning",
            "receiving",
            "peers",
            "invitation",
            "transfers",
            "folder",
            "history",
        ] {
            assert!(value.get(key).is_some(), "空壳快照缺字段 {key}");
        }
    }

    /// 接线形状：非 Windows/macOS 构建的命令必须回上面那份空壳。面板看到的就是
    /// 命令的返回值——这条分支一旦被改掉，用户就会看到「未启用」。
    #[test]
    fn the_command_falls_back_to_the_unsupported_snapshot() {
        let source = include_str!("mod.rs");
        let command = source
            .split("pub(crate) async fn lan_transfer(")
            .nth(1)
            // 只取命令函数本身：到下一个顶层 fn 为止（后面还有
            // unsupported_snapshot 的定义，取宽了就把定义也圈进来，断言失效）。
            .and_then(|rest| rest.split("\nfn ").next())
            .expect("命令函数体");
        assert!(
            command.contains("unsupported_snapshot()"),
            "命令的回退分支必须回 unsupported_snapshot()"
        );
    }

    /// macOS 15+ 的本地网络授权要 Info.plist 里的用途说明；Tauri 只认
    /// `src-tauri/Info.plist`。这个文件不参与 Rust 编译，删了不会有别的门禁变红，
    /// 所以在这里钉住。
    #[test]
    fn macos_bundle_declares_local_network_usage() {
        let plist = include_str!("../../Info.plist");
        assert!(plist.contains("<key>NSLocalNetworkUsageDescription</key>"));
    }
}
