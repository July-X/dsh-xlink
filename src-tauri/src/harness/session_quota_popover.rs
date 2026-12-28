//! Native frameless floating popover for the session toolbar token quota strip.
//!
//! Why a separate window instead of a DOM tooltip: the embedded workbench sits inside a
//! native child WebView (`session_surface.rs`), which paints above DOM z-index layers.
//! A DOM popover extending below `.session-toolbar` would either clip behind the
//! workbench or trigger `hideSessionSlot()` and blank the session.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tauri::{
    AppHandle, Emitter, EventTarget, LogicalSize, Manager, PhysicalPosition, PhysicalSize,
    WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};

use super::session_surface;
use crate::shell::{shell_events, window};

pub(crate) const LABEL: &str = "session-quota-popover";
const DEFAULT_WIDTH: f64 = 328.0;
const DEFAULT_HEIGHT: f64 = 180.0;
const MIN_HEIGHT: f64 = 84.0;
const MAX_HEIGHT: f64 = 560.0;
const ANCHOR_GAP: f64 = 6.0;
const WORK_AREA_MARGIN: f64 = 8.0;
const UPDATE_EVENT: &str = "session-quota-popover-update";
const HIDDEN_EVENT: &str = "session-quota-popover-hidden";
const POPOVER_BACKDROP_LIGHT: tauri::webview::Color = tauri::webview::Color(0xff, 0xfd, 0xf7, 0xff);
const POPOVER_BACKDROP_DARK: tauri::webview::Color = tauri::webview::Color(0x29, 0x32, 0x3e, 0xff);
const POPOVER_OPACITY: f64 = 0.86;

// Windows 的分层窗口透明度换算用；其它平台的单元测试直接验证同一套取整。
#[cfg(any(target_os = "windows", test))]
fn opacity_to_alpha_byte(opacity: f64) -> u8 {
    let clamped = if opacity.is_finite() {
        opacity.clamp(0.0, 1.0)
    } else {
        1.0
    };
    (clamped * 255.0).round() as u8
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PopoverAnchor {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct WorkAreaRect {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShowPopoverRequest {
    pub anchor: PopoverAnchor,
    #[serde(default)]
    pub strip_rect: Option<PopoverAnchor>,
    #[serde(default)]
    pub theme: Option<String>,
    pub state: serde_json::Value,
    #[serde(default)]
    pub update_only: bool,
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub height: Option<f64>,
}

static POPOVER_GEN: AtomicU64 = AtomicU64::new(0);
static POPOVER_WANTED: AtomicBool = AtomicBool::new(false);
static POPOVER_READY: AtomicBool = AtomicBool::new(false);
static POPOVER_VISIBLE: AtomicBool = AtomicBool::new(false);
static KEYBOARD_FOCUSED: AtomicBool = AtomicBool::new(false);
static KEYBOARD_FOCUS_PENDING_SINCE: AtomicU64 = AtomicU64::new(0);
const KEYBOARD_FOCUS_GRACE_MS: u64 = 800;
#[cfg(target_os = "windows")]
static WATCHDOG_RUNNING: AtomicBool = AtomicBool::new(false);

static LATEST_STATE: Mutex<Option<serde_json::Value>> = Mutex::new(None);
static LAST_BACKDROP: Mutex<Option<tauri::webview::Color>> = Mutex::new(None);
static LAST_PROVIDER_ID: Mutex<Option<String>> = Mutex::new(None);
static PROVIDER_HEIGHTS: Mutex<Option<HashMap<String, f64>>> = Mutex::new(None);
static LAST_ANCHOR: Mutex<Option<PopoverAnchor>> = Mutex::new(None);
static LAST_STRIP_RECT: Mutex<Option<PopoverAnchor>> = Mutex::new(None);
static LAST_POP_PHYSICAL: Mutex<Option<WorkAreaRect>> = Mutex::new(None);
static LAST_WIDTH: Mutex<f64> = Mutex::new(DEFAULT_WIDTH);
static LAST_HEIGHT: Mutex<f64> = Mutex::new(DEFAULT_HEIGHT);

fn backdrop_for_theme(theme: Option<&str>) -> tauri::webview::Color {
    match theme {
        Some("light") => POPOVER_BACKDROP_LIGHT,
        Some("dark") => POPOVER_BACKDROP_DARK,
        _ if crate::shell::appearance::shell_theme_is_light() => POPOVER_BACKDROP_LIGHT,
        _ => POPOVER_BACKDROP_DARK,
    }
}

fn sync_backdrop(pop: &WebviewWindow, backdrop: tauri::webview::Color) {
    let mut guard = crate::lock(&LAST_BACKDROP);
    if *guard != Some(backdrop) {
        let _ = pop.set_background_color(Some(backdrop));
        *guard = Some(backdrop);
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn keyboard_focus_holds(
    has_keyboard_id: bool,
    focused: bool,
    pending_since_ms: u64,
    now_ms: u64,
) -> bool {
    if !has_keyboard_id {
        return false;
    }
    focused || now_ms.saturating_sub(pending_since_ms) < KEYBOARD_FOCUS_GRACE_MS
}

fn keyboard_focus_grace_active() -> bool {
    keyboard_focus_holds(
        keyboard_id().is_some(),
        KEYBOARD_FOCUSED.load(Ordering::SeqCst),
        KEYBOARD_FOCUS_PENDING_SINCE.load(Ordering::SeqCst),
        now_ms(),
    )
}

fn keyboard_id() -> Option<String> {
    crate::lock(&LATEST_STATE)
        .as_ref()?
        .get("keyboardId")?
        .as_str()
        .map(str::to_owned)
}

fn open_seq() -> Option<u64> {
    crate::lock(&LATEST_STATE)
        .as_ref()?
        .get("openSeq")?
        .as_u64()
}

fn should_apply_resize(
    wanted: bool,
    gen_matches: bool,
    requested_provider: Option<&str>,
    current_provider: Option<&str>,
) -> bool {
    wanted && gen_matches && requested_provider.map_or(true, |id| current_provider == Some(id))
}

fn state_provider_id(state: &serde_json::Value) -> Option<String> {
    state.get("item")?.get("id")?.as_str().map(str::to_owned)
}

fn cached_provider_height(provider_id: Option<&str>) -> Option<f64> {
    let id = provider_id?;
    crate::lock(&PROVIDER_HEIGHTS)
        .as_ref()
        .and_then(|map| map.get(id).copied())
}

fn remember_provider_height(provider_id: Option<&str>, height: f64) {
    let Some(id) = provider_id else {
        return;
    };
    let mut guard = crate::lock(&PROVIDER_HEIGHTS);
    guard
        .get_or_insert_with(HashMap::new)
        .insert(id.to_owned(), height);
}

fn clamp_height(height: f64) -> f64 {
    if !height.is_finite() {
        return DEFAULT_HEIGHT;
    }
    height.clamp(MIN_HEIGHT, MAX_HEIGHT)
}

fn clamp_width(width: f64) -> f64 {
    if !width.is_finite() {
        return DEFAULT_WIDTH;
    }
    width.clamp(240.0, 420.0)
}

fn rect_contains_padded(
    rect: WorkAreaRect,
    cx: f64,
    cy: f64,
    pad_left: f64,
    pad_top: f64,
    pad_right: f64,
    pad_bottom: f64,
) -> bool {
    cx >= rect.left - pad_left
        && cx <= rect.right + pad_right
        && cy >= rect.top - pad_top
        && cy <= rect.bottom + pad_bottom
}

/// Checks if the cursor is inside the padded union of the toolbar strip and popover window
/// (including the small vertical gap bridging them).
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn cursor_in_hover_zone(
    cx: f64,
    cy: f64,
    strip: Option<WorkAreaRect>,
    pop: Option<WorkAreaRect>,
    scale: f64,
) -> bool {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let in_strip = strip
        .is_some_and(|r| rect_contains_padded(r, cx, cy, 12.0 * s, 14.0 * s, 12.0 * s, 14.0 * s));
    let in_pop = pop
        .is_some_and(|r| rect_contains_padded(r, cx, cy, 10.0 * s, 14.0 * s, 10.0 * s, 10.0 * s));
    in_strip || in_pop
}

/// Computes the popover top-left corner and size in physical screen pixels so
/// mixed-DPI secondary monitors stay pixel-accurate.
fn compute_popover_position_physical(
    origin_x: f64,
    origin_y: f64,
    scale: f64,
    anchor: PopoverAnchor,
    pop_w_logical: f64,
    pop_h_logical: f64,
    work_area: WorkAreaRect,
) -> (i32, i32, u32, u32) {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let pop_w = pop_w_logical * s;
    let pop_h = pop_h_logical * s;
    let gap = ANCHOR_GAP * s;
    let margin = WORK_AREA_MARGIN * s;

    let min_x = work_area.left + margin;
    let max_x = (work_area.right - pop_w - margin).max(min_x);
    let x = (origin_x + anchor.x * s).clamp(min_x, max_x);

    let anchor_top = origin_y + anchor.y * s;
    let anchor_bottom = anchor_top + anchor.height * s;
    let min_y = work_area.top + margin;
    let max_y = (work_area.bottom - pop_h - margin).max(min_y);

    let below_y = anchor_bottom + gap;
    let fits_below = below_y + pop_h <= work_area.bottom - margin;
    let above_y = anchor_top - gap - pop_h;
    let fits_above = above_y >= min_y;

    let y = if fits_below {
        below_y
    } else if fits_above {
        above_y
    } else {
        let space_below = work_area.bottom - margin - below_y;
        let space_above = anchor_top - gap - min_y;
        if space_above > space_below {
            above_y.clamp(min_y, max_y)
        } else {
            below_y.clamp(min_y, max_y)
        }
    };

    (
        x.round() as i32,
        y.round() as i32,
        pop_w.round().max(1.0) as u32,
        pop_h.round().max(1.0) as u32,
    )
}

fn main_origin_and_work_area(app: &AppHandle) -> Option<((f64, f64), f64, WorkAreaRect)> {
    let main = app.get_window("main")?;
    let scale = main.scale_factor().unwrap_or(1.0);
    let inner_pos = main.inner_position().ok()?;
    let monitor = main
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| main.primary_monitor().ok().flatten())?;
    let area = monitor.work_area();
    Some((
        (f64::from(inner_pos.x), f64::from(inner_pos.y)),
        scale,
        WorkAreaRect {
            left: f64::from(area.position.x),
            top: f64::from(area.position.y),
            right: f64::from(area.position.x) + f64::from(area.size.width),
            bottom: f64::from(area.position.y) + f64::from(area.size.height),
        },
    ))
}

fn apply_position(app: &AppHandle, pop: &WebviewWindow, anchor: PopoverAnchor, w: f64, h: f64) {
    let Some(((ox, oy), scale, work_area)) = main_origin_and_work_area(app) else {
        return;
    };
    let (px, py, pw, ph) =
        compute_popover_position_physical(ox, oy, scale, anchor, w, h, work_area);
    let _ = pop.set_size(PhysicalSize::new(pw, ph));
    let _ = pop.set_position(PhysicalPosition::new(px, py));
    *crate::lock(&LAST_POP_PHYSICAL) = Some(WorkAreaRect {
        left: f64::from(px),
        top: f64::from(py),
        right: f64::from(px) + f64::from(pw),
        bottom: f64::from(py) + f64::from(ph),
    });
}

#[cfg(target_os = "windows")]
fn show_no_activate(pop: &WebviewWindow) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SWP_SHOWWINDOW, SW_SHOWNOACTIVATE,
    };
    let Ok(tauri_hwnd) = pop.hwnd() else {
        let _ = pop.show();
        return;
    };
    let hwnd = tauri_hwnd.0 as isize as *mut core::ffi::c_void;
    unsafe {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
    }
}

#[cfg(target_os = "windows")]
fn hide_native(pop: &WebviewWindow) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
    if let Ok(tauri_hwnd) = pop.hwnd() {
        let hwnd = tauri_hwnd.0 as isize as *mut core::ffi::c_void;
        unsafe {
            ShowWindow(hwnd, SW_HIDE);
        }
    }
    let _ = pop.hide();
}

#[cfg(target_os = "macos")]
fn show_no_activate(pop: &WebviewWindow) {
    use objc2::{msg_send, runtime::AnyObject};
    if let Ok(ns_window) = pop.ns_window() {
        let ns_window = ns_window.cast::<AnyObject>();
        unsafe {
            if let Some(win) = ns_window.as_ref() {
                let _: () = msg_send![win, setLevel: 3i64];
                let _: () = msg_send![win, orderFront: std::ptr::null::<AnyObject>()];
                return;
            }
        }
    }
    let _ = pop.show();
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn show_no_activate(pop: &WebviewWindow) {
    let _ = pop.show();
}

#[cfg(not(target_os = "windows"))]
fn hide_native(pop: &WebviewWindow) {
    let _ = pop.hide();
}

#[cfg(target_os = "windows")]
fn apply_window_opacity(pop: &WebviewWindow) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowLongW, SetLayeredWindowAttributes, SetWindowLongW, GWL_EXSTYLE, LWA_ALPHA,
        WS_EX_LAYERED,
    };
    let Ok(tauri_hwnd) = pop.hwnd() else {
        return;
    };
    let hwnd = tauri_hwnd.0 as isize as *mut core::ffi::c_void;
    unsafe {
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE);
        SetWindowLongW(hwnd, GWL_EXSTYLE, ex | (WS_EX_LAYERED as i32));
        SetLayeredWindowAttributes(hwnd, 0, opacity_to_alpha_byte(POPOVER_OPACITY), LWA_ALPHA);
    }
}

#[cfg(target_os = "macos")]
fn apply_window_opacity(pop: &WebviewWindow) {
    use objc2::{msg_send, runtime::AnyObject};
    if let Ok(ns_window) = pop.ns_window() {
        let ns_window = ns_window.cast::<AnyObject>();
        unsafe {
            if let Some(win) = ns_window.as_ref() {
                let _: () = msg_send![win, setAlphaValue: POPOVER_OPACITY];
            }
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn apply_window_opacity(pop: &WebviewWindow) {
    let _ = pop;
}

#[cfg(target_os = "windows")]
fn ensure_cursor_watchdog(app: AppHandle) {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;

    if WATCHDOG_RUNNING
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    tauri::async_runtime::spawn(async move {
        let mut outside_ticks: u8 = 0;
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            if !POPOVER_VISIBLE.load(Ordering::SeqCst) {
                break;
            }

            let Some(main) = app.get_window("main") else {
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || hide_if_open(&handle));
                break;
            };
            let main_hidden =
                !main.is_visible().unwrap_or(false) || main.is_minimized().unwrap_or(false);
            if main_hidden {
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || hide_if_open(&handle));
                break;
            }

            if keyboard_id().is_some() {
                outside_ticks = 0;
                continue;
            }
            let gen = POPOVER_GEN.load(Ordering::SeqCst);
            let mut pt = POINT { x: 0, y: 0 };
            let got_cursor = unsafe { GetCursorPos(&mut pt) != 0 };
            if !got_cursor {
                continue;
            }

            let scale = main.scale_factor().unwrap_or(1.0);
            let strip = main.inner_position().ok().and_then(|pos| {
                let rect = (*crate::lock(&LAST_STRIP_RECT)).or(*crate::lock(&LAST_ANCHOR))?;
                let ox = f64::from(pos.x);
                let oy = f64::from(pos.y);
                Some(WorkAreaRect {
                    left: ox + rect.x * scale,
                    top: oy + rect.y * scale,
                    right: ox + (rect.x + rect.width) * scale,
                    bottom: oy + (rect.y + rect.height) * scale,
                })
            });
            let pop = *crate::lock(&LAST_POP_PHYSICAL);
            if cursor_in_hover_zone(f64::from(pt.x), f64::from(pt.y), strip, pop, scale) {
                outside_ticks = 0;
            } else {
                outside_ticks = outside_ticks.saturating_add(1);
                if outside_ticks >= 2 {
                    let handle = app.clone();
                    let _ = app.run_on_main_thread(move || {
                        if POPOVER_GEN.load(Ordering::SeqCst) == gen && keyboard_id().is_none() {
                            hide_if_open(&handle);
                        }
                    });
                    outside_ticks = 0;
                }
            }
        }
        WATCHDOG_RUNNING.store(false, Ordering::SeqCst);
    });
}

#[cfg(not(target_os = "windows"))]
fn ensure_cursor_watchdog(_app: AppHandle) {}

fn ensure_window(
    app: &AppHandle,
    backdrop: tauri::webview::Color,
) -> Result<WebviewWindow, String> {
    if let Some(existing) = app.get_webview_window(LABEL) {
        return Ok(existing);
    }
    let builder = WebviewWindowBuilder::new(
        app,
        LABEL,
        WebviewUrl::App("index.html?quota-popover=1".into()),
    )
    .title(window::window_title("套餐额度详情"))
    .theme(crate::shell::appearance::initial_theme(LABEL))
    .decorations(false)
    .resizable(false)
    .minimizable(false)
    .maximizable(false)
    .closable(false)
    .skip_taskbar(true)
    .always_on_top(true)
    .shadow(true)
    .transparent(false)
    .visible(false)
    .focused(false)
    .inner_size(DEFAULT_WIDTH, DEFAULT_HEIGHT)
    .background_color(backdrop);
    let pop = builder.build().map_err(|e| {
        let msg = format!("创建额度详情浮窗失败：{e}");
        shell_events::record("session-quota-popover", &msg);
        msg
    })?;
    apply_window_opacity(&pop);
    *crate::lock(&LAST_BACKDROP) = Some(backdrop);
    let handle = app.clone();
    pop.on_window_event(move |event| match event {
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            hide_if_open(&handle);
        }
        WindowEvent::Focused(true) => {
            KEYBOARD_FOCUSED.store(true, Ordering::SeqCst);
        }
        WindowEvent::Focused(false) => {
            KEYBOARD_FOCUSED.store(false, Ordering::SeqCst);
            let main_focused = handle
                .get_window("main")
                .and_then(|w| w.is_focused().ok())
                .unwrap_or(false);
            if keyboard_id().is_some() || !main_focused {
                hide_if_open(&handle);
            }
        }
        WindowEvent::Destroyed => {
            POPOVER_READY.store(false, Ordering::SeqCst);
            POPOVER_VISIBLE.store(false, Ordering::SeqCst);
            POPOVER_WANTED.store(false, Ordering::SeqCst);
            *crate::lock(&LAST_BACKDROP) = None;
        }
        _ => {}
    });
    Ok(pop)
}

pub(crate) fn hide_if_open(app: &AppHandle) {
    hide_popover(app, false);
}

fn hide_popover(app: &AppHandle, restore_focus: bool) {
    POPOVER_GEN.fetch_add(1, Ordering::SeqCst);
    let was_wanted = POPOVER_WANTED.swap(false, Ordering::SeqCst);
    POPOVER_VISIBLE.store(false, Ordering::SeqCst);
    KEYBOARD_FOCUSED.store(false, Ordering::SeqCst);
    KEYBOARD_FOCUS_PENDING_SINCE.store(0, Ordering::SeqCst);
    let id = keyboard_id();
    let seq = open_seq();
    *crate::lock(&LATEST_STATE) = None;
    if let Some(pop) = app.get_webview_window(LABEL) {
        hide_native(&pop);
    }
    if restore_focus && id.is_some() {
        if let Some(main) = app.get_window("main") {
            let _ = main.set_focus();
        }
        if let Some(webview) = app.get_webview("main") {
            let _ = webview.set_focus();
        }
    }
    if was_wanted {
        let _ = app.emit_to(
            EventTarget::webview("main"),
            HIDDEN_EVENT,
            serde_json::json!({ "keyboardId": id, "openSeq": seq, "restoreFocus": restore_focus }),
        );
    }
}

pub(crate) fn hide_if_unfocused(app: &AppHandle) {
    // 主窗先失焦、浮窗后获焦。键盘打开且已获焦（或仍在获焦宽限期内）时由浮窗自己的失焦事件负责关闭。
    if POPOVER_VISIBLE.load(Ordering::SeqCst) && keyboard_focus_grace_active() {
        return;
    }
    let pop_focused = app
        .get_webview_window(LABEL)
        .and_then(|w| w.is_focused().ok())
        .unwrap_or(false);
    if !pop_focused {
        hide_if_open(app);
    }
}

// 只在首次显示或由悬停转为键盘操作时激活。刷新与重测高度不能重新抢焦点。
fn present(app: &AppHandle, pop: &WebviewWindow, activate: bool) {
    let first_show = !POPOVER_VISIBLE.swap(true, Ordering::SeqCst);
    if first_show {
        show_no_activate(pop);
        ensure_cursor_watchdog(app.clone());
    }
    if (first_show || activate) && keyboard_id().is_some() {
        KEYBOARD_FOCUSED.store(false, Ordering::SeqCst);
        KEYBOARD_FOCUS_PENDING_SINCE.store(now_ms(), Ordering::SeqCst);
        let _ = pop.set_focus();
        if let Some(webview) = app.get_webview(LABEL) {
            let _ = webview.set_focus();
        }
        if pop.is_focused().unwrap_or(false) {
            KEYBOARD_FOCUSED.store(true, Ordering::SeqCst);
        }
    }
}

#[tauri::command]
pub async fn show_session_quota_popover(
    app: AppHandle,
    request: ShowPopoverRequest,
) -> Result<(), String> {
    let gen = if request.update_only {
        POPOVER_GEN.load(Ordering::SeqCst)
    } else {
        POPOVER_GEN.fetch_add(1, Ordering::SeqCst) + 1
    };
    let backdrop = backdrop_for_theme(request.theme.as_deref());
    let provider_id = state_provider_id(&request.state);
    let width = clamp_width(request.width.unwrap_or(DEFAULT_WIDTH));
    let height = request
        .height
        .map(clamp_height)
        .or_else(|| cached_provider_height(provider_id.as_deref()))
        .unwrap_or_else(|| *crate::lock(&LAST_HEIGHT));
    let state = request.state;
    let anchor = request.anchor;
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        session_surface::on_ui(&app, move || {
            if POPOVER_GEN.load(Ordering::SeqCst) != gen {
                return Ok(());
            }
            // 与隐藏在同一 UI 线程提交。刷新只能更新仍打开的同一轮浮窗。
            if request.update_only
                && (!POPOVER_WANTED.load(Ordering::SeqCst)
                    || keyboard_id().as_deref() != state["keyboardId"].as_str()
                    || *crate::lock(&LAST_PROVIDER_ID) != provider_id)
            {
                return Ok(());
            }
            let pop = ensure_window(&handle, backdrop)?;
            *crate::lock(&LATEST_STATE) = Some(state.clone());
            *crate::lock(&LAST_PROVIDER_ID) = provider_id;
            *crate::lock(&LAST_ANCHOR) = Some(anchor);
            *crate::lock(&LAST_STRIP_RECT) = request.strip_rect;
            *crate::lock(&LAST_WIDTH) = width;
            *crate::lock(&LAST_HEIGHT) = height;
            POPOVER_WANTED.store(true, Ordering::SeqCst);
            sync_backdrop(&pop, backdrop);
            apply_position(&handle, &pop, anchor, width, height);
            let _ = handle.emit_to(EventTarget::webview(LABEL), UPDATE_EVENT, state);
            if POPOVER_GEN.load(Ordering::SeqCst) != gen {
                return Ok(());
            }
            if POPOVER_VISIBLE.load(Ordering::SeqCst) {
                present(&handle, &pop, !request.update_only);
            } else if POPOVER_READY.load(Ordering::SeqCst) {
                let fallback_app = handle.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                    if POPOVER_GEN.load(Ordering::SeqCst) != gen
                        || !POPOVER_WANTED.load(Ordering::SeqCst)
                        || POPOVER_VISIBLE.load(Ordering::SeqCst)
                    {
                        return;
                    }
                    let ui_app = fallback_app.clone();
                    let _ = fallback_app.run_on_main_thread(move || {
                        if POPOVER_GEN.load(Ordering::SeqCst) != gen
                            || !POPOVER_WANTED.load(Ordering::SeqCst)
                            || POPOVER_VISIBLE.load(Ordering::SeqCst)
                        {
                            return;
                        }
                        if let Some(pop) = ui_app.get_webview_window(LABEL) {
                            present(&ui_app, &pop, false);
                        }
                    });
                });
            }
            Ok(())
        })
    })
    .await
    .map_err(|e| format!("后台任务异常结束：{e}"))?
}

#[tauri::command]
pub async fn hide_session_quota_popover(
    app: AppHandle,
    restore_focus: Option<bool>,
) -> Result<(), String> {
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        session_surface::on_ui(&app, move || {
            hide_popover(&handle, restore_focus.unwrap_or(false));
            Ok(())
        })
    })
    .await
    .map_err(|e| format!("后台任务异常结束：{e}"))?
}

#[tauri::command]
pub async fn resize_session_quota_popover(
    app: AppHandle,
    height: f64,
    provider_id: Option<String>,
) -> Result<(), String> {
    let gen = POPOVER_GEN.load(Ordering::SeqCst);
    POPOVER_READY.store(true, Ordering::SeqCst);
    if !POPOVER_WANTED.load(Ordering::SeqCst) || POPOVER_GEN.load(Ordering::SeqCst) != gen {
        return Ok(());
    }
    let clamped = clamp_height(height);
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        session_surface::on_ui(&app, move || {
            let current_provider = crate::lock(&LAST_PROVIDER_ID).clone();
            if !should_apply_resize(
                POPOVER_WANTED.load(Ordering::SeqCst),
                POPOVER_GEN.load(Ordering::SeqCst) == gen,
                provider_id.as_deref(),
                current_provider.as_deref(),
            ) {
                return Ok(());
            }
            let anchor = *crate::lock(&LAST_ANCHOR);
            let width = *crate::lock(&LAST_WIDTH);
            *crate::lock(&LAST_HEIGHT) = clamped;
            remember_provider_height(current_provider.as_deref(), clamped);
            let Some(pop) = handle.get_webview_window(LABEL) else {
                return Ok(());
            };
            if let Some(anchor) = anchor {
                apply_position(&handle, &pop, anchor, width, clamped);
            } else {
                let _ = pop.set_size(LogicalSize::new(width, clamped));
            }
            present(&handle, &pop, false);
            Ok(())
        })
    })
    .await
    .map_err(|e| format!("后台任务异常结束：{e}"))?
}

#[tauri::command]
pub fn get_session_quota_popover_state() -> Option<serde_json::Value> {
    crate::lock(&LATEST_STATE).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area() -> WorkAreaRect {
        WorkAreaRect {
            left: 0.0,
            top: 0.0,
            right: 1280.0,
            bottom: 720.0,
        }
    }

    #[test]
    fn stale_resize_for_previous_provider_is_rejected() {
        assert!(!should_apply_resize(true, true, Some("a"), Some("b")));
        assert!(!should_apply_resize(false, true, Some("a"), Some("a")));
        assert!(!should_apply_resize(true, false, Some("a"), Some("a")));
        assert!(should_apply_resize(true, true, Some("a"), Some("a")));
        assert!(should_apply_resize(true, true, None, Some("a")));
    }

    #[test]
    fn places_below_anchor_aligned_left() {
        let anchor = PopoverAnchor {
            x: 240.0,
            y: 8.0,
            width: 68.0,
            height: 26.0,
        };
        let (x, y, w, h) =
            compute_popover_position_physical(100.0, 40.0, 1.0, anchor, 328.0, 200.0, area());
        assert_eq!((x, y, w, h), (340, 80, 328, 200));
    }

    #[test]
    fn clamps_right_edge_inside_work_area() {
        let anchor = PopoverAnchor {
            x: 1100.0,
            y: 10.0,
            width: 68.0,
            height: 26.0,
        };
        let (x, y, _, _) =
            compute_popover_position_physical(0.0, 0.0, 1.0, anchor, 328.0, 200.0, area());
        assert_eq!(x, (1280.0 - 328.0 - WORK_AREA_MARGIN) as i32);
        assert_eq!(y, 42);
    }

    #[test]
    fn flips_above_anchor_when_bottom_overflows() {
        let anchor = PopoverAnchor {
            x: 200.0,
            y: 620.0,
            width: 68.0,
            height: 26.0,
        };
        let (x, y, _, _) =
            compute_popover_position_physical(0.0, 0.0, 1.0, anchor, 328.0, 200.0, area());
        assert_eq!(x, 200);
        assert_eq!(y, (620.0 - ANCHOR_GAP - 200.0) as i32);
    }

    #[test]
    fn respects_mixed_dpi_secondary_monitor_offset() {
        let work = WorkAreaRect {
            left: 2880.0,
            top: 0.0,
            right: 5280.0,
            bottom: 1350.0,
        };
        let anchor = PopoverAnchor {
            x: 200.0,
            y: 12.0,
            width: 60.0,
            height: 24.0,
        };
        let (x, y, w, h) =
            compute_popover_position_physical(3000.0, 80.0, 1.25, anchor, 328.0, 200.0, work);
        assert_eq!((x, y, w, h), (3250, 133, 410, 250));
    }

    #[test]
    fn clamps_invalid_and_extreme_heights() {
        assert_eq!(clamp_height(f64::NAN), DEFAULT_HEIGHT);
        assert_eq!(clamp_height(10.0), MIN_HEIGHT);
        assert_eq!(clamp_height(999.0), MAX_HEIGHT);
        assert_eq!(clamp_height(240.0), 240.0);
    }

    #[test]
    fn cursor_hover_zone_bridges_strip_and_popover_with_dpi_padding() {
        let strip = WorkAreaRect {
            left: 200.0,
            top: 100.0,
            right: 600.0,
            bottom: 140.0,
        };
        let pop = WorkAreaRect {
            left: 260.0,
            top: 146.0,
            right: 588.0,
            bottom: 420.0,
        };
        // Inside strip.
        assert!(cursor_in_hover_zone(
            300.0,
            120.0,
            Some(strip),
            Some(pop),
            1.0
        ));
        // Inside 6px gap bridge.
        assert!(cursor_in_hover_zone(
            300.0,
            143.0,
            Some(strip),
            Some(pop),
            1.0
        ));
        // Inside popover.
        assert!(cursor_in_hover_zone(
            400.0,
            300.0,
            Some(strip),
            Some(pop),
            1.0
        ));
        // Clearly outside both.
        assert!(!cursor_in_hover_zone(
            800.0,
            300.0,
            Some(strip),
            Some(pop),
            1.0
        ));
        assert!(!cursor_in_hover_zone(
            300.0,
            500.0,
            Some(strip),
            Some(pop),
            1.0
        ));
    }

    #[test]
    fn backdrop_matches_requested_theme() {
        assert_eq!(backdrop_for_theme(Some("light")), POPOVER_BACKDROP_LIGHT);
        assert_eq!(backdrop_for_theme(Some("dark")), POPOVER_BACKDROP_DARK);
    }

    #[test]
    fn opacity_to_alpha_byte_clamps_and_rounds() {
        assert_eq!(opacity_to_alpha_byte(0.86), 219);
        assert_eq!(opacity_to_alpha_byte(0.0), 0);
        assert_eq!(opacity_to_alpha_byte(1.0), 255);
        assert_eq!(opacity_to_alpha_byte(1.5), 255);
        assert_eq!(opacity_to_alpha_byte(-0.2), 0);
        assert_eq!(opacity_to_alpha_byte(f64::NAN), 255);
    }

    #[test]
    fn keyboard_focus_holds_only_while_focused_or_within_grace() {
        assert!(!keyboard_focus_holds(false, true, 1000, 1000));
        assert!(keyboard_focus_holds(true, false, 1000, 1500));
        assert!(!keyboard_focus_holds(
            true,
            false,
            1000,
            1000 + KEYBOARD_FOCUS_GRACE_MS
        ));
        assert!(keyboard_focus_holds(
            true,
            true,
            1000,
            1000 + KEYBOARD_FOCUS_GRACE_MS + 5000
        ));
    }
}
