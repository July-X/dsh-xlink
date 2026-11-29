//! 外观作用域：工作台页面按 WebView 更新，原生装饰只更新其独立宿主。
//!
//! 这些规则各对应一次真机故障或用户定案：
//!
//! 1. **只设当前 NSWindow**（2026-10-09）：tao 的 `set_theme` / 声明式主题会落到
//!    整个 `NSApplication`，一扇窗的固定配色会把别的窗口的系统配色查询一起带走。
//!    所以原生设置在 [`apply_native`] 里逐窗口做。
//! 2. **建窗时不替工作台钉主题**（2026-10-18）：工作台（[`WORKBENCH_LABEL`]）加载
//!    的是内核 Web UI，`system` 一档由内核在页内用
//!    `matchMedia('(prefers-color-scheme: dark)')` 解析。建窗钉死会让那个查询恒为
//!    同一档（实测：系统浅色 + 偏好 system，工作台仍渲染深色）。
//! 3. **管理面板主题优先且即时**（2026-11-29 用户定案，改写 2026-11-02 的
//!    「内核固定档优先」）：主壳把默认实例 `cordis.patch.yml` 的 `ui-theme` 偏好
//!    **钉回 `system`（只写一次）**；之后页面由 `workbench-appearance.js` 的壳偏好
//!    分支即时驱动，不再每次切档都等内核配置热加载（那是 1–2 秒延迟的来源）。
//! 4. **工作台开着时，Windows 上壳自有窗口不下发窗口主题**（2026-11-02 用户报
//!    「内核界面和 titlebar 切换速度不一致」）：下发原生主题也会写进**共享的
//!    WebView2 profile**，把工作台页面的 `prefers-color-scheme` 提前改掉，而工作台
//!    标题栏还在等镜像脚本——两半一前一后。即使工作台已逐页面模拟配色，首帧和
//!    模拟尚未生效的窗口仍可能被 profile 带着走，保留这个保护。工作台没开时照常
//!    下发，让 profile 提前对齐。见 [`applies_native_theme`]。
use std::sync::Mutex;

use tauri::{AppHandle, Manager, Theme, Window};

use crate::shell::window::{CHROME_BACKDROP, CHROME_BACKDROP_LIGHT};

/// 工作台文档的稳定 WebView label；独立宿主也用它选择主题策略。
pub const WORKBENCH_LABEL: &str = "harness";
pub const MCODE_WORKBENCH_LABEL: &str = "mcode-workbench";

/// 内核 `window.open` 弹窗的 label 前缀（账号登录的授权页、终端链接等）。
///
/// 它们加载的是 `about:blank` 随后导航去的**别人的页面**（或内核自己的回调页），
/// 与工作台同理：外观由页面 / 系统决定，壳不替它钉。
pub const POPUP_LABEL_PREFIX: &str = "workbench-popup";

/// 这扇窗的外观是不是由**壳**决定。
///
/// 壳自有窗口（面板与三扇副窗）是：主题真值在壳的 localStorage 里，Rust 建窗时
/// 读不到，于是建窗先钉深色避免首帧闪白，页面挂载后 `applyTheme()` 再按持久化
/// 偏好纠正本窗（见 `ui/src/shell/bridge.js` 的 `setWindowTheme`）。
///
/// 下面两类**不是**：
/// - 工作台（[`WORKBENCH_LABEL`]）：主题真值在内核的 `ui-theme` 设置里；
/// - 内核 `window.open` 弹窗（[`POPUP_LABEL_PREFIX`]）：页面是授权站点 / 内核回调页。
///
/// 给它们钉任何配色都会让页内的 `prefers-color-scheme` 恒为那一档，
/// 「跟随系统」从此失效。
pub fn owns_appearance(label: &str) -> bool {
    label != WORKBENCH_LABEL
        && label != MCODE_WORKBENCH_LABEL
        && !label.starts_with(POPUP_LABEL_PREFIX)
}

/// 建窗兜底主题。`label` 是这扇窗自己的 label——[`owns_appearance`] 按它判断，
/// 所以新增建窗链时必须把窗口 label 传进来，别让壳替内核的页面做决定。
///
/// Windows 的窗口主题 API 有窗口作用域；macOS 建窗阶段不能强制应用主题（那会落到
/// `NSApplication` 上），所以 macOS 返回 `None`，由页加载时的 [`initialize`] 按窗口
/// 补一次深色。
///
/// **工作台与内核弹窗在两个平台都返回 `None`**：它们不是「先深后纠正」，而是
/// 从头到尾由页面 / 内核决定。Windows 上这一条尤其要紧——`window.theme()` 会经
/// `tauri-runtime-wry` 变成 WebView2 的 `SetPreferredColorScheme`
/// （wry 0.57 `src/webview2/mod.rs` 的 `set_theme`），钉住它等于钉住
/// `prefers-color-scheme`。
pub fn initial_theme(label: &str) -> Option<Theme> {
    if !owns_appearance(label) {
        return None;
    }
    if cfg!(target_os = "macos") {
        None
    } else {
        Some(Theme::Dark)
    }
}

/// 页加载时给**壳自有窗口**一个深色起步；页面挂载后按持久化偏好纠正本窗。
///
/// 工作台与内核弹窗直接跳过，理由见 [`owns_appearance`]：这条钩子是 app 级的
/// （`lib.rs` 的 `.on_page_load` 对每个 webview 都跑），不按窗口分流的话它会把
/// 它们也钉成深色。
pub fn initialize(window: Window) {
    if !owns_appearance(window.label()) {
        return;
    }
    #[cfg(target_os = "macos")]
    {
        let target = window.clone();
        if let Err(error) = window.run_on_main_thread(move || {
            if let Err(error) = apply_native(&target, Some(Theme::Dark)) {
                eprintln!("dsh-xlink: 初始化窗口外观失败：{error}");
            }
        }) {
            eprintln!("dsh-xlink: 无法调度窗口外观初始化：{error}");
        }
    }
    // 非 macOS 在页加载后没有外观动作：标题栏主题在建窗期就定了（见
    // [`initial_theme`]，走 Tauri 的窗口主题实现）。**这个显式分支不能删**——
    // 砍掉它之后函数体在非 macOS 编译时只剩上面那条 `return`，clippy 的
    // `needless_return` 会建议把它删掉，而照删会让 macOS 失去对工作台 / 内核
    // 弹窗的豁免（那两扇窗的外观归页面自己决定）。
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
    }
}

/// 主壳当前**偏好**的镜像：外层 `None` = 还没上报过，`Some(None)` = 跟随系统。
///
/// 工作台脚本在拿到第一次上报前不动本窗外观——冷启动时把「还没答案」当成
/// 「system」会让内核的固定档在页面加载后被壳推翻。
static SHELL_THEME: Mutex<Option<Option<Theme>>> = Mutex::new(None);

/// 壳偏好变化时推给工作台的 DOM 事件名。
///
/// 不用 Tauri event 的 `emit`：工作台是 remote origin，页面侧 `listen` 属于 core
/// 插件命令，需要额外的 `core:event:allow-listen` 授权——漏了不会编译失败，症状
/// 是标题栏永远等下一拍轮询。`eval` 是本仓既有的「壳 → 工作台」通道（窗口标题、
/// 全屏状态都走它），不经过 ACL。
pub const SHELL_THEME_EVENT: &str = "dsh-shell-theme";

/// 工作台脚本读到的壳偏好。`reported = false` 表示主壳还没上报，保持现状。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct ShellThemeView {
    pub reported: bool,
    pub theme: Option<Theme>,
    /// 仅用于检测系统变化，不是偏好，也不写回偏好。
    #[serde(rename = "systemTheme")]
    pub system_theme: Option<Theme>,
}

fn store_shell_theme(theme: Option<Theme>) -> bool {
    let mut slot = SHELL_THEME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if *slot == Some(theme) {
        return false;
    }
    *slot = Some(theme);
    true
}

fn shell_theme_view() -> ShellThemeView {
    let slot = SHELL_THEME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    ShellThemeView {
        reported: slot.is_some(),
        theme: slot.flatten(),
        system_theme: None,
    }
}

/// 主壳在启动与每次切换后上报自己的偏好（`system` 传 `null`）。
///
/// `system` 档在系统明暗切换时值不变，但仍要推一次：工作台的原生外观由壳下发，
/// 只靠 1s 轮询会让面板先变、内嵌工作台后变（2026-11-29 用户报切换不同步）。
#[tauri::command]
pub async fn report_shell_theme(app: AppHandle, theme: Option<Theme>) {
    let changed = store_shell_theme(theme);
    if !changed && theme.is_some() {
        return;
    }
    push_shell_theme(&app, theme);
    // 写盘放 blocking：这是面板切档的必经路径，主线程上读文件会直接变成切换卡顿。
    // 每次上报都检查（应用启动、切档）：内核必须**在启动前**就看到 system，否则
    // 页面按固定档渲染，壳下发的原生外观对它是无效的（2026-11-29 实机复现）。
    let _ = tauri::async_runtime::spawn_blocking(ensure_workbench_theme_follows_shell).await;
}

/// 把工作台的 `ui-theme` 偏好钉回 `system`（面板优先）。
///
/// 只写一次：内核偏好变成 `system` 后，页面由 `workbench-appearance.js` 下发的
/// 原生外观即时驱动，后续面板切档不再等内核配置热加载（那是 1–2 秒延迟的来源）。
/// 写失败不挡主题切换——工作台退回旧行为（固定档听内核），下一次上报再试。
pub(crate) fn ensure_workbench_theme_follows_shell() {
    let (family, id) = crate::shell::instance::resolve_default();
    let path = crate::shell::paths::instance_profile_dir(
        family,
        id,
        crate::plugins::center::DEFAULT_PROFILE,
    )
    .join("cordis.patch.yml");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let Some(next) = override_theme_preference(&text, "system") else {
        return;
    };
    // 内核把这份 profile 文件保持打开（配置监听读同一个 inode）；原子写换 inode
    // 之后内核看不到新内容，必须原地截断重写。
    if let Err(error) = std::fs::write(&path, next.as_bytes()) {
        // 原地写失败的窗口里文件可能已被截断：尽力把原文写回去，别把内核配置
        // 留在半截状态（下一次热加载会读它）。
        let restored = std::fs::write(&path, text.as_bytes()).is_ok();
        crate::shell::shell_events::record(
            "workbench-theme",
            &format!(
                "同步工作台主题偏好失败：{error}（配置 {}）{}",
                path.display(),
                if restored {
                    ""
                } else {
                    "；原文也未能恢复，请检查磁盘权限"
                }
            ),
        );
    }
}

/// 只改 `- id: ui-theme` 行下的 `preference:`，其余字节原样保留。
fn override_theme_preference(text: &str, preference: &str) -> Option<String> {
    let mut lines: Vec<String> = text.split('\n').map(ToOwned::to_owned).collect();
    let start = lines
        .iter()
        .position(|line| line.trim_end() == "- id: ui-theme")?;
    let end = (start + 1..lines.len())
        .find(|&index| lines[index].starts_with("- "))
        .unwrap_or(lines.len());
    let target = format!("preference: {preference}");
    for line in &mut lines[start + 1..end] {
        let trimmed = line.trim_start();
        if !trimmed.starts_with("preference:") {
            continue;
        }
        if trimmed == target.as_str() {
            return None;
        }
        let indent = line.len() - trimmed.len();
        *line = format!("{}{}", " ".repeat(indent), target);
        return Some(lines.join("\n"));
    }
    None
}

/// 把壳偏好推进工作台页面；窗口没开 / 还在加载态页时 `eval` 可能落空，脚本的
/// 轮询（`get_shell_theme`）会补上。
fn push_shell_theme(app: &AppHandle, theme: Option<Theme>) {
    let payload = serde_json::to_string(&theme).unwrap_or_else(|_| "null".to_string());
    let script = format!(
        "window.dispatchEvent(new CustomEvent('{SHELL_THEME_EVENT}', {{ detail: {payload} }}));"
    );
    for label in [WORKBENCH_LABEL, MCODE_WORKBENCH_LABEL] {
        if let Some(window) = app.get_webview(label) {
            let _ = window.eval(&script);
        }
    }
}

/// 工作台脚本读壳偏好：冷启动读一次，之后靠推送 + 轮询。
#[tauri::command]
pub async fn get_shell_theme(webview: tauri::Webview) -> Result<ShellThemeView, String> {
    let mut view = shell_theme_view();
    if view.reported && view.theme.is_none() {
        view.system_theme = Some(read_system_theme(&webview.window()).await?);
    }
    Ok(view)
}

/// 这扇窗的窗口级主题是否值得下发。
///
/// Windows 的壳自有窗口（主壳 + 日志 / 用量 / 套餐）使用原生标题栏，但修改
/// 窗口主题也会经 tao 的 `ThemeChanged` → wry 的 `WebView::set_theme` 写进
/// **共享的 WebView2 profile**（所有窗口共用默认 profile）。
///
/// **工作台开着时必须跳过**：那次下发会把内核页面的 `prefers-color-scheme` 提前
/// 改掉，而工作台标题栏要等外观镜像脚本那一步才变——两半一前一后（2026-11-02
/// 用户报「切换速度不一致」）。工作台没开时照常下发：让共享 profile 提前对齐
/// 壳主题，下次开工作台不必先渲染一帧 OS 配色再翻。
///
/// 工作台走到这个守卫之前已经单独处理；其他非壳窗口保持原来的路径。
fn applies_native_theme(label: &str, workbench_open: bool) -> bool {
    !(cfg!(target_os = "windows") && workbench_open && owns_appearance(label))
}

/// 工作台页面的窗口 / WebView 底色：浅色页取白，其余取既有深色首帧底。
///
/// 页面给滚动条留了 `scrollbar-gutter: stable`，但槽里不画底色——露出来的就是
/// 这层。macOS 开「始终显示滚动条」时那条槽一直占位，浅色页配深底就是右侧一条
/// 黑边（2026-11-09 用户截图）。外观已经按页面主题同步过了，底色跟着换即可。
fn workbench_backdrop(theme: Theme) -> tauri::webview::Color {
    if theme == Theme::Light {
        CHROME_BACKDROP_LIGHT
    } else {
        CHROME_BACKDROP
    }
}

#[tauri::command]
pub async fn set_window_appearance(
    webview: tauri::Webview,
    theme: Option<Theme>,
) -> Result<(), String> {
    let window = webview.window();
    if matches!(webview.label(), WORKBENCH_LABEL | MCODE_WORKBENCH_LABEL) {
        let resolved = match theme {
            Some(theme) => theme,
            None => read_system_theme(&window).await?,
        };
        apply_workbench_view(&webview, resolved).await?;
        webview
            .set_background_color(Some(workbench_backdrop(resolved)))
            .map_err(|error| format!("设置工作台底色失败：{error}"))?;
        // 主题信号与底色只作用于调用者；绝不改内嵌宿主的装饰。
        let host = webview.window();
        if host.label() != "main" {
            #[cfg(target_os = "macos")]
            run_on_main(&host, move |window| apply_native(&window, theme)).await?;
            #[cfg(target_os = "windows")]
            run_on_main(&host, move |window| {
                apply_workbench_caption(&window, resolved)
            })
            .await?;
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            host.set_theme(theme).map_err(|e| e.to_string())?;
        }
        return Ok(());
    }
    // 面板切档时直接把配色下发给所有会话视图：隐藏 / 被节流的工作台与官网页签
    // 不保证及时执行页面脚本，只靠 DOM 事件会慢一拍甚至卡在旧颜色。**这一步不能
    // 放在下面的原生主题守卫之后**——Windows 上工作台开着时守卫会提前返回，
    // 会话视图就再也收不到配色了。
    if webview.label() == "main" {
        let resolved = match theme {
            Some(theme) => theme,
            None => read_system_theme(&window).await?,
        };
        crate::harness::session_surface::sync_surfaces(window.app_handle(), resolved);
    }
    let workbench_open = [WORKBENCH_LABEL, MCODE_WORKBENCH_LABEL]
        .into_iter()
        .any(|label| window.app_handle().get_webview(label).is_some());
    if !applies_native_theme(webview.label(), workbench_open) {
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    run_on_main(&window, move |window| apply_native(&window, theme)).await?;
    #[cfg(not(target_os = "macos"))]
    window.set_theme(theme).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
async fn run_on_main<T: Send + 'static>(
    window: &Window,
    f: impl FnOnce(Window) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let target = window.clone();
    window
        .run_on_main_thread(move || {
            let _ = tx.send(f(target));
        })
        .map_err(|e| e.to_string())?;
    rx.await.map_err(|e| format!("窗口外观响应中断：{e}"))?
}

async fn read_system_theme(window: &Window) -> Result<Theme, String> {
    #[cfg(target_os = "macos")]
    return run_on_main(window, |_| {
        macos_system_theme().ok_or_else(|| "无法读取系统外观".to_string())
    })
    .await;
    #[cfg(target_os = "windows")]
    {
        let _ = window;
        Ok(windows_system_theme())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    window.theme().map_err(|e| e.to_string())
}

/// 面板当前偏好：外层 `None` = 还没上报，`Some(None)` = 跟随系统。
pub(crate) fn shell_theme_preference() -> Option<Option<Theme>> {
    *SHELL_THEME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 当前系统明暗，**不经过异步命令**：显示 / 页面加载完成这些主线程回调里要
/// 立刻补一次外观，不能再排一次 IPC。macOS 必须在主线程调用。
pub(crate) fn system_theme_now(app: &AppHandle) -> Option<Theme> {
    #[cfg(target_os = "macos")]
    {
        let _ = app;
        macos_system_theme()
    }
    #[cfg(target_os = "windows")]
    {
        let _ = app;
        Some(windows_system_theme())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    app.get_window("main")?.theme().ok()
}

#[cfg(target_os = "macos")]
fn macos_system_theme() -> Option<Theme> {
    use objc2::{class, msg_send, runtime::AnyObject, MainThreadMarker};
    // AppKit 的外观只能主线程读；不在主线程时宁可不改，下一拍再补。
    let _main = MainThreadMarker::new()?;
    // SAFETY: 在主线程读取未被强制覆盖的 NSApplication 外观。
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let appearance: *mut AnyObject = msg_send![app, effectiveAppearance];
        let name: *mut AnyObject = msg_send![appearance, name];
        // 外观名有多个深色变体（DarkAqua、AccessibilityHighContrastDarkAqua、
        // VibrantDark），只认 `DarkAqua` 后缀会把后两者误判成浅色。
        let dark: objc2::runtime::Bool = msg_send![name, containsString: cocoa_string(c"Dark")];
        Some(if dark.as_bool() {
            Theme::Dark
        } else {
            Theme::Light
        })
    }
}

#[cfg(target_os = "windows")]
fn windows_system_theme() -> Theme {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    let key: Vec<u16> = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"
        .encode_utf16()
        .chain([0])
        .collect();
    let name: Vec<u16> = "AppsUseLightTheme".encode_utf16().chain([0]).collect();
    let mut light = 1u32;
    let mut size = std::mem::size_of_val(&light) as u32;
    // SAFETY: 两个 UTF-16 字符串均以 NUL 结尾；输出缓冲区为一个 DWORD。
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut light as *mut u32).cast(),
            &mut size,
        )
    };
    if status == 0 && light == 0 {
        Theme::Dark
    } else {
        Theme::Light
    }
}

#[cfg(target_os = "macos")]
unsafe fn cocoa_string(value: &std::ffi::CStr) -> *mut objc2::runtime::AnyObject {
    use objc2::{class, msg_send};
    unsafe { msg_send![class!(NSString), stringWithUTF8String: value.as_ptr()] }
}

#[cfg(target_os = "macos")]
unsafe fn named_appearance(theme: Theme) -> *mut objc2::runtime::AnyObject {
    use objc2::{class, msg_send};
    let name = if theme == Theme::Dark {
        c"NSAppearanceNameDarkAqua"
    } else {
        c"NSAppearanceNameAqua"
    };
    unsafe { msg_send![class!(NSAppearance), appearanceNamed: cocoa_string(name)] }
}

#[cfg(target_os = "macos")]
async fn apply_workbench_view(webview: &tauri::Webview, resolved: Theme) -> Result<(), String> {
    use objc2::{msg_send, runtime::AnyObject};
    let (tx, rx) = tokio::sync::oneshot::channel();
    webview
        .with_webview(move |platform| {
            // SAFETY: with_webview 在 UI 线程提供活的 WKWebView；只覆盖此 NSView。
            unsafe {
                let target = &*platform.inner().cast::<AnyObject>();
                let _: () = msg_send![target, setAppearance: named_appearance(resolved)];
            }
            let _ = tx.send(());
        })
        .map_err(|e| e.to_string())?;
    rx.await
        .map_err(|e| format!("工作台 WebKit 外观响应中断：{e}"))
}

#[cfg(target_os = "windows")]
async fn apply_workbench_view(webview: &tauri::Webview, resolved: Theme) -> Result<(), String> {
    use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
    use windows_core::HSTRING;

    let color = if resolved == Theme::Dark {
        "dark"
    } else {
        "light"
    };
    let params =
        serde_json::json!({ "features": [{ "name": "prefers-color-scheme", "value": color }] });
    let (tx, mut rx) = tauri::async_runtime::channel(1);
    webview
        .with_webview(move |platform| {
            let reply = tx.clone();
            let handler =
                CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, _| {
                    let _ = reply.try_send(result.map_err(|error| error.to_string()));
                    Ok(())
                }));
            // SAFETY: UI 线程持有该 WebView2 的 COM 控制器；CDP 仅作用于这一页面，
            // 不修改同进程其他 WebView 共用的 PreferredColorScheme。
            let sent = unsafe {
                platform.controller().CoreWebView2().and_then(|core| {
                    core.CallDevToolsProtocolMethod(
                        &HSTRING::from("Emulation.setEmulatedMedia"),
                        &HSTRING::from(params.to_string()),
                        &handler,
                    )
                })
            };
            if let Err(error) = sent {
                let _ = tx.try_send(Err(error.to_string()));
            }
        })
        .map_err(|e| e.to_string())?;
    // 1 秒足够 CDP 往返；隐藏视图偶发不回调时不能把调用方卡 3 秒——那会让
    // 工作台的外观同步队列整轮停住，显示时再补一次即可。
    tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
        .await
        .map_err(|_| "同步工作台 WebView2 外观超时".to_string())?
        .ok_or_else(|| "工作台 WebView2 外观响应中断".to_string())?
}

#[cfg(target_os = "windows")]
fn apply_workbench_caption(window: &Window, resolved: Theme) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::SetWindowSubclass;
    let hwnd = window.hwnd().map_err(|e| e.to_string())?.0 as windows_sys::Win32::Foundation::HWND;
    let dark = resolved == Theme::Dark;
    set_workbench_caption(hwnd, dark)?;
    // SAFETY: 同一窗口线程；回调只保存一个布尔值，销毁窗口时注销。重复注册更新该值。
    if unsafe { SetWindowSubclass(hwnd, Some(workbench_caption_proc), 0, usize::from(dark)) } == 0 {
        return Err("无法监听独立工作台标题栏的系统主题变化".into());
    }
    Ok(())
}

#[cfg(target_os = "windows")]
unsafe extern "system" fn workbench_caption_proc(
    hwnd: windows_sys::Win32::Foundation::HWND,
    msg: u32,
    wparam: usize,
    lparam: isize,
    id: usize,
    dark: usize,
) -> isize {
    use windows_sys::Win32::UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass},
        WindowsAndMessaging::{WM_NCDESTROY, WM_SETTINGCHANGE},
    };
    // SAFETY: comctl32 在其窗口线程调用；销毁时先注销，再交给原窗口过程。
    unsafe {
        if msg == WM_NCDESTROY {
            RemoveWindowSubclass(hwnd, Some(workbench_caption_proc), id);
        }
        let result = DefSubclassProc(hwnd, msg, wparam, lparam);
        if msg == WM_SETTINGCHANGE {
            // tao 可能按系统主题重置 DWM，即使没有发出 ThemeChanged。
            if let Err(error) = set_workbench_caption(hwnd, dark != 0) {
                crate::shell::shell_events::record("harness-window", &error);
            }
        }
        result
    }
}

#[cfg(target_os = "windows")]
fn set_workbench_caption(
    hwnd: windows_sys::Win32::Foundation::HWND,
    dark: bool,
) -> Result<(), String> {
    use windows_sys::Win32::{
        Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE},
        UI::{
            Input::KeyboardAndMouse::GetActiveWindow,
            WindowsAndMessaging::{DefWindowProcW, WM_NCACTIVATE},
        },
    };
    let dark = i32::from(dark);
    // SAFETY: 在窗口线程使用活 HWND，DWM 读取一个 BOOL。不要走 Tauri set_theme：
    // 它会让 tao 广播 ThemeChanged 并触发 Wry 改写 WebView2 profile。
    let set = |attribute| unsafe {
        DwmSetWindowAttribute(
            hwnd,
            attribute,
            (&dark as *const i32).cast(),
            std::mem::size_of_val(&dark) as u32,
        )
    };
    if set(DWMWA_USE_IMMERSIVE_DARK_MODE as u32) < 0 {
        let status = set(19); // 较早的 Windows 10 版本使用旧编号。
        if status < 0 {
            return Err(format!("设置独立工作台标题栏失败（HRESULT {status:#x}）"));
        }
    }
    // SAFETY: 按 tao 同样的方式重绘标题栏，不改变实际焦点。
    unsafe {
        let active = GetActiveWindow() == hwnd;
        DefWindowProcW(hwnd, WM_NCACTIVATE, usize::from(!active), 0);
        DefWindowProcW(hwnd, WM_NCACTIVATE, usize::from(active), 0);
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
async fn apply_workbench_view(_: &tauri::Webview, _: Theme) -> Result<(), String> {
    Ok(())
}

/// 把具体明暗钉到一个会话视图上：工作台页面、官网页签栏、官网内容页签都走它。
///
/// **必须由壳自己保证**：页面脚本的 DOM 事件在隐藏 / 被节流的 WebView 里不保证
/// 及时执行，只靠它会出现「切到别的页签再换主题，回来颜色还是旧的」。
pub(crate) async fn apply_view_theme(view: &tauri::Webview, theme: Theme) -> Result<(), String> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    apply_workbench_view(view, theme).await?;
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = theme;
    if matches!(view.label(), WORKBENCH_LABEL | MCODE_WORKBENCH_LABEL) {
        view.set_background_color(Some(workbench_backdrop(theme)))
            .map_err(|error| format!("设置工作台底色失败：{error}"))?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn apply_native(window: &Window, theme: Option<Theme>) -> Result<(), String> {
    use objc2::{msg_send, runtime::AnyObject};
    let native = window.ns_window().map_err(|e| e.to_string())?;
    // SAFETY: run_on_main_thread 保证 AppKit 线程；NSWindow 由持有的 Tauri 句柄保活。
    unsafe {
        let appearance = theme.map_or(std::ptr::null_mut(), |theme| named_appearance(theme));
        let native = &*(native as *const AnyObject);
        let _: () = msg_send![native, setAppearance: appearance];
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 壳偏好镜像：先「没上报」，再 system（None），再固定档；重复上报同一档
    /// 不该再广播（工作台每次轮询都会读到同一份值）。
    #[test]
    fn shell_theme_reports_roundtrip_and_only_announces_changes() {
        assert!(
            !shell_theme_view().reported,
            "测试开始前不应有上报（本模块唯一写者）"
        );
        assert!(store_shell_theme(None), "第一次上报必须算变化");
        let view = shell_theme_view();
        assert!(view.reported);
        assert_eq!(view.theme, None, "system 档上报为 None");
        assert!(!store_shell_theme(None), "重复上报同一档不该再广播");
        assert!(store_shell_theme(Some(Theme::Dark)));
        assert_eq!(shell_theme_view().theme, Some(Theme::Dark));
        assert!(!store_shell_theme(Some(Theme::Dark)));
        assert!(store_shell_theme(Some(Theme::Light)));
        assert_eq!(shell_theme_view().theme, Some(Theme::Light));
    }

    /// 工作台脚本读的是 `systemTheme`；重命名或改序列化形式都是静默失败
    /// （页面只是不再跟随系统），必须钉住这两个键和 `Theme` 的字符串值。
    #[test]
    fn shell_theme_view_serializes_the_keys_the_workbench_script_reads() {
        let value = serde_json::to_value(ShellThemeView {
            reported: true,
            theme: None,
            system_theme: Some(Theme::Dark),
        })
        .expect("壳偏好必须可序列化");
        assert!(
            value["reported"].as_bool().unwrap_or(false),
            "JS 读 view.reported"
        );
        assert_eq!(
            value["theme"],
            serde_json::Value::Null,
            "system 档必须是 null"
        );
        assert_eq!(value["systemTheme"], "dark", "JS 读 view.systemTheme");
    }

    /// Windows 上工作台开着时，避免壳自有窗口改写共享 WebView2 profile，
    /// 导致内核页面先于工作台标题栏变色。工作台没开时照常下发（给下次开窗
    /// 对齐 profile）；非壳窗口不受此守卫约束。
    #[test]
    fn windows_shell_windows_skip_the_shared_webview_profile_only_while_workbench_is_open() {
        let expected = !cfg!(target_os = "windows");
        assert_eq!(
            applies_native_theme("main", true),
            expected,
            "工作台开着时，Windows 的壳自有窗口不下发窗口主题"
        );
        assert_eq!(
            applies_native_theme("log-viewer", true),
            expected,
            "副窗同理"
        );
        assert!(
            applies_native_theme("main", false),
            "工作台没开时照常下发，给下次开窗把共享 profile 对齐"
        );
        assert!(
            applies_native_theme(WORKBENCH_LABEL, true),
            "工作台不归壳自有窗口主题策略管理"
        );
        assert!(
            applies_native_theme("workbench-popup-1", true),
            "内核弹窗不归壳管，但窗口主题动作本身不该被跳过"
        );
    }

    /// 工作台永远不吃壳的建窗兜底：钉住它 = 把内核的「跟随系统」钉死。
    #[test]
    fn workbench_never_gets_a_forced_theme() {
        assert!(!owns_appearance(WORKBENCH_LABEL));
        assert_eq!(initial_theme(WORKBENCH_LABEL), None);
        assert!(!owns_appearance(MCODE_WORKBENCH_LABEL));
        assert_eq!(initial_theme(MCODE_WORKBENCH_LABEL), None);
    }

    /// 工作台底色跟页面主题走：浅色页配深底会让 macOS「始终显示滚动条」下的
    /// stable gutter 变成右侧一条黑边（2026-11-09 用户截图）。
    #[test]
    fn workbench_backdrop_follows_the_page_theme() {
        assert_eq!(workbench_backdrop(Theme::Light), CHROME_BACKDROP_LIGHT);
        assert_eq!(workbench_backdrop(Theme::Dark), CHROME_BACKDROP);
        assert_eq!(
            CHROME_BACKDROP_LIGHT,
            tauri::webview::Color(0xff, 0xff, 0xff, 0xff),
            "浅色页取页面主背景的白"
        );
    }

    /// 内核 `window.open` 弹窗同理：页面是授权站点 / 内核回调页，外观由页面与系统决定。
    #[test]
    fn workbench_popups_never_get_a_forced_theme() {
        let label = format!("{POPUP_LABEL_PREFIX}-1");
        assert!(!owns_appearance(&label));
        assert_eq!(initial_theme(&label), None);
    }

    /// 壳自有窗口照旧：macOS 靠页加载兜底（建窗返回 `None`），其他平台建窗即深色。
    /// 两个平台都**不**返回浅色——浅色是页面按用户偏好纠正出来的结果，不是建窗兜底。
    #[test]
    fn shell_windows_keep_the_dark_bootstrap() {
        assert!(owns_appearance("main"));
        let expected = if cfg!(target_os = "macos") {
            None
        } else {
            Some(Theme::Dark)
        };
        assert_eq!(initial_theme("main"), expected);
        assert_eq!(initial_theme("usage-viewer"), expected);
    }

    /// 面板主题优先只改 `ui-theme` 这一行；同文件里别处同名的 `preference`
    /// （locale / 其它插件）一个字节都不许动。
    #[test]
    fn panel_theme_priority_rewrites_only_the_ui_theme_preference() {
        let source = "- id: locale\n  config:\n    preference: zh\n- id: ui-theme\n  name: \"@deepseek-ai/dsh-client-ui-theme\"\n  config:\n    preference: dark\n    fontSize: 17\n- id: other\n  config:\n    preference: keep\n";
        let next = override_theme_preference(source, "light").expect("固定档必须能改成面板档");
        assert!(next.contains("- id: ui-theme\n  name: \"@deepseek-ai/dsh-client-ui-theme\"\n  config:\n    preference: light\n    fontSize: 17"),
            "只改 ui-theme 的 preference：{next}");
        assert!(next.contains("preference: zh"), "locale 不动");
        assert!(next.contains("preference: keep"), "其它行不动");
        assert!(next.ends_with('\n'), "保留末尾换行");
    }

    /// 已经是目标档 / 没有 ui-theme 行时不写盘；写一次多余的文件会触发内核
    /// 重新加载配置，主题没变就不该有这次动作。
    #[test]
    fn panel_theme_priority_skips_matching_or_missing_rows() {
        let matching = "- id: ui-theme\n  config:\n    preference: system\n";
        assert_eq!(override_theme_preference(matching, "system"), None);
        let missing = "- id: locale\n  config:\n    preference: zh\n";
        assert_eq!(override_theme_preference(missing, "dark"), None);
    }
}
