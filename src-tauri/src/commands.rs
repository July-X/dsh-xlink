//! 支撑管理面板 UI 的 Tauri 命令。
//!
//! 所有命令都针对共享的 [`AppState`]（数据目录加上正在运行的内核子
//! 进程）以及持久化的 `settings.json` 工作。长时间运行的操作（内核
//! 安装）会放到主线程之外，并通过 `tauri::ipc::Channel` 汇报进度。

use crate::harness::official_chat::{
    brand_color_for, official_chat_layout, platform_data_store_identifier, resolved_tabs,
    OfficialChatRuntime, OFFICIAL_CHAT_BROWSER_ARGS, OFFICIAL_CHAT_REVEAL_GRACE,
    OFFICIAL_CHAT_STRIP_LABEL,
};
// 这个常量只在 macOS 上有定义（WKWebView 的 data store 标识符），而唯一
// 的使用点同样带 `#[cfg(target_os = "macos")]`。import 也必须带同一道门控：
// 无条件导入会让 Windows 侧编译期就报 E0432（2026-10-01 的 rc.2 就死在这）。
#[cfg(target_os = "macos")]
use crate::harness::official_chat::OFFICIAL_CHAT_DATA_STORE_IDENTIFIER;
use crate::harness::session_surface::{self, Kind};
use crate::kernel;
use crate::node;
use crate::plugins;
use crate::shell;
use crate::skills;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, State, Webview};
use tauri::{WebviewBuilder, WebviewUrl, WebviewWindowBuilder};
use url::Url;

use crate::diagnostics::startup_run;
use crate::harness::harness_window;
use crate::plugins::quarantine;
use crate::shell::error::AppError;
use crate::shell::process::{build_log_kind, read_tail, LogSpec};
use crate::{
    diagnostics::guard, pkg::releases::ReleaseOverview, pkg::updater, shell::settings,
    skills::skill_shadow,
};

/// 以 Tauri managed state 形式注册的共享 Shell 状态。
pub struct AppState {
    pub data_dir: PathBuf,
    pub running: Mutex<Option<Child>>,
    /// 串行化会改变内核、插件接线或工作台窗口状态的长操作，避免安装、
    /// 启动、切换和停止互相观察到半完成的文件系统状态。
    pub lifecycle: Mutex<()>,
    /// 最近一次解析到的 Node 运行时，以配置的 node 路径为键。状态轮
    /// 询每几秒就会跑一次；如果每次轮询都重新探测 `node --version`，
    /// 就会产生进程派生（Windows 上进程创建开销大），但解析结果其实
    /// 只在设置改变或机器的 Node 安装变化时才会变。
    pub node_cache: Mutex<Option<(Option<String>, node::detect::NodeInfo)>>,
    /// 工作台 webview 当前这一次加载所使用的入口 URL（含 launch token）。
    /// 「打开工作台窗口」据此判断已有窗口是否还持有有效地址：token 没变
    /// 就只把窗口带到台前，不重新导航（导航等于销毁并重建整个工作台前端
    /// 状态）。仅在内核重启签发新 token 时才需要真正跳转。
    pub harness_url: Mutex<Option<String>>,
    /// 工作台 webview 的加载观测量，看门狗逻辑见 [`crate::harness::harness_window`]。
    pub harness_page: Mutex<harness_window::HarnessPage>,
    /// 官网网页版窗口**这一次生命周期内**的页签表快照，取值见
    /// [`official_chat::resolved_tabs`]。
    ///
    /// 为什么是快照而不是每次现算：页签下标就是内容 webview 的 label
    /// （`official-chat-tab-<index>`），而条件页签的判据读的是会自己轮换的
    /// Codex 令牌。若条带渲染、内容 webview 建址与 relayout 各自现算，三者
    /// 可能落在不同的一份名单上——切到某个下标会加载出另一个站点。建窗时
    /// 求值一次、整轮复用，停靠和弹出时名单都不会漂。
    /// 下次新建会话时按当时的登录态重新求值。
    pub official_chat_tabs: Mutex<Vec<(&'static str, &'static str)>>,
    /// 官网网页版窗口的**运行时**状态：此刻该显示哪个页签、谁还在加载。
    ///
    /// 与 [`AppState::official_chat_tabs`] 分开：那份是「有哪些页签」（快照），
    /// 这份是「现在该看见哪一个」。拆开是因为前者整轮不变、后者每次切换都
    /// 变，混在一把锁里会让读页签表的调用被迫等切换。
    ///
    /// 判据与时序见 [`official_chat::OfficialChatRuntime`]。
    pub official_chat_runtime: Mutex<OfficialChatRuntime>,
    /// 后台启动（登录自启、hook 分析补启）成功却没有前端接住 report.warning
    /// 时暂存在这里；管理面板下一次 get_status 会带上它，弹完由命令清掉。
    pub pending_startup_warning: Mutex<Option<String>>,
}

/// 管理面板首次渲染所需的全部信息。
#[derive(Serialize)]
pub struct StatusView {
    /// 正在运行的 Shell 自身的版本（来自 tauri.conf.json）。
    pub shell_version: String,
    /// 在 debug 构建（`tauri dev`）下为 true。面板会用它把首列染上
    /// 鲸鱼眼红，让 dev shell 在屏幕上能一眼和已安装的 release shell
    /// 区分开。
    pub dev_build: bool,
    /// 当前 Shell 的构建模式（release / dev）。P1 之后用来替代部分场景下
    /// 含糊的"dev 文字"，明确告诉用户「这是 dsh-xlink 自己的 dev/release
    /// 构建，不影响内核数据」。UI 仍可同时使用 `dev_build` 来做色彩区分。
    pub shell_mode: crate::shell::paths::ShellMode,
    pub kernel: kernel::lifecycle::KernelStatus,
    pub node: node::detect::NodeInfo,
    pub settings: settings::Settings,
    /// 启动防护已经停用的插件。概览页据此渲染横幅，使得即便工作台
    /// 跑在安全模式下也不会对缺失的内容保持沉默。
    pub quarantined: Vec<quarantine::QuarantineItem>,
    /// 最近一次启动防护的故障（如果有）。通过 `last-incident.json`
    /// 跨 Shell 重启保留下来，因此「查看详情」在重新启动之后仍然可
    /// 用，不只限于启动命令的响应中。
    pub last_incident: Option<guard::Incident>,
    /// 专用 `official-chat` webview 窗口当前是否已注册到应用。状态
    /// 轮询以同样的 2.5s 节奏观察这个标志，让面板按钮的文案在「打
    /// 开官方对话」和「关闭官方对话」之间切换而无需额外的 IPC 往返。
    pub official_chat_open: bool,
    /// 后台成功启动留下的 warning。面板可见时弹一次，再调
    /// `clear_startup_warning` 清掉。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub startup_warning: Option<String>,
}

/// 把同步/阻塞逻辑放到阻塞线程池执行，并把两类失败折成命令层统一的
/// `Result<_, String>`：`JoinError`（任务 panic 或被取消）与业务错误。
///
/// 改用本助手之前，本文件里手工写 `spawn_blocking(...).await.map_err(|e| e.to_string())?`
/// 有 20 多处，每处的 `JoinError` 都会把 tauri 的英文 "task panicked" /
/// "task was cancelled" 直接甩到 UI 上；这里统一换成带下一步的中文文案。
pub(crate) async fn blocking<T, E>(
    f: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Result<T, String>
where
    T: Send + 'static,
    E: ToString + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|join| {
            format!(
                "后台任务异常结束（{join}）。请重试；若持续出现，请在终端用 `npm run dev` 启动以便看到完整输出"
            )
        })?
        .map_err(|e| e.to_string())
}

// 读取用于展示的定长文本文件尾部——已迁移到
// `crate::shell::process::read_tail`，以便启动防护以同样的方式读取。
///
/// 不可被 UI 吞掉的 web-app 级错误前缀。
fn app_err(data_dir: &Path, e: impl std::fmt::Display) -> String {
    format!("{e}（数据目录：{}）", data_dir.display())
}

// --- 状态 --------------------------------------------------------------------

#[tauri::command]
pub async fn get_status(
    app: AppHandle,
    state: State<'_, AppState>,
    source: Option<String>,
) -> Result<StatusView, String> {
    let data_dir = state.data_dir.clone();
    // 文件探测和端口检查在 blocking worker 上运行：如果作为同步命令，
    // 这个轮询会每几秒就霸占 Tauri 的主线程。
    blocking(move || {
        let view = crate::diagnostics::perf::collect_status(&app, &data_dir, source.as_deref());
        Ok::<_, std::convert::Infallible>(view)
    })
    .await
}

/// 通过 per-app 缓存解析 Node 运行时；只有 `node_path` 设置发生变化
/// 时才会触发一次新的探测。“帮我安装”成功后由 `install_node` 主动清缓存。
pub(crate) fn cached_node(
    state: &AppState,
    settings: &settings::Settings,
) -> node::detect::NodeInfo {
    let data_dir = state.data_dir.clone();
    let key = settings.node_path.clone();
    // 命中缓存时立刻返回；未命中则**先释放锁**再探测。
    // `node::resolve` 会派生 `node --version` 子进程（PATH + nvm + 系统位置
    // 逐个试），在持锁期间做这件事会把状态轮询里其它 `cached_node` 调用一起
    // 堵住（P2-27）。探测本身是幂等的，重复探测只是多花一次进程派生。
    {
        let guard = crate::lock(&state.node_cache);
        if let Some((cached_key, info)) = guard.as_ref() {
            if *cached_key == key {
                return info.clone();
            }
        }
    }
    let info = node::detect::resolve(settings, &data_dir);
    *crate::lock(&state.node_cache) = Some((key, info.clone()));
    info
}

#[tauri::command]
pub async fn detect_node(state: State<'_, AppState>) -> Result<node::detect::NodeInfo, String> {
    // 检测会忽略任何已配置的路径：它报告的是环境自身的探测结果，这样
    // UI 就能据它预填设置。解析过程对每个环境候选（PATH + nvm 管理的
    // 安装 + 系统位置）可能派生一个子进程——把这些进程派生放到 Tauri
    // 主线程之外。
    let data_dir = state.data_dir.clone();
    let info = blocking(move || {
        let mut s = settings::load_for_shell(settings::current_mode());
        s.node_path = None;
        Ok::<_, std::convert::Infallible>(node::detect::resolve(&s, &data_dir))
    })
    .await?;
    // 把新鲜结果写回缓存（键与 `cached_node` 一致：此时 `node_path` 视为未配置）：
    // 「检测 Node.js」是用户装好 Node 之后的第一个动作，不回写的话随后的「启动
    // 工作台」仍会命中旧的 `ok: false`（P2-8）。只在成功时写，失败结论留给下一次
    // 真实探测。
    if info.ok {
        *crate::lock(&state.node_cache) = Some((None, info.clone()));
        // MiniMax 的 Node 解析是独立进程内缓存，观测不到这次检测结果。
        kernel::mcode_service::reset_node_cache();
    }
    Ok(info)
}

/// 用户确认后的托管 Node.js 自动安装（下载官方二进制到数据目录，
/// 不扩大安装包体积）。进度经 Channel 推送；成功后清掉 per-app node
/// 缓存，让下一次 get_status 立即报告新运行时，无需重启外壳。
#[tauri::command]
pub async fn install_node(app: AppHandle, on_event: Channel<String>) -> Result<(), String> {
    let data_dir = app.state::<AppState>().data_dir.clone();
    blocking(move || -> Result<(), String> {
        let state = app.state::<AppState>();
        let _lifecycle_guard = crate::lock(&state.lifecycle);
        let logs_dir = kernel::lifecycle::logs_dir(&data_dir);
        let mut send = |msg: &str| {
            let _ = on_event.send(msg.to_string());
        };
        let installed =
            crate::node::node_install::verify_or_install(&data_dir, &logs_dir, &mut send)?;
        if installed.is_some() {
            // 用 crate::lock 而不是裸 lock()：锁被毒化时也要把缓存清掉，
            // 否则下一次 get_status 仍会报告旧的（不存在的）Node 运行时。
            *crate::lock(&state.node_cache) = None;
        }
        // 同上：MiniMax 那份缓存也要失效，否则安装成功后概览仍报未安装。
        kernel::mcode_service::reset_node_cache();
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn save_settings(
    state: State<'_, AppState>,
    settings: settings::Settings,
) -> Result<(), String> {
    let data_dir = state.data_dir.clone();
    blocking(move || -> Result<(), String> {
        let _memory_lock =
            crate::memory::share::lock_grants().map_err(|error| error.to_string())?;
        let previous = settings::load_for_shell(settings::current_mode());
        // 面板只提交 `port` 与 `profile`，其余字段（`node_path` / `pnpm_path` /
        // `npm_path`）在请求里缺失，会被 `#[serde(default)]` 填成 `None`。直接落盘
        // 等于把用户手写在 settings.json 里的 Node 路径静默清空——而托管 Node
        // 安装失败时的提示恰好让用户去改那个字段（P2-7/P1-6）。
        let settings = merge_settings(&settings, &previous);
        // 端口只在工作台停止时才能改。运行中的内核绑在它启动时那个端口上，
        // 改掉配置端口会让状态页把"运行中"读成"未运行"；用户随后点一次
        // 「启动工作台」就会在同一 data dir 上拉起第二个内核，两个内核写
        // 同一份会话日志（`seq gap` 损坏）。其余设置可以随时改。
        if settings.port != previous.port && kernel::lifecycle::workbench_running(&data_dir, &previous) {
            return Err(format!(
                "工作台正在运行，无法修改端口（当前 {}，新值 {}）。请先点击「关闭工作台」停止工作台，再回来保存设置",
                previous.port, settings.port
            ));
        }
        settings::save_for_shell(settings::current_mode(), &settings).map_err(|e| e.to_string())?;
        if settings.node_path != previous.node_path {
            // MiniMax 的 Node 缓存键也含这个设置，改路径后必须让它重新探测。
            kernel::mcode_service::reset_node_cache();
        }
        Ok(())
    })
    .await
}

/// 把面板提交的设置与磁盘上的现值合并：请求里为 `None` 的路径字段继承现值。
///
/// 语义：`None` = 这次请求没有提到该字段；`Some("")` = 显式清空。面板目前只发
/// `port` / `profile`，因此手改过 `node_path` 的用户不会再被一次「保存设置」清掉
/// （P2-7）。
fn merge_settings(
    incoming: &settings::Settings,
    previous: &settings::Settings,
) -> settings::Settings {
    settings::Settings {
        node_path: incoming
            .node_path
            .clone()
            .or_else(|| previous.node_path.clone()),
        pnpm_path: incoming
            .pnpm_path
            .clone()
            .or_else(|| previous.pnpm_path.clone()),
        npm_path: incoming
            .npm_path
            .clone()
            .or_else(|| previous.npm_path.clone()),
        port: incoming.port,
        profile: incoming.profile.clone(),
        // 通知设置由「任务通知」卡片自己的命令写入。面板的「保存设置」只发
        // 端口与 profile，因此这里与路径字段同样按「请求没提到就继承现值」
        // 处理，否则每次保存端口都会把用户打开的通知开关悄悄关掉。
        notify_enabled: incoming.notify_enabled.or(previous.notify_enabled),
        notify_away_only: incoming.notify_away_only.or(previous.notify_away_only),
        notify_sound: incoming.notify_sound.or(previous.notify_sound),
        // 预检开关同理：面板「保存设置」只发端口与 profile，不该顺手把用户
        // 关掉的安装预检重新打开。
        plugin_precheck: incoming.plugin_precheck.or(previous.plugin_precheck),
        // 本壳当前服务的实例只由 `set_default_instance` 写。与上面几个开关一起
        // 继承现值：面板保存端口时请求里没有这个字段，被 `#[serde(default)]` 填成
        // `None` 就等于把用户切好的实例悄悄退回默认。
        current_instance_id: previous.current_instance_id.clone(),
        // 登录后自动拉起工作台的开关同理：只由 `autostart_set_kernel` 写。
        autostart_kernel: incoming.autostart_kernel.or(previous.autostart_kernel),
        // 体验入口开关只由 `set_mcode_experience` 写；面板「保存配置」不发这个
        // 字段，`#[serde(default)]` 会填成 `None`，这里必须继承现值，否则每次
        // 保存端口都会把用户的选择悄悄退回「按构建模式取默认」。
        mcode_experience: incoming.mcode_experience.or(previous.mcode_experience),
        // 灰度抗锯齿同理：只由 `set_grayscale_antialiasing` 写，保存端口不能把它
        // 悄悄关掉（否则下次启动会退回 ClearType）。
        grayscale_antialiasing: incoming
            .grayscale_antialiasing
            .or(previous.grayscale_antialiasing),
        // 更新通道只由 `set_update_channel` 写；保存端口时请求里没有这个字段，
        // 不继承就会把用户的选择悄悄退回默认的测试版。
        update_channel: incoming.update_channel.or(previous.update_channel),
    }
}

/// 打开 / 关闭「安装前先做沙盒预检」。返回生效后的取值，供 UI 立即回显。
///
/// 独立命令而不是塞进 `save_settings`：预检开关属于「插件」卡片，和端口 /
/// profile 那张「设置」卡不是同一件事，混在一起会让面板的保存语义继续
/// 含糊不清。
#[tauri::command]
pub async fn plugin_set_precheck(enabled: bool) -> Result<bool, String> {
    blocking(move || {
        settings::update_for_shell(settings::current_mode(), |current| {
            current.plugin_precheck = Some(enabled);
        })?;
        Ok::<_, String>(enabled)
    })
    .await
}

/// 打开 / 关闭设置页里的 MiniMax 多内核体验入口。返回生效后的取值，供 UI
/// 立即回显。
///
/// 它只决定「界面里露不露出入口」：不安装、不启动、不停止内核，也不改动任何
/// 能力开关或授权。关掉入口不会让正在运行的工作台停下来——退出清理、错误恢复
/// 与状态跟踪仍按真实运行状态执行。
///
/// 独立命令而不是塞进 `save_settings`：体验开关即时保存，端口表单是另一颗
/// 「保存配置」按钮，两者语义不同（与 `plugin_set_precheck` 同一形状）。
#[tauri::command]
pub async fn set_mcode_experience(enabled: bool) -> Result<bool, String> {
    blocking(move || {
        settings::update_for_shell(settings::current_mode(), |current| {
            current.mcode_experience = Some(enabled);
        })?;
        Ok::<_, String>(enabled)
    })
    .await
}

/// 次级窗口（独立日志窗口）读取「体验入口是否展示」的只读入口。
///
/// 主面板从 `get_status.settings.mcode_experience` 读同一份真值；独立日志窗口
/// 没有 `get_status` 的 ACL，所以单独给一个只读命令，返回按壳模式解析后的偏好。
#[tauri::command]
pub async fn get_mcode_experience() -> Result<bool, String> {
    blocking(move || {
        let mode = settings::current_mode();
        Ok::<_, String>(settings::mcode_experience_enabled(
            mode,
            &settings::load_for_shell(mode),
        ))
    })
    .await
}

/// 打开 / 关闭「灰度抗锯齿（实验）」。返回生效后的**已保存**取值，供 UI 回显。
///
/// 偏好跨壳共享（dev 与 release 共用 WebView2 档案）；真正把
/// `--disable-lcd-text` 交给 WebView2 的是下一次启动（`shell::webview_rendering`
/// 在任何 WebView2 环境创建前读同一份设置）。当前进程的渲染不会变，所以 UI
/// 必须提示用户重启所有壳。
#[tauri::command]
pub async fn set_grayscale_antialiasing(enabled: bool) -> Result<bool, String> {
    blocking(move || {
        settings::save_shared_grayscale_antialiasing(enabled)?;
        Ok::<_, String>(enabled)
    })
    .await
}

/// 保存桌面端更新通道，返回已保存的通道供 UI 回显。
///
/// 独立命令而不是塞进 `save_settings`：更新通道是即时生效的单项偏好，
/// 端口表单是另一颗「保存端口」按钮；混在一起会让保存语义继续含糊。
#[tauri::command]
pub async fn set_update_channel(
    channel: settings::UpdateChannel,
) -> Result<settings::UpdateChannel, String> {
    blocking(move || {
        settings::update_for_shell(settings::current_mode(), |current| {
            current.update_channel = Some(channel);
        })?;
        Ok::<_, String>(channel)
    })
    .await
}

/// 把日志文件名拆成排序键 `(基名, 代次)`，用于「最新者优先」的稳定排序。
///
/// - `release-kernel-2026-09-10.log` → `("release-kernel-2026-09-10", 0)`
/// - `release-kernel-2026-09-10.1.log` → `("release-kernel-2026-09-10", 1)`
/// - 非数字后缀不算代次：`a.b.log` → `("a.b", 0)`
///
/// 代次按数值而非字符串比较，否则 `.10.log` 会排到 `.2.log` 前面。
pub fn log_sort_key(name: &str) -> (String, u32) {
    let base = name.strip_suffix(".log").unwrap_or(name);
    match base.rsplit_once('.') {
        Some((stem, tail)) if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) => {
            // 纯数字尾段当成代次；`u32` 溢出（异常长数字）时退回字符串形态，
            // 归类为「非代次」而不是 panic。
            match tail.parse::<u32>() {
                Ok(generation) => (stem.to_string(), generation),
                Err(_) => (base.to_string(), 0),
            }
        }
        _ => (base.to_string(), 0),
    }
}

/// `list_log_files` 的排序比较器：基名逆序（最新日期在前），同一基名内
/// 代次升序（`….log` → `….1.log` → `….2.log`，新 → 旧）。
pub fn compare_log_names(a: &str, b: &str) -> std::cmp::Ordering {
    let (base_a, generation_a) = log_sort_key(a);
    let (base_b, generation_b) = log_sort_key(b);
    base_b.cmp(&base_a).then(generation_a.cmp(&generation_b))
}

/// 日志文件面板页签列表中的一项。
#[derive(Serialize)]
pub struct LogFileEntry {
    /// 仅文件 basename（例如 `release-kernel-2024-01-15.log`、
    /// `release-install-0.1.0-rc.6-2024-01-15.log`）；UI 把它回传给
    /// `read_log_file`。绝不暴露绝对路径——UI 运行在沙箱化的 webview
    /// 中，不应该需要绝对路径。
    pub name: String,
    /// 文件大小（字节）；面板会把它显示在页签名旁边。
    pub size: u64,
}

/// 扫描 logs 目录，收集所有 `.log` 文件（含轮转备份）并按「最新者优先」排序。
///
/// 独立成同步函数是为了能被测试直接驱动：面板可见性完全取决于这里的扩展名
/// 过滤与排序，而 `list_log_files` 本身需要 Tauri 的 `State`，单测无法构造。
fn collect_log_entries(dir: &Path) -> std::io::Result<Vec<LogFileEntry>> {
    let entries = fs::read_dir(dir)?;
    let mut out: Vec<LogFileEntry> = entries
        .filter_map(|e| e.ok())
        .filter_map(|entry| {
            let path = entry.path();
            // 轮转备份命名成 `<base>.<n>.log`，扩展名仍是 `log`，因此这里
            // 天然收得到它们；只按扩展名判断即可，无需特判代次。
            if path.extension().and_then(|s| s.to_str()) != Some("log") {
                return None;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            Some(LogFileEntry { name, size })
        })
        .collect();

    // 排序：先按「基名」逆序，把最新的 `release-kernel-<today>.log` 排到
    // 列表头部；同一基名内再按代次升序，让同一天的日志按
    // `….log` → `….1.log` → `….2.log`（新 → 旧）排列。单纯按文件名字典序
    // 逆序会把 `.2.log` 排到 `.1.log` 前面，正好是反的。
    //
    // logs 目录目前没有任何保留策略：每个日期 × 每种 kind 最多留
    // `KERNEL_LOG_BACKUPS + 1` 代，但日期只增不减。历史上这里曾引用过一个
    // `cleanup_legacy_logs` 一次性清理函数，该函数已不存在——不要再按那个
    // 名字找清理逻辑（见台账 P2-62）。
    out.sort_by(|a, b| compare_log_names(&a.name, &b.name));
    Ok(out)
}

/// 列举 Shell 日志目录下的所有 `*.log` 文件，最新者优先。
///
/// `read_dir` 与 `metadata` 之间消失的文件会被静默跳过——安装日志会
/// 原地轮转，可能与本次扫描产生竞速。该列表涵盖 `RotatingLog` 写出
/// 的每一种「构建类型 + 名称 + 日期」组合，因此用户在面板中可以在
/// 同一份滚动里同时看到实时的内核日志以及昨天的安装尝试。
#[tauri::command]
pub async fn list_log_files(state: State<'_, AppState>) -> Result<Vec<LogFileEntry>, String> {
    let dir = kernel::lifecycle::logs_dir(&state.data_dir);
    blocking(move || collect_log_entries(&dir).map_err(|e| e.to_string())).await
}

/// 校验来自 UI 的日志文件名：必须是纯文件名（无路径分隔符、无 `..`），
/// 避免页签列表把读取或开窗引到 logs 目录之外。
///
/// 这个判据此前在三处各写了一遍（读文件、开独立窗口），改一处漏一处的风险
/// 很高（P2-28），现在只有一个实现。
fn validate_log_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains("..") {
        return Err(format!("非法的日志文件名：{name}"));
    }
    Ok(())
}

/// 读取 logs 目录下指定日志文件的尾部。
///
/// `name` 必须是纯文件名，不允许任何路径分隔符；本函数会拒绝其它形
/// 式以避免 UI 的页签列表越过 logs 目录。和启动防护读取内核日志尾部
/// （`kernel_workbench_url_from_log`）一样以 16 KiB 作为尾部上限，使面板
/// 在面对大型安装日志时仍然保持响应。
#[tauri::command]
pub async fn read_log_file(state: State<'_, AppState>, name: String) -> Result<String, String> {
    validate_log_name(&name)?;
    let logs_dir = kernel::lifecycle::logs_dir(&state.data_dir);
    let path = logs_dir.join(&name);
    if !path.starts_with(&logs_dir) {
        return Err(format!("日志路径越界：{name}"));
    }
    blocking(move || Ok::<_, std::convert::Infallible>(read_tail(&path, 16 * 1024))).await
}

/// 在操作系统文件管理器中显示 Shell 的**应用数据根目录**。
///
/// 打开的是 `paths::xlink_home()`（`~/.dsh-xlink`），不是
/// `AppState.data_dir` 那个当前实例目录（`~/.dsh-xlink/<family>/desktop/`）。
/// 2026-10-08 用户定的：那一格显示什么、这一颗按钮就打开什么，而那一格现在
/// 显示的是根——概览页要回答的是「这个应用的数据放在哪」，实例层是更细的
/// 事实，挂在 title 里就够。标签与动作指向不同目录正是上一版要避免的事。
///
/// 路径解析方式与 `lib::setup` 一致（同一个 `xlink_home()`），因此两平台都在
/// `~` 下面：macOS 的 `~/Library/Application Support` 与 Windows 的 `%APPDATA%`
/// 都已不在解析链上（见 `kernel::lifecycle::data_dir` 的注释）。
///
/// 改成走服务端（而不是让 UI 直接调 `opener.open_path`）可以绕开 opener 插件的
/// IPC scope 检查——`opener:default` 只授予 `open_url` /
/// `reveal_item_in_dir` / 默认 URL，并不包括 `open_path`。作为插件底
/// 层的 `open` crate 按平台分发：macOS 上 `open` 启动 Finder 并选中
/// 父目录中的目标项；Windows 上 `cmd /C start ""` 直接打开该目录对应
/// 的资源管理器。
#[tauri::command]
pub async fn open_data_dir(app: AppHandle) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let path = crate::shell::paths::xlink_home();
    // 根目录可能尚未创建（首装、home 权限异常等）。`open_path` 对不存在的
    // 路径只报一个含糊的错误，这里先建一次，让失败原因指向真实的 I/O 问题。
    if let Err(error) = std::fs::create_dir_all(&path) {
        return Err(format!("无法访问数据目录 {}：{error}", path.display()));
    }
    blocking(move || {
        app.opener()
            .open_path(path.to_string_lossy().into_owned(), None::<&str>)
            .map_err(|e| format!("无法打开数据目录：{e}"))
    })
    .await
}

// Global rules: these commands accept no arbitrary filesystem path. The backend resolves registered homes.
#[tauri::command]
pub async fn get_global_agents() -> Result<shell::global_agents::GlobalView, String> {
    blocking(shell::global_agents::get).await
}

#[tauri::command]
pub async fn save_global_agents(
    text: String,
    expected_revision: Option<String>,
) -> Result<shell::global_agents::GlobalView, String> {
    blocking(move || shell::global_agents::save(text, expected_revision)).await
}

#[tauri::command]
pub async fn preview_global_agents(
    family: String,
    id: String,
) -> Result<shell::global_agents::Preview, String> {
    blocking(move || shell::global_agents::preview(&family, &id)).await
}

#[tauri::command]
pub async fn resolve_global_agents_conflict(
    family: String,
    id: String,
    mode: shell::global_agents::ResolutionMode,
    expected_revision: String,
    expected_file_digest: String,
) -> Result<shell::global_agents::GlobalView, String> {
    blocking(move || {
        shell::global_agents::resolve_conflict(
            &family,
            &id,
            mode,
            expected_revision,
            expected_file_digest,
        )
    })
    .await
}

#[tauri::command]
pub async fn open_global_agents_dir(app: AppHandle) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    blocking(move || {
        let path = shell::global_agents::open_dir()?;
        app.opener()
            .open_path(path.to_string_lossy().into_owned(), None::<&str>)
            .map_err(|e| format!("无法打开全局规则目录：{e}"))
    })
    .await
}

// --- Shell 自我更新 ---------------------------------------------------------

/// 从 GitHub 检查是否有新的 Shell 发行版（手动的「检查更新」按钮）。
#[tauri::command]
pub async fn check_shell_update(app: AppHandle) -> Result<updater::ShellUpdateInfo, String> {
    updater::check(&app).await.map_err(|e| e.to_string())
}

/// 下载、校验、安装挂起的 Shell 更新，然后重启。
#[tauri::command]
pub async fn install_shell_update(
    app: AppHandle,
    state: State<'_, AppState>,
    on_event: Channel<String>,
) -> Result<(), String> {
    let data_dir = state.data_dir.clone();
    updater::install(&app, &data_dir, move |line| {
        let _ = on_event.send(line.to_string());
    })
    .await
    .map_err(|e| e.to_string())
}

/// 新版本管理面板完成首次状态刷新后调用，确认当前 Shell 已能正常运行，
/// 再回收 Windows 上被 `/UPDATE` 跳过的旧安装和 updater 临时目录。
#[tauri::command]
pub async fn confirm_shell_ready(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let data_dir = state.data_dir.clone();
    blocking(move || updater::confirm_shell_ready(&app, &data_dir).map_err(|e| e.to_string())).await
}

// --- 发行版 ------------------------------------------------------------------

/// 为更新菜单获取官方内核发行版列表，并顺带算出本机可升级到哪一版。
///
/// 组装逻辑在 `kernel::lifecycle::release_overview`：已装版本归那一侧管，
/// 「可升级到哪一版」也按本机状态算，命令层只做转发。
#[tauri::command]
pub async fn fetch_releases(state: State<'_, AppState>) -> Result<ReleaseOverview, String> {
    let data_dir = state.data_dir.clone();
    // ureq 是同步的；把这步会阻塞的 HTTPS 请求放到主线程之外。
    blocking(move || kernel::lifecycle::release_overview(&data_dir)).await
}

/// 针对已经探测好的 node（调用方缓存的 `node::NodeInfo`）来解析
/// pnpm，缺失时通过 npm 自动安装。返回 (node_path, pnpm_exe)。
pub(crate) fn promise_pnpm(
    data_dir: &Path,
    node_info: &node::detect::NodeInfo,
    mut on_progress: impl FnMut(&str),
) -> Result<(PathBuf, PathBuf), String> {
    if !node_info.ok {
        return Err(node_info.reason.clone());
    }
    let s = settings::load_for_shell(settings::current_mode());
    let node_dir = Path::new(&node_info.path)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    // 自动安装日志与安装日志一同放在 Shell 日志目录下；`run_pnpm` 使用
    // 的同一个按日轮转的 writer 会把日志追加到当天的文件里。「构建类
    // 型 + 日期」前缀让偶尔同机并存的 dev 与 release 尝试不会互相手
    // 覆。
    let logs_dir = kernel::lifecycle::logs_dir(data_dir);
    let epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let pnpm_log_spec = LogSpec::new(build_log_kind(), format!("pnpm-install-{epoch}"));
    let pnpm =
        node::detect::ensure_pnpm(&s, &node_dir, &logs_dir, &pnpm_log_spec, &mut on_progress)?;
    Ok((PathBuf::from(node_info.path.clone()), pnpm))
}

// --- 内核安装 / 切换 / 移除 ----------------------------------------------------

/// 命令边界的版本号闸门：`version` 会被当作路径段拼进 `kernels/<version>`，
/// 因此只接受 semver 形态（`.` / `..` / 路径分隔符一律拒绝，P1-7）。
///
/// `verb` 是本次操作的中文动词，`next_step` 是给用户的下一步；两者由调用点
/// 给出，这样每条命令的可见文案各自保持不变。
fn require_kernel_version(version: &str, verb: &str, next_step: &str) -> Result<(), String> {
    if !crate::shell::version::is_valid_kernel_version(version) {
        return Err(format!(
            "版本号 {version:?} 形态非法，拒绝{verb}；{next_step}"
        ));
    }
    Ok(())
}

/// 从 npm 安装指定版本的内核，期间通过事件流推送进度。
#[tauri::command]
pub async fn install_kernel(
    app: AppHandle,
    version: String,
    on_event: Channel<String>,
) -> Result<(), String> {
    // 命令边界的最后一道闸：版本号来自 UI（最终来自远端版本列表），会被拼进
    // `kernels/<version>` 与内核 stub package.json。这里拒绝一切非 semver 形态
    // 的输入，包括路径分隔符与引号。
    require_kernel_version(
        &version,
        "安装",
        "请从「内核版本」页的官方发布列表中选择版本",
    )?;
    let data_dir = app.state::<AppState>().data_dir.clone();
    let version_for_install = version.clone();
    blocking(move || -> Result<(), String> {
        let state = app.state::<AppState>();
        let _lifecycle_guard = crate::lock(&state.lifecycle);
        // 安装前主动作废 per-app node 缓存：用户可能在 GUI 启动之后才
        // 通过 nvm/brew/官方安装包等渠道装好 node，缓存键（`node_path`）
        // 没变，`cached_node` 就会继续返回旧的 `ok: false`，把安装挡在
        // `promise_pnpm` 这一步并抛出"未检测到满足 dsh 要求的 Node.js"——
        // 但实际上 pnpm 完全能跑。强制重新探测一次（成本是一次
        // `node --version`），同时把 fresh 结果回写缓存，让本轮安装
        // 结束后的 `get_status` 轮询也立刻看到正确的 Node 状态，
        // 避免关闭失败面板后又被 node 安装引导弹窗打扰一次。
        // 同样用 `crate::lock`：锁被毒化时也要清掉缓存。
        *crate::lock(&state.node_cache) = None;
        let settings = settings::load_for_shell(settings::current_mode());
        let node_info = cached_node(&state, &settings);
        let mut send = |msg: &str| {
            let _ = on_event.send(msg.to_string());
        };
        let (node_path, pnpm_exe) = promise_pnpm(&data_dir, &node_info, &mut send)?;
        // 与 `remove_version` 对齐：装内核同样会大面积改动 `kernels/` 树（一次
        // 两万多个文件），跨壳时还可能写到对方正在服务的实例上。「工作台必须已
        // 停止」那条已经放进 [`kernel::install_version`] 本身——放在那里而不是命令
        // 层，任何 caller 都绕不过去。
        let (family, instance_id) = shell::instance::resolve_default();
        shell::instance::ensure_instance_mutable(family, instance_id, "安装内核版本")?;
        // `install_version` 需要 node 可执行文件的完整路径——既用它本身
        // 在安装结束后启动 smoke-load 探针（见
        // `kernel::smoke_load_native_modules`），又把它所在目录前置到
        // 子进程的 PATH 上，这样 pnpm 的
        // `#!/usr/bin/env node` shebang 以及任何 shell-out 调
        // `node` 的 lifecycle 脚本都能解析到它，即便 GUI 进程继承
        // 到的只是 macOS .app 包那种 launchd-only PATH——这是 nvm 管
        // 理的安装里很常见的场景。
        kernel::lifecycle::install_version(
            crate::shell::instance::KERNEL_FAMILY_DSH,
            &data_dir,
            &node_path,
            &pnpm_exe,
            &version_for_install,
            |msg| send(msg),
        )
        .map_err(|e| e.to_string())?;

        complete_kernel_install(&data_dir, &version_for_install, &mut send)?;
        Ok(())
    })
    .await
}

fn complete_kernel_install(
    data_dir: &Path,
    version: &str,
    on_progress: &mut dyn FnMut(&str),
) -> Result<(), String> {
    // 装完即启用：写 active.txt，下一次启动用它。安装前置条件（工作台已停止）
    // 由 `install_version` 保证，这里的 set_active 不会被守卫拦下。
    // 安装完成后保持停止状态，由用户从「概览」页明确启动工作台。
    kernel::lifecycle::set_active(data_dir, version).map_err(|e| e.to_string())?;
    on_progress(&format!("已切换到版本 {version}"));
    Ok(())
}

#[tauri::command]
pub async fn activate_version(app: AppHandle, version: String) -> Result<(), String> {
    // 命令边界的最后一道闸（与 install_kernel 同一判据）：
    // 版本号是路径段，`".."` 之类的形态会被写进 active.txt，之后每次启动都按它
    // 去拼 `kernels/<version>/bin.js`（P1-7）。
    require_kernel_version(&version, "切换", "请从「内核版本」页的已安装列表中选择版本")?;
    let data_dir = app.state::<AppState>().data_dir.clone();
    // 接线会用 pnpm 跑插件商店；把整个切换放到主线程之外。
    blocking(move || -> Result<(), String> {
        let state = app.state::<AppState>();
        let _lifecycle_guard = crate::lock(&state.lifecycle);
        // 换版本会重跑插件接线 = 改写实例的 profile package.json。落在一个
        // 另一个壳正跑着的实例上，那边的工作台会当场崩掉（实测：dev 切内核
        // → release 工作台白屏），所以先问一句实例归谁管。
        let (family, instance_id) = shell::instance::resolve_default();
        shell::instance::ensure_instance_mutable(family, instance_id, "切换内核版本")?;
        let settings = settings::load_for_shell(settings::current_mode());
        // 换内核版本是安全网最该兜住的那一类变更：新版本 + 旧插件的组合
        // 正是"昨天还能用今天起不来"最常见的来源。打点必须在 set_active
        // **之前**——之后打就只会记下已经换过的状态。
        record_pre_change(&data_dir, &settings);
        // 切换会在下一次启动时生效，但为了避免运行中的服务与活动指针
        // 不一致，kernel::set_active 会要求工作台已经停止。
        kernel::lifecycle::set_active(&data_dir, &version).map_err(|e| e.to_string())?;
        // 重新接线插件到新活动内核（失败不阻断切换，原因进入插件卡片警告）
        let node_info = cached_node(&state, &settings);
        let _ = plugins::center::ensure_wiring_quiet(&data_dir, &settings, &node_info);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn remove_version(app: AppHandle, version: String) -> Result<(), String> {
    // 同 activate_version：`kernel::uninstall` 会对 `kernels/<version>` 直接
    // `remove_dir_all`，`".."` 会删掉整个数据目录（P1-7）。
    require_kernel_version(&version, "删除", "请从「内核版本」页的已安装列表中选择版本")?;
    let data_dir = app.state::<AppState>().data_dir.clone();
    // 对内核目录（包括 node_modules）的 remove_dir_all 在 Windows 上
    // 可能耗时数秒；绝对不能在主线程上做。
    blocking(move || {
        let state = app.state::<AppState>();
        let _lifecycle_guard = crate::lock(&state.lifecycle);
        // 与 `activate_version` 对齐：先问实例归谁管。删内核版本这条原先谁都不
        // 拦，是唯一一条会在运行中的服务旁边大面积改动 `kernels/` 树的路。
        // 「工作台必须已停止」那条已经放进 [`kernel::uninstall`] 本身——放在那里
        // 而不是命令层，任何 caller 都绕不过去。
        let (family, instance_id) = shell::instance::resolve_default();
        shell::instance::ensure_instance_mutable(family, instance_id, "删除内核版本")?;
        kernel::lifecycle::uninstall(&data_dir, &version).map_err(|e| app_err(&data_dir, e))
    })
    .await
}

#[cfg(test)]
mod settings_merge_tests {
    use super::*;

    /// P2-7：面板只提交 `port` / `profile`，合并必须保留下手改过的路径字段，
    /// 否则一次「保存设置」就把用户配置的 Node 路径静默清空。
    ///
    /// 通知开关走同一条规则：用户在「任务通知」卡片里打开的开关，不能被
    /// 面板的「保存设置」重置回默认值。
    #[test]
    fn merge_keeps_paths_the_panel_did_not_submit() {
        let previous = settings::Settings {
            node_path: Some("/opt/node/bin/node".into()),
            pnpm_path: Some("/opt/node/bin/pnpm".into()),
            npm_path: Some("/opt/node/bin/npm".into()),
            port: 3090,
            profile: "web".into(),
            notify_enabled: Some(false),
            notify_away_only: Some(false),
            notify_sound: Some(true),
            plugin_precheck: Some(false),
            current_instance_id: Some("work".into()),
            autostart_kernel: Some(true),
            mcode_experience: Some(false),
            grayscale_antialiasing: Some(true),
            update_channel: Some(settings::UpdateChannel::Test),
        };
        // 面板发来的请求：只有 port / profile，其余字段被 serde default 填成 None。
        let incoming = settings::Settings {
            node_path: None,
            pnpm_path: None,
            npm_path: None,
            port: 3100,
            profile: "dev".into(),
            ..settings::Settings::default()
        };

        let merged = merge_settings(&incoming, &previous);
        assert_eq!(merged.node_path.as_deref(), Some("/opt/node/bin/node"));
        assert_eq!(merged.pnpm_path.as_deref(), Some("/opt/node/bin/pnpm"));
        assert_eq!(merged.npm_path.as_deref(), Some("/opt/node/bin/npm"));
        assert_eq!(merged.port, 3100, "面板提交的字段必须生效");
        assert_eq!(merged.profile, "dev");
        assert_eq!(
            merged.notify_enabled,
            Some(false),
            "面板没提到的通知开关必须继承磁盘现值"
        );
        assert_eq!(merged.notify_away_only, Some(false));
        assert_eq!(merged.notify_sound, Some(true));
        assert_eq!(
            merged.plugin_precheck,
            Some(false),
            "面板没提到的预检开关必须继承磁盘现值，否则用户关掉的预检会被一次「保存设置」偷偷打开"
        );
        assert_eq!(
            merged.current_instance_id.as_deref(),
            Some("work"),
            "本壳切好的实例同样必须继承：面板保存端口时请求里没有这个字段，\
             被 serde default 填成 None 就等于把用户切到的实例悄悄退回默认"
        );
        assert_eq!(
            merged.autostart_kernel,
            Some(true),
            "「登录时启动工作台」同样必须继承：它在「后台常驻」卡片里设置，\
             而面板的「保存设置」只发端口与 profile，两者不是同一张卡"
        );
        assert_eq!(
            merged.mcode_experience,
            Some(false),
            "体验入口开关必须继承：它由 set_mcode_experience 即时写，面板「保存配置」\
             只发端口与 profile，不继承就会把用户的选择退回「按构建模式取默认」"
        );
        assert_eq!(
            merged.grayscale_antialiasing,
            Some(true),
            "灰度抗锯齿必须继承：它只由 set_grayscale_antialiasing 写，\
             面板保存端口不能把它悄悄关掉"
        );
        assert_eq!(
            merged.update_channel,
            Some(settings::UpdateChannel::Test),
            "更新通道必须继承：它只由 set_update_channel 写，\
             面板保存端口不能把它退回默认的测试版"
        );

        // 显式清空（空串）不被现值覆盖：`Some("")` 是"这次要清掉"。
        let clear = settings::Settings {
            node_path: Some(String::new()),
            ..incoming.clone()
        };
        assert_eq!(
            merge_settings(&clear, &previous).node_path.as_deref(),
            Some("")
        );
    }
}

#[cfg(test)]
mod kernel_install_tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// 装新版本必须切过去（这台机器已经有一个活动版本时也一样），
    /// 但只能写 active.txt，不能顺手把内核启动起来。
    #[test]
    fn install_completion_switches_active_version_without_starting_kernel() {
        let data_dir = std::env::temp_dir().join(format!(
            "dsh-xlink-install-completion-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let version = "0.1.2-alpha.test";
        let bin = kernel::lifecycle::kernel_dir(&data_dir, version)
            .join("node_modules/@deepseek-ai/dsh/lib/bin.js");
        fs::create_dir_all(bin.parent().expect("kernel bin parent")).expect("create kernel");
        fs::write(&bin, b"// test kernel").expect("write kernel marker");
        settings::save(
            &data_dir,
            &settings::Settings {
                port: 0,
                ..settings::Settings::default()
            },
        )
        .expect("write settings");
        // 装第二个版本时机器上已有活动版本：新版本必须取代它。
        kernel::lifecycle::write_active(&data_dir, Some("0.1.1-alpha.test")).expect("seed active");

        let mut progress = |_message: &str| {};
        let result = complete_kernel_install(&data_dir, version, &mut progress);
        let active = kernel::lifecycle::read_active(&data_dir);
        let port_open = kernel::lifecycle::port_open(0);
        let pid_file_exists = data_dir.join("kernel.pid").is_file();
        fs::remove_dir_all(&data_dir).expect("remove test data");

        result.expect("complete install");
        assert_eq!(
            active.as_deref(),
            Some(version),
            "装完的新版本必须成为活动版本"
        );
        assert!(
            !port_open,
            "install completion must leave the kernel stopped"
        );
        assert!(
            !pid_file_exists,
            "install completion must not register a kernel process"
        );
    }
}

// --- 内核生命周期 -----------------------------------------------------------

/// 把新内核句柄放进槽位，并**显式回收**被替换掉的旧句柄。
///
/// `Option::replace` 会直接把旧 `Child` 丢掉，而 `std::process::Child` 的 `Drop`
/// 不会 `wait` —— 在 Unix 上那个已经退出的子进程就成了僵尸，一直挂在进程表里
/// 直到壳退出（`kernel_running` 只在句柄仍被用到时才会顺手 `try_wait`，不能
/// 指望它兜底）。
///
/// 旧句柄仍在运行时**不杀它**（它可能正服务着用户的会话），但也绝不能把句柄
/// 丢掉了事：交给一个后台线程 `wait`，让它在自己退出时被回收，同时把这件事
/// 报给调用方 —— 同一个 data dir 上不该同时存在两个内核。
fn replace_child_slot(slot: &Mutex<Option<Child>>, child: Child) -> Option<String> {
    let previous = crate::lock(slot).replace(child);
    let mut previous = previous?;
    match previous.try_wait() {
        // `try_wait` 对已退出的子进程就是一次 `waitpid`：拿到状态即已回收。
        Ok(Some(_)) => None,
        Ok(None) => {
            let pid = previous.id();
            std::thread::spawn(move || {
                let _ = previous.wait();
            });
            Some(format!(
                "上一个内核进程（pid {pid}）仍在运行，已交给后台线程等待其退出；\
                 同一数据目录下不应同时存在两个内核，请确认是否有残留进程"
            ))
        }
        Err(error) => Some(format!("回收上一个内核句柄失败：{error}")),
    }
}

/// 为成功启动的内核子进程做注册：记录其 pid 与启动端口以便后续重启后的 Shell
/// 回收，并把句柄保存在应用状态中。
///
/// 端口必须一起记（P2-1）：只凭 pid 无法区分「这还是我们那个内核」与「OS 把同一
/// 个 pid 复用给了另一个 dsh 内核」，后者会让「关闭工作台」误杀别的实例。
///
/// 返回值是「句柄槽位里原来那个内核还活着」这类非致命异常：写 stderr 只进日志
/// 文件，用户看不到，而两个内核同时占着同一个数据目录是需要人去处理的事，
/// 因此调用方要把它放进 `StartReport` 让面板提示（见 `start_kernel`）。
pub(crate) fn register_child(
    state: &AppState,
    data_dir: &Path,
    port: u16,
    child: Child,
) -> Option<String> {
    kernel::lifecycle::write_pid(data_dir, child.id(), port);
    replace_child_slot(&state.running, child)
}

/// 为刚启动成功的内核挂上后台退出看护：进程意外消失且账本没有预期退出标记时，
/// 沿用现有 `Incident` / `harness-fault` 机制上报崩溃；主动停止 / 退出 / 重启
/// 会先写预期标记，看护自行退出，不产生崩溃报告。
pub(crate) fn spawn_kernel_exit_watcher(
    app: &AppHandle,
    data_dir: &Path,
    family: &str,
    instance_id: &str,
) {
    let Some(record) = kernel::lifecycle_state::read_record(family, instance_id) else {
        return;
    };
    let liveness: fn(u32, u16) -> kernel::lifecycle_state::Liveness =
        if family == shell::instance::KERNEL_FAMILY_MCODE {
            kernel::lifecycle::process_liveness
        } else {
            kernel::lifecycle::dsh_kernel_liveness
        };
    let app_handle = app.clone();
    let data_dir = data_dir.to_path_buf();
    let family_owned = family.to_string();
    let instance_owned = instance_id.to_string();
    kernel::lifecycle_state::spawn_watcher(
        family,
        instance_id,
        &record.launch_nonce,
        record.pid,
        record.port,
        liveness,
        move |record| {
            let log_path = kernel::lifecycle::current_kernel_log_path(
                &data_dir,
                &family_owned,
                &instance_owned,
            );
            let incident = guard::report_kernel_crash(
                &data_dir,
                &family_owned,
                &instance_owned,
                &record,
                &log_path,
                true,
            );
            if let Some(window) = app_handle.get_window("main") {
                let _ = window.emit("harness-fault", &incident);
            }
        },
    );
}

/// 在启动防护下启动当前活动的内核。幂等：如果端口已经有应答则返回
/// 一份 no-op 报告。
///
/// 防护会一直监听派生出的进程直至端口就绪；发生启动失败时，它会基于
/// 内核日志把崩溃归因到已安装的插件，隔离可疑项（必要时隔离所有第
/// 三方插件），在两次尝试之间重新接线，并无论如何都上报一份
/// [`guard::Incident`]，让 UI 能询问用户保留或移除哪些项。进度消息通
/// 过 `on_event` 流式推送，因为受防护的重试里会包含 pnpm 步骤，最坏
/// 情况下可能耗时几分钟。
#[tauri::command]
pub async fn start_kernel(
    app: AppHandle,
    on_event: Channel<String>,
) -> Result<guard::StartReport, String> {
    let data_dir = app.state::<AppState>().data_dir.clone();
    let handle = app.clone();
    // 接线和子进程派生都是阻塞的（pnpm、进程创建）；把它们放到 blocking
    // worker 上，而不是 Tauri 的主线程。
    let result = blocking(move || -> Result<guard::StartReport, String> {
        let mut send = |msg: &str| {
            let _ = on_event.send(msg.to_string());
        };
        start_kernel_blocking(&app, &data_dir, &mut send)
    })
    .await;
    // 内核没起来 ⇒ 收掉加载态窗口。它一直停在「内核启动中」就是骗人：失败
    // 原因由面板的事故面板与事件日志给出。
    if !result.as_ref().is_ok_and(|report| report.running) {
        harness_window::close_loading(&handle, "内核未能启动");
    }
    result
}

/// 启动内核的实际主体。**不接 Channel**，由调用方决定进度消息去哪。
///
/// 抽出这一层是为了登录自启：那是壳自己在 `setup` 里发起的（用户不开面板，
/// 没人能消费进度流），拿不到也不该伪造一个 Channel——`Channel` 的存在意义
/// 是把进度推到某个前端，而自启那一刻没有任何前端在场。进度改落 stderr，
/// 出问题时进日志文件，够排查。
pub(crate) fn start_kernel_blocking(
    app: &AppHandle,
    data_dir: &Path,
    send: &mut dyn FnMut(&str),
) -> Result<guard::StartReport, String> {
    {
        let state = app.state::<AppState>();
        let _lifecycle_guard = crate::lock(&state.lifecycle);
        let settings = settings::load_for_shell(settings::current_mode());
        // 内核启动**前**把 ui-theme 钉成 system：页面只在 system 档才吃壳下发的
        // 原生外观。启动后再写只能等 HMR 热加载（1–2 秒），首轮切档会明显偏慢，
        // 热加载没跟上时整轮切档都不生效。
        crate::shell::appearance::ensure_workbench_theme_follows_shell();
        let (family, instance_id) = shell::instance::resolve_default();
        // 运行记录从**解析实例之后**才开：Node 探测与 pnpm 解析仍在前面，
        // 那两步也要进时间线，所以记录本身要更早开，只是它的 family /
        // instance 需要先解析一次。这里复用同一次解析，不重复走注册表。
        let kernel_version = crate::kernel::lifecycle::read_active(data_dir).unwrap_or_default();
        // 在 Node 探测之前先对账上一轮启动凭据：即便 Node 缺失导致启动提前失败，
        // 上轮崩溃的 ledger 也会被清理，pending 崩溃事故会附到下面的失败事故里。
        let _ = guard::reconcile_previous_launch(data_dir, family, instance_id);
        let mut recorder = startup_run::begin(
            send,
            family,
            instance_id,
            &kernel_version,
            &settings.profile,
            data_dir,
        );
        let node_info = startup_run::resolve_node(send, &mut recorder, &state, &settings)?;
        let node_path = PathBuf::from(node_info.path.clone());
        let pnpm = std::cell::OnceCell::new();
        let resolve_pnpm = |progress: &mut dyn FnMut(&str)| {
            pnpm.get_or_init(|| {
                let (_, exe) = promise_pnpm(data_dir, &node_info, &mut *progress)?;
                progress("已准备 pnpm");
                Ok(exe)
            })
            .clone()
            .map_err(crate::shell::error::AppError::Plugin)
        };
        let mut deps = guard::GuardDeps {
            data_dir,
            settings: &settings,
            node_path: &node_path,
            resolve_pnpm: &resolve_pnpm,
            family,
            instance_id,
            // 看护把每次尝试的阶段推进写进同一条时间线。
            observer: Some(&mut startup_run::WatchObserver::new(&mut recorder)),
        };
        let (mut report, child) = guard::guarded_start(&mut deps, send);
        let started_dsh = child.is_some()
            && report.running
            && report.incident.is_none()
            && family == shell::instance::KERNEL_FAMILY_DSH;
        if !report.running {
            // 启动失败 / 被取消：回收本轮可能已经起过的桥；仍在运行的内核不会
            // 走到这里（running=true 时保留桥与其凭据）。
            crate::plugins::builtin::bridge::shutdown(&crate::plugins::builtin::bridge::scope_key(
                family,
                instance_id,
            ));
        }
        // 壳在启动途中开始退出：看护返回的是「取消」而不是失败。不能按
        // `finish` 的 (None, false) 兜底记成 `inconclusive`（证据不足）——
        // 运行记录里已有专门的 `canceled` 语义与前端文案。
        let canceled = crate::shell::shutdown::is_shutting_down()
            && !report.running
            && report.incident.is_none();
        startup_run::flush(send, &mut recorder);
        startup_run::after_started(app, &state, data_dir, settings.port, child, &mut report);
        startup_run::record_good_snapshot(
            send,
            &mut recorder,
            &report,
            data_dir,
            family,
            instance_id,
            &settings.profile,
            settings.port,
        );
        if canceled {
            startup_run::finish_canceled(&mut recorder, &mut report, "壳正在退出，已取消本次启动");
        } else {
            startup_run::finish(
                &mut recorder,
                &mut report,
                data_dir,
                family,
                instance_id,
                settings.port,
            );
        }
        if started_dsh {
            crate::plugins::builtin::upstream::schedule_check(family, instance_id);
        }
        if report.running {
            remember_startup_warning(app, report.warning.as_deref());
            // 成功启动统一收尾：清掉 last-incident（旧崩溃/旧启动失败），并把本轮
            // 应展示的崩溃事故只提示一次。带 recovered 事故的启动已由 guard 把
            // pending 崩溃摘要附到 recovered 事故上并静默消费 pending，这里不重复消费。
            if report.incident.is_none() {
                if let Some(incident) = startup_run::consume_crash_on_success(data_dir) {
                    if let Some(window) = app.get_window("main") {
                        let _ = window.emit("harness-fault", &incident);
                    }
                }
            }
        }
        Ok(report)
    }
}

/// 成功启动的 warning 先放进共享状态：登录自启、hook 分析补启没有前端能
/// 直接接住 report，管理面板下一次可见时再从 get_status 里补弹一次。
fn remember_startup_warning(app: &AppHandle, warning: Option<&str>) {
    if let Some(state) = app.try_state::<AppState>() {
        *crate::lock(&state.pending_startup_warning) = warning.map(str::to_string);
    }
}

/// 面板已经展示过这条启动 warning：只清同一段文案，避免轮询反复弹。
#[tauri::command]
pub fn clear_startup_warning(state: State<'_, AppState>, warning: String) {
    let mut pending = crate::lock(&state.pending_startup_warning);
    if pending.as_deref() == Some(warning.as_str()) {
        *pending = None;
    }
}

/// 停止内核并关闭工作台窗口，让 UI 的「关闭工作台」能拆掉整个工作台，
/// 而不是留下一个死掉的 webview。如果 Shell 在派生该内核之后又重启
/// 过，内存中的子进程句柄已经不在了，但 pid 文件里还记录着要回收的
/// 进程。
///
/// 工作台窗口的系统关闭按钮（macOS 交通灯红灯 / Windows ×）始终可
/// 用，用户随时可以自己收起窗口——内核与进行中的任务继续在后台运
/// 行，随时可经「打开工作台窗口」重新打开，所以收起窗口不会打断用
/// 户的会话。拆掉整个工作台的唯一路径是这条命令：窗口走
/// `destroy()`——强制让系统关掉窗口，而不理会窗口是否可关闭——内核
/// 随之在下面停止。
///
/// **停止语义（FIX-04）**：只有确认进程（及受管后代）退出才清理 Child 槽位、
/// pid 记录与桥接代次；`StillAlive` / `Unknown` 把 Child 放回槽位、保留 pid
/// 记录与桥，下一次「关闭工作台」还能接着重试，而不是因为句柄已经没了就
/// 误报成功。所有等待都有上界（`stop` 与 `wait_pid_identity` 内部封顶）。
#[tauri::command]
pub async fn stop_kernel(app: AppHandle) -> Result<(), String> {
    let data_dir = app.state::<AppState>().data_dir.clone();
    // 通知相关的收尾要用到 AppHandle，而下面的 `blocking` 会把 `app`
    // 移进闭包，因此先留一份句柄。
    let handle = app.clone();
    // kernel::stop 会等待子进程退出（最多等满它的 kill 超时），把这
    // 段等待放到主线程之外。失败要在通知收尾之后如实上报，因此先接住结果。
    let stop_result = blocking(move || -> Result<(), String> {
        let state = app.state::<AppState>();
        let _lifecycle_guard = crate::lock(&state.lifecycle);
        let _ = harness_window::close_surface(&app);
        let (family, instance_id) = shell::instance::resolve_default();
        let current = settings::load_for_shell(settings::current_mode());
        let mut failure: Option<String> = None;
        let mut had_child = false;
        {
            let mut guard = crate::lock(&state.running);
            if let Some(mut child) = guard.take() {
                had_child = true;
                let pid = child.id();
                let port = kernel::lifecycle::read_pid_record(&data_dir)
                    .filter(|record| record.pid == pid)
                    .and_then(|record| record.port)
                    .unwrap_or(current.port);
                // 主动停止是预期 teardown：优先用自有 Child 的 try_wait 判活；
                // 只有查询失败才回退 pid 身份探测（要明确 Alive），避免
                // 「Alive 后立刻退出」的竞态把真实崩溃写成预期退出。
                let alive = kernel::lifecycle_state::stop_target_alive(&mut child, || {
                    kernel::lifecycle::dsh_kernel_liveness(pid, port)
                });
                let marked = alive
                    && kernel::lifecycle_state::mark_expected_exit(
                        family,
                        instance_id,
                        Some(pid),
                        kernel::lifecycle_state::ExpectedExitReason::UserStop,
                    );
                let outcome = kernel::lifecycle::stop_with_expected_exit(
                    family,
                    instance_id,
                    pid,
                    marked,
                    || {
                        let outcome = kernel::lifecycle::stop(&mut child);
                        outcome.failure(pid).map_or(Ok(()), Err)
                    },
                );
                if let Err(message) = outcome {
                    // 停止失败（StillAlive / Unknown）：helper 已回滚预期标记；
                    // 保留句柄重试，仍在跑的内核随后若真的崩溃仍必须按意外退出上报。
                    failure = Some(message);
                    *guard = Some(child);
                }
            }
        }
        if !had_child {
            // 内存句柄不在（壳重启过 / pid 文件是唯一线索）时按 pid 记录回收。
            // 端口不是判据：内核可能绑在用户改端口之前那个端口上，所以先用
            // pid 文件；记录缺失才用配置端口反查监听者。`stop_tracked_pid`
            // 内部会做四态身份校验，pid 被复用给无关进程时是 no-op。
            let tracked = match kernel::lifecycle::read_pid_record(&data_dir) {
                Some(record) => Some((record.pid, record.port)),
                None => kernel::lifecycle::workbench_pid(&data_dir, &current)
                    .map(|pid| (pid, Some(current.port))),
            };
            if let Some((pid, port)) = tracked {
                let marked = kernel::lifecycle::mark_expected_exit_if_kernel(
                    family,
                    instance_id,
                    pid,
                    port,
                    kernel::lifecycle_state::ExpectedExitReason::UserStop,
                );
                let outcome = kernel::lifecycle::stop_with_expected_exit(
                    family,
                    instance_id,
                    pid,
                    marked,
                    || {
                        let outcome = kernel::lifecycle::stop_tracked_pid(pid, port);
                        outcome.failure(pid).map_or(Ok(()), Err)
                    },
                );
                failure = outcome.err();
            }
        }
        if let Some(message) = failure {
            // 保留 pid 记录与桥：它们是下一次停止 / 恢复的依据。状态已经
            // 收敛到「仍未确认停止」，但把原因如实报给 UI。
            return Err(message);
        }
        // 只有确认进程及受管后代退出后才清理记录与桥。
        kernel::lifecycle::clear_pid(&data_dir);
        crate::plugins::builtin::bridge::shutdown(&crate::plugins::builtin::bridge::scope_key(
            family,
            instance_id,
        ));
        Ok(())
    })
    .await;

    // 内核没了，事件流也就没有意义：停掉订阅线程，并把它那一份未读摘掉
    // （残留的数字会指向一个已经不存在的工作台）。只清 DSH 来源——MiniMax
    // 的未读是另一个工作台的账，停 DSH 不该替用户读过它。
    crate::notify::task::stop_watcher();
    crate::notify::task::mark_kernel_read(&handle, crate::notify::task::TaskKernel::Dsh);
    stop_result
}

/// 任务完成通知的当前状态（未读数、最近完成记录、订阅是否在线）。
///
/// 走 `spawn_blocking`：读设置文件是磁盘 IO，而状态命令由面板按秒级轮询，
/// 不该占住主线程（AGENTS.md 的实现约定）。
#[tauri::command]
pub async fn notification_status(
    app: AppHandle,
) -> Result<crate::notify::task::NotificationStatus, String> {
    blocking(move || Ok::<_, std::convert::Infallible>(crate::notify::task::status(&app))).await
}

/// 全部标记为已读：未读计数清零，macOS Dock / Windows 任务栏的数字角标摘掉。
#[tauri::command]
pub async fn notification_mark_read(
    app: AppHandle,
) -> Result<crate::notify::task::NotificationStatus, String> {
    let handle = app.clone();
    blocking(move || Ok::<_, std::convert::Infallible>(crate::notify::task::mark_all_read(&handle)))
        .await
}

/// 保存任务通知的三个开关。其余设置原样保留。
#[tauri::command]
pub async fn notification_save_settings(
    app: AppHandle,
    enabled: bool,
    notify_away_only: bool,
    sound: bool,
) -> Result<crate::notify::task::NotificationStatus, String> {
    let handle = app.clone();
    blocking(move || crate::notify::task::save_settings(&handle, enabled, notify_away_only, sound))
        .await
}

/// 发一条测试通知，用于确认系统通知权限与通路可用。
///
/// 失败信息（例如 macOS 上未打包的 dev 构建、Windows 上未安装的构建）会
/// 通过返回状态里的 `lastError` 交给面板显示，而不是静默失败。
///
/// 面板侧只在 dev 构建里显示这个按钮（正式版用户不需要凭空造一条未读）；
/// 命令本身保持在 ACL 白名单里，方便 dev 构建与排障使用。
#[tauri::command]
pub async fn notification_test(
    app: AppHandle,
) -> Result<crate::notify::task::NotificationStatus, String> {
    let handle = app.clone();
    blocking(move || Ok::<_, std::convert::Infallible>(crate::notify::task::send_test(&handle)))
        .await
}

/// 试听提示音：只播放一声系统提示音，不动未读、角标与通知气泡。
///
/// 刻意**不**走 `spawn_blocking`：两个平台的播放接口都是"交给系统后立即返回"
/// 的非阻塞调用，不涉及进程、网络或目录树（AGENTS.md 的实现约定）。
#[tauri::command]
pub fn notification_test_sound() -> Result<(), String> {
    crate::notify::task::play_test_sound()
}

/// 接收来自 harness webview 的一次性健康报告，并按当前内核日志对其进
/// 行归因。返回的故障也会发送给管理面板，这样空白页面不会再无声失
/// 败。
#[tauri::command]
pub async fn report_harness_fault(
    app: AppHandle,
    webview: Webview,
    kind: String,
    message: String,
    stack: String,
    page_url: String,
) -> Result<guard::Incident, String> {
    if webview.label() != "harness" {
        return Err(String::from("工作台自检只能由 harness 窗口报告"));
    }
    let kind = bounded_health_text("类型", kind, 80, true)?;
    // `slot-assembly` 是客户端模块装配未就绪（内核渲染器的槽位不变量），页面
    // 在上报之后会自己重载一次。归因仍按证据走内核（`guard.rs` 的
    // `SLOT_PHRASES`），但管理面板只上横幅不弹面板——工作台会自己回来。
    // 同一条证据若在额度用掉之后再次上报，页面会改用 `runtime-error` 弹面板。
    if !matches!(
        kind.as_str(),
        "blank" | "runtime-error" | "unhandled-rejection" | "bundle-load-failure" | "slot-assembly"
    ) {
        return Err(String::from("工作台自检类型无效，请重新打开工作台"));
    }
    let message = bounded_health_text("错误信息", message, 2_000, true)?;
    let stack = bounded_health_text("错误堆栈", stack, 8_000, false)?;
    let page_url = bounded_health_text("页面地址", page_url, 1_000, false)?;
    let report = guard::HealthReport {
        kind,
        message,
        stack,
        page_url,
    };
    // 换窗口要用 AppHandle，而下面那个 blocking 闭包按值收走了它——留一份给响应
    // 回来之后的那一步。
    let recreate_app = app.clone();
    let data_dir = app.state::<AppState>().data_dir.clone();
    let incident = blocking(move || -> Result<guard::Incident, String> {
        let state = app.state::<AppState>();
        let _lifecycle_guard = crate::lock(&state.lifecycle);
        let (family, instance_id) = shell::instance::resolve_default();
        let incident = guard::diagnose_runtime(&data_dir, family, instance_id, report);
        if let Some(window) = app.get_window("main") {
            let _ = window.emit("harness-fault", &incident);
        }
        Ok(incident)
    })
    .await?;
    // **响应回去之后**再问要不要换窗口：要拆掉的正是发起这次 IPC 的那个 webview，
    // 在它的响应还没回去时就拆，等于让这次调用回不去。证据不必另外留一份——
    // `Incident` 自带那份 `health`，判据与动作都在 harness_window 里。
    if let Some(health) = &incident.health {
        harness_window::recreate_after_fault(&recreate_app, health);
    }
    Ok(incident)
}

fn bounded_health_text(
    field: &str,
    value: String,
    max_chars: usize,
    required: bool,
) -> Result<String, String> {
    let value = value.trim().to_string();
    if required && value.is_empty() {
        return Err(format!("工作台自检的{field}不能为空"));
    }
    if value.chars().count() > max_chars {
        return Err(format!("工作台自检的{field}过长，请重新打开工作台"));
    }
    Ok(value)
}

///
/// 该命令在 blocking worker 上读取配置并探测端口。Webview 的创建仍然
/// 在一个新的 OS 线程上进行：在 Tauri 命令里同步构造 window 在
/// Windows 上可能死锁，把 builder 排除在 async executor 之外在所有平台
/// 上都更安全。
///
/// 窗口不再设置 `closable(false)`：macOS 交通灯与 Windows 关闭按钮保
/// 持可用，用户随时可以自己收起工作台窗口，内核与任务继续在后台运
/// 行，「打开工作台窗口」可随时重新打开。「关闭工作台」则经
/// `stop_kernel` 用 `destroy()` 强制拆窗口并停止内核。
/// 打开 dsh web 工作台窗口。原生标题栏保持 macOS / Windows / Linux 标
/// 准的窗口装饰，而不是用 Overlay，这样系统级的拖动 / 调整大小 / 双
/// 击最大化可以稳定工作（通过 `start_dragging` IPC 的 WKWebView 拖动
/// 区域路径在 Tauri 2.11.5 那版上表现不稳；当前栈是 2.13.1）。标题栏静态品牌条带由 Shell 端而非内
/// 核的 `packages/client/web/src/base.css` 拥有，通过
/// `initialization_script(titlebar-pulse.js)` 注入；脚本只创建静态 `<style>` 节点，
/// 不运行常驻 CSS 动画，避免流式会话更新时 WKWebView 持续布局和合成。规则带有
/// `!important`，使得无论内核版本是什么、也不论本脚本和工作台自身样式表的加载顺序，
/// Shell 的覆盖都能胜出。第二个
/// 注入脚本（`pullstring-launcher.js`）渲染一个浮在工作台左上角的拉
/// 绳小台灯；拉动它会调用 [`focus_main_shell`] 把管理窗口提到当前桌
/// 面之上。
/// 解析工作台 webview 应该加载的 URL，优先使用内核自带的 launch-token
/// URL。
///
/// 0.1.2-alpha.1 起的内核在 browser 入口前加上一个进程级的 launch
/// token（`dsh-client-connection` BrowserAuth）：`/?token=` 用来签发
/// 会话 cookie，裸的根请求会得到 401。token 的唯一出处就是内核启动时
/// 输出的 `dsh web: http://127.0.0.1:<port>/?token=…` 这一行，Shell
/// 会把它捕获到当天的内核日志中。每次内核重启都会追加新的一行。
///
/// 当天日志可能还保留着上一个进程的 token；仅取最后一条日志行会在新进程
/// 写出 URL 前选中旧 token，WebView 随后收到 401 并停在白屏。每个候选地址
/// 都必须先通过 loopback HTTP 探针：token 地址应返回 303，旧版内核的裸地址
/// 应返回 2xx。这样既等待当前进程的 token，也保留旧版内核的兼容路径。
/// 从当天内核日志里取出最后一条 launch-token 入口 URL（不做 HTTP 探针）。
/// 「窗口已存在」的快路径用它来比对 token 是否变化：这只是一次日志尾读，
/// 不会像 [`kernel_workbench_url`] 那样等待日志里的新入口。
///
/// 对 crate 内公开：`notify` 的事件订阅线程要用同一个 token 走一次
/// `GET /?token=…` 换取认证 cookie，才能以"另一个客户端"的身份连上内核的
/// `/api/remote.mux`。
pub(crate) fn kernel_workbench_url_from_log(
    data_dir: &std::path::Path,
    family: &str,
    instance_id: &str,
    port: u16,
) -> Option<String> {
    let tail = read_tail(
        &kernel::lifecycle::current_kernel_log_path(data_dir, family, instance_id),
        16 * 1024,
    );
    let needle = format!("http://127.0.0.1:{port}/?token=");
    let start = tail.rfind(&needle)?;
    let rest = &tail[start + needle.len()..];
    let token = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .map_or(rest, |end| &rest[..end]);
    if token.is_empty() {
        return None;
    }
    Some(format!("{needle}{token}"))
}

fn kernel_workbench_url(data_dir: &std::path::Path, port: u16) -> Result<String, String> {
    const PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(400);
    // 端口监听只说明 webServer 起来了；`dsh web:` 的带 token 地址要等插件
    // loader.await() 和启动审计结束，可选插件自身就可能耗 10 秒。10 秒的等待
    // 会在这段正常启动审计中先超时，留下一个「内核启动中」的加载窗。
    // shortcut: 60 秒仍覆盖不了正常 loader/审计时，升级为直接等入口 URL 事件。
    const URL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
    const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);
    let (family, instance_id) = shell::instance::resolve_default();

    let fallback = format!("http://127.0.0.1:{port}");
    let deadline = std::time::Instant::now() + URL_TIMEOUT;
    loop {
        if let Some(candidate) = kernel_workbench_url_from_log(data_dir, family, instance_id, port)
        {
            if workbench_url_responds(&candidate, PROBE_TIMEOUT) {
                return Ok(candidate);
            }
        }

        // 没有 token 的旧版内核仍接受裸地址；对 alpha.1 来说这里会返回
        // 401，因此不能把它当成当前地址，而要继续等新的 token 日志。
        if workbench_url_responds(&fallback, PROBE_TIMEOUT) {
            return Ok(fallback);
        }
        if std::time::Instant::now() >= deadline {
            return Err(format!(
                "无法确认内核工作台地址，请打开日志后重试（日志：{}）",
                kernel::lifecycle::current_kernel_log_path(data_dir, family, instance_id).display()
            ));
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// 只检查工作台入口的响应状态，不跟随 303。使用独立的无 cookie agent，
/// 探针不会把认证状态留给真正的工作台 webview。
fn workbench_url_responds(url: &str, timeout: std::time::Duration) -> bool {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .new_agent();
    let Ok(response) = agent.get(url).call() else {
        return false;
    };
    let status = response.status().as_u16();
    (200..300).contains(&status) || (300..400).contains(&status)
}

/// 端口上有一个**已确证不是内核**的监听者时，返回拒绝打开工作台的理由。
///
/// 只在 [`kernel::ListenerIdentity::NotKernel`] 时拒绝：端口被无关程序占用时
/// 打开工作台会把那个程序当成工作台显示出来（P2-6 的残留）。身份未知
/// （端口空闲、查不到 pid、命令行读不出来）时返回 `None` 保持原有宽松行为——
/// 收紧到 Unknown 会让「内核在跑但 pid 反查失败」的正常场景打不开工作台，
/// 那是比误开一个网页严重得多的回归。
fn harness_port_conflict(
    port: u16,
    identity: kernel::lifecycle::ListenerIdentity,
) -> Option<String> {
    match identity {
        kernel::lifecycle::ListenerIdentity::NotKernel => Some(format!(
            "端口 {port} 被另一个程序占用，它不是 dsh 内核。\
             请先结束占用该端口的程序，或在「设置」里换一个端口后重试"
        )),
        kernel::lifecycle::ListenerIdentity::Kernel
        | kernel::lifecycle::ListenerIdentity::Unknown => None,
    }
}

#[tauri::command]
pub async fn open_harness(app: AppHandle) -> Result<(), String> {
    let handle = app.clone();
    let result = open_harness_blocking(app).await;
    if result.is_err() {
        let _ = blocking(move || -> Result<(), String> {
            let settings = settings::load_for_shell(settings::current_mode());
            if kernel::lifecycle::port_open(settings.port) {
                harness_window::close_loading(&handle, "无法打开工作台");
            }
            Ok(())
        })
        .await;
    }
    result
}

async fn open_harness_blocking(app: AppHandle) -> Result<(), String> {
    let data_dir = app.state::<AppState>().data_dir.clone();
    blocking(move || -> Result<(), String> {
        let started = std::time::Instant::now();
        let state = app.state::<AppState>();
        let _lifecycle_guard = crate::lock(&state.lifecycle);
        let settings = settings::load_for_shell(settings::current_mode());
        if !kernel::lifecycle::port_open(settings.port) {
            // **这里不收加载态窗口**：内核可能正在启动（用户刚点完「工作台」，
            // 而通知横幅 / 任务栏图标也会走到这条命令）。端口已开却仍打不开
            // 时才是真正的启动失败，由外层 `open_harness` 收掉加载窗。
            // 内核可能仍在**旧**端口上服务（用户改过端口设置，或 settings.json
            // 被手工改过）。这种情况下让用户反复点「启动工作台」是死路，
            // 直接给出唯一能收敛状态的下一步。
            if kernel::lifecycle::workbench_pid(&data_dir, &settings).is_some() {
                return Err(format!(
                    "端口 {} 上没有工作台，但检测到内核仍在运行。请先点击「关闭工作台」停止它，再重新启动工作台",
                    settings.port
                ));
            }
            return Err(format!(
                "内核未在运行（端口 {}），请先点击「启动工作台」",
                settings.port
            ));
        }
        // 端口上有监听者，但它必须是内核：无关程序占着端口时不能把它当
        // 工作台打开（P2-6）。
        if let Some(reason) =
            harness_port_conflict(settings.port, kernel::lifecycle::port_listener_identity(settings.port))
        {
            return Err(reason);
        }
        // 已经开着的工作台先按「带到台前」处理，判据与导航规则见
        // `reuse_harness_surface`。它只认已经打开的内核页面。启动加载态由
        // `open_page_locked` 在验证本轮入口后接管。
        {
            let _surface_guard = crate::lock(&harness_window::SURFACE_MUTATION);
            if shell::shutdown::is_shutting_down() {
                return Err("应用正在退出，请重启后再打开工作台".into());
            }
            if reuse_harness_surface(&app, &state, &data_dir, settings.port)? {
                crate::shell::shell_events::record(
                    "workbench-open",
                    &format!(
                        "工作台窗口打开耗时：elapsed_ms={} reused=true",
                        started.elapsed().as_millis()
                    ),
                );
                return Ok(());
            }
        }

        // 地址解析放在变更锁外：`kernel_workbench_url` 要读内核日志并确认端口
        // 归属，占着锁会让同期的弹出 / 归位排在它后面。
        let resolved = kernel_workbench_url(&data_dir, settings.port)?;
        let url = Url::parse(&resolved).map_err(|e| e.to_string())?;
        let _surface_guard = crate::lock(&harness_window::SURFACE_MUTATION);
        if shell::shutdown::is_shutting_down() {
            return Err("应用正在退出，请重启后再打开工作台".into());
        }
        // 解析的这段时间里，后台自愈（`recreate_when_quiet`）或另一个入口可
        // 能已经建出了工作台。对同一个 label 重复 `add_child` 会直接失败，
        // 所以进锁后再认一次；认到了就按「已开」处理，不重建。
        if reuse_harness_surface(&app, &state, &data_dir, settings.port)? {
            crate::shell::shell_events::record(
                "workbench-open",
                &format!(
                    "工作台窗口打开耗时：elapsed_ms={} reused=true",
                    started.elapsed().as_millis()
                ),
            );
            return Ok(());
        }
        harness_window::open_page_locked(&app, harness_window::WorkbenchPage::Kernel(url), true)?;
        *crate::lock(&state.harness_url) = Some(resolved);
        crate::shell::shell_events::record(
            "workbench-open",
            &format!(
                "工作台窗口打开耗时：elapsed_ms={} reused=false",
                started.elapsed().as_millis()
            ),
        );
        Ok(())
    })
    .await
}

/// 只为管理类调用解析内核入口地址并记到 `harness_url`，不创建、不显示工作台
/// 窗口。`open_harness` 建窗时顺带做这件事，但 OpenAI Key 管理只需要插件 HTTP
/// 路由，不需要把工作台窗口打开；内核已经在后台启动时，这条命令让管理面板能
/// 直接连上同一份插件状态。
#[tauri::command]
pub async fn resolve_harness_url(app: AppHandle) -> Result<String, String> {
    let data_dir = app.state::<AppState>().data_dir.clone();
    blocking(move || -> Result<String, String> {
        let state = app.state::<AppState>();
        let _lifecycle_guard = crate::lock(&state.lifecycle);
        if shell::shutdown::is_shutting_down() {
            return Err("应用正在退出，请重启后再试".into());
        }
        let settings = settings::load_for_shell(settings::current_mode());
        if !kernel::lifecycle::port_open(settings.port) {
            return Err(format!(
                "内核未在运行（端口 {}），请先启动当前内核",
                settings.port
            ));
        }
        if let Some(reason) = harness_port_conflict(
            settings.port,
            kernel::lifecycle::port_listener_identity(settings.port),
        ) {
            return Err(reason);
        }
        let resolved = kernel_workbench_url(&data_dir, settings.port)?;
        *crate::lock(&state.harness_url) = Some(resolved.clone());
        Ok(resolved)
    })
    .await
}

/// 已有工作台时把它带到台前，返回 `false` 表示还没有可复用的文档。
///
/// 这个入口的语义是「把它带到台前」，不是重新加载：导航会丢掉工作台前端的
/// 全部运行时状态（会话滚动位置、侧栏面板、终端），用户观察到的就是「销毁
/// 旧的、重新拉起新的」。因此只有当内核重启签发了新的 launch token（日志里
/// 的入口 URL 与本次加载所用的 URL 不同）时才导航，否则只做 show /
/// unminimize / focus，跳过探针这些慢路径。
///
/// **调用方必须持有 [`harness_window::SURFACE_MUTATION`]**：加载态判定、URL
/// 读取与建窗用的是同一把锁，放开就会在「判定为已开」与「展示」之间被建窗
/// 插进来，变成两扇同 label 的视图。
fn reuse_harness_surface(
    app: &AppHandle,
    state: &AppState,
    data_dir: &Path,
    port: u16,
) -> Result<bool, String> {
    let Some(existing) = app
        .get_webview(Kind::Harness.label())
        .filter(|_| !harness_window::is_loading_window())
    else {
        return Ok(false);
    };
    let loaded = crate::lock(&state.harness_url).clone();
    let (family, instance_id) = shell::instance::resolve_default();
    let latest = kernel_workbench_url_from_log(data_dir, family, instance_id, port);
    let stale = match (&loaded, &latest) {
        (Some(loaded), Some(latest)) => loaded != latest,
        // 没有记录到本次加载的地址（例如壳重启后窗口仍在）时不去猜测，
        // 宁可保留现有页面。
        _ => false,
    };
    if stale {
        if let Some(latest) = latest {
            let url = Url::parse(&latest)
                .map_err(|e| format!("工作台地址无效：{e}；请查看内核日志后重试"))?;
            existing
                .navigate(url)
                .map_err(|e| format!("无法连接重启后的工作台：{e}；请从概览重试"))?;
            *crate::lock(&state.harness_url) = Some(latest);
        }
    }
    session_surface::present(app, Kind::Harness)?;
    Ok(true)
}

/// 在专属的可调大小查看器窗口中打开日志文件。
///
/// 管理窗口被固定为 480×800（tauri.conf.json），所以日志面板的「全
/// 屏」按钮把阅读工作交给它自己的 OS 窗口，而不是把页面内的对话框拉
/// 大。构造过程与 `open_harness` 一致：webview 在新线程上构建，因为
/// 在主线程上做这件事会在 Windows 上死锁。已有的查看器会被销毁并重
/// 建，这样打开另一个文件时不需要跨窗口消息；而该窗口是只读的，丢
/// 掉一个查看器也不会损失任何东西。
///
/// **吸附 + 移动跟随**：与 `usage::open_usage_window` 共用 `crate::shell::window`
/// 的 dock 算法——打开时贴在主窗右侧、顶边对齐（与用量窗口并排的两栏工作
/// 区），主窗拖动时由 `window::attach_dock_listener`（lib.rs setup 阶段挂
/// 上）按合帧窗口持续 set_position，保持吸附状态。
///
/// 页面是同一个 SPA：`ui/src/main.js` 在 `?log=<name>` 出现时挂载
/// 的是独立查看器，而不是管理面板；查看器自己调用 `read_log_file`
/// （capability `log-viewer.json` 仅授予该命令）。非空名称在这里就会
/// 过一遍 `validate_log_name`，所以错误的名字在窗口出现前就被拒掉。
///
/// **`name` 允许为空串**：概览「系统健康 → 日志系统」那一格手里只有
/// 份数、没有「当前签」，它要开窗就得能说「哪一份都行」。空名开出来的
/// 是 `index.html?log=`，查看器据此进入自己的兜底选择（先 `kernel` 分组
/// 的第一份，再任意第一份，见 `LogViewerWindow.listFiles`）。
/// **这个放宽只作用于开窗，不作用于读文件**：`read_log_file` 仍然拒绝空名，
/// 兜底选出来的名字在窗口内仍然逐个过校验——空名从头到尾不会变成一个
/// 越界读取的口子。
#[tauri::command]
pub async fn open_log_window(app: AppHandle, name: String) -> Result<(), String> {
    if !name.is_empty() {
        validate_log_name(&name)?;
    }
    // 建窗必须在**非主线程**上进行（Windows 上在主线程同步建 webview 会死锁，
    // 与 `open_harness` 同样的理由），因此把结果经 mpsc 回传：旧实现是同步
    // 命令 + 后台线程，失败只 `eprintln`，UI 永远返回成功——用户点了「全屏」
    // 却什么都不发生，且没有任何提示（P2-28）。
    let (tx, rx) = mpsc::channel();
    let handle = app.clone();
    std::thread::Builder::new()
        .name("dsh-open-log-viewer".into())
        .spawn(move || {
            if let Some(existing) = handle.get_webview_window("log-viewer") {
                let _ = existing.destroy();
            }
            let encoded: String = url::form_urlencoded::byte_serialize(name.as_bytes()).collect();
            use crate::shell::window::window_title;
            // 标题里那个应用名跟着 `window_title` 走；窗口名用「·」而不是「-」
            // 分隔日志名，免得拼出「日志 - kernel — Dsh-Xlink」两个同款分隔符。
            // 空名（由查看器自己挑一份）不加那个「·」，否则会留下一个悬空分隔符。
            let title = if name.is_empty() {
                "日志".to_string()
            } else {
                format!("日志 · {name}")
            };
            // 吸附定位与用量窗口共用一套算法：贴主窗右侧、顶边对齐，
            // 右侧放不下翻左侧；物理坐标换算成逻辑坐标交给 builder。
            let dock = handle.get_window("main").and_then(|main| {
                crate::shell::window::dock_position_logical(
                    &main,
                    crate::shell::window::LOG_VIEWER_SIZE,
                )
            });
            let mut builder = WebviewWindowBuilder::new(
                &handle,
                "log-viewer",
                WebviewUrl::App(format!("index.html?log={encoded}").into()),
            )
            .title(window_title(&title))
            .inner_size(
                crate::shell::window::LOG_VIEWER_SIZE.width,
                crate::shell::window::LOG_VIEWER_SIZE.height,
            )
            .theme(crate::shell::appearance::initial_theme("log-viewer"))
            .on_document_title_changed(|window, title| {
                // 共用 SPA 的初始 HTML 标题不能覆盖 Rust 提供的初始窗口名。
                if title == "日志" || title.starts_with("日志 · ") {
                    let _ = window.set_title(&window_title(&title));
                }
            });
            builder = crate::shell::window::decorate_native(builder);
            if let Some((x, y)) = dock {
                builder = builder.position(x, y);
            }
            let result = builder.build();
            if result.is_ok() {
                // 建出后以实测外框校正：外框高度对齐主壳 + 补偿不可见边框贴紧。
                crate::shell::window::snap_to_main(&handle, crate::shell::window::LOG_VIEWER_LABEL);
            }
            let result = result.map(|_| ()).map_err(|e| {
                format!("打开日志窗口失败：{e}。可改用主面板的「查看日志」弹窗，或重试")
            });
            let _ = tx.send(result);
        })
        .map_err(|e| format!("无法启动日志窗口线程：{e}"))?;

    // 等建窗结果。给足超时（webview 初始化在低配机器上可能偏慢），但绝不
    // 无限等待：超时按失败上报，让用户至少知道发生了什么。
    //
    // 等待必须放到 blocking 线程上：这是 async 命令，直接 `recv_timeout` 会占住
    // 一个 tokio worker 最长 20 秒，期间的其它命令都要排队（AGENTS.md 的约定是
    // 阻塞操作走 `blocking` 助手，`open_harness` 也是这么做的，P2-17）。
    // 超时/建窗失败都带着自己的中文说明返回；`blocking` 只兜住 JoinError
    //（任务 panic 或被取消），这里不再包一层前缀，免得把超时文案改成别的话。
    blocking(
        move || match rx.recv_timeout(std::time::Duration::from_secs(20)) {
            Ok(result) => result,
            Err(_) => {
                Err("打开日志窗口超时（20 秒）。请重试，或改用主面板的「查看日志」弹窗".into())
            }
        },
    )
    .await
}

/// 把 Shell 的主管理窗口提到当前桌面之上。
///
/// 由注入到工作台 webview 的拉绳小台灯（`pullstring-launcher.js`）
/// 通过 `window.__TAURI__.core.invoke` 调用，所以无论工作台运行在哪
/// 个内核版本下都能工作。`show` + `unminimize` 把窗口从隐藏或最小化
/// 状态恢复之后，再由 `set_focus` 把它放到前台；窗口被设置为不可调
/// 整大小且始终存在（tauri.conf.json），所以窗口丢失属于应当冒出来
/// 写到 webview 控制台的内部错误。
///
/// `set_focus` 之前的 always-on-top 切换是 Windows 前台锁的对策：当
/// 系统判断某个进程不能抢占前台（焦点是通过 IPC 到达，而不是直接的
/// 输入事件带来的）时，`SetForegroundWindow` 会被静默忽略，导致窗口
/// 「提到前面但仍藏在背后」。把窗口置顶再立即解除，会强制让它出现在
/// 正常 z-order 的最前面；在 macOS/Linux 上这次切换只是一个无害的
/// no-op 提升操作。恢复动作的实现在 [`crate::show_main_shell`]，与
/// Windows 托盘图标的「显示主界面」共用同一份。
///
/// `x`/`y` 是点击事件发生位置的屏幕坐标（CSS 像素，对应
/// `MouseEvent.screenX/Y`）；如果给到，窗口会先被重定位，使点击位置
/// 的 x 落在窗口的水平中心，窗口顶部则位于点击的 y 下方一点（被夹
/// 在所在显示器范围内，确保窗口完整可见），这样用户不必再到其它显示
/// 器上寻找它。两者都是可选的，所以旧版注入脚本即便不带参数调用也
/// 仍能把窗口提到原位置。
#[tauri::command]
pub fn focus_main_shell(app: AppHandle, x: Option<f64>, y: Option<f64>) -> Result<(), String> {
    let Some(window) = app.get_window("main") else {
        return Err("主壳窗口不存在（label: main）".to_string());
    };
    if let (Some(x), Some(y)) = (x, y) {
        reposition_near(&app, &window, x, y);
    }
    crate::show_main_shell(&app);
    Ok(())
}

pub(crate) fn official_chat_mutation_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// 取官网网页版窗口这一轮的页签表快照，首次调用时求值。
///
/// **所有读页签表的点都必须走这里**，不许直接碰 `OFFICIAL_CHAT_TABS` 或
/// `resolved_tabs`：条带渲染（`official_chat_tabs`）、内容 webview 建址
/// （`add_official_chat_tab`）、切换（`switch_official_chat_tab_blocking`）
/// 必须读同一份名单，否则同一个下标会解析到不同的站点。
fn current_official_chat_tabs(app: &AppHandle) -> Vec<(&'static str, &'static str)> {
    // `State` 先绑到局部变量再取字段：直接写 `app.state::<AppState>().field`
    // 会让锁借用挂在临时值上。
    let state = app.state::<AppState>();
    let mut guard = state
        .official_chat_tabs
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if guard.is_empty() {
        *guard = resolved_tabs(crate::usage::subscription_codex::chatgpt_web_available());
    }
    guard.clone()
}

/// 重新求值页签表快照。每次创建新会话时覆盖上一轮，停靠和弹出不重算。
fn refresh_official_chat_tabs(app: &AppHandle) {
    let state = app.state::<AppState>();
    let mut guard = state
        .official_chat_tabs
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = resolved_tabs(crate::usage::subscription_codex::chatgpt_web_available());
}

fn add_official_chat_tab(
    window: &tauri::Window,
    index: usize,
    profile_dir: &Path,
    tabs: &[(&'static str, &'static str)],
) -> Result<(), String> {
    let (_, url_text) = tabs
        .get(index)
        .ok_or_else(|| format!("官网网页版页签不存在：{index}"))?;
    let label = format!("official-chat-tab-{index}");
    let backdrop = crate::shell::appearance::initial_view_backdrop(&label, window);
    let url = Url::parse(url_text).map_err(|e| format!("非法页签地址：{e}"))?;
    let popup_app = window.app_handle().clone();
    // 托管弹窗要用的档案：与内容页签**同一份**（见下面 `on_new_window` 的注释）。
    let popup_profile_dir = profile_dir.to_path_buf();
    let builder = WebviewBuilder::new(label, WebviewUrl::External(url))
        .background_color(backdrop)
        .data_directory(profile_dir.to_path_buf())
        .additional_browser_args(OFFICIAL_CHAT_BROWSER_ARGS)
        // **不再注入 `titlebar-pulse.js`**（2026-10-24 用户拍板「移除下方的彩
        // 色条」）：此前它给内容页顶端画了一条 3px 的品牌线。现在品牌色改由
        // **页签栏的文字**承担（见 `official_chat_tabs` 下发的 color），内容页
        // 顶部不再有任何壳画的条带——内容页是别人的页面，那条线本来就盖在人家
        // 的页头上。`titlebar-pulse.js` 仍服务于工作台（DeepSeek 蓝渐变顶条）。
        .initialization_script(include_str!("harness/chat-fingerprint.js"))
        .initialization_script(include_str!("harness/no-context-menu.js"))
        // 内容页是**别人的站点**，`window.open` 必须能工作。此前这里没装处理器，
        // wry 在 WebView2 上把每条 `NewWindowRequested` 直接 `SetHandled(true)`
        // 吞掉：`window.open()` 返回 null，页面侧看到的只是「点了没反应」。三家
        // 官网都用它做文件下载（ChatGPT 的文件下载就是
        // `window.open(download_url, '_blank')`，站点 bundle 实证），所以「下载
        // 设计规范文档」这类按钮永远不落盘；查看器等靠新窗口的流程同理。路由沿用
        // 工作台弹窗那一套：`about:blank` / 本机页面建壳托管的临时窗口，外部
        // http(s) 交系统浏览器，其它 scheme 拒绝。
        //
        // **官方对话多一条**：**认证域留在壳内**。普通外链交系统浏览器是对的，
        // 但认证链交出去 ⇒ 会话 cookie 落在别的浏览器里 ⇒ 壳内的 webview 永远
        // 拿不到登录态 ⇒ 「登录做完了但页签还是未登录」，且壳侧一行日志都没有。
        // 托管弹窗同时**继承内容页签的浏览器档案**：Windows 上是 user-data
        // 目录 + 同一套浏览器参数；macOS 上是**同一个 WKWebsiteDataStore 标识符**
        // （WKWebView 不认 `data_directory`，只认标识符）——弹窗与页签必须是
        // 同一份 cookie jar，否则弹窗里出不来 Google 账号选择器。
        .on_new_window(move |link, features| {
            crate::shell::shell_events::record(
                OFFICIAL_CHAT_LOG,
                &format!(
                    "window.open 来源：{}",
                    harness_window::popup_log_origin(&link)
                ),
            );
            harness_window::new_window_response_with(
                &popup_app,
                link,
                features,
                harness_window::PopupPolicy {
                    keep_login_in_shell: true,
                    profile_dir: Some(popup_profile_dir.clone()),
                    browser_args: Some(OFFICIAL_CHAT_BROWSER_ARGS.to_string()),
                    data_store_identifier: platform_data_store_identifier(),
                    fingerprint: true,
                    popup_owner: None,
                },
            )
        })
        // 下载落点由壳显式指定并落日志：此前 WebView2 用自己的默认路径，下载
        // 有没有发生、落到哪里都无从查起。
        .on_download(official_chat_download);
    // data_store_identifier（本仓字段名）只在 macOS 存在；用 cfg 下的绑定遮蔽代替
    // `let mut`，其他平台不会留下 unused_mut 告警。
    #[cfg(target_os = "macos")]
    let builder = builder.profile_identifier(OFFICIAL_CHAT_DATA_STORE_IDENTIFIER);
    // **页面加载完成时把页签标记为就绪**（2026-10-24）：切换的时机由
    // 「新页面已经好了」决定，而不是「用户点了」。回调线程不固定，但
    // `Webview::show` / `hide` 走 dispatcher（内部派发到主线程），跨线程
    // 调用是安全的。
    let app_for_load = window.app_handle().clone();
    let generation = OFFICIAL_CHAT_GENERATION.load(Ordering::Relaxed);
    let builder = builder.on_page_load(move |_webview, payload| {
        if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) {
            official_chat_tab_ready(&app_for_load, index, generation);
        }
    });
    let webview = window
        .add_child(
            builder,
            LogicalPosition::new(-2.0, 0.0),
            LogicalSize::new(1.0, 1.0),
        )
        .map_err(|e| format!("无法创建官网网页版页签：{e}"))?;
    // **新建的 webview 默认是可见的**（wry 的 `WebViewBuilder` 默认
    // `visible: true`，tauri 没覆盖它）。它会在自己的页面加载完成之前就盖在
    // 旧页面上面——用户看到的是「旧页瞬间消失 → 白屏 → 几秒后新页面才出来」。
    // 于是这里立刻隐藏：显示权交给状态机（见 `OfficialChatRuntime`），由它
    // 在「新页面就绪」那一刻才把这个页签放出来。
    let _ = webview.hide();
    Ok(())
}

/// 把某个内容页签标记为「加载中」。
///
/// 挂载成功即进入加载态：页签栏据此显示加载指示，切换逻辑据此判断「这个
/// 页签还不能显示」。
fn mark_official_chat_tab_loading(app: &AppHandle, index: usize) {
    let state = app.state::<AppState>();
    let mut runtime = state
        .official_chat_runtime
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    runtime.mark_loading(index);
}

/// 某个内容页签的页面加载完成：标记为就绪，并在用户正等着它时切过去。
///
/// 「用户正等着它」由状态机判定（`mark_ready` 返回 `true`）——先加载完的
/// 那个页签不该把用户从当前页面上抢走。
fn official_chat_tab_ready(app: &AppHandle, index: usize, generation: u64) {
    let should_switch = {
        let state = app.state::<AppState>();
        let mut runtime = state
            .official_chat_runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if generation != OFFICIAL_CHAT_GENERATION.load(Ordering::Relaxed) {
            return;
        }
        runtime.mark_ready(index)
    };
    if should_switch {
        show_official_chat_tab(app);
    }
}

/// Called on the UI thread by slot changes, window events, and tab transitions.
pub(crate) fn refresh_official_chat_surface(app: &AppHandle) {
    let Some(strip) = app.get_webview(OFFICIAL_CHAT_STRIP_LABEL) else {
        return;
    };
    let bounds = session_surface::display_bounds(app, Kind::OfficialChat)
        .filter(|bounds| bounds.width > 0.0 && bounds.height > 0.0);
    let content_bounds = bounds.and_then(|bounds| {
        let layout = official_chat_layout(bounds.width, bounds.height);
        let _ = strip.set_bounds(
            session_surface::Bounds {
                height: layout.strip_height,
                ..bounds
            }
            .rect(),
        );
        let _ = strip.show();
        (layout.content_height > 0.0).then_some(session_surface::Bounds {
            y: bounds.y + layout.content_y,
            height: layout.content_height,
            ..bounds
        })
    });
    if bounds.is_none() {
        let _ = strip.hide();
        session_surface::mark_surface_hidden(OFFICIAL_CHAT_STRIP_LABEL);
    } else if session_surface::mark_surface_visible(OFFICIAL_CHAT_STRIP_LABEL) {
        // 页签栏是本地页、靠媒体查询跟宿主；宿主外观在隐藏期间可能变过，
        // 显示时由壳补一次，不等它的 matchMedia 自己醒过来。
        session_surface::sync_surface(app, OFFICIAL_CHAT_STRIP_LABEL);
    }

    let active_index = crate::lock(&app.state::<AppState>().official_chat_runtime).active();
    let active_label = format!("official-chat-tab-{active_index}");
    for view in app.webviews().into_values() {
        if view.label().starts_with("official-chat-tab-") && view.label() != active_label {
            let _ = view.hide();
            session_surface::mark_surface_hidden(view.label());
        }
    }
    if let Some(view) = app.get_webview(&active_label) {
        if let Some(bounds) = content_bounds {
            let _ = view.set_bounds(bounds.rect());
            let _ = view.show();
            // 新页签第一次显示 / 从别的页签切回来：内容页是远程站点，没有主题
            // 脚本，必须由壳把当前配色再钉一次，否则它会停在创建时的外观。
            if session_surface::mark_surface_visible(&active_label) {
                session_surface::sync_surface(app, &active_label);
            }
        } else {
            let _ = view.hide();
            session_surface::mark_surface_hidden(&active_label);
        }
    }
}

fn show_official_chat_tab(app: &AppHandle) {
    // Read the current slot and active index on the UI thread: a page-load
    // callback must not block waiting for the mutation lock.
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || refresh_official_chat_surface(&handle));
}

// Async page-load callbacks and warm/reveal timers from a closed group must
// not change the next group that reuses the same labels.
static OFFICIAL_CHAT_GENERATION: AtomicU64 = AtomicU64::new(0);

/// 官网网页版的壳侧事件日志名（按日轮转，自动出现在「查看日志」面板）。
const OFFICIAL_CHAT_LOG: &str = "official-chat";

/// 官网网页版内容页签的下载事件。
///
/// 落点显式给成系统「下载」目录（解析不到时用壳数据目录下的 `downloads`），重名
/// 不覆盖（`名字 (1).ext`）。起止各落一行 `shell_events`——下载是**用户看得见后果**
/// 的动作，此前 WebView2 用自己的默认路径，下载有没有发生、落到哪里都无从查起。
fn official_chat_download(webview: Webview, event: tauri::webview::DownloadEvent<'_>) -> bool {
    match event {
        tauri::webview::DownloadEvent::Requested { url, destination } => {
            let dir = official_chat_download_dir(&webview);
            if let Err(error) = fs::create_dir_all(&dir) {
                crate::shell::shell_events::record(
                    OFFICIAL_CHAT_LOG,
                    &format!(
                        "下载目录不可用 {}：{error}（沿用 WebView2 默认落点）",
                        dir.display()
                    ),
                );
                return true;
            }
            let name = crate::harness::official_chat::download_file_name(
                &url,
                Some(destination.as_path()),
            );
            let target = crate::harness::official_chat::unique_download_path(&dir, &name);
            *destination = target.clone();
            crate::shell::shell_events::record(
                OFFICIAL_CHAT_LOG,
                &format!("开始下载 {url} → {}", target.display()),
            );
            true
        }
        tauri::webview::DownloadEvent::Finished { url, path, success } => {
            let shown = path
                .as_deref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "（未给出路径）".to_string());
            let outcome = if success { "完成" } else { "失败" };
            crate::shell::shell_events::record(
                OFFICIAL_CHAT_LOG,
                &format!("下载{outcome} {url} → {shown}"),
            );
            true
        }
        // `DownloadEvent` 是 `#[non_exhaustive]`：将来新增的阶段默认放行，
        // 下载本身不该被壳拦下。
        _ => true,
    }
}

/// 官网网页版的下载目录：系统「下载」目录，解析不到就退回壳数据目录。
fn official_chat_download_dir(webview: &Webview) -> PathBuf {
    let app = webview.app_handle();
    if let Ok(dir) = app.path().download_dir() {
        return dir;
    }
    app.state::<AppState>().data_dir.join("downloads")
}

/// Ensure the tab exists in the strip’s current host. Callers hold the mutation lock.
fn ensure_official_chat_tab(
    app: &AppHandle,
    index: usize,
    profile_dir: &Path,
    tabs: &[(&'static str, &'static str)],
) -> Result<(), String> {
    let strip = app
        .get_webview(OFFICIAL_CHAT_STRIP_LABEL)
        .ok_or("官网网页版未打开，请从概览打开")?;
    if app
        .get_webview(&format!("official-chat-tab-{index}"))
        .is_none()
    {
        add_official_chat_tab(&strip.window(), index, profile_dir, tabs)?;
        mark_official_chat_tab_loading(app, index);
    }
    Ok(())
}

/// Open the official chat in the main shell, or focus its existing popout.
#[tauri::command]
pub async fn open_official_chat(app: AppHandle) -> Result<(), String> {
    // On Windows add_child must run off the event-loop thread.
    blocking(move || {
        let _guard = official_chat_mutation_lock()
            .lock()
            .map_err(|_| "官网网页版窗口状态锁已损坏".to_string())?;
        if shell::shutdown::is_shutting_down() {
            return Err("应用正在退出，请重启后再打开官网网页版".into());
        }
        if app.get_webview(OFFICIAL_CHAT_STRIP_LABEL).is_some() {
            return present_official_chat(&app);
        }

        let host = session_surface::main(&app)?;
        refresh_official_chat_tabs(&app);
        let tabs = current_official_chat_tabs(&app);
        let profile_dir = app
            .state::<AppState>()
            .data_dir
            .join("webview-official-chat");
        fs::create_dir_all(&profile_dir).map_err(|e| {
            format!(
                "无法创建官网网页版档案目录 {}：{e}；请检查目录权限后重试",
                profile_dir.display()
            )
        })?;
        let generation = {
            let state = app.state::<AppState>();
            let mut runtime = crate::lock(&state.official_chat_runtime);
            *runtime = OfficialChatRuntime::new(0);
            OFFICIAL_CHAT_GENERATION.fetch_add(1, Ordering::Relaxed) + 1
        };

        let strip_backdrop =
            crate::shell::appearance::initial_view_backdrop(OFFICIAL_CHAT_STRIP_LABEL, &host);
        let strip_builder = WebviewBuilder::new(
            OFFICIAL_CHAT_STRIP_LABEL,
            WebviewUrl::App("index.html?chatstrip=1".into()),
        )
        .background_color(strip_backdrop)
        .initialization_script(include_str!("harness/pullstring-launcher.js"));
        let result = (|| {
            add_official_chat_tab(&host, 0, &profile_dir, &tabs)?;
            mark_official_chat_tab_loading(&app, 0);
            session_surface::add_hidden(&host, strip_builder)
                .map_err(|e| format!("无法创建官网网页版页签栏：{e}"))?;
            present_official_chat(&app)
        })();
        if let Err(error) = result {
            let _ = close_official_chat_surface(&app);
            crate::shell::shell_events::record(OFFICIAL_CHAT_LOG, &error);
            return Err(format!("{error}；请查看官网网页版日志后重试"));
        }

        // Backfill hidden tabs without holding the open command, and pick the
        // current host under the same lock as switch, popout, dock and close.
        if let Err(error) = std::thread::Builder::new()
            .name("dsh-warm-official-chat-tabs".into())
            .spawn({
                let app = app.clone();
                move || {
                    for (index, _) in tabs.iter().enumerate().skip(1) {
                        let _guard = crate::lock(official_chat_mutation_lock());
                        if generation != OFFICIAL_CHAT_GENERATION.load(Ordering::Relaxed)
                            || app.get_webview(OFFICIAL_CHAT_STRIP_LABEL).is_none()
                        {
                            break;
                        }
                        if let Err(error) =
                            ensure_official_chat_tab(&app, index, &profile_dir, &tabs)
                        {
                            crate::shell::shell_events::record(
                                OFFICIAL_CHAT_LOG,
                                &format!("预热页签 {index} 失败：{error}"),
                            );
                        }
                    }
                }
            })
        {
            crate::shell::shell_events::record(
                OFFICIAL_CHAT_LOG,
                &format!("无法启动页签预热：{error}"),
            );
        }
        Ok(())
    })
    .await
}

fn present_official_chat(app: &AppHandle) -> Result<(), String> {
    let handle = app.clone();
    session_surface::on_ui(app, move || {
        let result = session_surface::present(&handle, Kind::OfficialChat);
        refresh_official_chat_surface(&handle);
        result
    })
}

/// strip webview 渲染的官方对话页签栏里的一项。
#[derive(Serialize)]
pub struct OfficialChatTab {
    pub index: usize,
    pub title: String,
    /// 该站的品牌主色（深色页签栏上的可读档），页签文字用它上色。
    ///
    /// 由后端随页签一起下发而不是前端写死：页签栏是本地 SPA，它不许出现
    /// 十六进制字面量（判据扫 `OfficialChatTabs.vue`）。`None` 表示该页签
    /// 没登记品牌色，页签栏退回中性色。
    pub color: Option<String>,
    /// 该页签的页面**还在加载**（首屏未完成）。
    ///
    /// 后端是唯一权威：内容 webview 加载完成与否只有壳知道（webview 的
    /// `on_page_load` 回调）。页签栏据此显示加载指示——加载期不给任何反馈
    /// 时，用户读到的是「卡死了」，不是「在加载」。
    pub loading: bool,
}

/// 返回 strip webview 渲染所用的页签列表。只读：strip 在挂载时调用
/// 它，页签点击时再调 [`switch_official_chat_tab`]。这里被定义为一条命
/// 令（而不是一份需要被 SPA 复制的编译期常量），使页签列表只存在一处。
///
/// 列表里可能含一条按登录状态追加的条件页签（本机 Codex 登录可用时的
/// ChatGPT），取值走窗口生命周期内的那份快照。
#[tauri::command]
pub fn official_chat_tabs(app: AppHandle) -> Vec<OfficialChatTab> {
    // `State` 先绑到局部变量再取字段：直接写 `app.state::<AppState>().field`
    // 会让 `State` 临时值在闭包里就被释放。
    let state = app.state::<AppState>();
    let runtime = state
        .official_chat_runtime
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    current_official_chat_tabs(&app)
        .into_iter()
        .enumerate()
        .map(|(index, (title, _))| OfficialChatTab {
            index,
            title: title.to_string(),
            color: brand_color_for(title).map(str::to_string),
            loading: runtime.is_loading(index),
        })
        .collect()
}

/// 切换官方对话窗口中的激活页签。
///
/// 页签在首次选中时被创建。创建发生在任何已有页签被隐藏之前，因此即
/// 便某个 WebView 初始化失败也不会影响当前页面的可用性。生命周期锁
/// 把打开、切换、关闭三组操作串行化。
///
/// 每次成功切换都顺带派一个**宽限期兜底**（[`OFFICIAL_CHAT_REVEAL_GRACE`]）：
/// 到时目标页签仍未就绪就先把这一页显示出来。隐藏的 webview 里风控挑战页
/// （Cloudflare Turnstile 这类）无法完成，`on_page_load(Finished)` 永远等不到
/// ——没有这条兜底，用户看到的是「点了没反应、内容还是上一站」，且无从自救。
/// 是否真的显示仍由状态机判定：立即切换、改点别的页签、窗口已关一律 no-op。
#[tauri::command]
pub async fn switch_official_chat_tab(app: AppHandle, index: usize) -> Result<(), String> {
    let app_for_switch = app.clone();
    let outcome = blocking(move || switch_official_chat_tab_blocking(app_for_switch, index)).await;
    if let Err(error) = &outcome {
        // 切换失败对用户是可见的（页签栏的乐观高亮会退回去），而页签栏是
        // 无 chrome 浮层、不弹错——这条失败只有落进日志才查得到原因。
        crate::shell::shell_events::record(
            OFFICIAL_CHAT_LOG,
            &format!("切换到页签 {index} 失败：{error}"),
        );
    }
    if let Ok(generation) = outcome {
        spawn_official_chat_reveal(app, index, generation);
    }
    outcome.map(|_| ())
}

fn switch_official_chat_tab_blocking(app: AppHandle, index: usize) -> Result<u64, String> {
    let _mutation_guard = official_chat_mutation_lock()
        .lock()
        .map_err(|_| "官网网页版窗口状态锁已损坏".to_string())?;
    let tabs = current_official_chat_tabs(&app);
    if index >= tabs.len() {
        return Err(format!("官网网页版页签不存在：{index}"));
    }
    let profile_dir = app
        .state::<AppState>()
        .data_dir
        .join("webview-official-chat");
    ensure_official_chat_tab(&app, index, &profile_dir, &tabs)?;

    // **状态机决定「现在切不切」**（2026-10-24）：目标页签还没加载完时
    // **不切**——旧页面继续显示，新 webview 是隐藏的，它在自己的页面就绪
    // 之前不会顶掉旧页面（那正是「旧页瞬间消失 → 白屏 → 几秒后新页面才
    // 出来」的成因）。等它就绪的那一刻由 [`official_chat_tab_ready`] 完成
    // 切换。
    let should_switch = {
        let state = app.state::<AppState>();
        let mut runtime = state
            .official_chat_runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        runtime.request_switch(index)
    };
    #[cfg(debug_assertions)]
    eprintln!(
        "dsh-xlink: official-chat switch tab {index} → {}",
        if should_switch {
            "已就绪，立即切换"
        } else {
            "尚未就绪，保持当前页面，加载完成后自动切换"
        }
    );
    if should_switch {
        show_official_chat_tab(&app);
    }
    Ok(OFFICIAL_CHAT_GENERATION.load(Ordering::Relaxed))
}

/// 宽限期到点后，把**用户正在等的**那个页签先显示出来（页面继续加载）。
///
/// 隐藏的 webview 里风控挑战页（Cloudflare Turnstile 等）无法完成，
/// `on_page_load(Finished)` 永远不来——状态机就一直保持「加载中」、从不切页，
/// 用户看到的是「点了没反应、内容还是上一站」。到点后仍没就绪就按原生浏览器的
/// 做法先把这一页给他：页面继续加载，页签栏的转圈也不收。
///
/// 判定全部交给状态机（[`OfficialChatRuntime::reveal_after_grace`]）：期间
/// 页面可能已经就绪、用户可能改点了别的页签、窗口可能已经被关掉，这些情况
/// 一律 no-op——「谁该被看见」仍然只有状态机一处事实源。
fn spawn_official_chat_reveal(app: AppHandle, index: usize, generation: u64) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(OFFICIAL_CHAT_REVEAL_GRACE).await;
        let revealed =
            blocking(move || reveal_official_chat_tab_blocking(&app, index, generation)).await;
        match revealed {
            Ok(true) => crate::shell::shell_events::record(
                OFFICIAL_CHAT_LOG,
                &format!(
                    "页签 {index} 首屏 {}ms 内未完成，已先显示该页（页面继续加载）",
                    OFFICIAL_CHAT_REVEAL_GRACE.as_millis()
                ),
            ),
            Ok(false) => {}
            Err(error) => crate::shell::shell_events::record(
                OFFICIAL_CHAT_LOG,
                &format!("页签 {index} 宽限期后显示失败：{error}"),
            ),
        }
    });
}

/// 宽限期兜底的实际动作：状态机说「该显示」才显示。
fn reveal_official_chat_tab_blocking(
    app: &AppHandle,
    index: usize,
    generation: u64,
) -> Result<bool, String> {
    let _mutation_guard = official_chat_mutation_lock()
        .lock()
        .map_err(|_| "官网网页版窗口状态锁已损坏".to_string())?;
    if generation != OFFICIAL_CHAT_GENERATION.load(Ordering::Relaxed)
        || app.get_webview(OFFICIAL_CHAT_STRIP_LABEL).is_none()
    {
        return Ok(false);
    }

    let reveal = {
        let state = app.state::<AppState>();
        let mut runtime = state
            .official_chat_runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        runtime.reveal_after_grace(index)
    };
    #[cfg(debug_assertions)]
    eprintln!("dsh-xlink: official-chat reveal tab {index} → {reveal}");
    if reveal {
        show_official_chat_tab(app);
    }
    Ok(reveal)
}

/// Close the official chat group, without closing the management window.

#[tauri::command]
pub async fn close_official_chat(app: AppHandle) -> Result<(), String> {
    blocking(move || close_official_chat_blocking(app)).await
}

#[tauri::command]
pub async fn get_mcode_status(
    app: AppHandle,
) -> Result<kernel::mcode_service::McodeStatus, String> {
    blocking(move || {
        let mut status = kernel::mcode_service::status()?;
        status.window_open = app
            .get_webview(shell::appearance::MCODE_WORKBENCH_LABEL)
            .is_some();
        Ok::<_, String>(status)
    })
    .await
}

#[tauri::command]
pub async fn detect_mcode_installation(
    app: AppHandle,
) -> Result<kernel::mcode_service::McodeStatus, String> {
    get_mcode_status(app).await
}

/// 重新探测 MiniMax 使用的 Node：清掉进程内解析缓存，调用方随后拉一次状态
/// 就能拿到新结论。与 DSH 的 `detect_node` 对齐——概览页「重新检测」在两个
/// 内核页签下都可用。
#[tauri::command]
pub async fn refresh_mcode_node() -> Result<(), String> {
    kernel::mcode_service::reset_node_cache();
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McodeBuiltinInfo {
    id: &'static str,
    display_name: &'static str,
}

#[tauri::command]
pub fn list_mcode_builtin_catalog() -> Vec<McodeBuiltinInfo> {
    crate::plugins::builtin::builtins::BUILTINS
        .iter()
        .map(|spec| McodeBuiltinInfo {
            id: spec.id,
            display_name: spec.display_name,
        })
        .collect()
}

#[tauri::command]
pub async fn save_mcode_installation(
    package_path: Option<String>,
    node_path: Option<String>,
) -> Result<(), String> {
    blocking(move || kernel::mcode_service::save_installation(package_path, node_path)).await
}

#[tauri::command]
pub async fn save_mcode_ports(port: u16, miniapp_port: u16) -> Result<(), String> {
    blocking(move || kernel::mcode_service::save_ports(port, miniapp_port)).await
}

/// 官网对话引用的 MiniMax 插件包根：内置资源里的 `official-chat/minimax`。
///
/// 安装器要的包根是**这一层**（`.minimax-plugin/` 就在它下面），不是内置
/// 插件资源根——传错了会把 DSH 的 host/client 一起塞进 MiniMax 的 plugins/。
fn mcode_official_chat_source(app: &AppHandle) -> Option<std::path::PathBuf> {
    crate::plugins::builtin::builtins::find(crate::plugins::builtin::builtins::OFFICIAL_CHAT)
        .and_then(|spec| crate::plugins::builtin::cmd::resolve_plugin_source(app, spec))
        .map(|root| root.join("minimax"))
}

#[tauri::command]
pub async fn start_mcode(app: AppHandle, on_progress: Channel<String>) -> Result<(), String> {
    // 订阅线程要用 AppHandle，而下面的启动闭包会把它移走。
    let watcher_app = app.clone();
    let pending = blocking(move || {
        let memory_source =
            crate::plugins::builtin::builtins::find(crate::plugins::builtin::builtins::MEMORY)
                .and_then(|spec| crate::plugins::builtin::cmd::resolve_plugin_source(&app, spec));
        let ponytail_source =
            crate::plugins::builtin::builtins::find(crate::plugins::builtin::builtins::PONYTAIL)
                .and_then(|spec| crate::plugins::builtin::cmd::resolve_plugin_source(&app, spec));
        let official_chat_source = mcode_official_chat_source(&app);
        let port = kernel::mcode_service::start(
            memory_source.as_deref(),
            ponytail_source.as_deref(),
            official_chat_source.as_deref(),
            &mut |message| {
                let _ = on_progress.send(message.to_owned());
            },
        )?;
        let _window_guard = crate::lock(mcode_window_lock());
        if shell::shutdown::is_shutting_down() {
            return Err("壳正在退出，已取消打开 MiniMax 工作台".into());
        }
        let status = kernel::mcode_service::status()?;
        if !status.running {
            return Err("MiniMax 工作台已停止，请重新启动".into());
        }
        let id = status
            .instance_id
            .ok_or("MiniMax 实例记录不存在，请查看日志")?;
        let data_dir = app.state::<AppState>().data_dir.clone();
        spawn_kernel_exit_watcher(&app, &data_dir, shell::instance::KERNEL_FAMILY_MCODE, &id);
        // 成功启动统一收尾：清掉 last-incident，并把 pending 崩溃事故只提示一次。
        if let Some(incident) = crate::diagnostics::startup_run::consume_crash_on_success(&data_dir)
        {
            if let Some(window) = app.get_window("main") {
                let _ = window.emit("harness-fault", &incident);
            }
        }
        crate::harness::mcode_window::open(&app, &id, port)
    })
    .await?;
    // 建窗最多等 20 秒，放在锁外：锁里等会把「停止 MiniMax」与退出一起堵住。
    blocking(move || match pending {
        Some(rx) => crate::harness::mcode_window::await_open(rx),
        None => Ok(()),
    })
    .await?;
    // 工作台已经在服务：订阅它的任务完成事件。幂等，重复启动不会叠线程。
    crate::notify::mcode_watch::start(&watcher_app);
    Ok(())
}

#[tauri::command]
pub async fn set_mcode_ponytail(
    app: AppHandle,
    instance_id: String,
    enabled: bool,
    on_progress: Channel<String>,
) -> Result<(), String> {
    blocking(move || {
        let source =
            crate::plugins::builtin::builtins::find(crate::plugins::builtin::builtins::PONYTAIL)
                .and_then(|spec| crate::plugins::builtin::cmd::resolve_plugin_source(&app, spec));
        let log = LogSpec::new(build_log_kind(), "mcode-ponytail").path_for(
            &shell::process::shell_logs_dir(),
            &shell::process::current_date_string(),
        );
        shell::shell_events::record(
            "mcode-ponytail",
            if enabled {
                "开始准备 Ponytail"
            } else {
                "开始撤销 Ponytail 授权"
            },
        );
        let result = kernel::mcode_service::set_ponytail(
            &instance_id,
            enabled,
            source.as_deref(),
            &mut |message| {
                shell::shell_events::record("mcode-ponytail", message);
                let _ = on_progress.send(message.to_owned());
            },
        );
        match result {
            Ok(()) => {
                shell::shell_events::record("mcode-ponytail", "操作完成");
                Ok(())
            }
            Err(error) => {
                shell::shell_events::record("mcode-ponytail", &error);
                Err(format!("{error}；日志：{}", log.display()))
            }
        }
    })
    .await
}

/// 修改 MiniMax 侧内置插件的接入开关（当前只有 `official-chat` 需要壳动作）。
///
/// Ponytail 有自己那条命令（带上游内容事务与进度）；OpenAI 登录是 MiniMax
/// 自带能力，壳没有开关可拨（面板只读显示），因此不在这里。
#[tauri::command]
pub async fn set_mcode_plugin_target(
    app: AppHandle,
    plugin: String,
    instance_id: String,
    enabled: bool,
) -> Result<(), String> {
    blocking(move || {
        let id = plugin.trim().to_owned();
        let result = match id.as_str() {
            crate::plugins::builtin::mcode_official_chat::TARGET_ID => {
                let source = mcode_official_chat_source(&app);
                kernel::mcode_service::set_official_chat(&instance_id, enabled, source.as_deref())
            }
            _ => Err(format!("未知的内置插件 {id}")),
        };
        shell::shell_events::record(
            "mcode-plugin-target",
            &match &result {
                Ok(()) => format!("{id} → {}", if enabled { "开启" } else { "关闭" }),
                Err(error) => format!("{id}：{error}"),
            },
        );
        result
    })
    .await
}

#[tauri::command]
pub async fn upgrade_mcode_ponytail(
    app: AppHandle,
    instance_id: String,
    on_progress: Channel<String>,
) -> Result<bool, String> {
    blocking(move || {
        let source =
            crate::plugins::builtin::builtins::find(crate::plugins::builtin::builtins::PONYTAIL)
                .and_then(|spec| crate::plugins::builtin::cmd::resolve_plugin_source(&app, spec));
        let log = LogSpec::new(build_log_kind(), "mcode-ponytail").path_for(
            &shell::process::shell_logs_dir(),
            &shell::process::current_date_string(),
        );
        shell::shell_events::record("mcode-ponytail", "开始更新 Ponytail");
        let result = kernel::mcode_service::upgrade_ponytail(
            &instance_id,
            source.as_deref(),
            &mut |message| {
                shell::shell_events::record("mcode-ponytail", message);
                let _ = on_progress.send(message.to_owned());
            },
        );
        match result {
            Ok(changed) => {
                shell::shell_events::record("mcode-ponytail", "更新处理完成");
                Ok(changed)
            }
            Err(error) => {
                shell::shell_events::record("mcode-ponytail", &error);
                Err(format!("{error}；日志：{}", log.display()))
            }
        }
    })
    .await
}

#[tauri::command]
pub async fn check_mcode_ponytail_update(
    app: AppHandle,
    instance_id: String,
    on_progress: Channel<String>,
) -> Result<serde_json::Value, String> {
    blocking(move || {
        let log = LogSpec::new(build_log_kind(), "mcode-ponytail").path_for(
            &shell::process::shell_logs_dir(),
            &shell::process::current_date_string(),
        );
        shell::shell_events::record("mcode-ponytail", "开始检查 Ponytail 更新");
        let result = (|| -> Result<serde_json::Value, String> {
            if kernel::mcode_service::configured_instance_id()?.as_deref()
                != Some(instance_id.as_str())
            {
                return Err("MiniMax 实例已改变，请刷新页面后重试".into());
            }
            let source = crate::plugins::builtin::builtins::find(
                crate::plugins::builtin::builtins::PONYTAIL,
            )
            .and_then(|spec| crate::plugins::builtin::cmd::resolve_plugin_source(&app, spec))
            .ok_or("Ponytail 内置资源不可用，请重新安装应用")?;
            let result = crate::plugins::builtin::mcode_ponytail_source::check_latest(
                &instance_id,
                &source,
                &mut |message| {
                    shell::shell_events::record("mcode-ponytail", message);
                    let _ = on_progress.send(message.to_owned());
                },
            )?;
            if kernel::mcode_service::configured_instance_id()?.as_deref()
                != Some(instance_id.as_str())
            {
                return Err("MiniMax 实例已改变，请重新检查".into());
            }
            serde_json::to_value(result).map_err(|error| error.to_string())
        })();
        match result {
            Ok(value) => {
                shell::shell_events::record("mcode-ponytail", "更新检查完成");
                Ok(value)
            }
            Err(error) => {
                shell::shell_events::record("mcode-ponytail", &error);
                Err(format!("{error}；日志：{}", log.display()))
            }
        }
    })
    .await
}

#[tauri::command]
pub async fn list_mcode_installed_versions() -> Result<serde_json::Value, String> {
    blocking(|| {
        let versions = crate::kernel::mcode_install::installed_versions()?;
        serde_json::to_value(versions).map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn list_mcode_available_versions() -> Result<serde_json::Value, String> {
    blocking(|| {
        let versions = crate::kernel::mcode_install::available_versions()?;
        serde_json::to_value(versions).map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn install_mcode(
    version: Option<String>,
    on_progress: Channel<String>,
) -> Result<(), String> {
    // 不指定版本时按默认版本装；官方版本列表里点哪个版本就装哪个。
    let version = version
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| kernel::mcode_install::default_version().to_string());
    blocking(move || {
        kernel::mcode_service::install(version, &mut |message| {
            let _ = on_progress.send(message.to_owned());
        })
    })
    .await
}

#[tauri::command]
pub async fn remove_mcode_version(version: String) -> Result<(), String> {
    blocking(move || kernel::mcode_service::remove_version(&version)).await
}

#[tauri::command]
pub async fn open_mcode_workbench(app: AppHandle) -> Result<(), String> {
    let watcher_app = app.clone();
    let pending = blocking(move || {
        let _window_guard = crate::lock(mcode_window_lock());
        if shell::shutdown::is_shutting_down() {
            return Err("壳正在退出，已取消打开 MiniMax 工作台".into());
        }
        let status = kernel::mcode_service::status()?;
        if !status.running {
            return Err("MiniMax 工作台未运行，请先启动".into());
        }
        let id = status
            .instance_id
            .ok_or("MiniMax 实例记录不存在，请查看日志")?;
        let port = status.port.ok_or("MiniMax 端口不存在，请查看日志")?;
        crate::harness::mcode_window::open(&app, &id, port)
    })
    .await?;
    // 建窗最多等 20 秒，放在锁外：锁里等会把「停止 MiniMax」与退出一起堵住。
    blocking(move || match pending {
        Some(rx) => crate::harness::mcode_window::await_open(rx),
        None => Ok(()),
    })
    .await?;
    // 工作台可能在上一次壳退出后仍由别的路径拉起：这里同样是接线点。
    crate::notify::mcode_watch::start(&watcher_app);
    Ok(())
}

#[tauri::command]
pub async fn close_mcode_popups(app: AppHandle) -> Result<(), String> {
    blocking(move || crate::harness::mcode_window::dismiss_popups(&app)).await
}

/// 用户确认后清理无法确认归属的旧运行记录（只删记录，不结束进程）。
#[tauri::command]
pub async fn discard_mcode_run_record(
    instance_id: String,
    expected_snapshot: String,
) -> Result<Option<u32>, String> {
    blocking(move || {
        crate::kernel::mcode_service::discard_run_record(&instance_id, &expected_snapshot)
    })
    .await
}

#[tauri::command]
pub async fn stop_mcode(app: AppHandle) -> Result<(), String> {
    let notify_app = app.clone();
    blocking(move || {
        let _window_guard = crate::lock(mcode_window_lock());
        crate::harness::mcode_window::cancel_pending_open();
        kernel::mcode_service::stop()?;
        crate::harness::mcode_window::close_surface(&app)?;
        crate::harness::mcode_window::close_popups(&app)?;
        Ok::<_, String>(())
    })
    .await?;
    // 工作台没了，订阅线程与它的未读一起收尾：残留的数字指向一个已经不存在
    // 的窗口，与 DSH 停止时的处理保持一致。
    crate::notify::mcode_watch::stop();
    crate::notify::task::mark_kernel_read(&notify_app, crate::notify::task::TaskKernel::Mcode);
    Ok(())
}

pub(crate) fn mcode_window_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn close_official_chat_blocking(app: AppHandle) -> Result<(), String> {
    let _mutation_guard = official_chat_mutation_lock()
        .lock()
        .map_err(|_| "官网网页版窗口状态锁已损坏".to_string())?;
    if app.get_webview(OFFICIAL_CHAT_STRIP_LABEL).is_none() {
        return Err("官网网页版未打开，请从概览打开".into());
    }
    close_official_chat_surface(&app)
}

fn close_official_chat_surface(app: &AppHandle) -> Result<(), String> {
    let handle = app.clone();
    session_surface::on_ui(app, move || {
        session_surface::close(&handle, Kind::OfficialChat)
    })
}

/// 在用户从「确认退出」提示中确认完全退出后，拆解整个 Shell。
/// `lib::run` 中的窗口关闭拦截器会先调用 `prevent_close()`，因此这个
/// `destroy()` 才是真正让系统 X 按钮能关闭掉管理面板的唯一动作；之
/// 后 `RunEvent::Exit` 处理器会通过 pid 文件回收任何残留的内核。
///
/// 已确认的退出必须**自己**关闭每一个窗口，而不是把这件事交给
/// `RunEvent::Exit` 处理器——该事件要等到整个事件循环结束才会触发，
/// 在 Windows / Linux 上这要求最后一个窗口已经消失，在 macOS 上则
/// 只有显式退出才会发生（关掉所有窗口并不会让 app 退出）。如果把
/// `official-chat`（或任何临时窗口）丢给 Exit 分支去处理，就会在面
/// 板已经消失后把它——连同整个 macOS 上的 app——留在一侧。所以先销
/// 毁临时窗口，再到主窗口，再退出事件循环本身，这样在每个平台上
/// Exit 分支都能正常跑起来。
#[tauri::command]
pub async fn confirm_close_shell(app: AppHandle) -> Result<(), String> {
    blocking(move || confirm_close_shell_blocking(app)).await
}

fn confirm_close_shell_blocking(app: AppHandle) -> Result<(), String> {
    shell::shutdown::begin();
    // 等已经过闸门的子进程派生结束。退出标记已封住后续派生；
    // 不能持闸门等待主线程处理窗口（RunEvent::Exit 自己也会拿它）。
    drop(shell::shutdown::spawn_gate());
    let _window_guard = crate::lock(mcode_window_lock());
    crate::harness::mcode_window::cancel_pending_open();
    if let Err(error) = kernel::mcode_service::stop() {
        shell::shutdown::cancel();
        return Err(error);
    }
    if let Err(error) = crate::harness::mcode_window::close_popups(&app) {
        shell::shutdown::cancel();
        return Err(error);
    }
    let _mutation_guard = official_chat_mutation_lock().lock().map_err(|_| {
        shell::shutdown::cancel();
        "官网网页版窗口状态锁已损坏".to_string()
    })?;
    let _surface_guard = crate::lock(&harness_window::SURFACE_MUTATION);
    let main = app.get_window("main");
    // 销毁宿主就会关闭其所有原生子 WebView。主面板仍留到最后。
    for kind in [Kind::OfficialChat, Kind::Harness, Kind::McodeWorkbench] {
        if let Some(host) = app.get_window(kind.host_label()) {
            let _ = host.destroy();
        }
    }
    if let Some(window) = app.get_window("log-viewer") {
        let _ = window.destroy();
    }
    if let Some(window) = app.get_window(crate::harness::session_quota_popover::LABEL) {
        let _ = window.destroy();
    }
    if let Some(main) = main {
        main.destroy().map_err(|e| {
            shell::shutdown::cancel();
            e.to_string()
        })?;
    }
    app.exit(0);
    Ok(())
}

/// 移动 `window` 使其左上角位于逻辑屏幕点 `(x, y)` 的右下方一点，并
/// 夹在包含该点的显示器范围内，避免面板落到屏幕外。显示器几何按显
/// 示器换算成逻辑单位（`position` / `size` 是物理量，`scale_factor`
/// 在两者之间桥接）；当没有任何显示器包含该点（显示变更后坐标已过
/// 期）时，回退到主显示器（或第一个枚举到的显示器）。
fn reposition_near(app: &AppHandle, window: &tauri::Window, x: f64, y: f64) {
    let Ok(monitors) = app.available_monitors() else {
        return;
    };
    let containing = monitors.iter().find(|m| {
        let s = m.scale_factor();
        let p = m.position();
        let sz = m.size();
        x >= p.x as f64 / s
            && x < (p.x as f64 + sz.width as f64) / s
            && y >= p.y as f64 / s
            && y < (p.y as f64 + sz.height as f64) / s
    });
    let monitor = match containing.cloned().or_else(|| {
        app.primary_monitor()
            .ok()
            .flatten()
            .or_else(|| monitors.first().cloned())
    }) {
        Some(m) => m,
        None => return,
    };
    let s = monitor.scale_factor();
    let p = monitor.position();
    let sz = monitor.size();
    let (mx, my) = (p.x as f64 / s, p.y as f64 / s);
    let (mw, mh) = (sz.width as f64 / s, sz.height as f64 / s);
    let win = window
        .outer_size()
        .unwrap_or(tauri::PhysicalSize::new(480, 800));
    let (ww, wh) = (win.width as f64 / s, win.height as f64 / s);
    // 让面板在水平方向上以点击的 x 为中心，让拉动点落在窗口的水平中
    // 部；垂直锚点与原来一致——顶部位于点击位置下方约 12 像素处
    // （避开光标），让窗口从小台灯的下方垂下来，而不是纵向跨越台
    // 灯。`.clamp(..)` 在点击位置靠近边缘时仍保证窗口完整落在所在
    // 显示器内；`.max(m*)` 防御窗口比显示器更宽或更高的情况（不然
    // clamp 区间会反掉）。
    let nx = (x - ww / 2.0).clamp(mx, (mx + mw - ww).max(mx));
    let ny = (y + 12.0).clamp(my, (my + mh - wh).max(my));
    let _ = window.set_position(tauri::LogicalPosition::new(nx, ny));
}

// --- 插件 --------------------------------------------------------------------

/// 插件商店以及按内核粒度的物化状态快照。
#[tauri::command]
pub async fn plugin_status(
    state: State<'_, AppState>,
) -> Result<plugins::center::PluginStatus, String> {
    let data_dir = state.data_dir.clone();
    blocking(move || {
        let settings = settings::load_for_shell(settings::current_mode());
        Ok::<_, std::convert::Infallible>(plugins::center::status(&data_dir, &settings))
    })
    .await
}

/// 插件商店命令的共享主体：基于已经缓存好的 node 探测来解析 pnpm
/// （自动安装的进度会被转发），再在 blocking worker 上跑对应的
/// `plugins::` 操作，进度通过通道转发出去。
async fn run_plugin_command(
    app: AppHandle,
    on_event: Channel<String>,
    op: impl FnOnce(&Path, &settings::Settings, &Path, &mut dyn FnMut(&str)) -> Result<(), AppError>
        + Send
        + 'static,
) -> Result<(), String> {
    let data_dir = app.state::<AppState>().data_dir.clone();
    blocking(move || -> Result<(), String> {
        let state = app.state::<AppState>();
        let _lifecycle_guard = crate::lock(&state.lifecycle);
        let settings = settings::load_for_shell(settings::current_mode());
        let node_info = cached_node(&state, &settings);
        let promise_send = on_event.clone();
        let (_, pnpm_exe) = promise_pnpm(&data_dir, &node_info, move |msg| {
            let _ = promise_send.send(msg.to_string());
        })?;
        let mut progress = |msg: &str| {
            let _ = on_event.send(msg.to_string());
        };
        op(&data_dir, &settings, &pnpm_exe, &mut progress).map_err(|e| e.to_string())
    })
    .await
}

/// 安全网 P0：用户主动变更配置**之前**打一个 `pre-change` 快照。
///
/// **只打点、绝不阻断**。快照写不进去（磁盘满、文档损坏）绝不能让用户的
/// 安装 / 卸载失败——那等于用安全网反过来卡住用户正事。失败只写 stderr。
fn record_pre_change(data_dir: &Path, settings: &settings::Settings) {
    let (family, instance_id) = plugins::center::default_instance_key();
    if let Err(error) = crate::diagnostics::snapshot::record(
        data_dir,
        &family,
        &instance_id,
        &settings.profile,
        settings.port,
        crate::diagnostics::snapshot::reason::PRE_CHANGE,
    ) {
        eprintln!("dsh-xlink: 记录变更前快照失败：{error}");
    }
}

/// 变更类插件命令的入口：先打回退点，再走 [`run_plugin_command`]。
///
/// 读类命令（检查更新、拉目录）**不能**用它——那些动作不改配置，打一个
/// 「变更前」快照是假的，会把真有价值的回退点挤掉。
async fn run_plugin_mutation_command(
    app: AppHandle,
    on_event: Channel<String>,
    op: impl FnOnce(&Path, &settings::Settings, &Path, &mut dyn FnMut(&str)) -> Result<(), AppError>
        + Send
        + 'static,
) -> Result<(), String> {
    let data_dir = app.state::<AppState>().data_dir.clone();
    let settings = settings::load_for_shell(settings::current_mode());
    // 装完新内核要重跑插件接线，同样会改写实例 profile：先确认这个实例没被
    // 另一个壳的内核占着。
    let (family, instance_id) = shell::instance::resolve_default();
    shell::instance::ensure_instance_mutable(family, instance_id, "安装内核")?;
    record_pre_change(&data_dir, &settings);
    run_plugin_command(app, on_event, op).await
}

/// 把一个社区插件（npm 包名或 git URL）安装到中央商店，物化到每个内
/// 核，并完成 profile 接线。
///
/// `mode` 是安装时的物化模式。它是可选的，所以调用方不必在安装时决
/// 定——「已安装」列表拥有模式开关界面（`plugin_set_mode`），而
/// `plugins::install` 在调用方传入除 `copy` 之外的任何值时已经会回
/// 退到 `link`。
#[tauri::command]
pub async fn plugin_install(
    app: AppHandle,
    spec: String,
    mode: Option<String>,
    on_event: Channel<String>,
) -> Result<(), String> {
    let mode = mode.unwrap_or_else(|| String::from("link"));
    run_plugin_mutation_command(
        app,
        on_event,
        move |data_dir, settings, pnpm_exe, progress| {
            plugins::center::install(data_dir, settings, pnpm_exe, &spec, &mode, progress)
                .map(|_| ())
        },
    )
    .await
}

/// 拉取一个已安装插件的最新版本并重新物化。
#[tauri::command]
pub async fn plugin_update(
    app: AppHandle,
    id: String,
    on_event: Channel<String>,
) -> Result<(), String> {
    run_plugin_mutation_command(
        app,
        on_event,
        move |data_dir, settings, pnpm_exe, progress| {
            plugins::center::update(data_dir, settings, pnpm_exe, &id, progress).map(|_| ())
        },
    )
    .await
}

/// 在所有位置（商店、各内核、profile 接线）卸载一个插件。
#[tauri::command]
pub async fn plugin_uninstall(
    app: AppHandle,
    id: String,
    on_event: Channel<String>,
) -> Result<(), String> {
    run_plugin_mutation_command(
        app,
        on_event,
        move |data_dir, settings, pnpm_exe, progress| {
            plugins::center::uninstall(data_dir, settings, pnpm_exe, &id, progress)
        },
    )
    .await
}

/// 重新物化所有内容并重新接线 profile（「同步」按钮）。
#[tauri::command]
pub async fn plugin_sync(app: AppHandle, on_event: Channel<String>) -> Result<(), String> {
    run_plugin_mutation_command(
        app,
        on_event,
        move |data_dir, settings, pnpm_exe, progress| {
            plugins::center::sync_all(data_dir, settings, pnpm_exe, progress)
        },
    )
    .await
}

/// 切换一个插件的物化模式（link/copy）并重新同步。
#[tauri::command]
pub async fn plugin_set_mode(
    app: AppHandle,
    id: String,
    mode: String,
    on_event: Channel<String>,
) -> Result<(), String> {
    run_plugin_mutation_command(
        app,
        on_event,
        move |data_dir, settings, pnpm_exe, progress| {
            plugins::center::set_mode(data_dir, settings, pnpm_exe, &id, &mode, progress)
        },
    )
    .await
}

/// 检查每个已安装插件在其来源处是否有更新版本。
#[tauri::command]
pub async fn plugin_check_updates(
    state: State<'_, AppState>,
) -> Result<Vec<plugins::center::UpdateInfo>, String> {
    let data_dir = state.data_dir.clone();
    blocking(move || plugins::center::check_updates(&data_dir)).await
}

/// 处理一次启动故障中的一项被隔离插件。
///
/// - `remove`：完整卸载（商店、各内核的物化、profile 接线）；隔离
///   记录随之一起删除。
/// - `enable`：删除隔离记录并立即重新接线。已经运行的内核保持它当
///   前的插件集合，直到下次重启——UI 会向用户说明，因为重新启用
///   一个确实有问题的插件，下次重启只会再次复现启动失败（防护会再
///   跑一遍，不会丢失任何东西）。
#[tauri::command]
pub async fn plugin_resolve(
    app: AppHandle,
    id: String,
    action: String,
    on_event: Channel<String>,
) -> Result<(), String> {
    match action.as_str() {
        "remove" => {
            run_plugin_mutation_command(
                app,
                on_event,
                move |data_dir, settings, pnpm_exe, progress| {
                    plugins::center::uninstall(data_dir, settings, pnpm_exe, &id, progress)
                },
            )
            .await
        }
        "enable" => {
            let data_dir = app.state::<AppState>().data_dir.clone();
            blocking(move || -> Result<(), String> {
                let state = app.state::<AppState>();
                let _lifecycle_guard = crate::lock(&state.lifecycle);
                let _store_guard = plugins::center::lock_store();
                quarantine::remove(&data_dir, &id).map_err(|e| e.to_string())?;
                let settings = settings::load_for_shell(settings::current_mode());
                let node_info = cached_node(&state, &settings);
                // 重新接线需要 pnpm；这条路径没有长安装，所以没有可流式推送的消
                // 息——只跑一次 profile 重新同步。
                let mut noop = |_: &str| {};
                let (_, pnpm_exe) = promise_pnpm(&data_dir, &node_info, &mut noop)?;
                plugins::center::ensure_wiring(&data_dir, &settings, &pnpm_exe, &mut noop)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            })
            .await
        }
        other => Err(format!("未知操作 {other:?}，支持 remove / enable")),
    }
}

// --- 技能 --------------------------------------------------------------------
// --- 技能 --------------------------------------------------------------------

/// 技能商店以及按技能的 active-root 状态快照。
#[tauri::command]
pub async fn skill_status() -> Result<skills::manage::SkillStatus, String> {
    blocking(|| Ok::<_, std::convert::Infallible>(skills::manage::status())).await
}

/// 技能商店命令的共享主体：在 blocking worker 上运行 `skills::` 操作，
/// 并通过通道把进度转发出去。技能不需要 pnpm / profile 接线，因此这
/// 条路径比 `run_plugin_command` 更精简。
pub(crate) async fn run_skill_command(
    app: AppHandle,
    on_event: Channel<String>,
    op: impl FnOnce(&mut dyn FnMut(&str)) -> Result<(), AppError> + Send + 'static,
) -> Result<(), String> {
    let locale_root = skills::pstack_i18n::resolve_locale_root(&app);
    blocking(move || -> Result<(), String> {
        let state = app.state::<AppState>();
        let _lifecycle_guard = crate::lock(&state.lifecycle);
        let mut progress = |msg: &str| {
            let _ = on_event.send(msg.to_string());
        };
        op(&mut progress).map_err(|e| e.to_string())?;
        if let Some(root) = locale_root.as_deref() {
            let outcome = skills::pstack_i18n::apply_installed(root);
            if outcome.changed {
                skills::manage::reconcile();
            }
        }
        Ok(())
    })
    .await
}

/// 安装一个技能包（npm spec、git URL 或本地目录路径）到中央商店，
/// 并把它包含的技能物化到内核的技能根目录。运行中的工作台通过内核
/// watcher 实时接收变更。Shell 一律请求 link 模式；`ensure_entry` 在
/// 符号链接不可用时会自己回退到 copy，而实际使用的模式会通过
/// `SkillRow.actual_mode` 回传给 UI。
#[tauri::command]
pub async fn skill_install(
    app: AppHandle,
    spec: String,
    on_event: Channel<String>,
) -> Result<(), String> {
    run_skill_command(app, on_event, move |progress| {
        skills::manage::install(&spec, "link", progress).map(|_| ())
    })
    .await
}

/// 拉取一个已安装技能包的最新版本，并在 active root 中协调它的技能。
#[tauri::command]
pub async fn skill_update(
    app: AppHandle,
    id: String,
    on_event: Channel<String>,
) -> Result<(), String> {
    run_skill_command(app, on_event, move |progress| {
        skills::manage::update(&id, progress).map(|_| ())
    })
    .await
}

/// 在所有位置（active root 条目 + 商店树）卸载一个技能包。
#[tauri::command]
pub async fn skill_uninstall(
    app: AppHandle,
    id: String,
    on_event: Channel<String>,
) -> Result<(), String> {
    run_skill_command(app, on_event, move |progress| {
        skills::manage::uninstall(&id, progress)
    })
    .await
}

/// 启用或禁用某个包的某一个技能（在根目录中 link/unlink）。
#[tauri::command]
pub async fn skill_set_enabled(
    app: AppHandle,
    id: String,
    name: String,
    enabled: bool,
    on_event: Channel<String>,
) -> Result<(), String> {
    run_skill_command(app, on_event, move |progress| {
        skills::manage::set_enabled(&id, &name, enabled, progress)
    })
    .await
}

/// 设置某个技能是否接入 MiniMax（安装与中央库是全局的，这里只改目标标记）。
/// 不动物化、不影响 DSH；下次启动 MiniMax 时生效。
#[tauri::command]
pub async fn skill_set_mcode_enabled(
    id: String,
    name: String,
    enabled: bool,
) -> Result<(), String> {
    blocking(move || skills::manage::set_mcode_enabled(&id, &name, enabled)).await
}

/// 包级总开关：一次启用/停用整包全部技能（只有 pstack 镜像包走这条路）。
///
/// 与 `skill_set_enabled` 的区别是原子性：调用方看到的是一行开关，所以全开
/// 中途遇冲突时要整批回滚，不能留下半包启用。
#[tauri::command]
pub async fn skill_set_package_enabled(
    app: AppHandle,
    id: String,
    enabled: bool,
    on_event: Channel<String>,
) -> Result<(), String> {
    run_skill_command(app, on_event, move |progress| {
        skills::manage::set_package_enabled(&id, enabled, progress)
    })
    .await
}

/// 包级 MiniMax 总开关：整包统一置为接入/不接入，不碰活动视图与 DSH。
#[tauri::command]
pub async fn skill_set_package_mcode_enabled(id: String, enabled: bool) -> Result<(), String> {
    blocking(move || skills::manage::set_package_mcode_enabled(&id, enabled)).await
}

/// 把技能包回退到**应用内置**的 pstack 快照（离线，保留逐技能启用状态）。
///
/// 只有内置包 id 才接受；快照缺失/损坏时直接报错。确认框与按钮在 UI，
/// 判据（包 id 与内置 commit）由后端给——前端不硬编码 URL 或 commit。
#[tauri::command]
pub async fn skill_rollback_builtin(
    app: AppHandle,
    id: String,
    on_event: Channel<String>,
) -> Result<(), String> {
    let bundle_root = skills::builtin::resolve_bundle_root(&app);
    let app_version = app.package_info().version.to_string();
    run_skill_command(app, on_event, move |progress| {
        if let Some(reason) = bundle_root.problem() {
            return Err(AppError::Skill(reason.to_string()));
        }
        skills::builtin::rollback_builtin(
            &shell::paths::dirs_home(),
            &app_version,
            bundle_root.ready(),
            &id,
            progress,
        )
        .map(|_| ())
    })
    .await
}

/// 把盖住活动视图的那几份同名条目**改名让路**（只改名，不删除；回退 = 改回
/// 原名）。面板上的「移走被盖住的条目」，不要求工作台停止——内核 watcher 会
/// 自己发现，壳管理的那一份当场接管。
#[tauri::command]
pub async fn skill_move_aside_shadowed(
    app: AppHandle,
    on_event: Channel<String>,
) -> Result<(), String> {
    run_skill_command(app, on_event, move |progress| {
        skill_shadow::move_aside_shadowed(progress)
    })
    .await
}

/// 检查每个已安装的技能包在其来源处是否有更新版本。
#[tauri::command]
pub async fn skill_check_updates() -> Result<Vec<skills::manage::SkillUpdateInfo>, String> {
    blocking(skills::manage::check_updates).await
}

// ─── P2：实例管理命令 ────────────────────────────────────────────────────
//
// 多内核改造 P2 把"实例"作为管理单位引入。下面的命令暴露给 UI：
//   - list_instances / get_instance：列 / 查
//   - create_instance / delete_instance / rename_instance：增删改
//   - set_default_instance：切到某个实例
//   - start_instance / stop_instance / restart_instance：生命周期
//
// 旧 start_kernel / stop_kernel 仍按 legacy data_dir 单实例工作，但 setup()
// 在 [`crate::shell::instance::ensure_default_registered`] 里会先把现有用户的
// active.txt + settings 吸收为当前壳的默认实例，让 UI 能立刻看到「我的实例」。
//
// **「把旧状态吸收成默认实例」只有一个入口：`ensure_default_registered`。**
// 这里曾挂过一个同名的 Tauri 命令 `ensure_default_instance_migrated`，
// 前端从来没有调用者（全仓只有权限清单和注释提到它），而它把 id hard-code 成
// `DEFAULT_INSTANCE_ID` —— dev 壳一旦走到它，就会往共享注册表里塞一条名为
// `default`、端口取 dev 的 3091、`kernel_version` 为空的幽灵记录，并把共享指针
// 一并改写掉（下面 `set_default_instance` 当年犯的是同一个错，只是它是活的）。
// 两条纪律因此写进门禁（`scripts/check-invariants.mjs`）：
//   ① 生产代码里 `InstanceRecord::new` 的 id 实参不得是常量；
//   ② 注册表那个共享的 `default_instance_id` 只准 `instance.rs` 写。

/// UI 看到的实例摘要：注册表条目 + 运行时状态。
#[derive(serde::Serialize)]
pub struct InstanceSummary {
    pub record: shell::instance::InstanceRecord,
    pub runtime: shell::instance::InstanceRuntime,
    pub is_default: bool,
}

/// UI 列实例。`family` 暂固定为 `"dsh"`，未来 mcode 通过独立命令暴露。
#[tauri::command]
pub async fn list_instances() -> Result<Vec<InstanceSummary>, String> {
    blocking(move || -> Result<Vec<InstanceSummary>, String> {
        let _guard = crate::lock(shell::instance::lifecycle_mutex());
        let registry =
            shell::instance::load_registry().map_err(|e| format!("读取实例注册表失败：{e}"))?;
        let summaries = registry
            .instances
            .iter()
            .map(|record| {
                let runtime = shell::instance::load_runtime(&record.kernel_family, &record.id);
                // 「默认」按**当前壳**判定：用户切过页签就用他选的那个，否则用
                // 按壳分家的默认值。不看注册表里那个共享字段——它是 release 壳
                // 的族解析输入，拿它标 UI 会让两个壳互相把对方的实例标成"默认"。
                let is_default = record.id == shell::instance::current_instance_id();
                InstanceSummary {
                    record: record.clone(),
                    runtime,
                    is_default,
                }
            })
            .collect::<Vec<_>>();
        Ok(summaries)
    })
    .await
}

/// UI 创建实例。
#[tauri::command]
pub async fn create_instance(
    app: AppHandle,
    id: String,
    port: u16,
    label: Option<String>,
) -> Result<InstanceSummary, String> {
    let data_dir = app.state::<AppState>().data_dir.clone();
    blocking(move || -> Result<InstanceSummary, String> {
        let _guard = crate::lock(shell::instance::lifecycle_mutex());
        shell::paths::validate_id_component(&id).map_err(str::to_owned)?;
        let now_ms = crate::shell::process::epoch_millis();
        let mut record = shell::instance::InstanceRecord::new(
            id.clone(),
            shell::instance::KERNEL_FAMILY_DSH,
            port,
            now_ms,
        );
        record.label = label;
        shell::instance::register_new_instance(&record)?;
        let runtime = shell::instance::load_runtime(&record.kernel_family, &record.id);
        let _ = data_dir;
        Ok(InstanceSummary {
            record,
            runtime,
            is_default: shell::instance::current_instance_id() == id,
        })
    })
    .await
}

/// UI 删除实例（仅未运行中的实例）。
#[tauri::command]
pub async fn delete_instance(app: AppHandle, id: String) -> Result<(), String> {
    let data_dir = app.state::<AppState>().data_dir.clone();
    blocking(move || -> Result<(), String> {
        let _guard = crate::lock(shell::instance::lifecycle_mutex());
        let registry =
            shell::instance::load_registry().map_err(|e| format!("读取注册表失败：{e}"))?;
        let Some(record) = registry.get(&id).cloned() else {
            return Err(format!("实例 {id} 不存在"));
        };
        if kernel::lifecycle::instance_workbench_running(&record.kernel_family, &id, record.port) {
            return Err(format!("实例 {id} 仍在运行，请先停止后再删除"));
        }
        // 后台上游更新写实例目录。删除完成后，排队的任务会发现目录已不存在。
        let _upstream_sync = crate::lock(&crate::plugins::builtin::upstream::SYNC_MUTATION);
        let _memory_lock =
            crate::memory::share::lock_grants().map_err(|error| error.to_string())?;
        shell::instance::delete_instance_dirs(&record)
            .map_err(|e| format!("清理实例目录失败：{e}"))?;
        let mut registry = registry;
        registry.remove(&id);
        // 被删的正是本壳默认指针指向的那个 → 置空（指针的维护只在 instance.rs
        // 里做，见 `instance::forget_default_pointer`）。置 `None` 而不是改指某个
        // 兄弟实例：下次启动的 `ensure_default_registered` 会按本壳默认值重建。
        shell::instance::forget_default_pointer(&mut registry, &id);
        // 本壳自己选中的就是被删的那个 → 退回按壳分家的默认值，别让壳停在一个
        // 已经不存在的实例上。
        let mode = crate::shell::settings::current_mode();
        let mut settings = crate::shell::settings::load_for_shell(mode);
        if settings.current_instance_id.as_deref() == Some(id.as_str()) {
            settings.current_instance_id = None;
            crate::shell::settings::save_for_shell(mode, &settings).map_err(|e| e.to_string())?;
        }
        shell::instance::save_registry(&registry).map_err(|e| format!("写入注册表失败：{e}"))?;
        let _ = data_dir;
        Ok(())
    })
    .await
}

/// UI 把本壳切到某个实例。
///
/// **只写壳自己的 settings**，绝不碰注册表里那份共享的 `default_instance_id`
/// ——它是 release 壳 `data_dir` 族解析的输入（见 [`instance::default_family`]）。
/// 当年这个命令直接 `registry.default_instance_id = Some(id)`，后果是 dev 壳在
/// 顶部点一下页签就把共享指针永久改成了 `default-dev`，而
/// `ensure_default_registered` 的认领条件是「无人认领」，被改之后它再也不会
/// 纠正回来，只能手改注册表文件。
#[tauri::command]
pub async fn set_default_instance(id: String) -> Result<(), String> {
    blocking(move || -> Result<(), String> {
        let _guard = crate::lock(shell::instance::lifecycle_mutex());
        let registry =
            shell::instance::load_registry().map_err(|e| format!("读取注册表失败：{e}"))?;
        if registry.get(&id).is_none() {
            return Err(format!("实例 {id} 不存在"));
        }
        shell::instance::set_current_instance_id(&id)
    })
    .await
}

/// UI 按实例启动。`node` 走 shell settings；启动逻辑委托给
/// [`kernel::start_instance`]。
#[tauri::command]
pub async fn start_instance(
    app: AppHandle,
    id: String,
) -> Result<kernel::lifecycle::InstanceStartReport, String> {
    let data_dir = app.state::<AppState>().data_dir.clone();
    blocking(
        move || -> Result<kernel::lifecycle::InstanceStartReport, String> {
            let _guard = crate::lock(shell::instance::lifecycle_mutex());
            start_instance_locked(&app, &data_dir, &id)
        },
    )
    .await
}

/// 启动实例的实体；调用方必须持有 `lifecycle_mutex`。
fn start_instance_locked(
    app: &AppHandle,
    data_dir: &Path,
    id: &str,
) -> Result<kernel::lifecycle::InstanceStartReport, String> {
    const ABORTED: &str = "壳正在退出，已取消启动";
    let id = id.to_string();
    let data_dir = data_dir.to_path_buf();
    // 壳正在退出时不再派生新内核：与看护路径共用同一套退出标记与
    // 派生闸门，否则这条入口能在退出清理之后拉起一个占端口的孤儿。
    if crate::shell::shutdown::is_shutting_down() {
        return Err(String::from(ABORTED));
    }
    let settings = settings::load_for_shell(settings::current_mode());
    let family = shell::instance::KERNEL_FAMILY_DSH;
    let log_path = kernel::lifecycle::current_kernel_log_path(&data_dir, family, &id);
    let emit_incident = |incident: &guard::Incident| {
        if let Some(window) = app.get_window("main") {
            let _ = window.emit("harness-fault", incident);
        }
    };
    // 先对账上一份启动凭据：预期退出静默清理；真正的意外退出写 pending 事故，
    // 这样即便随后 Node 探测失败也能把崩溃摘要附到失败事故里，不会泄露 ledger。
    let _ = guard::reconcile_previous_launch(&data_dir, family, &id);
    // 不走 cached_node —— instance 启动可能发生在面板不知道的实例上；
    // 至少重探一次避免拿旧缓存拒绝。
    let node_info = {
        use crate::node::detect::resolve as node_resolve;
        let mut probe = settings.clone();
        probe.node_path = None;
        node_resolve(&probe, &data_dir)
    };
    if !node_info.ok {
        let code = crate::kernel::start_failure::classify_detail(&node_info.reason);
        let failure = crate::kernel::start_failure::StartFailure::new(
            crate::kernel::start_failure::StartStage::DetectNode,
            code,
            node_info.reason.clone(),
        )
        .with_context(
            family,
            &id,
            kernel::lifecycle::read_active(&data_dir).as_deref(),
        );
        failure.record();
        let incident = guard::report_start_failure(&data_dir, family, &id, &failure, &log_path);
        emit_incident(&incident);
        return Err(node_info.reason.clone());
    }
    let node_path = PathBuf::from(node_info.path.clone());
    // 派生闸门只包住 `start_instance`：退出路径拿同一把闸门，
    // 拿到后就能确定「不会再有新的实例 pid」。
    let child = {
        let _spawn_gate = crate::shell::shutdown::spawn_gate();
        if crate::shell::shutdown::is_shutting_down() {
            return Err(String::from(ABORTED));
        }
        kernel::lifecycle::start_instance_detailed(family, &id, &data_dir, &node_path, &settings)
            .map_err(|failure| {
                failure.record();
                let incident =
                    guard::report_start_failure(&data_dir, family, &id, &failure, &log_path);
                emit_incident(&incident);
                failure.detail
            })?
    };
    let now_ms = crate::shell::process::epoch_millis();
    let mut runtime = shell::instance::load_runtime(family, &id);
    runtime.status = shell::instance::InstanceStatus::Running;
    runtime.last_updated_ms = now_ms;
    runtime.port = Some(settings.port);
    let _ = shell::instance::save_runtime(family, &id, &runtime);
    if child.is_some() {
        spawn_kernel_exit_watcher(app, &data_dir, family, &id);
        crate::plugins::builtin::upstream::schedule_check(family, &id);
    }
    // 成功启动统一清理 last-incident 并只提示一次 pending 崩溃。
    if let Some(incident) = crate::diagnostics::startup_run::consume_crash_on_success(&data_dir) {
        emit_incident(&incident);
    }
    Ok(kernel::lifecycle::InstanceStartReport {
        instance_id: id,
        started: child.is_some(),
        warning: None,
    })
}

/// UI 按实例停止。
#[tauri::command]
pub async fn stop_instance(app: AppHandle, id: String) -> Result<(), String> {
    let _ = app;
    blocking(move || -> Result<(), String> {
        let _guard = crate::lock(shell::instance::lifecycle_mutex());
        let family = shell::instance::KERNEL_FAMILY_DSH;
        kernel::lifecycle::stop_instance(family, &id).map_err(|e| format!("{e}"))?;
        Ok(())
    })
    .await
}

/// 探测 + 决策 + 停止在调用方已持有 `lifecycle_mutex` 的同一次临界区里完成，
/// 避免「探测后实例被替换 / 锁释放窗口」导致停错实例。`defer_start` 为真时只
/// 按复探结论停止旧实例（供 UI 在启用插件等步骤后再启动）；否则在同一把锁内
/// 继续启动。
fn restart_instance_locked(
    app: &AppHandle,
    data_dir: &Path,
    id: &str,
    defer_start: bool,
) -> Result<kernel::lifecycle::InstanceStartReport, String> {
    restart_instance_with(data_dir, id, defer_start, |data_dir, id| {
        start_instance_locked(app, data_dir, id)
    })
}

/// 重启流程的可测试核心：探测、决策、停止在调用方已持有的同一把生命周期锁内；
/// 需要继续启动时调用 `start`。`defer_start` 只停止，由 UI 在完成中间步骤后再
/// 走正常启动入口。
fn restart_instance_with(
    data_dir: &Path,
    id: &str,
    defer_start: bool,
    start: impl FnOnce(&Path, &str) -> Result<kernel::lifecycle::InstanceStartReport, String>,
) -> Result<kernel::lifecycle::InstanceStartReport, String> {
    const ABORTED: &str = "壳正在退出，已取消重启";
    let family = shell::instance::KERNEL_FAMILY_DSH;
    let log_path = kernel::lifecycle::current_kernel_log_path(data_dir, family, id);
    let candidate = kernel::lifecycle::inspect_restart_candidate(family, id, &log_path);
    let candidate = match candidate {
        Some(candidate)
            if candidate.identity == kernel::lifecycle::RestartIdentity::SameInstance
                && !candidate.responsive =>
        {
            Some(kernel::lifecycle::reprobe_restart_candidate(
                candidate, &log_path,
            ))
        }
        other => other,
    };
    match kernel::lifecycle::plan_restart_probe(candidate.as_ref()) {
        kernel::lifecycle::RestartPlan::KeepSlowStart { pid } => {
            Ok(kernel::lifecycle::InstanceStartReport {
                instance_id: id.to_string(),
                started: false,
                warning: Some(format!(
                    "实例 {id} 的进程 {pid} 仍在启动中且暂时没有应答，复探后保留现有进程（未判定为挂死）；请稍后再确认状态"
                )),
            })
        }
        kernel::lifecycle::RestartPlan::RefuseUnknown { pid } => Err(format!(
            "实例 {id} 的进程 {pid} 无法按 pid + launch nonce 确认仍属于当前实例，已拒绝强制重启；请先查看状态与日志"
        )),
        kernel::lifecycle::RestartPlan::RestartNow { .. }
        | kernel::lifecycle::RestartPlan::StartFresh => {
            let _ = guard::reconcile_previous_launch(data_dir, family, id);
            if crate::shell::shutdown::is_shutting_down() {
                return Err(String::from(ABORTED));
            }
            // stop_instance_with_reason 只在确认 Ours 时写 Restart 标记，停止失败会
            // 自动回滚；Gone/StartFresh 路径不会写预期标记。
            kernel::lifecycle::stop_instance_with_reason(
                family,
                id,
                kernel::lifecycle_state::ExpectedExitReason::Restart,
            )
            .map_err(|e| e.to_string())?;
            if defer_start {
                return Ok(kernel::lifecycle::InstanceStartReport {
                    instance_id: id.to_string(),
                    started: false,
                    warning: None,
                });
            }
            if crate::shell::shutdown::is_shutting_down() {
                return Err(String::from(ABORTED));
            }
            start(data_dir, id)
        }
    }
}

/// UI 按实例重启。
///
/// 显式重启前先复探现有实例：有应答的实例按正常重启处理；无应答但仍在完整
/// 就绪窗口 / 日志仍有进度（含轮转日志）的慢启动会保留、不判挂死；进程已不在
/// （Gone）按新鲜启动处理；只有 pid + launch nonce 确认还是同一实例且再次复探
/// 仍无应答时，才替换挂死的旧进程。探测、决策、停止、启动全在同一把
/// `lifecycle_mutex` 内完成。
#[tauri::command]
pub async fn restart_instance(
    app: AppHandle,
    id: String,
    defer_start: Option<bool>,
) -> Result<kernel::lifecycle::InstanceStartReport, String> {
    let data_dir = app.state::<AppState>().data_dir.clone();
    let defer_start = defer_start.unwrap_or(false);
    blocking(
        move || -> Result<kernel::lifecycle::InstanceStartReport, String> {
            let _guard = crate::lock(shell::instance::lifecycle_mutex());
            restart_instance_locked(&app, &data_dir, &id, defer_start)
        },
    )
    .await
}

#[cfg(test)]
mod restart_flow_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn temp_restart_home(tag: &str) -> PathBuf {
        let home = std::env::temp_dir().join(format!(
            "dsh-restart-flow-{tag}-{}-{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::create_dir_all(&home).expect("temp home");
        home
    }

    fn setup_instance(data_dir: &Path, family: &str, id: &str) -> PathBuf {
        let home = data_dir.parent().expect("data parent").to_path_buf();
        std::fs::create_dir_all(data_dir).expect("data dir");
        let record = shell::instance::InstanceRecord::new(
            id,
            family,
            3091,
            crate::shell::process::epoch_millis(),
        );
        shell::instance::ensure_instance_dirs(&record).expect("instance dirs");
        shell::instance::save_record_to_disk(&record).expect("save instance record");
        home
    }

    #[test]
    fn restart_instance_gone_ledger_reconciles_crash_without_writing_expected() {
        let home = temp_restart_home("gone");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let data_dir = home.join("desktop");
        let _ = setup_instance(&data_dir, "dsh", "restart-gone");
        // 当前测试进程的命令行不是 dsh 内核 → pid_identity = NotOurs => Gone。
        crate::kernel::lifecycle_state::record_launch(
            "dsh",
            "restart-gone",
            std::process::id(),
            3091,
            Some("0.8.10"),
        );
        let started = AtomicBool::new(false);
        let report = restart_instance_with(&data_dir, "restart-gone", true, |_, _| {
            started.store(true, Ordering::SeqCst);
            panic!("defer_start 不应调用启动");
        })
        .expect("Gone 实例按新鲜启动路径处理并停止旧记录");
        assert!(!report.started);
        assert!(report.warning.is_none());
        assert!(
            crate::kernel::lifecycle_state::read_record("dsh", "restart-gone").is_none(),
            "Gone 账本由启动前对账消费，且不能写 Restart 预期标记掩盖崩溃"
        );
        assert!(
            crate::diagnostics::startup_run::load_pending_crash(&data_dir).is_some(),
            "没有预期标记的 Gone 账本应产生一次性崩溃事故"
        );
        assert!(!started.load(Ordering::SeqCst));
        drop(_guard);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn restart_instance_without_defer_starts_after_stop_under_same_lock_contract() {
        let home = temp_restart_home("start");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let data_dir = home.join("desktop");
        let _ = setup_instance(&data_dir, "dsh", "restart-start");
        crate::kernel::lifecycle_state::record_launch(
            "dsh",
            "restart-start",
            std::process::id(),
            3091,
            Some("0.8.10"),
        );
        let called = AtomicBool::new(false);
        let report = restart_instance_with(&data_dir, "restart-start", false, |_, id| {
            called.store(true, Ordering::SeqCst);
            Ok(kernel::lifecycle::InstanceStartReport {
                instance_id: id.to_string(),
                started: true,
                warning: None,
            })
        })
        .expect("重启成功");
        assert!(
            called.load(Ordering::SeqCst),
            "defer_start=false 必须继续启动"
        );
        assert!(report.started);
        drop(_guard);
        let _ = std::fs::remove_dir_all(&home);
    }
}

#[cfg(test)]
mod workbench_url_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn respond(mut stream: TcpStream, new_token: &str) {
        let mut request = [0u8; 4096];
        let size = stream.read(&mut request).unwrap_or(0);
        let request = String::from_utf8_lossy(&request[..size]);
        let status = if request.contains(&format!("token={new_token}")) {
            "303 See Other"
        } else {
            "401 Unauthorized"
        };
        let response =
            format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let _ = stream.write_all(response.as_bytes());
    }

    #[test]
    fn waits_for_current_token_when_daily_log_contains_previous_process_token() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind probe server");
        listener
            .set_nonblocking(true)
            .expect("set probe server nonblocking");
        let port = listener.local_addr().expect("probe address").port();
        let stale_token = "stale-process-token";
        let current_token = "current-process-token";
        let root = std::env::temp_dir().join(format!(
            "dsh-xlink-workbench-url-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        // P1：`kernel::logs_dir` 现在指向 shell-aware 路径（解析
        // `DSH_XLINK_HOME`，忽略传入的 data_dir）。必须先 scoping 再算
        // `log_path`，否则夹具会写进用户真实的 `~/.dsh-xlink` 日志，
        // 而被测代码在临时目录里什么也读不到。
        let _xlink_home = crate::tests::scoped_xlink_home(&root);
        let log_path = kernel::lifecycle::current_kernel_log_path(
            &root,
            crate::shell::instance::KERNEL_FAMILY_DSH,
            // 夹具必须跟生产同一套解析：默认实例按壳分家（dev 壳是
            // `default-dev`），写死 `default` 会让夹具与被测代码看不同的日志。
            crate::shell::instance::resolve_default().1,
        );
        fs::create_dir_all(log_path.parent().expect("log parent")).expect("create log dir");
        fs::write(
            &log_path,
            format!("dsh web: http://127.0.0.1:{port}/?token={stale_token}\n"),
        )
        .expect("write stale token");

        let stop_server = Arc::new(AtomicBool::new(false));
        let server_stop = Arc::clone(&stop_server);
        let server = std::thread::spawn(move || {
            while !server_stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => respond(stream, current_token),
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        let log_for_append = log_path.clone();
        let append = std::thread::spawn(move || {
            // 真实启动中端口先监听，`dsh web:` 要等插件加载与启动审计
            // （可选插件超时本身就有 10 秒）后才出现。等过旧上限再写，
            // 防止把“端口已开但 URL 还没打印”误判成失败。
            std::thread::sleep(Duration::from_millis(10_500));
            let mut log = fs::OpenOptions::new()
                .append(true)
                .open(log_for_append)
                .expect("open log for current token");
            writeln!(
                log,
                "dsh web: http://127.0.0.1:{port}/?token={current_token}"
            )
            .expect("append current token");
        });

        let result = kernel_workbench_url(&root, port);

        append.join().expect("append thread");
        stop_server.store(true, Ordering::Relaxed);
        server.join().expect("probe server thread");
        fs::remove_dir_all(&root).expect("remove test data");
        assert_eq!(
            result,
            Ok(format!("http://127.0.0.1:{port}/?token={current_token}"))
        );
    }
}

#[cfg(test)]
mod log_listing_tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn sorted(names: &[&str]) -> Vec<String> {
        let mut owned: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        owned.sort_by(|a, b| compare_log_names(a, b));
        owned
    }

    /// 在真实目录里跑一遍面板用的列举路径（含扩展名过滤），返回文件名字序列。
    fn listed(dir: &Path) -> Vec<String> {
        collect_log_entries(dir)
            .expect("listing logs")
            .into_iter()
            .map(|entry| entry.name)
            .collect()
    }

    fn temp_logs_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "dsh-xlink-logs-{}-{}-{}",
            label,
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).expect("create temp logs dir");
        dir
    }

    #[test]
    fn listing_includes_rotated_backups_and_skips_other_extensions() {
        // P2-4 的核心：轮转出去的 `<base>.<n>.log` 必须在面板列表里可见，
        // 而 `notes.txt`、`X.log.1`（旧命名，扩展名是 `1`）都不该混进来。
        let dir = temp_logs_dir("rotation");
        for name in [
            "release-kernel-2026-09-10.log",
            "release-kernel-2026-09-10.1.log",
            "release-kernel-2026-09-10.2.log",
            "release-kernel-2026-09-09.log",
        ] {
            fs::write(dir.join(name), b"x").expect("write log");
        }
        fs::write(dir.join("notes.txt"), b"x").expect("write txt");
        fs::write(dir.join("legacy.log.1"), b"x").expect("write legacy naming");

        assert_eq!(
            listed(&dir),
            vec![
                "release-kernel-2026-09-10.log",
                "release-kernel-2026-09-10.1.log",
                "release-kernel-2026-09-10.2.log",
                "release-kernel-2026-09-09.log",
            ]
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn listing_reports_file_sizes() {
        let dir = temp_logs_dir("sizes");
        fs::write(dir.join("release-kernel-2026-09-10.log"), b"12345").expect("write log");
        let entries = collect_log_entries(&dir).expect("listing logs");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].size, 5);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn log_sort_key_splits_base_and_generation() {
        assert_eq!(
            log_sort_key("release-kernel-2026-09-10.log"),
            ("release-kernel-2026-09-10".to_string(), 0)
        );
        assert_eq!(
            log_sort_key("release-kernel-2026-09-10.1.log"),
            ("release-kernel-2026-09-10".to_string(), 1)
        );
        // 非数字后缀不是代次，属于基名的一部分。
        assert_eq!(log_sort_key("a.b.log"), ("a.b".to_string(), 0));
        // 数字后缀按数值比较，而不是字符串。
        assert_eq!(log_sort_key("x.10.log"), ("x".to_string(), 10));
        // 没有扩展名时整体当基名。
        assert_eq!(log_sort_key("kernel"), ("kernel".to_string(), 0));
    }

    #[test]
    fn newest_log_first_then_its_backups_in_order() {
        // 新日期在最前；同一天内 `.log` → `.1.log` → `.2.log`；老日期最后。
        // 旧实现用纯字典序逆序，会把 `.2.log` 排到 `.1.log` 前面。
        assert_eq!(
            sorted(&[
                "release-kernel-2026-09-09.log",
                "release-kernel-2026-09-10.2.log",
                "release-kernel-2026-09-10.log",
                "release-kernel-2026-09-10.1.log",
            ]),
            vec![
                "release-kernel-2026-09-10.log",
                "release-kernel-2026-09-10.1.log",
                "release-kernel-2026-09-10.2.log",
                "release-kernel-2026-09-09.log",
            ]
        );
    }

    #[test]
    fn two_digit_generations_sort_numerically() {
        assert_eq!(
            sorted(&["x.log", "x.2.log", "x.10.log"]),
            vec!["x.log", "x.2.log", "x.10.log"]
        );
    }
}

#[cfg(test)]
mod harness_open_tests {
    use super::*;

    #[test]
    fn refuses_to_open_a_port_held_by_a_known_non_kernel() {
        // P2-6 残留：端口被无关程序占用时，面板此前会把这个端口当工作台
        // 打开 —— 用户看到的是别人的网页。
        let reason = harness_port_conflict(3090, kernel::lifecycle::ListenerIdentity::NotKernel)
            .expect("已知的非内核监听者必须被拒绝");
        assert!(reason.contains("3090"), "理由里要带上端口：{reason}");
        assert!(reason.contains("设置"), "要给出可操作的下一步：{reason}");
    }

    #[test]
    fn allows_the_kernel_and_unknown_listeners() {
        assert!(harness_port_conflict(3090, kernel::lifecycle::ListenerIdentity::Kernel).is_none());
        // 身份未知时必须保持宽松：读不到命令行不等于"不是内核"，收紧会让
        // pid 反查失败的用户打不开工作台。
        assert!(
            harness_port_conflict(3090, kernel::lifecycle::ListenerIdentity::Unknown).is_none()
        );
    }
}

#[cfg(all(test, unix))]
mod child_slot_tests {
    use super::*;
    use std::process::Command;
    use std::time::{Duration, Instant};

    fn spawn_exit() -> Child {
        Command::new("sh")
            .arg("-c")
            .arg("exit 0")
            .spawn()
            .expect("spawn")
    }

    /// 等 `pid` 从进程表里消失（被回收）或超时。
    ///
    /// 用 `kill(pid, 0)` 探测而**不能**用 `waitpid`：`waitpid` 本身就会回收僵尸，
    /// 于是"观测"这个动作把被观测对象消掉了，测试永远看到"已回收"——该用例的
    /// 第一版正是这样失去区分度（反证时退化实现照样通过）。`kill(pid, 0)` 对
    /// 僵尸同样返回成功，只有进程真正被回收（pid 从进程表消失）后才报 ESRCH。
    fn wait_for_reap(pid: u32) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if unsafe { libc::kill(pid as i32, 0) } != 0 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// 等 `pid` 进入僵尸态（已退出、尚未被回收），最多 5 秒。返回是否等到。
    ///
    /// `kill(pid, 0)` 对僵尸返回成功，所以它回答不了"退出了没有"；但可以反过来
    /// 用 `/proc` 式的进程状态读不出来……macOS/Linux 上通用且**不回收**的判据是
    /// 「自己看自己的子进程」：`Child::try_wait`。这里不能在用例主体里调用它
    /// ——那会把僵尸收掉，正是被测函数要做的观察——所以单独用一个 `sh -c
    /// "exit 0"` 探针来测「这个 shell 在 macOS 上进入僵尸态需要多久」，它测出来
    /// 的是环境事实而不是被测行为。
    ///
    /// 存在的理由：`replacing_a_dead_handle_reaps_it_instead_of_leaving_a_zombie`
    /// 原先固定 `sleep(300ms)` 就假定 `spawn_exit()` 的 shell 已经退出。在多核
    /// 机器上并行跑 270 多个用例时，派生一个 `sh` 偶尔会超过 300ms（rc.20 的
    /// macOS 质量门禁上真实发生过），于是 `try_wait` 返回 `Ok(None)`，用例报
    /// 「已退出的旧句柄应被静默回收」而红——被测逻辑完全正常，纯粹是等待时长
    /// 不够。固定时长换成"轮询到环境确认退出为止"即可根除。
    fn wait_for_child_exit(child: &mut Child) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    #[test]
    fn replacing_a_dead_handle_reaps_it_instead_of_leaving_a_zombie() {
        // P2-1：`Option::replace` 丢掉旧句柄而不 wait，已退出的子进程会以僵尸
        // 态留在进程表里。这里把"已退出但未回收"的句柄放进槽位，再替换它。
        let mut victim = spawn_exit();
        let pid = victim.id();
        // 用**另一个**同类 shell 探针确认这类进程在本机确实会退出（用例主体
        // 的 `try_wait` 会把僵尸收掉，不能拿被测句柄做探测），再对真正要放进
        // 槽位的句柄轮询到退出为止。
        let mut probe = spawn_exit();
        let entered = wait_for_child_exit(&mut probe);
        let _ = probe.wait();
        assert!(entered, "sh -c 'exit 0' 未在 5 秒内退出，环境异常");
        assert!(
            wait_for_child_exit(&mut victim),
            "要替换的旧句柄未在 5 秒内退出"
        );

        let slot: Mutex<Option<Child>> = Mutex::new(Some(victim));

        let warning = replace_child_slot(&slot, spawn_exit());
        assert!(warning.is_none(), "已退出的旧句柄应被静默回收：{warning:?}");
        assert!(
            wait_for_reap(pid),
            "旧子进程必须已被回收，否则它是僵尸（pid {pid}）"
        );

        if let Some(mut child) = slot.into_inner().unwrap() {
            let _ = child.wait();
        }
    }

    #[test]
    fn replacing_a_live_handle_hands_it_to_a_background_reaper() {
        // 旧句柄仍活着时不能杀（可能正在服务用户），但也不能丢句柄 —— 否则
        // 它退出时同样没人回收。
        let mut probe = spawn_exit();
        assert!(wait_for_child_exit(&mut probe), "环境异常：shell 无法退出");
        let _ = probe.wait();
        // `sleep 30` 而非 `sleep 0.3`：这个句柄必须在替换时**仍在运行**，
        // 让用例的判据只取决于被测逻辑，而不取决于调度延迟。
        let slot: Mutex<Option<Child>> = Mutex::new(Some(
            Command::new("sh")
                .arg("-c")
                .arg("sleep 30")
                .spawn()
                .expect("spawn"),
        ));
        let pid = slot.lock().unwrap().as_ref().unwrap().id();

        let warning = replace_child_slot(&slot, spawn_exit());
        let warning = warning.expect("仍在运行的旧句柄必须报告出来");
        assert!(
            warning.contains(&pid.to_string()),
            "诊断里要带上旧 pid：{warning}"
        );

        // 主动结束这个长睡进程来验证后台线程确实在等它：等它自然退出要 30 秒，
        // 测试不该依赖那个时长。SIGKILL 后仍要轮询——信号投递与进程真正消失
        // 之间有窗口，直接断言会变成新的竞速。
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        assert!(wait_for_reap(pid), "后台线程应负责回收它（pid {pid}）");

        if let Some(mut child) = slot.into_inner().unwrap() {
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod log_name_tests {
    use super::*;

    #[test]
    fn log_name_validation_rejects_anything_that_could_escape_logs_dir() {
        // P2-28：这个判据原先在三个地方各写了一遍，合并后必须逐条钉住。
        for bad in [
            "",
            "kernel.log/../../etc/passwd",
            "..\\..\\windows\\system32\\config",
            "/etc/passwd",
            "sub/dir.log",
            "sub\\dir.log",
            "..",
        ] {
            assert!(
                validate_log_name(bad).is_err(),
                "{bad:?} 必须被拒绝（否则会读到 logs 目录之外）"
            );
        }
        for good in [
            "release-kernel-2026-09-10.log",
            "release-kernel-2026-09-10.1.log",
        ] {
            assert!(validate_log_name(good).is_ok(), "{good:?} 是合法日志名");
        }
    }
}
