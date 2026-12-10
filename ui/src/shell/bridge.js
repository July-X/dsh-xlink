// Tauri 桥接封装：所有与 Rust 外壳的通信都经过这里的 invoke。
// 页面在纯浏览器（vite dev 单独调试）中没有 __TAURI__，此时命令直接拒绝，
// 让调用方走 catch 提示，而不是抛 TypeError。
const core = window.__TAURI__ && window.__TAURI__.core;
const tauriEvent = window.__TAURI__ && window.__TAURI__.event;
const tauriWindow = window.__TAURI__ && window.__TAURI__.window;
const tauriPath = window.__TAURI__ && window.__TAURI__.path;

let homeDirPromise = null;

/// 当前用户 home 目录（路径显示折叠 `~` 用），返回 Promise；桥接未注入
/// 或 path API 不可用（纯浏览器调试）时 resolve null，调用方按原路径
/// 显示兜底。进程内只取一次。
export function homeDir() {
  if (!tauriPath || typeof tauriPath.homeDir !== 'function') return null;
  if (!homeDirPromise) homeDirPromise = tauriPath.homeDir().catch(() => null);
  return homeDirPromise;
}

export function invoke(cmd, args) {
  if (!core) {
    return Promise.reject(new Error('当前未在桌面应用中运行，无法执行此操作'));
  }
  return core.invoke(cmd, args || {});
}

/// 桥接是否注入。试点 IPC 契约据此把「页面跑在纯浏览器里」归为 transport，
/// 而不是把一条 invoke 拒绝都当成后端业务错误。
export function hasBridge() {
  return !!core;
}

// 长任务的进度通道：Rust 侧把阶段消息 / pnpm 原始日志行推过 Channel。
export function makeChannel(onMessage) {
  if (!core) return null;
  const channel = new core.Channel();
  channel.onmessage = onMessage;
  return channel;
}

export function listen(event, handler) {
  if (!tauriEvent) return Promise.resolve();
  return tauriEvent.listen(event, handler);
}

export async function listenFileDrop(handler) {
  const webview = window.__TAURI__?.webview?.getCurrentWebview();
  if (!webview) throw new Error('原生拖放不可用，请使用「选文件发送」');
  return webview.onDragDropEvent(({ payload }) => handler(payload));
}

/// 向**所有窗口**广播一个事件（Tauri 的 `emit` 本身是全局的）。
///
/// 主题联动用它：主壳切换后，已经开着的日志 / 用量 / 套餐 / 官网页签栏窗口
/// 不会因为别的窗口改了 localStorage 就重绘——它们的 `html.dark` 是**加载时**
/// 定下的，而 localStorage 没有 `storage` 事件跨 webview 生效。2026-10-08 用户
/// 报「切换主题时弹出的 window 也要跟着改变」，根因就是这条链路缺失。
///
/// 只在主壳这一侧调用（切换主题的发起方）；副窗是接收方，不要回广播，
/// 否则两扇副窗会互相触发。
export function emit(event, payload) {
  if (!tauriEvent) return Promise.resolve();
  return tauriEvent.emit(event, payload);
}

/// 当前窗口句柄；桥接未注入（纯浏览器调试）时返回 null。
function currentWindow() {
  if (!tauriWindow || typeof tauriWindow.getCurrentWindow !== 'function') return null;
  return tauriWindow.getCurrentWindow();
}

/// 把应用当前主题同步给**本窗口的原生装饰**（macOS 标题栏 / Windows 标题栏）。
///
/// 为什么必须由前端推：原生 chrome 是系统按窗口的 `NSWindow.appearance` 画的，
/// 与 web 内容的 token 是两套独立机制。Rust 建窗时对所有副窗钉死
/// `Theme::Dark`（深色是本应用的默认值），于是浅色主题的用户打开「模型用量」
/// 会得到**浅色内容 + 深色原生标题栏**的割裂窗口（2026-10-07 用户截图）。
/// 主题的真值在 localStorage，只有读得到它的前端知道该用哪个。
///
/// macOS 的 Tauri setTheme 是应用级覆盖，必须通过 Rust 的 NSWindow 适配器。
/// **只改本窗口**：窗口的内容主题与原生 chrome 必须在任何时刻一致，而已开着的
/// 副窗不会因为主面板切了主题就重绘（它的 `html.dark` 是加载时定下的）。若在这里
/// 批量改所有窗口，就会反向造出「深色内容 + 浅色标题栏」，把同一个割裂换个方向。
let appearanceQueue = Promise.resolve();
export function setWindowTheme(theme) {
  const win = currentWindow();
  if (!win) return Promise.resolve();
  // 保持用户切档顺序；上一档失败也不能阻断后续主题。
  const update = appearanceQueue.catch(() => {}).then(() => invoke('set_window_appearance', { theme }));
  appearanceQueue = update;
  return update;
}

/// 把主壳当前**偏好**上报给 Rust（`system` 传 `null`），供工作台外观脚本采用。
///
/// 只由主壳调用：DSH 两层 patch 解除旧固定档后跟随面板；MiniMax 的固定档优先。
/// 固定档重复上报去重，system 仍会推送以响应系统明暗变化。
export function reportShellTheme(theme) {
  return invoke('report_shell_theme', { theme });
}

/// 用系统浏览器打开外部链接（opener 插件按 OS 分发）。
///
/// 与 `windowAction` 同理，失败**不吞**：旧实现是 `.catch(() => {})`，于是没有默认
/// 浏览器、opener 被拒或桥接缺失时，用户点了「打开仓库」既没反应也没提示。错误抛给
/// 调用方；面板里的按钮请用 `notify.js` 的 `openExternalLink`，它负责给出出路。
export function openExternal(url) {
  return invoke('plugin:opener|open_url', { url });
}
