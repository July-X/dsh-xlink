//! WebView2 渲染相关的启动期环境开关。
//!
//! 目前只有一项：设置页的「灰度抗锯齿（实验）」。它必须映射成
//! `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` 里的 `--disable-lcd-text`，而且
//! 要在 **任何 WebView2 环境创建之前** 写进进程环境——Tauri 先建配置窗口，
//! 再跑 `setup()`，所以只能放在 `run()` 入口、`tauri::Builder` 之前。
//!
//! 作用范围是这个桌面进程里的**所有** WebView2 环境：主面板、日志 / 用量 /
//! 套餐查看器、工作台，以及使用独立 user-data 目录的官网对话。WebView2 的
//! 浏览器参数是环境级而不是页面级，UI 文案因此不能写「只影响管理界面」。
//!
//! dev 与 release 共用同一个 WebView2 档案（同一个 bundle identifier），所以
//! 浏览器参数实际上是**跨壳共享**的：灰度偏好从 `settings::load_for_shell`
//! 读取共享结果，两个壳必须用同一个值，改动后要重启所有壳。
//!
//! 不覆盖用户/测试自己设置的参数：只追加，不去重已有条目以外的内容。

#[cfg(target_os = "windows")]
use crate::shell::settings;

/// WebView2 读取的附加参数环境变量。
pub(crate) const BROWSER_ARGUMENTS_ENV: &str = "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS";

/// 关闭 LCD 次像素抗锯齿（ClearType），只留灰度抗锯齿。
pub(crate) const DISABLE_LCD_TEXT_ARG: &str = "--disable-lcd-text";

/// 把灰度参数合并进已有的浏览器参数串。
///
/// - `enabled = false`：原样返回（**不删除**用户自己设的 `--disable-lcd-text`，
///   也不改动其他参数）；
/// - 已经含该参数：原样返回，避免重复追加；
/// - 其余情况：在非空旧值后追加一个空格再接参数。
pub(crate) fn merged_browser_arguments(existing: Option<&str>, enabled: bool) -> Option<String> {
    let existing = existing.unwrap_or("");
    if !enabled {
        return if existing.is_empty() {
            None
        } else {
            Some(existing.to_string())
        };
    }
    if existing
        .split_whitespace()
        .any(|arg| arg == DISABLE_LCD_TEXT_ARG)
    {
        return Some(existing.to_string());
    }
    let trimmed = existing.trim_end();
    if trimmed.is_empty() {
        Some(DISABLE_LCD_TEXT_ARG.to_string())
    } else {
        Some(format!("{trimmed} {DISABLE_LCD_TEXT_ARG}"))
    }
}

/// 启动期读取本壳设置，把灰度参数写进进程环境。
///
/// 非 Windows 平台没有 WebView2，保持环境原样。读设置失败（损坏 / 无权限）
/// 时退回 `Settings::default()`，即不启用——宁可保持 ClearType，也不因为
/// 一个读不出的实验开关让窗口建不出来。
pub(crate) fn apply_startup_environment() {
    #[cfg(target_os = "windows")]
    {
        let settings = settings::load_for_shell(settings::current_mode());
        if !settings::grayscale_antialiasing_enabled(&settings) {
            return;
        }
        let current = std::env::var(BROWSER_ARGUMENTS_ENV).ok();
        if let Some(merged) = merged_browser_arguments(current.as_deref(), true) {
            std::env::set_var(BROWSER_ARGUMENTS_ENV, merged);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_leaves_existing_arguments_untouched() {
        assert_eq!(merged_browser_arguments(None, false), None);
        assert_eq!(
            merged_browser_arguments(Some("--remote-debugging-port=9333"), false),
            Some("--remote-debugging-port=9333".to_string())
        );
        // 用户自己设的灰度参数不归开关管：关闭时不删除。
        assert_eq!(
            merged_browser_arguments(Some("--disable-lcd-text"), false),
            Some("--disable-lcd-text".to_string())
        );
    }

    #[test]
    fn enabled_appends_without_losing_existing_arguments() {
        assert_eq!(
            merged_browser_arguments(None, true),
            Some("--disable-lcd-text".to_string())
        );
        assert_eq!(
            merged_browser_arguments(Some("--remote-debugging-port=9333"), true),
            Some("--remote-debugging-port=9333 --disable-lcd-text".to_string())
        );
        assert_eq!(
            merged_browser_arguments(Some("  --foo=bar  "), true),
            Some("  --foo=bar --disable-lcd-text".to_string())
        );
    }

    #[test]
    fn enabled_is_idempotent() {
        assert_eq!(
            merged_browser_arguments(Some("--foo --disable-lcd-text"), true),
            Some("--foo --disable-lcd-text".to_string())
        );
        assert_eq!(
            merged_browser_arguments(Some("--foo --disable-lcd-text=1"), true),
            Some("--foo --disable-lcd-text=1 --disable-lcd-text".to_string()),
            "只有独立参数才算已存在，带 = 的是另一个 switch"
        );
    }
}
