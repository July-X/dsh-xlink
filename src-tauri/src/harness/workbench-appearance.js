/**
 * 初始化脚本，注入到 `harness` 工作台 webview（两条建窗链都要）与 `mcode-workbench`
 * MiniMax 工作台（那里的偏好信号由 `mcode-appearance.js` 翻译成同一套语义）。
 *
 * 让工作台的原生外观与页面内容同色，规则**先看内核、再问外壳**：
 *
 *   · 内核 `ui-theme = light / dark` ⇒ 钉成同一档。2026-11-29 起壳把内核偏好
 *     **钉回 `system`（只写一次）**，由下面的壳偏好分支即时驱动；这条固定分支
 *     只保留给写盘失败 / 旧内核 / 页面先于配置热加载启动的兜底。
 *   · 内核 `ui-theme = system`（工作台设置里选的是「跟随系统」）
 *     ⇒ 跟**外壳**主题走：壳固定浅/深就钉这一档；壳也是「跟随系统」就下发
 *       `null`，由原生侧读取系统明暗而不是读取当前宿主的外观。这样在系统级切换
 *       明暗时，外壳与工作台一起变（壳自己的 `matchMedia` 监听负责外壳那半）。
 *   · 内核版本太旧、没有 `data-ds-theme-source` 信号 ⇒ 什么都不做，降级行为
 *     与「没有这个脚本」一致。旧内核只有解析结果（body 的 dark 属性），只敢
 *     认深色；切回浅色时没有信号，不猜。
 *
 * 内核为此发布了只读信号（`dsh-client-ui-layout` 的 ThemePresenter，
 * `THEME_SOURCE_ATTRIBUTE` 的注释写明是给原生壳镜像 nativeTheme 用的）：
 * `html[data-ds-theme-source]` = `light` / `dark` / `system`（**偏好**；固定
 * 偏好发布的是它解析出来的那一档）。壳偏好由主壳经 `report_shell_theme`
 * 上报，Rust 用 `eval` 推一个 `dsh-shell-theme` DOM 事件（不走 Tauri event：
 * 工作台是 remote origin，页面侧 `listen` 要 `core:event:allow-listen` 授权，
 * 漏了是静默失败），`get_shell_theme` 的 1s 轮询是推送丢失时的兜底。
 *
 * 建窗时仍然不钉主题（`appearance::initial_theme(WORKBENCH_LABEL)` 返回
 * `None`）：壳在上报之前没有任何答案，此时冻住 `prefers-color-scheme` 会让
 * 内核的「跟随系统」第二次失效（2026-10-18 实测）。
 *
 * 命令授权在 `capabilities/harness-remote.json`（`allow-window-appearance` +
 * `allow-get-shell-theme`）：工作台是 remote origin，漏一条就是真机 ACL 静默拒、
 * `.catch` 吞掉，症状是「标题栏不跟主题」且没有任何线索——由
 * `check-invariants` 第 ⑥ 项与 `ui/test/windowChrome.test.js` 钉住。
 *
 * 页面还补一层配色过渡：工作台页面是内核 / MiniMax 自己的，壳改不了它的样式；
 * `prefers-color-scheme` 一变就给 `<html>` 挂一个短暂属性并注入颜色 transition，
 * 让背景 / 文字 / 边框淡到新配色。系统开了「减少动态效果」时不加。
 */
(function () {
  if (window.top !== window.self) {
    return;
  }

  var SOURCE_ATTRIBUTE = 'data-ds-theme-source';
  var DARK_ATTRIBUTE = 'data-ds-dark-theme';
  var POLL_MS = 1000;
  var FADE_ATTRIBUTE = 'data-dsh-theme-fade';
  /** 比 CSS 的 200ms 多留一拍，等页面换完色再摘掉属性。 */
  var FADE_MS = 300;

  /** 已下发的值：`undefined` = 还没下发过，`null` = 跟随系统，否则是固定档。 */
  var applied;
  var appliedSystem;
  var applying = false;
  /** 壳偏好：`undefined` = 主壳还没上报，`null` = 跟随系统，否则是固定档。 */
  var shell;
  var systemTheme;
  var pendingRead;
  var warned = false;
  var observer = null;

  /** 内核声明的偏好；读不到返回 `null`（**无信号**，不是 system）。 */
  function readKernelSource() {
    var root = document.documentElement;
    var source = root && root.getAttribute(SOURCE_ATTRIBUTE);
    if (source === 'system' || source === 'light' || source === 'dark') {
      return source;
    }
    // 兜底：旧内核只有解析结果（body 的 dark 属性），没有偏好属性。
    if (document.body && document.body.hasAttribute(DARK_ATTRIBUTE)) {
      return 'dark';
    }
    return null;
  }

  function bridge() {
    var api = window.__TAURI__ && window.__TAURI__.core;
    return api && typeof api.invoke === 'function' ? api : null;
  }

  /**
   * 该下发什么：内核固定档兜底（壳通常已把偏好钉回 system）；内核 system 时用壳偏好；
   * 任一侧还没答案时返回 `undefined`（保持现状，下一拍再问）。
   */
  function wanted() {
    var source = readKernelSource();
    if (!source) {
      return undefined;
    }
    if (source !== 'system') {
      return source;
    }
    if (shell === undefined) {
      return undefined;
    }
    return shell;
  }

  function sync() {
    var target = wanted();
    var system = target === null ? systemTheme : undefined;
    if (applying || target === undefined || (target === applied && system === appliedSystem)) {
      return;
    }
    var api = bridge();
    if (!api) {
      return; // 桥还没就绪：不记 applied，下一拍重试。
    }
    // 原生调用返回前页面就可能换色，也可能晚一拍；先开过渡，媒体查询那半到了会再续一次。
    if (applied !== undefined) fadeTheme();
    // 串行下发；原生调用在途时若换主题或迁移，完成后再应用最新状态。
    applying = true;
    applied = target;
    appliedSystem = system;
    function failed(error) {
      applying = false;
      applied = undefined; // 下一拍重试，避免失败时立即递归。
      if (!warned) {
        warned = true;
        console.warn('[dsh-xlink] 工作台窗口外观同步失败：', error);
      }
    }
    try {
      // 命令名保留字面量，由 check-invariants 核对注册及授权。
      Promise.resolve(api.invoke('set_window_appearance', { theme: target })).then(function () {
        applying = false;
        sync();
      }, failed);
    } catch (error) {
      failed(error);
    }
  }

  /** 读主壳上报的偏好；主壳还没启动完时每拍重试。 */
  function readShell() {
    var api = bridge();
    if (!api || pendingRead) {
      return;
    }
    var read = {};
    pendingRead = read;
    function finish() {
      if (pendingRead !== read) return false;
      pendingRead = null;
      return true;
    }
    try {
      Promise.resolve(api.invoke('get_shell_theme', {})).then(function (view) {
        if (!finish() || !view || !view.reported) return;
        shell = view.theme || null;
        systemTheme = view.systemTheme || undefined;
        sync();
      }, finish);
    } catch (error) {
      finish(); // 读失败保持现状，下一拍重试。
    }
  }

  /** 壳偏好变化立刻生效：Rust 用 eval 推 DOM 事件，不等下一拍轮询。 */
  function followShell() {
    window.addEventListener('dsh-shell-theme', function (event) {
      pendingRead = null; // 不让较旧的轮询结果盖掉推送。
      shell = (event && event.detail) || null;
      if (shell === null) {
        // system 档：偏好没变，能变的只有系统明暗。先重读再决定，别先清空
        // systemTheme——否则每次推送都会多下发一次外观（系统没变也白切一遍）。
        readShell();
        return;
      }
      systemTheme = undefined;
      sync();
    });
  }

  /**
   * 主题切换的页面过渡：监听媒体查询而不是 `set_window_appearance` 的返回——后者
   * 只代表原生侧改完了，页面真正换色发生在 `prefers-color-scheme` 生效时。
   */
  var fadeSheet;
  var fadeTimer;
  var composerCursorSheet;

  /**
   * 输入框区域的光标：卡片的 padding / 占位层与可编辑区各给一套 cursor，鼠标在
   * 边界上来回时会 I-beam ↔ 箭头切换。把卡片与编辑器钉成 text，按钮 / 下拉保留
   * pointer；表单控件区（没有工作区时的整卡选择器）不钉，仍用 pointer。
   */
  function installComposerCursor() {
    if (composerCursorSheet && composerCursorSheet.isConnected !== false) return;
    if (!document.documentElement || typeof document.createElement !== 'function') return;
    var style = document.createElement('style');
    var normalCard = '[data-composer-card]:not(:has([contenteditable][aria-haspopup="menu"]))';
    style.textContent =
      normalCard + '{cursor:text!important}' +
      normalCard + ' [contenteditable="true"],' + normalCard + ' textarea{cursor:text!important}' +
      '[data-composer-card] button,[data-composer-card] [role="button"],' +
      '[data-composer-card] select,[data-composer-card] [aria-haspopup="listbox"]{cursor:pointer!important}';
    (document.head || document.documentElement).appendChild(style);
    composerCursorSheet = style;
  }

  function installFadeStyle() {
    if (typeof document.createElement !== 'function' || !document.documentElement) {
      return null;
    }
    var style = document.createElement('style');
    style.textContent = 'html[' + FADE_ATTRIBUTE + '],html[' + FADE_ATTRIBUTE + '] *,' +
      'html[' + FADE_ATTRIBUTE + '] *::before,html[' + FADE_ATTRIBUTE + '] *::after{' +
      'transition:background-color .2s ease,border-color .2s ease,color .2s ease,' +
      'fill .2s ease,stroke .2s ease!important}';
    (document.head || document.documentElement).appendChild(style);
    return style;
  }

  /** 系统开了「减少动态效果」时连样式都不注入；问不到偏好时按可以动画处理。 */
  function motionAllowed() {
    try {
      var query = window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)');
      return !(query && query.matches);
    } catch (_) {
      // 问不到动态效果偏好时按「可以动画」处理，与页面自身的行为一致。
      return true;
    }
  }

  /** 预注入：第一次切档不该再付建样式表的钱（那一次恰好最需要顺滑）。 */
  function ensureFadeStyle() {
    if (!motionAllowed()) return;
    if (!fadeSheet || fadeSheet.isConnected === false) {
      fadeSheet = installFadeStyle();
    }
  }

  function fadeTheme() {
    var root = document.documentElement;
    // 每次切换都重新问一遍：样式可能是页面加载时预注入的，用户之后才打开
    // 「减少动态效果」，不能让常驻样式表继续接管过渡。
    if (!root || !motionAllowed()) return;
    ensureFadeStyle();
    if (!fadeSheet) return;
    root.setAttribute(FADE_ATTRIBUTE, '');
    if (fadeTimer) clearTimeout(fadeTimer);
    fadeTimer = setTimeout(function () {
      fadeTimer = undefined;
      root.removeAttribute(FADE_ATTRIBUTE);
    }, FADE_MS);
  }

  function watchThemeFade() {
    var query = window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)');
    if (!query) return;
    if (typeof query.addEventListener === 'function') query.addEventListener('change', fadeTheme);
    else if (typeof query.addListener === 'function') query.addListener(fadeTheme);
  }

  /** 注入脚本在 document-start 跑，`documentElement` 可能还没有：观察者尽力挂，挂了就靠定时。 */
  function attach() {
    if (observer || typeof MutationObserver !== 'function' || !document.documentElement) {
      return;
    }
    observer = new MutationObserver(sync);
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: [SOURCE_ATTRIBUTE],
    });
  }

  function tick() {
    attach();
    installComposerCursor();
    ensureFadeStyle();
    readShell();
    sync();
  }

  window.addEventListener('dsh-xlink-surface-host-changed', function () {
    applied = undefined;
    sync();
  });
  // 会话视图重新显示（页签切回来）：隐藏期间页面可能被节流，丢掉过一次下发；
  // 清掉「已下发」缓存再算一次，壳侧的应用只是快速路径，页面自己的偏好仍优先。
  window.addEventListener('dsh-xlink-surface-shown', function () {
    applied = undefined;
    sync();
  });
  // 系统明暗变化只能靠轮询发现。窗口重新可见或拿到焦点时立刻补读一次，
  // 别让后台节流把「跟随系统」拖到下一拍之后——最小化再切回来的人看到的
  // 第一眼就是旧配色。
  window.addEventListener('focus', readShell);
  document.addEventListener('visibilitychange', function () {
    if (!document.hidden) readShell();
  });
  followShell();
  watchThemeFade();
  tick();
  setInterval(tick, POLL_MS);
  document.addEventListener('DOMContentLoaded', tick, { once: true });
})();
