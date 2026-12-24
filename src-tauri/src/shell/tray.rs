//! Windows 通知区域（托盘）图标。
//!
//! 管理面板在 Windows 上「常驻后台」：标题栏的关闭按钮与最小化按钮都只是
//! 把主窗口收起来，内核、官方对话与更新检查继续运行；真正的退出走托盘右键
//! 菜单的「退出」。托盘图标因此必须存在——没有它就等于「窗口消失且无法找回」。
//!
//! **关闭语义与 macOS 已统一**（2026-10-02），实现在
//! [`crate::shell::resident`]：本模块只负责 Windows 特有的那几件事——
//! 按 DPI 与任务栏主题选帧、监听注册表主题变化。
//! 「收起 / 恢复 / 退出」这三个动作刻意不在这里另写一份，两端各有一份就会
//! 漂移（2026-10-02 之前 macOS 走的就是另一套语义）。任务栏按钮的删 / 补也是
//! 这一对动作的一半，因此同样住在 `resident` 里并按 `cfg(windows)` 分段——
//! 它一度单独放在本模块的 `show_main_shell` 中，而没有任何调用方走它
//! （2026-10-09）。macOS 对端见 [`crate::shell::menu_bar`]。
//!
//! 任务栏主题也是**窗口图标**的唯一来源（任务栏按钮 / Alt-Tab / 标题栏）：
//! 本模块是 Windows 上唯一读 `SystemUsesLightTheme` 的地方，窗口图标的切换就
//! 挂在这条监听上，见 [`apply_window_icons`]。
//!
//! 整个模块按 `cfg(windows)` 编译。

use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager};

/// 主管理窗口的 label（与 `tauri.conf.json`、其它命令保持一致）。
pub const MAIN_WINDOW: &str = "main";
/// 托盘图标 id：`refresh_icon` 靠它取回同一个托盘项写新帧。
const TRAY_ID: &str = "main-tray";
// 菜单项（显示 / 退出）的 id 与接线都在 `resident::build_background_menu`，
// 与 macOS 菜单栏共用一份——见该函数的文档注释。

/// 托盘图标的全部档位：由 `scripts/build-icons.sh` 从 `assets/whale-head.svg`
/// 生成的 `tray-*.png`——整条鲸鱼 + 放大的红眼。两套帧对应两种任务栏主题，
/// 运行时按 [`taskbar_is_light`] 选一套、按 [`small_icon_size`] 选一档：
///
/// - `tray-light-*`（浅色任务栏）：满画布白色圆角套板（不再沿用桌面图标
///   824/1024 的 16% 留白；否则托盘鲸鱼会比邻图标小一圈），鲸鱼按母版叠到
///   101%，与深色帧的深色墨迹同大。
/// - `tray-dark-*`（深色任务栏）：透明底 + 白描边（白描边是**在目标尺寸上**做的
///   1px/档栅格膨胀）。白瓦片在深色任务栏上是一块刺眼的白方块，读作"徽标"
///   而不是系统图标；近黑的鲸体又必须靠这圈白边才认得出轮廓。
///
/// 两套共十二档都用 `include_image!` 在编译期解码成 RGBA 常量，运行时不需要
/// 图片解码依赖。几何与取舍见 `docs/ui/icon-design.md`。
const TRAY_FRAMES_DARK: [(i32, tauri::image::Image<'static>); 6] = [
    (16, tauri::include_image!("icons/tray-dark-16.png")),
    (20, tauri::include_image!("icons/tray-dark-20.png")),
    (24, tauri::include_image!("icons/tray-dark-24.png")),
    (32, tauri::include_image!("icons/tray-dark-32.png")),
    (40, tauri::include_image!("icons/tray-dark-40.png")),
    (48, tauri::include_image!("icons/tray-dark-48.png")),
];
const TRAY_FRAMES_LIGHT: [(i32, tauri::image::Image<'static>); 6] = [
    (16, tauri::include_image!("icons/tray-light-16.png")),
    (20, tauri::include_image!("icons/tray-light-20.png")),
    (24, tauri::include_image!("icons/tray-light-24.png")),
    (32, tauri::include_image!("icons/tray-light-32.png")),
    (40, tauri::include_image!("icons/tray-light-40.png")),
    (48, tauri::include_image!("icons/tray-light-48.png")),
];

/// 运行中的窗口图标（任务栏按钮 / Alt-Tab / 标题栏）：`Window::set_icon` 只收
/// **一张位图**，没有多尺寸帧可用；96px 在 100–200% 缩放下由系统缩放，
/// 24/32/48 都是它的整除数。浅色任务栏用白瓦片，深色任务栏换成深色底板 +
/// 白鲸（与浅色版同一几何，只是明暗相反）。
const WINDOW_ICON_LIGHT: tauri::image::Image<'static> =
    tauri::include_image!("icons/window-light.png");
const WINDOW_ICON_DARK: tauri::image::Image<'static> =
    tauri::include_image!("icons/window-dark.png");

/// `SystemUsesLightTheme` 所在子键与值名：通知区域的底色跟着它走。
const PERSONALIZE_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const LIGHT_THEME_VALUE: &str = "SystemUsesLightTheme";

/// 通知区域槽位的边长（物理像素）。
///
/// Windows 用 `SM_CXSMICON` 告诉应用托盘图标该画多大：100/125/150/200% 缩放下
/// 分别是 16/20/24/32。而壳交给 shell 的 HICON 是按图片自身尺寸建的（`tray-icon`
/// 的 Windows 实现走 `CreateIcon(w, h)`），尺寸不对就只能由 shell 缩放——那样
/// 自带的 16px 帧永远显示不出来，最小档还要多挨一次缩放。所以这里按当前 DPI 选帧。
///
/// DPI 取主窗口所在显示器：通知区域在任务栏上，而任务栏基本就在用户正在用的那块
/// 屏幕；窗口换屏或系统缩放变化时 `WindowEvent::ScaleFactorChanged` 会回调
/// [`refresh_icon`] 重取。
fn small_icon_size(app: &AppHandle) -> i32 {
    use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi};
    use windows_sys::Win32::UI::WindowsAndMessaging::SM_CXSMICON;

    let dpi = app
        .get_window(MAIN_WINDOW)
        .and_then(|window| window.hwnd().ok())
        .map(|hwnd| unsafe { GetDpiForWindow(hwnd.0) })
        .filter(|dpi| *dpi > 0)
        .unwrap_or_else(|| unsafe { GetDpiForSystem() });
    unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) }
}

/// 取不小于目标边长的最小一档；超出最大档时用最大档（放大总比糊成一片好）。
fn frame_for(
    frames: &[(i32, tauri::image::Image<'static>)],
    size: i32,
) -> tauri::image::Image<'static> {
    let index = frames
        .iter()
        .position(|(frame, _)| *frame >= size)
        .unwrap_or(frames.len() - 1);
    frames[index].1.clone()
}

/// UTF-16 + NUL 结尾，供 Win32 的 `…W` 系列接口使用。
fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 打开 `Personalize` 键。`KEY_READ` 已包含 `KEY_NOTIFY`，读值与等变化共用。
fn open_personalize_key() -> Option<windows_sys::Win32::System::Registry::HKEY> {
    use windows_sys::Win32::System::Registry::{RegOpenKeyExW, HKEY_CURRENT_USER, KEY_READ};

    let subkey = wide(PERSONALIZE_KEY);
    let mut key = std::ptr::null_mut();
    let status =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut key) };
    (status == 0 && !key.is_null()).then_some(key)
}

/// 任务栏（连同通知区域）当前是不是浅色。
///
/// **读不到时按深色处理**：透明底 + 白描边在两种底色上都能看，白瓦片在深色
/// 任务栏上不能看——失败要退到两种底色都成立的那一边。
fn taskbar_is_light() -> bool {
    use windows_sys::Win32::System::Registry::{RegCloseKey, RegQueryValueExW, REG_DWORD};

    let Some(key) = open_personalize_key() else {
        return false;
    };
    let name = wide(LIGHT_THEME_VALUE);
    let mut kind = 0u32;
    let mut data = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegQueryValueExW(
            key,
            name.as_ptr(),
            std::ptr::null(),
            &mut kind,
            &mut data as *mut u32 as *mut u8,
            &mut len,
        )
    };
    unsafe { RegCloseKey(key) };
    status == 0 && kind == REG_DWORD && data == 1
}

/// 阻塞等待 `Personalize` 键的下一次变化，成功返回 `true`。
///
/// 主题切换既不广播给应用（通知区域不是我们的窗口），注册表也没有回调，
/// 所以直接把这次等待压在注册表上：`hEvent` 为空、`bAsync = 0` 时
/// `RegNotifyChangeKeyValue` 会阻塞到变化发生，不占 CPU。
fn wait_personalize_change() -> bool {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegNotifyChangeKeyValue, REG_NOTIFY_CHANGE_LAST_SET,
    };

    let Some(key) = open_personalize_key() else {
        return false;
    };
    let status = unsafe {
        RegNotifyChangeKeyValue(key, 0, REG_NOTIFY_CHANGE_LAST_SET, std::ptr::null_mut(), 0)
    };
    unsafe { RegCloseKey(key) };
    status == 0
}

/// 当前该显示哪一帧：先按任务栏主题选一套，再按显示缩放选一档。
fn tray_icon(app: &AppHandle) -> tauri::image::Image<'static> {
    let frames = if taskbar_is_light() {
        &TRAY_FRAMES_LIGHT
    } else {
        &TRAY_FRAMES_DARK
    };
    frame_for(frames, small_icon_size(app))
}

/// 当前任务栏主题该用的窗口图标。
fn window_icon(light: bool) -> tauri::image::Image<'static> {
    if light {
        WINDOW_ICON_LIGHT.clone()
    } else {
        WINDOW_ICON_DARK.clone()
    }
}

/// 任务栏按钮读的是 ICON_BIG；Tauri 的 `set_icon` 只写 ICON_SMALL（标题栏），
/// 不补这一下按钮会退回系统默认的空白页图标。
fn set_taskbar_icon(hwnd: windows_sys::Win32::Foundation::HWND, light: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageW, ICON_BIG, WM_SETICON};

    let hicon = taskbar_hicon(light);
    if hicon == 0 {
        return;
    }
    unsafe {
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, hicon);
    }
}

/// 进程内缓存两枚大图标（浅 / 深各一）：窗口存活期间一直引用，不能销毁。
fn taskbar_hicon(light: bool) -> isize {
    static ICONS: std::sync::Mutex<[isize; 2]> = std::sync::Mutex::new([0, 0]);
    let mut icons = ICONS.lock().unwrap_or_else(|error| error.into_inner());
    let slot = usize::from(!light);
    if icons[slot] == 0 {
        icons[slot] = create_hicon(&window_icon(light));
    }
    icons[slot]
}

/// RGBA → HICON：与 tao 给窗口小图标用的转换同一套（alpha 取反作 AND 掩码 + BGRA）。
fn create_hicon(icon: &tauri::image::Image<'_>) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::CreateIcon;

    let (width, height) = (icon.width() as i32, icon.height() as i32);
    let rgba = icon.rgba();
    let mut bgra = Vec::with_capacity(rgba.len());
    let mut mask = Vec::with_capacity((width * height) as usize);
    let (pixels, _) = rgba.as_chunks::<4>();
    for pixel in pixels {
        mask.push(pixel[3].wrapping_sub(u8::MAX));
        bgra.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
    }
    unsafe {
        CreateIcon(
            std::ptr::null_mut(),
            width,
            height,
            1,
            32,
            mask.as_ptr(),
            bgra.as_ptr(),
        ) as isize
    }
}

/// 给**一扇**窗口换当前任务栏主题的图标。
///
/// 窗口图标是逐窗口的：新建的查看器 / 工作台窗口不会继承主窗的图标，所以它们
/// 第一次获得焦点时要补一次（见 `lib.rs` 的全局 `on_window_event`）。
pub fn apply_window_icon(window: &tauri::Window) {
    let light = taskbar_is_light();
    if let Err(error) = window.set_icon(window_icon(light)) {
        eprintln!(
            "dsh-xlink: 无法按任务栏主题更新窗口「{}」的图标（{error}）；\
             该窗口会沿用旧图标，切一次浅/深色或重启应用即可恢复。",
            window.label()
        );
        return;
    }
    if let Ok(hwnd) = window.hwnd() {
        set_taskbar_icon(hwnd.0, light);
    }
}

/// 给**所有**已存在的窗口换图标：启动时一次，任务栏主题变化时一次。
pub fn apply_window_icons(app: &AppHandle) {
    let light = taskbar_is_light();
    let icon = window_icon(light);
    for (label, window) in app.webview_windows() {
        if let Err(error) = window.set_icon(icon.clone()) {
            eprintln!(
                "dsh-xlink: 无法按任务栏主题更新窗口「{label}」的图标（{error}）；\
                 该窗口会沿用旧图标，切一次浅/深色或重启应用即可恢复。"
            );
            continue;
        }
        if let Ok(hwnd) = window.hwnd() {
            set_taskbar_icon(hwnd.0, light);
        }
    }
}

/// 主题切换后换一套帧。用一个后台线程等注册表变化，而不是轮询：切换浅/深色后
/// 图标立刻跟上，空闲时不占 CPU。线程与进程同生命周期，退出时随进程结束。
pub fn watch_theme(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let mut last = taskbar_is_light();
        loop {
            if !wait_personalize_change() {
                // 等不到（键不存在 / 权限异常）时退避，避免变成忙循环。
                std::thread::sleep(std::time::Duration::from_secs(30));
            }
            let now = taskbar_is_light();
            if now == last {
                continue;
            }
            last = now;
            let handle = app.clone();
            // 托盘与窗口图标都只能在主线程上改（窗口图标走 WM_SETICON）。
            let _ = app.run_on_main_thread(move || {
                refresh_icon(&handle);
                apply_window_icons(&handle);
            });
        }
    });
}

/// 显示缩放或任务栏主题变化后重选帧。
///
/// 托盘图标是 shell 侧的一张 HICON 快照：系统不会替我们按新 DPI 重取，而
/// `tray-icon` 也不处理 DPI 变化（它的 Windows 实现里只有 `TaskbarCreated`
/// 的重建，没有 `WM_DPICHANGED`），所以必须在窗口缩放事件里自己重设一次。
pub fn refresh_icon(app: &AppHandle) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    if let Err(error) = tray.set_icon(Some(tray_icon(app))) {
        eprintln!(
            "dsh-xlink: 无法按新的显示缩放/任务栏主题更新通知区域图标（{error}）；\
             托盘图标会继续用旧样式，显示略糊但功能不受影响。\
             若图标明显错位或消失，重启应用即可恢复。"
        );
    }
}

/// 建立托盘图标。必须在事件循环启动前的 `setup` 里调用。
pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    let builder = TrayIconBuilder::with_id(TRAY_ID)
        .icon(tray_icon(app))
        .tooltip("Dsh-Xlink")
        // 右键出菜单；左键在共用接线里处理成「显示主界面」——Windows 上单击
        // 托盘图标把窗口叫回来，比让用户先右键再选更顺手。
        .show_menu_on_left_click(false);
    super::resident::build_background_menu(builder, app, "显示主界面", "退出 Dsh-Xlink")?;
    // 托盘项建好之后再起主题监听：用户切浅/深色模式时换另一套帧（见 [`watch_theme`]）。
    watch_theme(app);
    // 启动时先按当前任务栏主题设一遍窗口图标；之后新建的窗口由 `lib.rs` 的
    // 全局 `on_window_event` 在第一次获得焦点时补上。
    apply_window_icons(app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 两套窗口图标必须真的不同（否则切主题等于没切），底板颜色也要对得上：
    /// 96px 档瓦片从 (9, 9) 开始、鲸鱼顶边约在 y=20，所以 (48, 12) 是瓦片本身。
    #[test]
    fn window_icon_variants_are_square_and_theme_distinct() {
        for icon in [WINDOW_ICON_LIGHT.clone(), WINDOW_ICON_DARK.clone()] {
            assert_eq!((icon.width(), icon.height()), (96, 96));
            assert_eq!(icon.rgba().len(), 96 * 96 * 4);
        }
        assert_ne!(WINDOW_ICON_LIGHT.rgba(), WINDOW_ICON_DARK.rgba());
        let plate_pixel = |icon: &tauri::image::Image<'static>| {
            let offset = (2 * 96 + 48) * 4;
            let rgba = icon.rgba();
            [
                rgba[offset],
                rgba[offset + 1],
                rgba[offset + 2],
                rgba[offset + 3],
            ]
        };
        assert_eq!(plate_pixel(&WINDOW_ICON_LIGHT), [255, 255, 255, 255]);
        assert_eq!(plate_pixel(&WINDOW_ICON_DARK), [0x22, 0x2b, 0x34, 255]);
    }

    /// 底板占满画布、鲸鱼几乎铺满：任务栏按钮按 ~32px 渲染，留白一大就比邻图标小一圈。
    #[test]
    fn window_icon_whale_fills_the_plate() {
        let ink_span = |icon: &tauri::image::Image<'static>, plate: [u8; 3]| {
            let width = icon.width() as usize;
            let (min, max) = icon
                .rgba()
                .as_chunks::<4>()
                .0
                .iter()
                .enumerate()
                .filter(|(_, pixel)| pixel[3] > 0 && (0..3).any(|c| pixel[c] != plate[c]))
                .fold((width, 0), |(min, max), (index, _)| {
                    (min.min(index % width), max.max(index % width))
                });
            (max + 1).saturating_sub(min)
        };
        assert!(ink_span(&WINDOW_ICON_LIGHT, [255, 255, 255]) >= 90);
        assert!(ink_span(&WINDOW_ICON_DARK, [0x22, 0x2b, 0x34]) >= 90);
    }

    /// 任务栏按钮要的大图标：两套都能建出 HICON，同一档只建一次（窗口引用它）。
    #[test]
    fn taskbar_icons_are_built_once_per_variant() {
        let light = taskbar_hicon(true);
        let dark = taskbar_hicon(false);
        assert_ne!(light, 0);
        assert_ne!(dark, 0);
        assert_ne!(light, dark);
        assert_eq!(taskbar_hicon(true), light);
    }

    /// 浅色帧不再套桌面图标的 824 留白：各档鲸鱼都要铺满槽位，并与深色帧同大。
    #[test]
    fn tray_light_whale_fills_slot_like_dark() {
        let ink_span = |icon: &tauri::image::Image<'_>| {
            let width = icon.width() as usize;
            let height = icon.height() as usize;
            let (mut min_x, mut min_y, mut max_x, mut max_y) = (width, height, 0, 0);
            for (index, pixel) in icon.rgba().as_chunks::<4>().0.iter().enumerate() {
                if pixel[3] > 128 && (0..3).all(|c| pixel[c] < 100) {
                    min_x = min_x.min(index % width);
                    max_x = max_x.max(index % width);
                    min_y = min_y.min(index / width);
                    max_y = max_y.max(index / width);
                }
            }
            (max_x + 1 - min_x, max_y + 1 - min_y)
        };

        for ((size, light), (_, dark)) in TRAY_FRAMES_LIGHT.iter().zip(TRAY_FRAMES_DARK.iter()) {
            let light_span = ink_span(light);
            assert_eq!(light_span, ink_span(dark), "浅色 {size}px 帧应与深色帧等大");
            assert!(
                light_span.0 * 5 >= *size as usize * 4,
                "浅色 {size}px 帧的鲸鱼仍被留白缩小：{light_span:?}"
            );
        }
    }
}
