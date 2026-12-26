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
//! 4. Windows 只按页面模拟配色、按 HWND 更新标题栏，建窗也不钉 profile 主题。
//!    外观操作按 WebView 各自排队（`appearance_lock`）：同一视图的旧配色不能
//!    晚到覆盖新档，不同视图之间并发——全局串行会让多开页签时每次切档排 N 次。
use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Manager, Theme, Window};

use crate::shell::window::{
    CHROME_BACKDROP, CHROME_BACKDROP_LIGHT, OFFICIAL_CHAT_STRIP_BACKDROP_DARK,
    OFFICIAL_CHAT_STRIP_BACKDROP_LIGHT,
};
#[cfg(target_os = "windows")]
use windows_sys::Win32::Graphics::Dwm::DWMWA_COLOR_DEFAULT;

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
/// macOS 建窗主题会覆盖应用，Windows 建窗主题会写共享 WebView2 profile；
/// 两者均返回 `None`，页加载时由 [`initialize`] 只给原生装饰补深色。
///
/// **工作台与内核弹窗在两个平台都返回 `None`**：它们不是「先深后纠正」，而是
/// 从头到尾由页面 / 内核决定。Windows 上这一条尤其要紧——`window.theme()` 会经
/// `tauri-runtime-wry` 变成 WebView2 的 `SetPreferredColorScheme`
/// （wry 0.58.2 `src/webview2/mod.rs` 的 `set_theme`），钉住它等于钉住
/// `prefers-color-scheme`。
pub fn initial_theme(label: &str) -> Option<Theme> {
    if !owns_appearance(label) {
        return None;
    }
    if cfg!(any(target_os = "macos", target_os = "windows")) {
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
    #[cfg(any(target_os = "macos", target_os = "windows"))]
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
    // 其它平台在建窗期设置主题；保留显式分支以覆盖各平台的返回路径。
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = window;
    }
}

/// 原生 OS 事件不受 WebView2 档案或 CDP 模拟影响；由主窗统一唤醒壳页面。
/// 系统外观变化时顺带换 Dock 图标（macOS，见 `refresh_dock_icon`）。
pub(crate) fn watch_system_theme(app: &AppHandle) {
    let Some(main) = app.get_window("main") else {
        return;
    };
    // macOS 没有窗口图标可设：启动时先按当前系统外观把 Dock 图标设一次。
    #[cfg(target_os = "macos")]
    refresh_dock_icon();
    let handle = app.clone();
    main.on_window_event(move |event| {
        if !matches!(event, tauri::WindowEvent::ThemeChanged(_)) {
            return;
        }
        // 系统外观换了：Dock 图标与页面里的「系统主题变了」通知一起跟上。
        #[cfg(target_os = "macos")]
        refresh_dock_icon();
        for label in [
            "main",
            "log-viewer",
            "usage-viewer",
            "subscription-viewer",
            "session-quota-popover",
        ] {
            if let Some(view) = handle.get_webview(label) {
                let _ = view.eval("window.dispatchEvent(new Event('dsh-system-theme-changed'));");
            }
        }
    });
}

/// 主壳当前**偏好**的镜像：外层 `None` = 还没上报过，`Some(None)` = 跟随系统。
///
/// 工作台脚本在拿到第一次上报前不动本窗外观——冷启动时把「还没答案」当成
/// 「system」会让内核的固定档在页面加载后被壳推翻。
static SHELL_THEME: Mutex<Option<Option<Theme>>> = Mutex::new(None);

/// 外观操作按 **WebView label** 排队。
///
/// 同一视图仍按调用顺序落地（旧任务不能晚到覆盖新颜色），不同视图并发。曾经全局
/// 串行：多开工作台 / 官网页签时每次切档排 N 次 CDP 往返（隐藏视图还要等满 1s
/// 超时），面板自己的标题栏也排在队尾，用户看到的就是「切主题不跟手」。
static APPEARANCE_LOCKS: Mutex<Vec<(String, Arc<tokio::sync::Mutex<()>>)>> = Mutex::new(Vec::new());

/// 取某扇窗口 / 页签自己的外观锁；数量是窗口加页签，几次线性查找比建映射便宜。
pub(crate) fn appearance_lock(label: &str) -> Arc<tokio::sync::Mutex<()>> {
    let mut locks = crate::lock(&APPEARANCE_LOCKS);
    if let Some((_, lock)) = locks.iter().find(|(key, _)| key == label) {
        return Arc::clone(lock);
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    locks.push((label.to_string(), Arc::clone(&lock)));
    lock
}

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
    crate::harness::session_surface::sync_surfaces(&app);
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
    if family != crate::shell::instance::KERNEL_FAMILY_DSH {
        return;
    }
    let home = crate::shell::paths::instance_dsh_home(family, id);
    ensure_theme_in_home(&home);
}

fn ensure_theme_in_home(home: &std::path::Path) {
    let _patch_guard = crate::lock(&crate::kernel::profile_manifest::PATCH_MUTATION);
    // 根 patch 后加载，优先级高于 profile；两层都要解除旧的固定主题。
    for path in [
        home.join("profiles")
            .join(crate::plugins::center::DEFAULT_PROFILE)
            .join("cordis.patch.yml"),
        home.join("cordis.patch.yml"),
    ] {
        ensure_theme_in_patch(&path);
    }
}

fn ensure_theme_in_patch(path: &std::path::Path) {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            crate::shell::shell_events::record(
                "workbench-theme",
                &format!(
                    "读取主题配置失败（{}）：{error}；请检查配置文件权限后重试",
                    path.display()
                ),
            );
            return;
        }
    };
    let Some(next) = override_theme_preference(&text, "system") else {
        return;
    };
    // 内核把这份 profile 文件保持打开（配置监听读同一个 inode）；原子写换 inode
    // 之后内核看不到新内容，必须原地截断重写。
    if let Err(error) = std::fs::write(path, next.as_bytes()) {
        // 原地写失败的窗口里文件可能已被截断：尽力把原文写回去，别把内核配置
        // 留在半截状态（下一次热加载会读它）。
        let restored = std::fs::write(path, text.as_bytes()).is_ok();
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

fn official_chat_strip_backdrop(theme: Theme) -> tauri::webview::Color {
    if theme == Theme::Light {
        OFFICIAL_CHAT_STRIP_BACKDROP_LIGHT
    } else {
        OFFICIAL_CHAT_STRIP_BACKDROP_DARK
    }
}

/// 会话视图的 WebView 底色：官网页签栏跟 `--el-bg-color`，内容页签跟页面主背景，
/// 工作台仍用白 / 深色建窗底。其它视图不归这里管。
fn session_view_backdrop(label: &str, theme: Theme) -> Option<tauri::webview::Color> {
    if label == "official-chat-strip" {
        Some(official_chat_strip_backdrop(theme))
    } else if label.starts_with("official-chat-tab-")
        || matches!(label, WORKBENCH_LABEL | MCODE_WORKBENCH_LABEL)
    {
        Some(workbench_backdrop(theme))
    } else {
        None
    }
}

fn system_theme_now(window: &Window) -> Theme {
    #[cfg(target_os = "windows")]
    {
        let _ = window;
        windows_system_theme()
    }
    #[cfg(not(target_os = "windows"))]
    {
        window.theme().unwrap_or(Theme::Dark)
    }
}

/// 建窗 / 页面首次绘制前的初始底色：按壳当前明暗挑，不再让浅色模式先闪深色。
pub(crate) fn initial_view_backdrop(label: &str, window: &Window) -> tauri::webview::Color {
    let theme = match shell_theme_preference() {
        Some(Some(theme)) => theme,
        Some(None) => system_theme_now(window),
        None => Theme::Dark,
    };
    session_view_backdrop(label, theme).unwrap_or(CHROME_BACKDROP)
}

#[tauri::command]
pub async fn set_window_appearance(
    webview: tauri::Webview,
    theme: Option<Theme>,
) -> Result<Theme, String> {
    let view_lock = appearance_lock(webview.label());
    let _guard = view_lock.lock().await;
    let window = webview.window();
    // DSH 面板优先；旧页面脚本的在途固定档不能覆盖主壳刚选择的新档。
    let theme = if matches!(webview.label(), WORKBENCH_LABEL | "official-chat-strip") {
        shell_theme_preference().unwrap_or(theme)
    } else {
        theme
    };
    let resolved = match theme {
        Some(theme) => theme,
        None => read_system_theme(&window).await?,
    };
    if webview.label() == "official-chat-strip" {
        // 页签栏的 system 指跟随面板；内嵌时不可反向改 main 的原生装饰。
        apply_view_theme(&webview, resolved).await?;
        return Ok(resolved);
    }
    if matches!(webview.label(), WORKBENCH_LABEL | MCODE_WORKBENCH_LABEL) {
        apply_workbench_view(&webview, resolved).await?;
        webview
            .set_background_color(Some(workbench_backdrop(resolved)))
            .map_err(|error| format!("设置工作台底色失败：{error}"))?;
        sync_detached_caption(&webview, resolved).await?;
        return Ok(resolved);
    }
    #[cfg(target_os = "windows")]
    {
        // system 也采用 OS 读数：旧版本残留的 profile 固定档不能再次劫持媒体查询。
        apply_workbench_view(&webview, resolved).await?;
        run_on_main(&window, move |window| {
            apply_workbench_caption(&window, resolved, true)
        })
        .await?;
    }
    #[cfg(target_os = "macos")]
    run_on_main(&window, move |window| apply_native(&window, theme)).await?;
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    window.set_theme(theme).map_err(|e| e.to_string())?;
    Ok(resolved)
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

pub(crate) async fn read_system_theme(window: &Window) -> Result<Theme, String> {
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

pub(crate) fn shell_theme_is_light() -> bool {
    shell_theme_preference() == Some(Some(Theme::Light))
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

/// 把 Dock 图标换成当前系统外观对应的一枚（macOS）。
///
/// `Window::set_icon` 在 macOS 上是 no-op——tao 的 `set_window_icon` 明确不实现
/// 窗口图标（"macOS doesn't have window icons"），Dock 图标只能走
/// `NSApplication.setApplicationIconImage:`。切换时机来自 tao 对
/// `AppleInterfaceThemeChangedNotification` 的监听经 `WindowEvent::ThemeChanged`
/// 送到 [`watch_system_theme`]，与系统外观同拍。
///
/// 浅色档就是 bundle 那张 512 底板（`icon.png`），深色档是深色底板 + 白鲸；
/// 两者与 `icon.icns` 同一几何，切档时不变形。
#[cfg(target_os = "macos")]
pub(crate) fn refresh_dock_icon() {
    use objc2::AnyThread;
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    // 系统外观与 AppKit 都只能在主线程碰；不在主线程时留给下一次 ThemeChanged。
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return;
    };
    let Some(theme) = macos_system_theme() else {
        return;
    };
    let png: &[u8] = if theme == Theme::Dark {
        include_bytes!("../../icons/icon-dark.png")
    } else {
        include_bytes!("../../icons/icon.png")
    };
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(png)) else {
        return;
    };
    // SAFETY: 主线程上持有 NSApplication；该方法会把传入的图像保留在应用上。
    unsafe {
        NSApplication::sharedApplication(mtm).setApplicationIconImage(Some(&image));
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
fn apply_workbench_caption(
    window: &Window,
    resolved: Theme,
    shell_chrome: bool,
) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::SetWindowSubclass;
    let hwnd = window.hwnd().map_err(|e| e.to_string())?.0 as windows_sys::Win32::Foundation::HWND;
    let dark = resolved == Theme::Dark;
    set_workbench_caption(hwnd, dark, shell_chrome)?;
    // SAFETY: 同一窗口线程；回调只保存标记位，销毁窗口时注销。重复注册更新该值。
    let flags = usize::from(dark) | (usize::from(shell_chrome) << 1);
    if unsafe { SetWindowSubclass(hwnd, Some(workbench_caption_proc), 0, flags) } == 0 {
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
    flags: usize,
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
            let dark = flags & 1 != 0;
            let shell_chrome = flags & 2 != 0;
            if let Err(error) = set_workbench_caption(hwnd, dark, shell_chrome) {
                crate::shell::shell_events::record("harness-window", &error);
            }
        }
        result
    }
}

/// 浅色壳窗的标题栏配色，对齐 `ui/src/theme.css` 的 `--chrome` / `--border`。
/// `COLORREF` 是 0x00BBGGRR；标题栏着色仅 Windows 11 支持，旧系统保持默认。
#[cfg(target_os = "windows")]
const SHELL_CAPTION_CHROME: u32 = 0x00e3ecef;
#[cfg(target_os = "windows")]
const SHELL_CAPTION_BORDER: u32 = 0x00c0cfd4;

#[cfg(target_os = "windows")]
fn caption_colors(dark: bool, shell_chrome: bool) -> (u32, u32) {
    if dark || !shell_chrome {
        (DWMWA_COLOR_DEFAULT, DWMWA_COLOR_DEFAULT)
    } else {
        (SHELL_CAPTION_CHROME, SHELL_CAPTION_BORDER)
    }
}

#[cfg(target_os = "windows")]
fn set_workbench_caption(
    hwnd: windows_sys::Win32::Foundation::HWND,
    dark: bool,
    shell_chrome: bool,
) -> Result<(), String> {
    use windows_sys::Win32::{
        Graphics::Dwm::{
            DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
        },
        UI::{
            Input::KeyboardAndMouse::GetActiveWindow,
            WindowsAndMessaging::{DefWindowProcW, WM_NCACTIVATE},
        },
    };
    // SAFETY: 在窗口线程使用活 HWND，DWM 读取一个 BOOL。不要走 Tauri set_theme：
    // 它会让 tao 广播 ThemeChanged 并触发 Wry 改写 WebView2 profile。
    let set = |attribute: u32, value: i32| unsafe {
        DwmSetWindowAttribute(
            hwnd,
            attribute,
            (&value as *const i32).cast(),
            std::mem::size_of_val(&value) as u32,
        )
    };
    let dark_flag = i32::from(dark);
    if set(DWMWA_USE_IMMERSIVE_DARK_MODE as u32, dark_flag) < 0 {
        let status = set(19, dark_flag); // 较早的 Windows 10 版本使用旧编号。
        if status < 0 {
            return Err(format!("设置独立工作台标题栏失败（HRESULT {status:#x}）"));
        }
    }
    // 旧系统不支持着色时保持系统色，不让一次外观同步报错。
    let (caption, border) = caption_colors(dark, shell_chrome);
    let _ = set(DWMWA_CAPTION_COLOR as u32, caption as i32);
    let _ = set(DWMWA_BORDER_COLOR as u32, border as i32);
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
    if let Some(backdrop) = session_view_backdrop(view.label(), theme) {
        view.set_background_color(Some(backdrop))
            .map_err(|error| format!("设置会话视图底色失败：{error}"))?;
    }
    sync_detached_caption(view, theme).await?;
    Ok(())
}

async fn sync_detached_caption(view: &tauri::Webview, theme: Theme) -> Result<(), String> {
    if !matches!(
        view.label(),
        WORKBENCH_LABEL | MCODE_WORKBENCH_LABEL | "official-chat-strip"
    ) {
        return Ok(());
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let target = view.clone();
        run_on_main(&view.window(), move |_| {
            // 排队期间可能已归位：以执行时的宿主为准，绝不改 main 的标题栏。
            let host = target.window();
            if host.label() == "main" {
                return Ok(());
            }
            apply_native(&host, Some(theme))
        })
        .await?;
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    if view.window().label() != "main" {
        view.window()
            .set_theme(Some(theme))
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn apply_native(window: &Window, theme: Option<Theme>) -> Result<(), String> {
    apply_workbench_caption(window, theme.unwrap_or_else(windows_system_theme), false)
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

    /// 多开页签时切档不能排队：同一视图必须按顺序落地，不同视图必须并发。
    #[tokio::test]
    async fn appearance_locks_serialize_one_view_but_not_across_views() {
        let harness = appearance_lock("harness");
        let held = harness.lock().await;
        assert!(
            appearance_lock("harness").try_lock().is_err(),
            "同一视图必须等上一档落地"
        );
        assert!(
            appearance_lock("official-chat-tab-1").try_lock().is_ok(),
            "不同视图不得互相排队"
        );
        drop(held);
        assert!(
            appearance_lock("harness").try_lock().is_ok(),
            "上一档落地后必须放行"
        );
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

    /// 浅色壳窗标题栏跟 Kami 暖纸 chrome 一致；暗色与弹出的工作台交还系统默认。
    #[cfg(target_os = "windows")]
    #[test]
    fn light_shell_caption_matches_theme_chrome() {
        assert_eq!(
            caption_colors(false, true),
            (SHELL_CAPTION_CHROME, SHELL_CAPTION_BORDER)
        );
        assert_eq!(SHELL_CAPTION_CHROME, 0x00e3ecef, "--chrome #efece3");
        assert_eq!(SHELL_CAPTION_BORDER, 0x00c0cfd4, "--border #d4cfc0");
        assert_eq!(
            caption_colors(true, true),
            (DWMWA_COLOR_DEFAULT, DWMWA_COLOR_DEFAULT)
        );
        assert_eq!(
            caption_colors(false, false),
            (DWMWA_COLOR_DEFAULT, DWMWA_COLOR_DEFAULT)
        );
    }

    /// 官网页签栏与内容页签的首帧 / 切主题底色都要跟壳主题，不能固定在深色。
    #[test]
    fn official_chat_backdrops_follow_the_shell_theme() {
        assert_eq!(
            session_view_backdrop("official-chat-strip", Theme::Light),
            Some(OFFICIAL_CHAT_STRIP_BACKDROP_LIGHT)
        );
        assert_eq!(
            session_view_backdrop("official-chat-strip", Theme::Dark),
            Some(OFFICIAL_CHAT_STRIP_BACKDROP_DARK)
        );
        assert_eq!(
            OFFICIAL_CHAT_STRIP_BACKDROP_LIGHT,
            tauri::webview::Color(0xfa, 0xf9, 0xf5, 0xff)
        );
        assert_eq!(
            OFFICIAL_CHAT_STRIP_BACKDROP_DARK,
            tauri::webview::Color(0x22, 0x2b, 0x34, 0xff)
        );
        assert_eq!(
            session_view_backdrop("official-chat-tab-0", Theme::Light),
            Some(CHROME_BACKDROP_LIGHT)
        );
        assert_eq!(
            session_view_backdrop("official-chat-tab-0", Theme::Dark),
            Some(CHROME_BACKDROP)
        );
        assert_eq!(
            session_view_backdrop(WORKBENCH_LABEL, Theme::Light),
            Some(CHROME_BACKDROP_LIGHT)
        );
        assert_eq!(session_view_backdrop("main", Theme::Light), None);
    }

    /// 内核 `window.open` 弹窗同理：页面是授权站点 / 内核回调页，外观由页面与系统决定。
    #[test]
    fn workbench_popups_never_get_a_forced_theme() {
        let label = format!("{POPUP_LABEL_PREFIX}-1");
        assert!(!owns_appearance(&label));
        assert_eq!(initial_theme(&label), None);
    }

    /// Windows / macOS 均以独立原生装饰兜底，建窗不覆盖应用或共享 profile。
    /// 两个平台都**不**返回浅色——浅色是页面按用户偏好纠正出来的结果，不是建窗兜底。
    #[test]
    fn shell_windows_keep_the_dark_bootstrap() {
        assert!(owns_appearance("main"));
        let expected = if cfg!(any(target_os = "macos", target_os = "windows")) {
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

    #[test]
    fn panel_theme_clears_both_patch_layers_preserving_wiring_and_open_file() {
        use std::io::Read;
        let root = std::env::temp_dir().join(format!(
            "dsh-theme-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let guard = crate::tests::scoped_xlink_home(&root);
        let home = root.join("fixture");
        let profile = home.join("profiles/web");
        std::fs::create_dir_all(&profile).unwrap();
        let source =
            "- id: ui-theme\n  config:\n    preference: dark\n- id: xlink-plugin\n  name: keep\n";
        for dir in [&home, &profile] {
            std::fs::write(dir.join("cordis.patch.yml"), source).unwrap();
        }
        let mut open = std::fs::File::open(home.join("cordis.patch.yml")).unwrap();
        ensure_theme_in_home(&home);
        let expected = source.replace("preference: dark", "preference: system");
        for dir in [&home, &profile] {
            assert_eq!(
                std::fs::read_to_string(dir.join("cordis.patch.yml")).unwrap(),
                expected
            );
        }
        let mut actual = String::new();
        open.read_to_string(&mut actual).unwrap();
        assert_eq!(actual, expected, "热加载持有的文件句柄必须看到新配置");
        drop(open);
        ensure_theme_in_home(&home);
        assert_eq!(
            std::fs::read_to_string(profile.join("cordis.patch.yml")).unwrap(),
            expected
        );
        std::fs::remove_dir_all(&root).unwrap();
        drop(guard);
    }

    #[test]
    fn panel_theme_reads_patch_only_after_the_wiring_transaction_finishes() {
        let root = std::env::temp_dir().join(format!(
            "dsh-theme-lock-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let guard = crate::tests::scoped_xlink_home(&root);
        let home = root.join("fixture");
        std::fs::create_dir_all(&home).unwrap();
        let path = home.join("cordis.patch.yml");
        std::fs::write(&path, "- id: ui-theme\n  config:\n    preference: dark\n").unwrap();
        let patch_guard = crate::lock(&crate::kernel::profile_manifest::PATCH_MUTATION);
        let target = home.clone();
        let task = std::thread::spawn(move || ensure_theme_in_home(&target));
        // 模拟接线持锁完成一次读改写；主题必须在此后读取整份文件。
        crate::shell::process::atomic_write(
            &path,
            b"- id: ui-theme\n  config:\n    preference: dark\n- id: new-plugin\n  name: keep\n",
        )
        .unwrap();
        drop(patch_guard);
        task.join().unwrap();
        let actual = std::fs::read_to_string(path).unwrap();
        assert!(actual.contains("preference: system"));
        assert!(actual.contains("- id: new-plugin\n  name: keep"));
        std::fs::remove_dir_all(&root).unwrap();
        drop(guard);
    }
}
