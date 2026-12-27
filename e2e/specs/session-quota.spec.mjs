// 隔离桌面实跑：验证用量分析页（套餐与工作台 / AI 账号）布局与
// 工作台顶栏额度悬浮窗 IPC（非激活显示、状态回环、明暗切换、隐藏）。
import { browser, expect } from '@wdio/globals';

const runAsync = (body) =>
  browser.executeAsync(
    'var done = arguments[arguments.length - 1]; (async () => {' +
      body +
      '})().then(done, (e) => done({ __error: String(e) }));'
  );

describe('额度条、悬浮窗与多账号界面', function () {
  before(async () => {
    await browser.waitUntil(
      async () =>
        (await browser.execute(
          () => typeof window.__TAURI__ !== 'undefined' && typeof window.document !== 'undefined'
        )) === true,
      { timeout: 30_000, timeoutMsg: '等待壳页面加载超时' }
    );
    await browser.execute(() => {
      window.requestAnimationFrame = (callback) => window.setTimeout(() => callback(Date.now()), 16);
      window.cancelAnimationFrame = (id) => window.clearTimeout(id);
    });
  });

  it('用量分析页 AI 账号与套餐页签无横向溢出，布局约束与品牌标志生效', async () => {
    const nav = await runAsync(
      'const items = [...document.querySelectorAll(".nav-item")];' +
        'const target = items.find((el) => el.textContent.trim().startsWith("用量分析"));' +
        'if (!target) return { missing: true };' +
        'target.click();' +
        'return { ok: true };'
    );
    expect(nav?.__error).toBeUndefined();
    expect(nav?.ok).toBe(true);

    await browser.waitUntil(
      async () =>
        (await runAsync("return document.querySelector('h1.page-title')?.textContent.trim();")) ===
        '用量分析',
      { timeout: 30_000, timeoutMsg: '用量分析页面未挂载' }
    );

    const accountsTab = await runAsync(
      'const btn = document.getElementById("usage-page-tab-accounts");' +
        'if (!btn) return { missing: true };' +
        'btn.click();' +
        'return { ok: true };'
    );
    expect(accountsTab?.ok).toBe(true);

    await browser.waitUntil(
      async () => (await runAsync('return !!document.querySelector(".accounts-panel");')) === true,
      { timeout: 15_000, timeoutMsg: 'AI 账号面板未挂载' }
    );

    const measure = await runAsync(
      'const main = document.querySelector("main");' +
        'const panel = document.querySelector(".accounts-panel");' +
        'const guards = [...document.querySelectorAll(".accounts-guard__controls")];' +
        'const logos = [...document.querySelectorAll(".accounts-provider-mark")];' +
        'const html = document.documentElement;' +
        'const card = panel.querySelector(".card");' +
        'const wasDark = html.classList.contains("dark");' +
        'html.classList.remove("dark");' +
        'const lightColor = getComputedStyle(card).color;' +
        'const lightBg = getComputedStyle(card).backgroundColor;' +
        'html.classList.add("dark");' +
        'const darkColor = getComputedStyle(card).color;' +
        'const darkBg = getComputedStyle(card).backgroundColor;' +
        'html.classList.toggle("dark", wasDark);' +
        'return {' +
        ' overflow: main.scrollWidth > main.clientWidth + 1,' +
        ' scrollWidth: main.scrollWidth,' +
        ' clientWidth: main.clientWidth,' +
        ' maxWidth: getComputedStyle(panel).maxWidth,' +
        ' guardCount: guards.length,' +
        ' logoCount: logos.length,' +
        ' logosLoaded: logos.every((img) => img.complete && img.naturalWidth > 0),' +
        ' themeDiffers: lightColor !== darkColor || lightBg !== darkBg' +
        '};'
    );
    expect(measure?.__error).toBeUndefined();
    expect(measure.overflow).toBe(false);
    expect(measure.maxWidth).toBe('1120px');
    expect(measure.guardCount).toBe(2);
    expect(measure.logoCount).toBe(3);
    expect(measure.logosLoaded).toBe(true);
    expect(measure.themeDiffers).toBe(true);
  });

  it('session-quota-popover IPC 显示、回读、缩放、隐藏且不抢占主窗焦点', async () => {
    const res = await runAsync(
      'const invoke = window.__TAURI__.core.invoke;' +
        'const focusedBeforeShow = document.hasFocus();' +
        'window.__DSH_CONSOLE__.clear();' +
        'const payload = {' +
        '  item: {' +
        '    id: "minimax_cn",' +
        '    label: "MiniMax-CN",' +
        '    kind: "plan",' +
        '    logo: "/minimax-logo.svg",' +
        '    regionTag: "",' +
        '    summaryText: "61%",' +
        '    summaryTone: "normal",' +
        '    hasWarning: false,' +
        '    hasAutoSwitch: true,' +
        '    shortState: null,' +
        '    stateText: null,' +
        '    isAvailable: true,' +
        '    unavailableMessage: "",' +
        '    queriedAt: "刚刚",' +
        '    queriedCompact: "<1min",' +
        '    tiers: [{ name: "5h", fullName: "5 小时限额", unlimited: false, missing: false, percent: 61, usedPercent: 39, level: "warning", countdown: "2h", countdownTitle: "2 小时后重置", resetLabel: "2h 后重置", tip: "已用 39% · 剩余 61%", guardUsedPercent: 80, guardRemainingThreshold: 20 }],' +
        '    balances: [],' +
        '    accountContext: null' +
        '  },' +
        '  refreshing: false,' +
        '  busy: false' +
        '};' +
        'await invoke("show_session_quota_popover", { request: { anchor: { x: 180, y: 12, width: 64, height: 26 }, state: payload } });' +
        'const roundtrip = await invoke("get_session_quota_popover_state");' +
        'await invoke("resize_session_quota_popover", { height: 240 });' +
        'const focusedAfterShow = document.hasFocus();' +
        'await invoke("hide_session_quota_popover");' +
        'const consoleErrors = window.__DSH_CONSOLE__.items.filter((e) => e.level === "error").map((e) => e.message);' +
        'return { id: roundtrip?.item?.id, summary: roundtrip?.item?.summaryText, focusedBeforeShow, focusedAfterShow, consoleErrors };'
    );
    expect(res?.__error).toBeUndefined();
    expect(res.id).toBe('minimax_cn');
    expect(res.summary).toBe('61%');
    expect(res.focusedAfterShow).toBe(res.focusedBeforeShow);
    expect(res.consoleErrors).toEqual([]);
  });

  it('键盘打开后系统焦点进入浮窗，关闭后归还主窗，迟到的刷新和缩放不能复活浮窗', async () => {
    const res = await runAsync(`
      const invoke = window.__TAURI__.core.invoke;
      const windows = window.__TAURI__.window;
      const request = {
        anchor: { x: 180, y: 12, width: 64, height: 26 },
        state: {
          keyboardId: "keyboard-test",
          item: {
            id: "minimax_cn", label: "MiniMax-CN", kind: "plan", tiers: [], balances: [],
            accountContext: { poolProvider: "minimax_cn", accounts: [
              { id: "a", name: "主号", active: true }, { id: "b", name: "备用", coolingDown: true }
            ] }
          }
        }
      };
      window.quotaActions = [];
      window.stopQuotaListener = await window.__TAURI__.event.listen("session-quota-popover-action", ({ payload }) => {
        window.quotaActions.push([payload.type, payload.poolProvider, payload.accountId]);
      });
      window.quotaRequest = request;
      const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
      await invoke("show_session_quota_popover", { request });
      const pop = (await windows.getAllWindows()).find(w => w.label === "session-quota-popover");
      for (let i = 0; i < 30 && !(await pop.isFocused()); i++) await delay(50);
      await delay(350);
      return { popupFocused: await pop.isFocused(), mainBlurred: !(await windows.getCurrentWindow().isFocused()) };
    `);
    expect(res).toEqual({ popupFocused: true, mainBlurred: true });
    try {
      await browser.switchToWindow('session-quota-popover');
      const active = () => browser.execute(() => document.activeElement?.getAttribute('aria-label'));
      expect(await active()).toBe('刷新 MiniMax-CN 额度');
      await browser.keys('\uE004'); // Tab
      expect(await active()).toBe('解除 备用 的冷却');
      await browser.keys('\uE00D'); // 空格
      await browser.keys('\uE004');
      expect(await active()).toBe('切换到 备用');
      await browser.keys('\uE007'); // Enter
      // 隐藏后的 WebView 无法继续应答 WebDriver，返回后再触发页面的 Esc 处理。
      await browser.execute(() => {
        setTimeout(() => window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' })), 50);
      });
    } finally {
      await browser.switchToWindow('main');
    }
    const closed = await runAsync(`
      const invoke = window.__TAURI__.core.invoke;
      const windows = window.__TAURI__.window;
      const pop = (await windows.getAllWindows()).find(w => w.label === "session-quota-popover");
      const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
      for (let i = 0; i < 30 && (await pop.isVisible()); i++) await delay(50);
      window.stopQuotaListener();
      await invoke("show_session_quota_popover", { request: { ...window.quotaRequest, updateOnly: true } });
      await invoke("resize_session_quota_popover", { height: 250 });
      await delay(200);
      return { actions: window.quotaActions, restored: await windows.getCurrentWindow().isFocused(),
        hidden: !(await pop.isVisible()), empty: !(await invoke("get_session_quota_popover_state")) };
    `);
    expect(closed).toEqual({
      actions: [['clear-cooldown', 'minimax_cn', 'b'], ['switch-account', 'minimax_cn', 'b']],
      restored: true, hidden: true, empty: true,
    });
  });
});
