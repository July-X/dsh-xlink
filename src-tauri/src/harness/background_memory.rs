//! Windows 工作台后台物理内存试验。不暂停页面、不改变挂载或会话生命周期。

use std::sync::OnceLock;
use tauri::{Manager, Webview, Window};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
};
use windows_core::{Interface, BOOL};

use super::session_surface::Kind;

fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("DSH_XLINK_BACKGROUND_MEMORY").as_deref() == Ok("1"))
}

fn hidden(visible: Option<bool>, minimized: Option<bool>) -> bool {
    visible == Some(false) || minimized == Some(true)
}

fn host_hidden(host: &Window) -> bool {
    hidden(host.is_visible().ok(), host.is_minimized().ok())
}

enum Target {
    Normal,
    Reconcile { host_hidden: bool },
}

/// 从同一个 UI 线程读实际状态并改具体视图的 COM 属性，不传递旧的显隐事件值。
/// 锁定的 Tauri/Wry 在 UI 线程同步执行 `with_webview`；不缓存控制器或按 label 延迟设置。
fn apply(view: &Webview, target: Target) {
    let _ = view.with_webview(move |platform| {
        let changed = (|| {
            let controller = platform.controller();
            // SAFETY: 回调在控制器所属的 UI 线程上，所有 COM 引用都在回调内使用。
            unsafe {
                let api = controller.CoreWebView2()?.cast::<ICoreWebView2_19>()?;
                let low = match target {
                    Target::Normal => false,
                    Target::Reconcile { host_hidden } => {
                        let mut visible = BOOL(0);
                        host_hidden
                            || (controller.IsVisible(&mut visible).is_ok() && !visible.as_bool())
                    }
                };
                let level = if low {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                } else {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                };
                let mut current = COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL;
                api.MemoryUsageTargetLevel(&mut current)?;
                if current == level {
                    return Ok(None);
                }
                api.SetMemoryUsageTargetLevel(level)?;
                api.MemoryUsageTargetLevel(&mut current)?;
                Ok::<_, windows_core::Error>((current == level).then_some(low))
            }
        })();
        if let Ok(Some(low)) = changed {
            let level = if low { "Low" } else { "Normal" };
            crate::shell::shell_events::record("workbench-memory", level);
        }
    });
}

pub(super) fn normal(view: &Webview) {
    if enabled() && view.label() == Kind::Harness.label() {
        apply(view, Target::Normal);
    }
}

pub(super) fn before_child_show(view: &Webview) {
    if enabled() && view.label() == Kind::Harness.label() && !host_hidden(&view.window()) {
        apply(view, Target::Normal);
    }
}

pub(super) fn sync_child(view: &Webview) {
    if enabled() && view.label() == Kind::Harness.label() {
        apply(
            view,
            Target::Reconcile {
                host_hidden: host_hidden(&view.window()),
            },
        );
    }
}

/// 窗口事件可能来自恢复 / 托盘命令。派发到 UI 后重新找当前子视图和当前宿主；
/// 已弹出或销毁的视图不会收到旧宿主的 Low 请求。恢复先排 Normal，再排 show。
pub(crate) fn host_changed(host: &Window, before_show: bool) {
    let label = host.label();
    if (label != "main" && label != Kind::Harness.host_label()) || !enabled() {
        return;
    }
    let label = label.to_owned();
    let app = host.app_handle().clone();
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(view) = handle
            .get_webview(Kind::Harness.label())
            .filter(|view| view.window().label() == label)
        {
            if before_show {
                normal(&view);
            } else {
                sync_child(&view);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_confirmed_host_hiding_or_minimization_is_background() {
        assert!(hidden(Some(false), Some(false)));
        assert!(hidden(Some(true), Some(true)));
        assert!(hidden(None, Some(true)));
        assert!(!hidden(Some(true), Some(false)));
        assert!(!hidden(Some(true), None));
        assert!(!hidden(None, None));
    }
}
