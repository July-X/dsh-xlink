//! 桌面外壳的持久化设置。
//!
//! P1 之后，**Shell 设置**保存到 `<xlink_home>/shell/<mode>/settings.json`，
//! 由 [`load_for_shell`] / [`save_for_shell`] 读写。旧版「按 data_dir 读写」
//! 的 [`load`] / [`save`] 仍保留，作为只读兼容入口供迁移期使用：P6 之前
//! 不应再调用它们。
//!
//! 旧布局是 `<dsh_home>/desktop[-dev]/settings.json`（参见
//! [`crate::kernel::lifecycle::data_dir`]），路径在 [`settings_file`]；新布局由
//! [`crate::shell::paths::shell_settings_file`] 给出。

use crate::shell;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::shell::paths::ShellMode;
use crate::shell::process::atomic_write;

/// 用户尚未保存自己的端口值时，管理面板期望 dsh web 服务器所使用的端口。
/// 这里重新导出 [`crate::kernel::lifecycle::DEFAULT_PORT`]，避免两个定义发生偏移——
/// debug 构建（3091）和 release 构建（3090）共用同一个回退值。
pub use crate::kernel::lifecycle::DEFAULT_PORT;

/// 桌面端自身的更新通道。
///
/// `stable` 只认版本号里不带预发布后缀的发布（例如 `0.8.1`），`test` 连
/// `0.8.3-rc.4` 这类测试版一起认。切换通道只改变“查哪一条发布”，不会降级：
/// updater 仍只在新版本号高于当前版本时提示，所以从测试版切回稳定版后，
/// 要等稳定版版本号超过当前版本才会收到更新。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    Stable,
    Test,
}

/// 桌面外壳运行内核所需的用户配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// `node` 可执行文件的显式路径；当为空时由外壳从环境中探测。
    pub node_path: Option<String>,
    /// `pnpm` 可执行文件的显式路径；当为空时从 `node` 旁边或环境中解析。
    /// pnpm 用来安装内核版本。
    pub pnpm_path: Option<String>,
    /// `npm` 可执行文件的显式路径；当为空时从 `node` 旁边或环境中解析。
    /// 在 pnpm 缺失时，npm 是自动安装的备选，因此对于自定义安装（便携式
    /// 布局、未带 node 同伴 npm 的 nvm）需要通过此字段跳过无效的探测。
    pub npm_path: Option<String>,
    /// 内核的 web UI 监听的端口（dsh 默认 3080）。
    pub port: u16,
    /// 外壳将插件接入的 profile 名称（dsh 默认：web）。
    pub profile: String,
    /// 任务完成通知总开关。`None` 表示用户从未设置过（走 [`crate::notify::task`]
    /// 的默认值），而不是"关闭"——面板的 `save_settings` 只提交端口与
    /// profile，用 `bool` 会让每次保存设置都把这些开关静默重置。
    pub notify_enabled: Option<bool>,
    /// 仅当工作台窗口不在前台时才弹通知气泡（未读计数不受此开关影响）。
    pub notify_away_only: Option<bool>,
    /// 通知是否带提示音。
    pub notify_sound: Option<bool>,
    /// 插件安装前是否先在沙盒实例里预检一次。
    ///
    /// `None` = 用户从未设置过（走 [`crate::plugins::center::precheck_enabled`] 的
    /// 默认值），而不是「关闭」——与上面三个通知开关同样的理由：用 `bool`
    /// 会让每次面板「保存设置」都把用户的选择静默重置。
    pub plugin_precheck: Option<bool>,
    /// **本壳**当前服务的实例 id。`None` = 用户没切过，回退到
    /// [`crate::shell::instance::current_instance_id`] 里按壳分家的那个默认值。
    ///
    /// **刻意不进注册表**：`instances.json` 的 `default_instance_id` 是 dev 壳与
    /// release 壳**共享**的一份，它是 [`crate::shell::instance::default_family`] 解析
    /// `data_dir` 的输入。让任何一壳改它，等于让一个壳改掉另一个壳的族目录。
    /// 壳自己的选择只落在壳自己的 settings 里——dev 与 release 的 settings
    /// 本来就是两份文件（`shell/<mode>/settings.json`）。
    pub current_instance_id: Option<String>,
    /// 登录后是否自动把工作台（内核）也拉起来。`None` = 用户从未设置过。
    ///
    /// 与 `autostart.rs` 的登录项**刻意分开存**：开不开登录项是「系统要不要
    /// 拉起壳」，要不要连内核一起起是「拉起之后占不占端口 / 起不起 node 进程」。
    /// 两者代价不同、用户接受度也不同，合成一个开关等于逼用户二选一。
    /// 默认**关**——开机就占端口、订阅事件流，多数用户不需要。
    pub autostart_kernel: Option<bool>,
    /// 界面里是否展示 MiniMax 多内核体验入口。`None` = 用户从未选择过，按
    /// 当前 Shell 构建模式给默认值（开发壳开、正式壳关，见
    /// [`mcode_experience_enabled`]）；显式值跨重启保留。
    ///
    /// 它只决定「露不露出入口」：不安装、不启动、不停止内核，也不改动任何
    /// 能力开关或授权。关掉入口不会让正在运行的工作台停下来。
    pub mcode_experience: Option<bool>,
    /// 是否给本进程的 WebView2 追加 `--disable-lcd-text`（灰度抗锯齿，实验）。
    /// `None` = 默认关。必须落在这里而不是浏览器 localStorage：该参数要在
    /// **任何 WebView2 环境创建之前**读出来，前端启动时已经太晚。
    /// 实际值跨壳共享（见 [`save_shared_grayscale_antialiasing`]）：dev 与
    /// release 共用同一个 WebView2 档案，参数不一致时后启动的壳建不出环境。
    /// 本字段保留给设置页与旧版迁移；`load_for_shell` 会用共享文件覆盖它。
    /// 只在 Windows 生效，其他平台忽略。
    pub grayscale_antialiasing: Option<bool>,
    /// 桌面端更新通道。`None` = 用户从未选择过，按测试版处理：当前发布流程
    /// 一直把最近一次发布（多为 rc）推给所有人，默认值不能悄悄停掉这条更新流。
    pub update_channel: Option<UpdateChannel>,
}

/// 安装预检是否生效。**默认开启**：预检只多花十几秒，却能在装坏插件时保住
/// 用户整个工作环境；关掉它必须是用户自己做的决定，而不是默认值。
///
/// **生产路径不调它**（2026-10-12 `--force-warn dead_code` 扫出）：真正决定走
/// 不走预检的是前端——`PluginsPanel.vue` 读 `view.settings.plugin_precheck`
/// 决定调 `plugin_precheck_install` 还是直接 `plugin_install`，后端这两个
/// 命令各自是终态。这条只被 `plugins/precheck.rs` 的测试调用，用途是钉住
/// 「`None` 按 true 解释」这条**默认值语义不漂**——它在前端也有一份
/// （`PluginsPanel.vue` 的注释里写着同样的话），两边各写一遍是这个函数还留着的
/// 唯一理由。真要在后端也用上这个判据，删掉本条标注即可。
#[cfg_attr(not(test), allow(dead_code))]
pub fn plugin_precheck_enabled(settings: &Settings) -> bool {
    settings.plugin_precheck.unwrap_or(true)
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            node_path: None,
            pnpm_path: None,
            npm_path: None,
            port: DEFAULT_PORT,
            profile: crate::plugins::center::DEFAULT_PROFILE.to_string(),
            notify_enabled: None,
            notify_away_only: None,
            notify_sound: None,
            plugin_precheck: None,
            current_instance_id: None,
            autostart_kernel: None,
            mcode_experience: None,
            grayscale_antialiasing: None,
            update_channel: None,
        }
    }
}

/// 实际生效的更新通道。未保存过时用测试版，与「releases/latest」的既有行为一致；
/// 用户主动选择稳定版后，才等正式版发布（稳定清单在第一次正式版发布时生成）。
pub fn update_channel(settings: &Settings) -> UpdateChannel {
    settings.update_channel.unwrap_or(UpdateChannel::Test)
}

/// 登录后是否自动拉起工作台。**默认关**：开机就占端口、起 node 进程、
/// 订阅事件流，多数用户不需要（与三个通知开关同样的理由：用 `bool` 会让
/// 每次面板「保存设置」都把用户的选择静默重置）。
pub fn autostart_kernel_enabled(settings: &Settings) -> bool {
    settings.autostart_kernel.unwrap_or(false)
}

/// 体验入口是否展示。显式偏好优先；没选过时开发壳默认开、正式壳默认关
/// （正式构建要打开包含开关之前须先通过实机门禁，见
/// `docs/ui/multi-kernel-ui-development-plan.md`）。
pub fn mcode_experience_enabled(mode: ShellMode, settings: &Settings) -> bool {
    settings
        .mcode_experience
        .unwrap_or(matches!(mode, ShellMode::Dev))
}

/// 灰度抗锯齿（实验）是否启用。默认关；未保存过时按关处理。
/// 生产消费方只有 Windows 的启动期；其他平台只在测试里核对默认值语义。
#[cfg(any(target_os = "windows", test))]
pub fn grayscale_antialiasing_enabled(settings: &Settings) -> bool {
    settings.grayscale_antialiasing.unwrap_or(false)
}

/// 跨壳共享的 WebView2 渲染偏好文件（不按 Shell 模式分目录）。
const SHARED_RENDERING_FILE: &str = "webview-rendering.json";

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct SharedRendering {
    #[serde(default)]
    grayscale_antialiasing: Option<bool>,
}

fn shared_rendering_path() -> PathBuf {
    shell::paths::shell_shared_file(SHARED_RENDERING_FILE)
}

fn read_shared_grayscale_antialiasing() -> Option<bool> {
    let text = fs::read_to_string(shared_rendering_path()).ok()?;
    serde_json::from_str::<SharedRendering>(&text)
        .ok()?
        .grayscale_antialiasing
}

/// 保存跨壳共享的灰度抗锯齿偏好；下一次启动时由所有壳读取。
pub fn save_shared_grayscale_antialiasing(enabled: bool) -> Result<(), String> {
    let path = shared_rendering_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(&SharedRendering {
        grayscale_antialiasing: Some(enabled),
    })
    .map_err(|e| e.to_string())?;
    atomic_write(&path, text.as_bytes()).map_err(|e| e.to_string())
}

fn explicit_grayscale_antialiasing(mode: ShellMode) -> Option<bool> {
    load_checked_inner(&shell::paths::shell_settings_file(mode))
        .0
        .grayscale_antialiasing
}

/// 首次升级：旧版把偏好按壳模式写成两份 settings.json。两个壳共用同一个
/// WebView2 档案，值必须一致；release 是安装版，优先作为迁移来源。
fn migrate_shared_grayscale_antialiasing() {
    if shared_rendering_path().exists() {
        return;
    }
    let Some(value) = explicit_grayscale_antialiasing(ShellMode::Release)
        .or_else(|| explicit_grayscale_antialiasing(ShellMode::Dev))
    else {
        return;
    };
    let _ = save_shared_grayscale_antialiasing(value);
}

fn resolve_grayscale_antialiasing(current: Option<bool>) -> Option<bool> {
    read_shared_grayscale_antialiasing()
        .or_else(|| {
            migrate_shared_grayscale_antialiasing();
            read_shared_grayscale_antialiasing()
        })
        .or(current)
}

/// 设置文件在 `data_dir` 下的路径。**仅用于旧版 data_dir 解析**——P1 之后
/// 新写入请用 [`paths::shell_settings_file`]。
#[cfg_attr(not(test), allow(dead_code))]
pub fn settings_file(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("settings.json")
}

/// 读取设置。文件缺失（首次启动的正常路径）静默返回默认值；
/// **解析失败**时备份损坏文件并返回一条可操作的诊断。
///
/// 旧实现把"不存在"和"坏了/读不出来"一起吞成默认值：用户自定义的端口会
/// 无声回退到 3090/3091，面板上没有任何提示，重启后"工作台怎么跑到别的
/// 端口去了"完全无从解释（P2-19）。
///
/// **仅用于旧版 data_dir 解析**。P1 之后新代码请用 [`load_for_shell`]。
#[cfg_attr(not(test), allow(dead_code))]
pub fn load_checked(data_dir: &Path) -> (Settings, Option<String>) {
    load_checked_inner(&settings_file(data_dir))
}

/// 读取设置，忽略诊断信息。需要向用户展示"设置被回退了"的调用方应当用
/// [`load_checked`]。
///
/// **仅用于旧版 data_dir 解析**。P1 之后新代码请用 [`load_for_shell`]。
#[cfg_attr(not(test), allow(dead_code))]
pub fn load(data_dir: &Path) -> Settings {
    load_checked(data_dir).0
}

/// 持久化设置，必要时创建父目录。
///
/// **仅用于旧版 data_dir 解析**。P1 之后新代码请用 [`save_for_shell`]。
#[cfg_attr(not(test), allow(dead_code))]
pub fn save(data_dir: &Path, settings: &Settings) -> Result<(), String> {
    let path = settings_file(data_dir);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    atomic_write(&path, text.as_bytes()).map_err(|e| e.to_string())
}

/// 读取当前 Shell 模式下的设置。文件位于
/// `<xlink_home>/shell/<mode>/settings.json`；首次启动或模式全新时
/// 文件不存在，返回默认值与 `None` 诊断。
///
/// 与 [`load_checked`] 共享损坏备份策略——新写入与新损坏都走同一条
/// 「不反复重写备份」的逻辑，保证面板上看到的 mtime 与磁盘一致。
pub fn load_checked_for_shell(mode: ShellMode) -> (Settings, Option<String>) {
    let path = shell::paths::shell_settings_file(mode);
    load_checked_inner(&path)
}

/// 读取当前 Shell 模式的生效设置，同时带回设置文件损坏警告。
///
/// 灰度抗锯齿的生效值来自跨壳共享文件；只读 per-shell settings 时，状态轮询
/// 会把已开启的开关回显成关闭。
pub fn load_for_shell_checked(mode: ShellMode) -> (Settings, Option<String>) {
    let (mut settings, warning) = load_checked_for_shell(mode);
    settings.grayscale_antialiasing =
        resolve_grayscale_antialiasing(settings.grayscale_antialiasing);
    (settings, warning)
}

/// 读取当前 Shell 模式的生效设置，忽略诊断信息。
pub fn load_for_shell(mode: ShellMode) -> Settings {
    load_for_shell_checked(mode).0
}

/// 持久化当前 Shell 模式的设置。
///
/// 写之前确保父目录存在；与旧 [`save`] 同样使用 [`atomic_write`]
/// 避免写盘过程中读到截断 JSON。
pub fn save_for_shell(mode: ShellMode, settings: &Settings) -> Result<(), String> {
    // A profile change must wait until any in-flight MiniMax memory response is sent.
    let _memory_lock = crate::memory::share::lock_grants().map_err(|error| error.to_string())?;
    let path = shell::paths::shell_settings_file(mode);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    atomic_write(&path, text.as_bytes()).map_err(|e| e.to_string())
}

/// Serialize partial changes with memory bridge responses and other settings writers.
pub(crate) fn update_for_shell(
    mode: ShellMode,
    update: impl FnOnce(&mut Settings),
) -> Result<(), String> {
    let _lock = crate::memory::share::lock_grants().map_err(|error| error.to_string())?;
    let mut current = load_for_shell(mode);
    update(&mut current);
    save_for_shell(mode, &current)
}

/// 当前 Shell 模式快捷别名。生产代码里反复写 `paths::ShellMode::current()`
/// 既冗长又容易漂移到不相关的语境——把"settings 与 Shell 模式绑定"这层
/// 语义集中到 settings 模块里。
pub fn current_mode() -> ShellMode {
    shell::paths::ShellMode::current()
}

fn load_checked_inner(path: &Path) -> (Settings, Option<String>) {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (Settings::default(), None);
        }
        Err(error) => {
            return (
                Settings::default(),
                Some(format!(
                    "设置文件无法读取（{error}），已改用默认设置（端口回到默认端口）。文件：{}",
                    path.display()
                )),
            );
        }
    };
    match serde_json::from_str::<Settings>(&text) {
        Ok(settings) => (settings, None),
        Err(error) => {
            let backup = path.with_extension("json.corrupt");
            let already_saved = fs::read(&backup)
                .map(|previous| previous == text.as_bytes())
                .unwrap_or(false);
            let backed_up = already_saved || fs::copy(path, &backup).is_ok();
            let detail = if backed_up {
                format!(
                    "原文件已备份到 {}，修好它并重启应用即可恢复",
                    backup.display()
                )
            } else {
                format!("原文件未能备份，请先自行复制 {} 再修改", path.display())
            };
            (
                Settings::default(),
                Some(format!(
                    "设置文件损坏（{error}），已改用默认设置（端口回到默认端口）。{detail}"
                )),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// UI 只发送 `{port, profile}`；Tauri 用 serde_json::from_value 反序列化
    /// `settings` 参数，和这里的做法一致。
    #[test]
    fn ui_payload_deserializes() {
        let v = serde_json::json!({"port": 8080, "profile": "web"});
        let s: Settings = serde_json::from_value(v).unwrap();
        assert_eq!(s.port, 8080);
        assert_eq!(s.node_path, None);
    }

    /// 超出 u16 范围的端口会在 IPC 边界被拒绝；UI 在发送前会校验
    /// 1024–65535，因此用户会得到一条可操作的提示。
    #[test]
    fn out_of_range_port_rejected() {
        let v = serde_json::json!({"port": 70000, "profile": "web"});
        assert!(serde_json::from_value::<Settings>(v).is_err());
    }

    /// 云端套餐用量凭据不由 Shell 设置存储（设计决策：复用内核模型凭据，
    /// 工作台模型设置是唯一凭据编辑入口）。
    #[test]
    fn settings_carry_no_subscription_credentials() {
        let s: Settings = serde_json::from_value(serde_json::json!({"port": 3090})).unwrap();
        let text = serde_json::to_string(&s).unwrap();
        assert!(
            !text.contains("subscription")
                && !text.contains("api_key")
                && !text.contains("API_KEY"),
            "settings.json 不得出现任何订阅凭据字段：{text}"
        );
    }

    /// `Settings` 对外的键名是 **snake_case**。这条钉的是反方向：哪天有人给这个
    /// struct 补上 `#[serde(rename_all = "camelCase")]`，前端立刻全线读成
    /// undefined，而它同时还要按原样读写磁盘上的 settings.json——存量文件会静默
    /// 丢掉所有多词字段（`#[serde(default)]` 让它们「读得出默认值」，症状是用户
    /// 改过的端口号、预检开关无声回默认）。
    ///
    /// 2026-10-07 用户实测的「预检」开关点了没反应是这一类的镜像：前端按
    /// camelCase 读 `settings.pluginPrecheck`，拿到 undefined，而判据里
    /// 「undefined 按 true 解释」把它变成恒真。前端那一侧由 `check-invariants`
    /// 第 19 项钉，这里钉 Rust 侧不会先变。
    #[test]
    fn settings_serializes_snake_case_keys() {
        let json = serde_json::to_string(&Settings::default()).expect("Settings 一定能序列化");
        assert!(
            json.contains("\"plugin_precheck\""),
            "Settings 必须以 plugin_precheck 对外（前端照这个名字读）：{json}"
        );
        assert!(
            json.contains("\"mcode_experience\""),
            "体验开关必须以 mcode_experience 对外（前端照这个名字读）：{json}"
        );
        assert!(
            json.contains("\"grayscale_antialiasing\""),
            "灰度抗锯齿必须以 grayscale_antialiasing 对外（前端照这个名字读）：{json}"
        );
        assert!(
            json.contains("\"update_channel\""),
            "更新通道必须以 update_channel 对外（前端照这个名字读）：{json}"
        );
        for wrong in [
            "\"pluginPrecheck\"",
            "\"notifyEnabled\"",
            "\"currentInstanceId\"",
            "\"autostartKernel\"",
            "\"mcodeExperience\"",
            "\"grayscaleAntialiasing\"",
            "\"updateChannel\"",
        ] {
            assert!(
                !json.contains(wrong),
                "Settings 不该出现 camelCase 键 {wrong}——加了 rename_all？存量 settings.json 会静默读不出多词字段：{json}"
            );
        }
    }

    /// 前端下拉的取值是 `stable` / `test`，枚举序列化必须与它逐字一致。
    #[test]
    fn update_channel_serializes_as_lowercase() {
        assert_eq!(
            serde_json::to_string(&UpdateChannel::Stable).unwrap(),
            "\"stable\""
        );
        assert_eq!(
            serde_json::to_string(&UpdateChannel::Test).unwrap(),
            "\"test\""
        );
        assert_eq!(update_channel(&Settings::default()), UpdateChannel::Test);
    }
}

#[cfg(test)]
mod load_checked_tests {
    use super::*;

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "dsh-xlink-settings-{}-{}-{}",
            label,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn missing_file_is_not_a_warning() {
        let dir = temp_dir("missing");
        let (settings, warning) = load_checked(&dir);
        assert_eq!(settings.port, DEFAULT_PORT);
        assert!(warning.is_none(), "首次启动的缺文件不该报警：{warning:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn corrupt_file_is_reported_and_backed_up() {
        // P2-19：损坏的设置此前会静默回退到默认端口，用户无从得知。
        let dir = temp_dir("corrupt");
        let path = settings_file(&dir);
        std::fs::write(&path, b"{ \"port\": 3095, ").unwrap();

        let (settings, warning) = load_checked(&dir);
        let warning = warning.expect("损坏必须产生诊断");
        assert_eq!(settings.port, DEFAULT_PORT, "损坏时回退到默认设置");
        assert!(warning.contains("损坏"), "诊断要说明是损坏：{warning}");
        assert!(
            warning.contains("备份"),
            "诊断要说清原文件去哪了：{warning}"
        );
        assert!(
            dir.join("settings.json.corrupt").exists(),
            "损坏的原文件必须被备份下来"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn corrupt_file_is_not_backed_up_again_on_every_poll() {
        // `kernel::status()` 每 2.5s 轮询一次、每次都调 `load_checked`：无条件
        // `fs::copy` 会一直重写同一个备份。把备份设成只读来观测"到底有没有再写"——
        // 内容与磁盘上那份损坏文件一致时必须跳过复制（复制到只读目标会失败，
        // 于是诊断会从"已备份"变成"未能备份"）。这里不还原权限：删除只读文件
        // 取决于父目录是否可写，清理不受影响；而 `set_readonly(false)` 在 Unix 上
        // 会把文件变成人人可写，clippy 会直接拦。
        let dir = temp_dir("corrupt-once");
        let path = settings_file(&dir);
        let corrupt: &[u8] = b"{ \"port\": 3095, ";
        std::fs::write(&path, corrupt).unwrap();

        let (_, first) = load_checked(&dir);
        let first = first.expect("首次损坏必须产生诊断");
        assert!(first.contains("已备份"), "首次应真的写出备份：{first}");

        let backup = dir.join("settings.json.corrupt");
        let mut readonly = std::fs::metadata(&backup).unwrap().permissions();
        readonly.set_readonly(true);
        std::fs::set_permissions(&backup, readonly).unwrap();

        // 同一份损坏内容再读两次：都不该尝试写备份。
        for round in 1..=2 {
            let (_, warning) = load_checked(&dir);
            let warning = warning.expect("损坏依旧要产生诊断");
            assert!(
                warning.contains("已备份"),
                "第 {round} 次轮询不该重写备份（说明又执行了一次 fs::copy）：{warning}"
            );
        }
        assert_eq!(
            std::fs::read(&backup).unwrap(),
            corrupt,
            "跳过的只是重复写入，备份内容必须原样保留"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn corrupt_backup_follows_changed_content() {
        // 跳过重复写入不能变成"永远不再更新"：用户又改出一份新的损坏内容时，
        // 备份必须跟着变，否则照备份里的旧内容改不回去。
        let dir = temp_dir("corrupt-changed");
        let path = settings_file(&dir);
        std::fs::write(&path, b"{ \"port\": 3095, ").unwrap();
        let (_, warning) = load_checked(&dir);
        assert!(warning.expect("首次损坏要产生诊断").contains("已备份"));

        let changed: &[u8] = b"{ \"port\": 3096, ";
        std::fs::write(&path, changed).unwrap();
        let (_, warning) = load_checked(&dir);
        assert!(warning.expect("仍要产生诊断").contains("已备份"));
        assert_eq!(
            std::fs::read(dir.join("settings.json.corrupt")).unwrap(),
            changed,
            "损坏内容变化后备份必须跟着更新"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn valid_file_round_trips_without_warning() {
        let dir = temp_dir("valid");
        let settings = Settings {
            port: 3199,
            ..Settings::default()
        };
        save(&dir, &settings).expect("save");

        let (loaded, warning) = load_checked(&dir);
        assert_eq!(loaded.port, 3199);
        assert!(warning.is_none());
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod shell_aware_tests {
    use super::*;
    use crate::shell::paths::ShellMode;

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "dsh-xlink-settings-shell-{}-{}-{}",
            label,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn partial_settings_updates_preserve_a_concurrent_profile_change() {
        let home = temp_dir("partial-concurrency");
        let home_guard = crate::tests::scoped_xlink_home(&home);
        let mode = current_mode();
        let initial = Settings {
            profile: "old".into(),
            ..Settings::default()
        };
        save_for_shell(mode, &initial).unwrap();

        let held = crate::memory::share::lock_grants().unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let (observed_tx, observed_rx) = std::sync::mpsc::channel();
        let updater = std::thread::spawn(move || {
            update_for_shell(mode, |settings| {
                observed_tx.send(settings.profile.clone()).unwrap();
                settings.notify_enabled = Some(true);
            })
        });
        let writer = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            done_tx
                .send(crate::shell::instance::set_current_instance_id("work"))
                .unwrap();
        });
        started_rx.recv().unwrap();
        assert!(done_rx
            .recv_timeout(std::time::Duration::from_millis(100))
            .is_err());
        assert!(observed_rx
            .recv_timeout(std::time::Duration::from_millis(100))
            .is_err());
        update_for_shell(mode, |settings| settings.profile = "new-profile".into()).unwrap();
        drop(held);
        assert_eq!(
            observed_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap(),
            "new-profile"
        );
        updater.join().unwrap().unwrap();
        done_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap()
            .unwrap();
        writer.join().unwrap();

        tauri::async_runtime::block_on(async {
            crate::shell::autostart::autostart_set_kernel(true)
                .await
                .unwrap();
            crate::commands::plugin_set_precheck(false).await.unwrap();
        });
        let actual = load_for_shell(mode);
        assert_eq!(actual.profile, "new-profile");
        assert_eq!(actual.current_instance_id.as_deref(), Some("work"));
        assert_eq!(actual.notify_enabled, Some(true));
        assert_eq!(actual.autostart_kernel, Some(true));
        assert_eq!(actual.plugin_precheck, Some(false));
        drop(home_guard);
        std::fs::remove_dir_all(home).unwrap();
    }

    /// release / dev 的设置文件必须互不串写：同一目录树下两个 mode 的文件
    /// 同时存在时不会相互覆盖。
    ///
    /// P4 起改用共享 RAII `crate::tests::scoped_xlink_home`，与
    /// `plugins::TestHome` 走同一把进程级互斥锁——之前本模块自带的
    /// `ENV_LOCK` 跟 plugin 那边不互通，并行跑会同时改 DSH_XLINK_HOME
    /// 把对方覆盖。
    #[test]
    fn release_and_dev_settings_do_not_cross() {
        let home = temp_dir("shell-isolated");
        let _guard = crate::tests::scoped_xlink_home(&home);

        let release = Settings {
            port: 3190,
            ..Settings::default()
        };
        let dev = Settings {
            port: 3191,
            ..Settings::default()
        };

        save_for_shell(ShellMode::Release, &release).expect("save release");
        save_for_shell(ShellMode::Dev, &dev).expect("save dev");

        let loaded_release = load_for_shell(ShellMode::Release);
        let loaded_dev = load_for_shell(ShellMode::Dev);
        assert_eq!(loaded_release.port, 3190, "release 应保留自己的端口");
        assert_eq!(loaded_dev.port, 3191, "dev 应保留自己的端口");

        // 文件落点必须分别落在 shell/release 与 shell/dev。
        let release_path = home.join("shell").join("release").join("settings.json");
        let dev_path = home.join("shell").join("dev").join("settings.json");
        assert!(
            release_path.exists(),
            "release 设置文件应存在：{}",
            release_path.display()
        );
        assert!(
            dev_path.exists(),
            "dev 设置文件应存在：{}",
            dev_path.display()
        );

        std::fs::remove_dir_all(&home).ok();
    }

    /// 体验入口的默认值按壳模式分：没保存过时开发壳开、正式壳关；显式值
    /// 优先于模式默认，且两个模式各存各的（settings.json 本来就按模式分文件）。
    #[test]
    fn mcode_experience_default_depends_on_shell_mode() {
        let default = Settings::default();
        assert!(mcode_experience_enabled(ShellMode::Dev, &default));
        assert!(!mcode_experience_enabled(ShellMode::Release, &default));

        let explicit_off = Settings {
            mcode_experience: Some(false),
            ..Settings::default()
        };
        assert!(!mcode_experience_enabled(ShellMode::Dev, &explicit_off));

        let explicit_on = Settings {
            mcode_experience: Some(true),
            ..Settings::default()
        };
        assert!(mcode_experience_enabled(ShellMode::Release, &explicit_on));
    }

    /// 灰度抗锯齿默认关，显式开启跨重启保留；与壳模式无关。
    #[test]
    fn grayscale_antialiasing_defaults_off_and_keeps_explicit_value() {
        assert!(!grayscale_antialiasing_enabled(&Settings::default()));
        assert!(!grayscale_antialiasing_enabled(&Settings {
            grayscale_antialiasing: Some(false),
            ..Settings::default()
        }));
        assert!(grayscale_antialiasing_enabled(&Settings {
            grayscale_antialiasing: Some(true),
            ..Settings::default()
        }));
    }

    /// dev 与 release 共用 WebView2 档案，灰度偏好必须跨壳一致；旧版两份
    /// settings.json 首次读取时迁移到一份共享文件，release 的显式值优先。
    #[test]
    fn grayscale_preference_is_shared_across_shell_modes() {
        let home = temp_dir("grayscale-shared");
        let _guard = crate::tests::scoped_xlink_home(&home);
        save_for_shell(
            ShellMode::Release,
            &Settings {
                grayscale_antialiasing: Some(true),
                ..Settings::default()
            },
        )
        .expect("save release");
        save_for_shell(
            ShellMode::Dev,
            &Settings {
                grayscale_antialiasing: Some(false),
                ..Settings::default()
            },
        )
        .expect("save dev");

        assert!(
            grayscale_antialiasing_enabled(&load_for_shell(ShellMode::Dev)),
            "两份旧值冲突时 release 优先，dev 必须拿到同一个值"
        );
        assert!(
            grayscale_antialiasing_enabled(&load_for_shell_checked(ShellMode::Dev).0),
            "状态轮询读的 checked 版本也必须拿到共享值"
        );
        let shared = home.join("shell").join("webview-rendering.json");
        assert!(shared.exists(), "第一次读取应迁移出共享偏好文件");

        save_shared_grayscale_antialiasing(false).expect("save shared");
        assert!(!grayscale_antialiasing_enabled(&load_for_shell(
            ShellMode::Release
        )));
        assert!(!grayscale_antialiasing_enabled(&load_for_shell(
            ShellMode::Dev
        )));
        std::fs::remove_dir_all(home).ok();
    }

    /// 首次启动的 release 与 dev 都应该是「缺文件 = 默认 + 无警告」。
    #[test]
    fn shell_settings_missing_is_not_a_warning() {
        let home = temp_dir("shell-missing");
        let _guard = crate::tests::scoped_xlink_home(&home);

        let (release, warn_release) = load_checked_for_shell(ShellMode::Release);
        let (dev, warn_dev) = load_checked_for_shell(ShellMode::Dev);
        assert_eq!(release.port, DEFAULT_PORT);
        assert_eq!(dev.port, DEFAULT_PORT);
        assert!(warn_release.is_none(), "release 缺文件不该报警");
        assert!(warn_dev.is_none(), "dev 缺文件不该报警");

        std::fs::remove_dir_all(&home).ok();
    }

    /// 损坏备份策略与旧版一致：内容相同不重写，损坏再次发生仍备份。
    #[test]
    fn shell_settings_corrupt_backup_follows_content() {
        let home = temp_dir("shell-corrupt");
        let _guard = crate::tests::scoped_xlink_home(&home);

        let path = crate::shell::paths::shell_settings_file(ShellMode::Release);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"{ \"port\": 3192, ").unwrap();

        let (_, first) = load_checked_for_shell(ShellMode::Release);
        assert!(first.expect("首次损坏必须报警").contains("已备份"));

        let backup = path.with_extension("json.corrupt");
        let mut readonly = std::fs::metadata(&backup).unwrap().permissions();
        readonly.set_readonly(true);
        std::fs::set_permissions(&backup, readonly).unwrap();

        let (_, second) = load_checked_for_shell(ShellMode::Release);
        assert!(second.expect("损坏依旧要报警").contains("已备份"));

        std::fs::remove_dir_all(&home).ok();
    }
}
