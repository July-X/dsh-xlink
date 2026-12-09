//! 嵌入工作台的鼠标光标归属：主面板与子 WebView 同窗重叠时，WebKit 会让两边
//! 各自请求光标（[WebKit #315425](https://bugs.webkit.org/show_bug.cgi?id=315425)）。
//! 面板 DOM 按槽位裁掉命中区只能挡住元素级光标，根节点仍会持续请求默认箭头，
//! 指针在工作台上移动时就和子页面自己的 text / pointer 来回抢。
//!
//! 这里在指针进入槽位时让主面板忽略鼠标移动（WebKit 私有
//! `_setIgnoresMouseMoveEvents:`），离开槽位立刻恢复，子 WebView 的光标因此
//! 不再被面板覆盖。SPI 不存在时保持旧行为，只记一条 shell 事件，不挡任何操作。
//!
//! 只对两个嵌入工作台生效；官网页签不走这里。

#[cfg(not(target_os = "macos"))]
use tauri::AppHandle;

use super::session_surface::Bounds;

/// 槽位坐标是主 WebView 视口左上角的 CSS 像素，命中判断与 DOM 一致。
#[cfg(any(target_os = "macos", test))]
fn contains(slot: Bounds, x: f64, y: f64) -> bool {
    x >= slot.x && x < slot.x + slot.width && y >= slot.y && y < slot.y + slot.height
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn set_slot(_app: &AppHandle, _bounds: Option<Bounds>) {}

#[cfg(not(target_os = "macos"))]
pub(crate) fn clear() {}

#[cfg(target_os = "macos")]
mod macos {
    use std::ptr::NonNull;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};

    use block2::RcBlock;
    use objc2::{msg_send, runtime::AnyObject, MainThreadMarker};
    use objc2_app_kit::{NSEvent, NSEventMask};
    use objc2_foundation::{NSPoint, NSRect};
    use tauri::{AppHandle, Manager};

    use super::contains;
    use super::Bounds;
    use crate::shell::shell_events;

    struct State {
        view: usize,
        window: isize,
        slot: Option<Bounds>,
        ignoring: bool,
    }

    impl State {
        fn new() -> Self {
            Self {
                view: 0,
                window: 0,
                slot: None,
                ignoring: false,
            }
        }
    }

    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    static INSTALLED: AtomicBool = AtomicBool::new(false);
    static WARNED: AtomicBool = AtomicBool::new(false);

    fn state() -> &'static Mutex<State> {
        STATE.get_or_init(|| Mutex::new(State::new()))
    }

    pub(crate) fn set_slot(app: &AppHandle, bounds: Option<Bounds>) {
        {
            let mut state = crate::lock(state());
            state.slot = bounds;
            if bounds.is_none() && state.ignoring {
                state.ignoring = false;
                set_ignore(state.view, false);
            }
        }
        if bounds.is_some() {
            install(app);
        }
    }

    pub(crate) fn clear() {
        let mut state = crate::lock(state());
        state.slot = None;
        if state.ignoring {
            state.ignoring = false;
            set_ignore(state.view, false);
        }
    }

    fn install(app: &AppHandle) {
        if INSTALLED.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(webview) = app.get_webview("main") else {
            INSTALLED.store(false, Ordering::SeqCst);
            return;
        };
        let _ = webview.with_webview(|platform| {
            if MainThreadMarker::new().is_none() {
                INSTALLED.store(false, Ordering::SeqCst);
                return;
            }
            let view = platform.inner() as usize;
            let window: *mut AnyObject = unsafe { msg_send![view as *mut AnyObject, window] };
            if window.is_null() {
                INSTALLED.store(false, Ordering::SeqCst);
                return;
            }
            let window_number: isize = unsafe { msg_send![window, windowNumber] };
            {
                let mut state = crate::lock(state());
                state.view = view;
                state.window = window_number;
            }
            let block = RcBlock::new(|event: NonNull<NSEvent>| -> *mut NSEvent {
                handle(event);
                event.as_ptr()
            });
            let monitor = unsafe {
                NSEvent::addLocalMonitorForEventsMatchingMask_handler(
                    NSEventMask::MouseMoved
                        | NSEventMask::MouseEntered
                        | NSEventMask::LeftMouseDragged,
                    &block,
                )
            };
            if let Some(monitor) = monitor {
                // 监视器跟随进程存活；没有退出路径需要摘除。
                std::mem::forget(monitor);
            } else {
                INSTALLED.store(false, Ordering::SeqCst);
            }
        });
    }

    fn handle(event: NonNull<NSEvent>) {
        let (view, window, slot, ignoring) = {
            let state = crate::lock(state());
            (state.view, state.window, state.slot, state.ignoring)
        };
        let Some(slot) = slot else { return };
        if view == 0 {
            return;
        }
        let event = unsafe { event.as_ref() };
        if event.windowNumber() != window {
            return;
        }
        let point: NSPoint = unsafe { msg_send![event, locationInWindow] };
        let local: NSPoint = unsafe {
            msg_send![view as *mut AnyObject, convertPoint: point, fromView: std::ptr::null::<AnyObject>()]
        };
        let bounds: NSRect = unsafe { msg_send![view as *mut AnyObject, bounds] };
        let flipped: bool = unsafe { msg_send![view as *mut AnyObject, isFlipped] };
        let x = local.x - bounds.origin.x;
        let y = if flipped {
            local.y - bounds.origin.y
        } else {
            bounds.size.height - (local.y - bounds.origin.y)
        };
        let inside = contains(slot, x, y);
        if inside == ignoring {
            return;
        }
        {
            let mut state = crate::lock(state());
            state.ignoring = inside;
        }
        set_ignore(view, inside);
    }

    fn set_ignore(view: usize, ignore: bool) {
        if view == 0 {
            return;
        }
        let selector = objc2::runtime::Sel::register(c"_setIgnoresMouseMoveEvents:");
        unsafe {
            let object = view as *mut AnyObject;
            let responds: objc2::runtime::Bool = msg_send![object, respondsToSelector: selector];
            if responds.as_bool() {
                let _: () = msg_send![object, _setIgnoresMouseMoveEvents: ignore];
            } else if !WARNED.swap(true, Ordering::Relaxed) {
                shell_events::record(
                    "session-cursor",
                    "当前 WebKit 没有 _setIgnoresMouseMoveEvents:，嵌入工作台的光标仍可能与主面板互抢",
                );
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) use macos::{clear, set_slot};

#[cfg(test)]
mod tests {
    use super::*;

    fn slot() -> Bounds {
        Bounds {
            x: 64.0,
            y: 40.0,
            width: 400.0,
            height: 300.0,
        }
    }

    #[test]
    fn hit_test_uses_the_webview_viewport_origin() {
        assert!(contains(slot(), 64.0, 40.0), "左上角属于槽位");
        assert!(contains(slot(), 463.9, 339.9), "右下角内侧属于槽位");
        assert!(!contains(slot(), 63.9, 40.0), "槽位左侧不属于");
        assert!(!contains(slot(), 64.0, 39.9), "槽位上侧不属于");
        assert!(!contains(slot(), 464.0, 200.0), "槽位右侧不属于");
        assert!(!contains(slot(), 100.0, 340.0), "槽位下侧不属于");
    }
}
