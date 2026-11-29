import assert from "node:assert/strict";
import test from "node:test";
import vm from "node:vm";

import { readShellSource } from "./lib/shell-source.mjs";

// 按文件名定位（注入脚本 2026-10-01 搬进了 `harness/`）。解析器见
// scripts/lib/shell-source.mjs 的文件头。
const source = readShellSource("workbench-appearance.js");

/// 在假 DOM / 假 Tauri 桥上跑一遍注入脚本，返回它下发给 `set_window_appearance`
/// 的参数序列，以及一个「Rust 用 eval 推 DOM 事件」的模拟入口。
///
/// 2026-11-02 的语义（内核设置里选「跟随系统」＝跟随外壳）：
/// - 内核偏好固定 `light` / `dark`：钉同一档，壳偏好不参与；
/// - 内核偏好 `system`：用壳上报的偏好；壳也是 `system` 时下发 `null`，
///   让原生侧按操作系统外观更新视图，不能继承可能已钉住的宿主外观。
const settle = () => new Promise(setImmediate);

async function run({ themeSource, darkAttribute = false, reducedMotion = false, shell = { reported: false } } = {}) {
  let nextApply;
  let nextRead;
  let currentShell = shell;
  let reduced = reducedMotion;
  const calls = [];
  const listeners = new Map();
  const docListeners = new Map();
  const attributes = new Map();
  const mediaHandlers = [];
  const styles = [];
  const timers = new Map();
  let timerId = 0;
  if (themeSource) {
    attributes.set("data-ds-theme-source", themeSource);
  }
  const document = {
    documentElement: {
      getAttribute: (name) => (attributes.has(name) ? attributes.get(name) : null),
      setAttribute: (name, value) => attributes.set(name, value),
      removeAttribute: (name) => attributes.delete(name),
      appendChild: (node) => { node.isConnected = true; styles.push(node); return node; },
    },
    body: {
      hasAttribute: (name) => name === "data-ds-dark-theme" && darkAttribute,
    },
    head: {
      appendChild: (node) => { node.isConnected = true; styles.push(node); return node; },
    },
    createElement: (tag) => ({ tagName: tag, textContent: "", isConnected: false }),
    addEventListener: (name, handler) => docListeners.set(name, handler),
  };
  const window = {
    addEventListener: (name, handler) => listeners.set(name, handler),
    matchMedia: (query) => ({
      matches: query.includes("prefers-reduced-motion") && reduced,
      addEventListener: (name, handler) => {
        if (query.includes("prefers-color-scheme") && name === "change") mediaHandlers.push(handler);
      },
    }),
    __TAURI__: {
      core: {
        invoke: (command, args) => {
          if (command === "get_shell_theme") {
            const result = nextRead ?? Promise.resolve({ ...currentShell });
            nextRead = undefined;
            return result;
          }
          calls.push({ command, args });
          const result = nextApply ?? Promise.resolve();
          nextApply = undefined;
          return result;
        },
      },
    },
  };
  window.top = window;
  window.self = window;

  let poll;
  vm.runInNewContext(source, {
    window,
    document,
    console,
    MutationObserver: class {
      observe() {}
    },
    setInterval: (callback) => { poll = callback; },
    setTimeout: (callback) => {
      const id = ++timerId;
      timers.set(id, callback);
      return id;
    },
    clearTimeout: (id) => { timers.delete(id); },
  });

  // 等当前轮的跨 VM Promise 链全部完成，不猜微任务层数。
  await settle();

  return {
    calls,
    dispatch: (detail) => listeners.get("dsh-shell-theme")?.({ detail }),
    hostChanged: () => listeners.get("dsh-xlink-surface-host-changed")?.(),
    shown: () => listeners.get("dsh-xlink-surface-shown")?.(),
    focus: () => listeners.get("focus")?.(),
    visible: () => docListeners.get("visibilitychange")?.(),
    setShell: (next) => { currentShell = next; },
    setReducedMotion: (value) => { reduced = value; },
    poll: async () => {
      poll();
      await settle();
    },
    changeScheme: () => { for (const handler of mediaHandlers) handler({ matches: true }); },
    rootAttribute: (name) => (attributes.has(name) ? attributes.get(name) : null),
    styles,
    runTimers: () => {
      for (const callback of [...timers.values()]) callback();
      timers.clear();
    },
    deferApply: () => {
      let resolve;
      nextApply = new Promise((done) => { resolve = done; });
      return resolve;
    },
    deferRead: () => {
      let resolve;
      nextRead = new Promise((done) => { resolve = done; });
      return resolve;
    },
  };
}

test("内核跟随系统时用壳偏好：壳固定深色就钉深色", async () => {
  const { calls } = await run({
    themeSource: "system",
    shell: { reported: true, theme: "dark" },
  });
  assert.deepEqual(calls.map((call) => call.args.theme), ["dark"]);
});

test("内核跟随系统、壳也跟随系统时下发 null（由原生侧读取系统配色）", async () => {
  const { calls } = await run({
    themeSource: "system",
    shell: { reported: true, theme: null },
  });
  assert.deepEqual(calls.map((call) => call.args.theme), [null]);
});

test("脚本层固定档兜底（壳通常已把内核偏好钉回 system）", async () => {
  const dark = await run({ themeSource: "dark", shell: { reported: true, theme: "light" } });
  assert.deepEqual(dark.calls.map((call) => call.args.theme), ["dark"]);
  const light = await run({ themeSource: "light", shell: { reported: true, theme: "dark" } });
  assert.deepEqual(light.calls.map((call) => call.args.theme), ["light"]);
});

test("输入框区域钉文字光标，按钮与下拉保留指针光标", async () => {
  const { styles } = await run({ themeSource: "dark" });
  const css = styles.map((style) => style.textContent).join("\n");
  assert.match(css, /\[data-composer-card\][^{]*\{[^}]*cursor:text!important/);
  assert.match(css, /\[data-composer-card\]:not\([^}]*\[contenteditable="true"\][^{]*\{[^}]*cursor:text!important/);
  assert.match(css, /\[data-composer-card\] button[^{]*\{[^}]*cursor:pointer!important/);
});

test("读不到内核信号时什么都不做（降级为「没有这个脚本」）", async () => {
  assert.equal((await run({})).calls.length, 0);
  // 只有 body 上的解析结果、没有偏好属性时按固定档当深色处理（旧版内核兜底）。
  assert.deepEqual(
    (await run({ darkAttribute: true })).calls.map((call) => call.args.theme),
    ["dark"],
  );
});

test("壳还没上报时不动窗口；Rust 推来 DOM 事件后立即生效且同档不重复下发", async () => {
  const { calls, dispatch } = await run({
    themeSource: "system",
    shell: { reported: false },
  });
  assert.equal(calls.length, 0, "壳还没上报时不能把「没答案」当成 system");

  dispatch("light");
  assert.deepEqual(calls.map((call) => call.args.theme), ["light"], "推送到达就立刻切");
  dispatch("light");
  assert.equal(calls.length, 1, "同一档不重复跨 IPC");
});

test("弹出和归位时向新宿主重放当前外观，不改变工作台的偏好", async () => {
  const { calls, hostChanged } = await run({
    themeSource: "dark",
    shell: { reported: true, theme: "light" },
  });
  hostChanged();
  await settle();
  hostChanged();
  await settle();
  assert.deepEqual(calls.map((call) => call.args.theme), ["dark", "dark", "dark"]);
});

test("迁移发生在外观 IPC 在途时，等完成后重放，不并发覆盖", async () => {
  const { calls, hostChanged, deferApply } = await run({ themeSource: "dark" });
  const complete = deferApply();
  hostChanged();
  hostChanged();
  assert.equal(calls.length, 2, "在途期间不并发下发");
  complete();
  await settle();
  assert.deepEqual(calls.map((call) => call.args.theme), ["dark", "dark", "dark"]);
});

test("迟到的轮询结果不能覆盖较新的壳推送", async () => {
  const { calls, dispatch, poll, deferRead } = await run({ themeSource: "system" });
  const reply = deferRead();
  await poll();
  dispatch("dark");
  reply({ reported: true, theme: "light" });
  await settle();
  assert.deepEqual(calls.map((call) => call.args.theme), ["dark"]);
});

test("系统明暗变化时重发 system，不把解析结果写成固定档", async () => {
  const shell = { reported: true, theme: null, systemTheme: "light" };
  const { calls, poll } = await run({ themeSource: "system", shell });
  await poll();
  assert.deepEqual(calls.map((call) => call.args.theme), [null]);
  shell.systemTheme = "dark";
  await poll();
  await poll();
  assert.deepEqual(calls.map((call) => call.args.theme), [null, null]);
});

test("窗口重新获得焦点或重新可见时立刻重读系统明暗，不等下一拍轮询", async () => {
  const { calls, focus, visible, setShell } = await run({
    themeSource: "system",
    shell: { reported: true, theme: null, systemTheme: "light" },
  });
  assert.deepEqual(calls.map((call) => call.args.theme), [null], "初始按 light 下发 system");
  setShell({ reported: true, theme: null, systemTheme: "dark" });
  focus();
  await settle();
  assert.deepEqual(
    calls.map((call) => call.args.theme),
    [null, null],
    "获得焦点必须立刻补读，不能等下一拍轮询",
  );
  setShell({ reported: true, theme: null, systemTheme: "light" });
  visible();
  await settle();
  assert.equal(calls.length, 3, "重新可见同样要补读，避免最小化回来第一眼是旧配色");
});

test("会话视图重新显示时清掉已下发缓存并重算", async () => {
  const { calls, shown } = await run({
    themeSource: "system",
    shell: { reported: true, theme: "dark" },
  });
  assert.deepEqual(calls.map((call) => call.args.theme), ["dark"]);
  // 同一次显示期间的重复 refresh 不调用它；重新显示时必须真的再下发一次，
  // 而不是被 applied 缓存当成「已经做过」跳过。
  shown();
  await settle();
  assert.deepEqual(calls.map((call) => call.args.theme), ["dark", "dark"]);
});

test("壳推 system（null）时按系统明暗重读，系统没变不重复下发", async () => {
  const { calls, dispatch, setShell } = await run({
    themeSource: "system",
    shell: { reported: true, theme: null, systemTheme: "light" },
  });
  assert.deepEqual(calls.map((call) => call.args.theme), [null]);
  dispatch(null);
  await settle();
  assert.equal(calls.length, 1, "系统没变时，推送只触发重读，不再白下发一次外观");
  setShell({ reported: true, theme: null, systemTheme: "dark" });
  dispatch(null);
  await settle();
  assert.deepEqual(
    calls.map((call) => call.args.theme),
    [null, null],
    "系统明暗变了，推送后要重发一次",
  );
});

test("页面配色跟着媒体查询换档时补一段颜色过渡，到点摘掉属性", async () => {
  const { changeScheme, rootAttribute, styles, runTimers } = await run({
    themeSource: "system",
    shell: { reported: true, theme: "dark" },
  });
  assert.equal(rootAttribute("data-dsh-theme-fade"), null, "静止时不许一直接管页面自己的过渡");
  changeScheme();
  assert.equal(rootAttribute("data-dsh-theme-fade"), "", "媒体查询一变就开过渡");
  const fadeStyles = styles.filter((style) => /transition:background-color/.test(style.textContent));
  assert.equal(fadeStyles.length, 1, "过渡样式只注入一份");
  assert.match(fadeStyles[0].textContent, /transition:background-color[^}]*color/, "背景与文字都要淡");
  assert.match(fadeStyles[0].textContent, /!important/, "页面自己的 transition 会在同一属性上抢先");
  runTimers();
  assert.equal(rootAttribute("data-dsh-theme-fade"), null, "替换动画结束后摘掉属性");

  changeScheme();
  assert.equal(styles.filter((style) => /transition:background-color/.test(style.textContent)).length, 1, "第二次切换复用同一份样式，不重复注入");
});

test("系统开了减少动态效果时不补过渡", async () => {
  const { changeScheme, rootAttribute, styles } = await run({
    themeSource: "system",
    shell: { reported: true, theme: "dark" },
    reducedMotion: true,
  });
  changeScheme();
  assert.equal(rootAttribute("data-dsh-theme-fade"), null);
  assert.equal(styles.some((style) => /transition:background-color/.test(style.textContent)), false, "不注入过渡样式才真正不产生任何过渡");
});

test("页面加载后才打开「减少动态效果」，后续切换也不再补过渡", async () => {
  const { changeScheme, rootAttribute, runTimers, setReducedMotion } = await run({
    themeSource: "system",
    shell: { reported: true, theme: "dark" },
  });
  changeScheme();
  assert.equal(rootAttribute("data-dsh-theme-fade"), "", "允许动画时照常补过渡");
  runTimers();
  setReducedMotion(true);
  changeScheme();
  assert.equal(
    rootAttribute("data-dsh-theme-fade"),
    null,
    "预注入的样式还在，但每次切换都要重新问「减少动态效果」",
  );
});

test("壳偏好变化时也开过渡，不押注页面自己监听媒体查询", async () => {
  const { dispatch, rootAttribute } = await run({ themeSource: "system" });
  dispatch("dark");
  assert.equal(rootAttribute("data-dsh-theme-fade"), null, "第一次下发只是在纠正首帧，不做过渡");
  await settle();
  dispatch("light");
  assert.equal(rootAttribute("data-dsh-theme-fade"), "", "后续切档要立刻开过渡");
});
