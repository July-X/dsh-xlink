use serde_json::Value;
use tauri::{AppHandle, Webview};

#[cfg(windows)]
mod files;
#[cfg(windows)]
mod ipc;
#[cfg(windows)]
mod network;
#[cfg(windows)]
mod pairing;
#[cfg(windows)]
mod runner;
#[cfg(windows)]
mod secret;
#[cfg(windows)]
mod session;
#[cfg(windows)]
mod state;
#[cfg(windows)]
mod wire;

#[tauri::command]
pub(crate) async fn lan_transfer(
    app: AppHandle,
    window: Webview,
    request: Value,
) -> Result<Value, String> {
    if !is_local_panel(&window) {
        return Err("仅本机 dsh-xlink 管理面板可以访问文件传输".into());
    }
    #[cfg(windows)]
    if preview_enabled() {
        return tauri::async_runtime::spawn_blocking(move || ipc::invoke(&app, request))
            .await
            .map_err(|_| "文件传输操作未能完成".to_owned())?;
    }
    let _ = (app, request);
    Ok(
        serde_json::json!({ "supported": false, "device": "", "interfaces": [], "selected": null, "network_error": null, "network_warning": null, "receiving": false, "pairing_code": null, "peers": [], "invitation": null, "transfers": [], "folder": "", "history": [] }),
    )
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
#[cfg(windows)]
fn preview_enabled() -> bool {
    cfg!(debug_assertions) || cfg!(feature = "lan-transfer-preview")
}

pub(crate) fn on_webview_event(window: &Webview, event: &tauri::WebviewEvent) {
    #[cfg(windows)]
    if preview_enabled() && is_local_panel(window) {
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
    #[cfg(windows)]
    if window.label() == "main" {
        ipc::record_drop(&[]);
    }
    let _ = window;
}

pub(crate) fn stop() {
    #[cfg(windows)]
    ipc::stop();
}
#[cfg(windows)]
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
}
