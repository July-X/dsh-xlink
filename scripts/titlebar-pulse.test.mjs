import assert from "node:assert/strict";
import test from "node:test";
import vm from "node:vm";

import { readShellSource } from "./lib/shell-source.mjs";

// 按文件名定位，不写死 `src-tauri/src/titlebar-pulse.js`：注入脚本 2026-10-01
// 搬进了 `harness/`，写死路径的话这条测试会以 ENOENT 变红，而它要查的契约
// （没有常驻动画）一个字都没变。解析器见 lib/shell-source.mjs 的文件头。
const source = readShellSource("titlebar-pulse.js");

/** 在假的 document 里跑一遍注入脚本，返回生成的 CSS 与它所在的那个 window。 */
function boot(hostname, surface) {
  const styles = [];
  const document = {
    readyState: "complete",
    documentElement: { getBoundingClientRect: () => ({ width: 1280 }) },
    getElementById: () => null,
    createElement: () => ({ id: "", textContent: "" }),
    head: { appendChild: (style) => styles.push(style) },
  };
  const window = { location: { hostname }, innerWidth: 1280 };
  if (surface) window.__DSH_SHELL_SURFACE__ = surface;
  window.top = window;
  window.self = window;

  vm.runInNewContext(source, { document, window });

  assert.equal(styles.length, 1, "每个表面只挂一条品牌线");
  return { css: styles[0].textContent, window };
}

function renderFor(hostname, surface) {
  return boot(hostname, surface).css;
}

test("标题栏注入脚本不包含常驻渲染动画", () => {
  assert.doesNotMatch(source, /@keyframes/);
  assert.doesNotMatch(source, /animation:[^\n]*infinite/);
  assert.doesNotMatch(source, /requestAnimationFrame|setInterval|setTimeout/);
  assert.doesNotMatch(source, /transform:/);
  assert.doesNotMatch(source, /filter: blur/);
  assert.doesNotMatch(source, /box-shadow: 0/);
  assert.match(source, /animation: none !important/);
});

test("标题栏脚本注入静态品牌线", () => {
  const css = renderFor("127.0.0.1");

  assert.match(css, /width: 100% !important/);
  assert.match(css, /animation: none !important/);
  assert.doesNotMatch(css, /@keyframes|translateX|blur\(/);
});

test("光带只在工作台弹出成独立窗口时生效，嵌入管理面板不画", () => {
  const css = renderFor("127.0.0.1");

  // 标记由壳在页面加载完成与视图迁移后同步到 <html>（与拉绳灯同一份）：
  // 嵌在管理面板里的会话视图没有它，光带连同这条规则一起不生效。
  assert.match(css, /:root\[data-dsh-xlink-popped-out\] body::after/);
  assert.doesNotMatch(
    css,
    /(^|\n)body::after\s*\{/,
    "无门控的 body::after 会让嵌入模式也画光带",
  );
});

test("工作台那条线保持原来的渐变（不同表面，不在本次改动范围）", () => {
  const css = renderFor("127.0.0.1");

  assert.match(css, /linear-gradient/);
  assert.match(css, /transparent 0%/);
  assert.match(css, /background: linear-gradient/);
});

test("两个工作台各用各的品牌色：dsh 是 DeepSeek 蓝，MiniMax 是品牌粉", () => {
  // 两个工作台同为 loopback origin，URL 上分不出来；MiniMax 建窗链先写
  // `window.__DSH_SHELL_SURFACE__ = "mcode"`，脚本按它换色。
  const dsh = renderFor("127.0.0.1");
  assert.ok(dsh.includes("#4D6BFE"), "dsh 工作台的顶线要是 DeepSeek 蓝");
  assert.ok(dsh.includes("rgba(77, 107, 254, 0.45)"), "dsh 顶线的渐晕也要跟着蓝");
  assert.ok(!dsh.includes("#ed94bd"), "dsh 顶线不许混进 MiniMax 粉");

  const mcode = renderFor("127.0.0.1", "mcode");
  assert.ok(mcode.includes("#ed94bd"), "MiniMax 工作台的顶线要是品牌粉");
  assert.ok(mcode.includes("rgba(237, 148, 189, 0.45)"), "MiniMax 顶线的渐晕也要跟着粉");
  assert.ok(!mcode.includes("#4D6BFE"), "MiniMax 顶线不许残留 dsh 的蓝");
});

test("光带取色：拉绳在接触点能拿到同一份渐变的颜色（含光带整条 0.92 的透明度）", () => {
  const dsh = boot("127.0.0.1").window.__DSH_TITLEBAR_PULSE_COLOR__;
  assert.equal(typeof dsh, "function", "光带脚本要把取色函数暴露给拉绳");
  assert.equal(dsh(640), "rgba(77, 107, 254, 0.92)", "50% 色标是纯品牌色");
  assert.equal(dsh(192), "rgba(77, 107, 254, 0.414)", "15% 色标是 0.45 透明度");
  assert.equal(dsh(218), "rgba(77, 107, 254, 0.443)", "接触点取两档色标之间的插值色");
  assert.equal(dsh(0), "rgba(77, 107, 254, 0)", "两端为 0 透明度");
  assert.equal(dsh(1280), "rgba(77, 107, 254, 0)");
  assert.equal(dsh(-10), "rgba(77, 107, 254, 0)", "越界夹到两端");
  assert.equal(dsh(2000), "rgba(77, 107, 254, 0)");
  assert.equal(dsh("abc"), null, "取不到横坐标时回 null，调用方退回品牌色");

  const mcode = boot("127.0.0.1", "mcode").window.__DSH_TITLEBAR_PULSE_COLOR__;
  assert.equal(mcode(640), "rgba(237, 148, 189, 0.92)", "MiniMax 同一条曲线、换品牌粉");
});

test("官方分支已随那条彩色条一起退役，脚本里不许留着站表", () => {
  // 2026-10-24 用户拍板「移除下方的彩色条」：官方内容页**不再**注入本脚本，
  // 品牌色改由页签栏的文字承担（Rust 侧 `OFFICIAL_CHAT_BRAND_COLORS` →
  // `official_chat_tabs` → 页签栏）。
  //
  // 脚本里若还留着那张按 hostname 分色的站表，它就是一份**没有消费方的死事实
  // 源**：它与 Rust 那份迟早漂，而漂了没人会发现——官方内容页压根不跑这个脚本
  // 了。判据第 20 项比的是 Rust 那张表。
  assert.doesNotMatch(source, /OFFICIAL_HOSTNAMES/);
  assert.doesNotMatch(source, /var SITES/);
  assert.doesNotMatch(source, /isOfficial/);
});
