import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import test from 'node:test';
import { SRC } from './lib/css-cascade.mjs';

const source = readFileSync(new URL('../src/shell/theme.js', import.meta.url), 'utf8');
const code = source
  .replace(/\/\*[\s\S]*?\*\//g, '')
  .replace(/\/\/.*$/gm, '');

/** `ui/src` 下所有 `.vue` 与 `.js`，递归（与 designAlignment 的 srcScriptFiles 同口径）。 */
function sourceFiles(dir = SRC, out = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const p = resolve(dir, entry.name);
    if (entry.isDirectory()) sourceFiles(p, out);
    else if (p.endsWith('.vue') || p.endsWith('.js')) out.push(p);
  }
  return out;
}

/** 三类注释都剥：JS 块 / 行注释与模板 HTML 注释里正当地解释过这个坑。 */
function stripAllComments(src) {
  return src
    .replace(/<!--[\s\S]*?-->/g, '')
    .replace(/\/\*[\s\S]*?\*\//g, '')
    .replace(/\/\/.*$/gm, '');
}

test('主题只用 html.dark 作为暗色判据', () => {
  assert.match(
    code,
    /document\.documentElement\.classList\.toggle\('dark',\s*resolvedTheme\.value === 'dark'\)/,
    '主题切换必须落到 html.dark'
  );
});

// 只扫 theme.js 挡不住「在别处另写一套 data-theme」：判据必须覆盖整个 `ui/src`，
// 否则在 main.js 或某个组件里写第二套判据仍然是绿的。
test('ui/src 里没有第二套 data-theme 判据', () => {
  for (const file of sourceFiles()) {
    assert.doesNotMatch(
      stripAllComments(readFileSync(file, 'utf8')),
      /document\.documentElement\.dataset|data-theme/,
      `${file} 不应写第二套主题判据；暗色真值只有 html.dark`
    );
  }
});

// 隔离窗口与存储，验证系统变化、固定模式、持久化与跨窗事件。
import { runInNewContext } from 'node:vm';
function loadTheme(stored = 'dark', dark = false, nativeOverride = false) {
  let listener, subscriber, nativeListener;
  let mediaDark = dark;
  const media = { get matches() { return mediaDark; }, addEventListener: (_, cb) => { listener = cb; } };
  const colors = [], native = [], broadcasts = [], writes = [], reports = [];
  const context = {
    ref: (value) => ({ value }),
    computed: (get) => ({ get value() { return get(); } }),
    window: {
      localStorage: { getItem: () => stored, setItem: (...args) => writes.push(args) },
      matchMedia: () => media,
      addEventListener: (_, cb) => { nativeListener = cb; },
    },
    document: { documentElement: { classList: { toggle: (_, value) => colors.push(value) } } },
    setWindowTheme: (value) => { native.push(value); if (nativeOverride) mediaDark = value === null ? dark : value === 'dark'; return Promise.resolve(); },
    reportShellTheme: (value) => { reports.push(value); return Promise.resolve(); },
    broadcastTheme: (value) => broadcasts.push(value),
    subscribeThemeChanges: (cb) => { subscriber = cb; },
  };
  runInNewContext(source.replace(/^import .*$/gm, '').replace(/export /g, '') + '\nthis.api = { theme, resolvedTheme, applyTheme, setTheme, followThemeBroadcast };', context);
  return { ...context.api, colors, native, broadcasts, writes, reports, change: (matches) => { mediaDark = matches; listener({ matches }); }, receive: (value) => subscriber(value), nativeChange: () => nativeListener() };
}

test('跟随系统读取启动配色，变化时页面与原生装饰同步，保留 system 偏好', () => {
  const app = loadTheme('system', true);
  app.applyTheme();
  assert.equal(app.colors.at(-1), true);
  app.change(false);
  assert.equal(app.colors.at(-1), false);
  assert.equal(app.native.at(-1), null);
  assert.equal(app.theme.value, 'system');
  assert.equal(app.writes.length, 0);
});

test('固定模式忽略系统切换，改为跟随系统立即采用最新系统配色并广播模式', () => {
  const app = loadTheme('dark');
  app.applyTheme();
  app.change(true);
  app.change(false);
  assert.equal(app.colors.length, 1);
  app.setTheme('system');
  assert.equal(app.native.at(-1), null);
  assert.equal(app.reports.at(-1), null, 'system 上报 null（不是当时解析出来的那一档）');
  assert.equal(app.writes.at(-1)[1], 'system');
  assert.equal(app.broadcasts.at(-1), 'system');
  app.setTheme('invalid');
  assert.equal(app.theme.value, 'system');
  assert.equal(app.reports.length, 1, '非法主题不改变真值，也不该上报');
});

test('副窗接收 system 后自行跟随配色，不再次广播；旧 light 偏好保留', () => {
  const app = loadTheme('light', true);
  assert.equal(app.theme.value, 'light');
  app.followThemeBroadcast();
  app.receive('system');
  assert.equal(app.native.at(-1), null);
  app.change(false);
  assert.equal(app.native.at(-1), null);
  assert.equal(app.broadcasts.length, 0);
});


test('原生窗口覆盖了媒体查询时，跟随系统先清除覆盖，再重新读取配色', async () => {
  const app = loadTheme('light', true, true);
  app.applyTheme();
  await Promise.resolve();
  app.setTheme('system');
  await Promise.resolve();
  assert.equal(app.native.at(-1), null, 'system 必须解除原生主题覆盖');
  assert.equal(app.colors.at(-1), true, '系统深色不能被先前的浅色覆盖');
  assert.equal(app.theme.value, 'system');
});


test('解除原生覆盖的异步响应不能覆盖随后选择的固定深色', async () => {
  const app = loadTheme('light', false, true);
  app.setTheme('system');
  app.setTheme('dark');
  await Promise.resolve();
  assert.equal(app.theme.value, 'dark');
  assert.equal(app.colors.at(-1), true);
  assert.equal(app.native.at(-1), 'dark');
});

// 建窗主题在 macOS 是进程级覆盖，会使所有媒体查询失去系统变化。
test('macOS 建窗与运行时主题必须经过窗口作用域适配器', () => {
  const bridge = readFileSync(new URL('../src/shell/bridge.js', import.meta.url), 'utf8');
  assert.match(bridge, /invoke\('set_window_appearance'/);
  const config = JSON.parse(readFileSync(new URL('../../src-tauri/tauri.conf.json', import.meta.url)));
  assert.equal(config.app.windows[0].theme, undefined);
  for (const path of ['commands.rs', 'harness/harness_window.rs', 'usage/local.rs', 'usage/subscription.rs']) {
    const rust = readFileSync(new URL('../../src-tauri/src/' + path, import.meta.url), 'utf8');
    assert.doesNotMatch(rust, /\.theme\(Some\(tauri::Theme::Dark\)\)/);
  }
});

test('外观命令只授权壳页面，禁止应用级 setTheme 入口', () => {
  for (const name of ['default', 'log-viewer', 'usage-viewer', 'subscription-viewer', 'session-quota-popover']) {
    const cap = JSON.parse(readFileSync(new URL('../../src-tauri/capabilities/' + name + '.json', import.meta.url)));
    assert(!cap.permissions.includes('core:window:allow-set-theme'));
  }
  const rust = readFileSync(new URL('../../src-tauri/src/shell/appearance.rs', import.meta.url), 'utf8');
  // 应用级外观一律不设：固定配色只落在具体 NSWindow 上（`apply_native` 对
  // `native` 设 appearance），系统明暗只读 `NSApplication.effectiveAppearance`。
  // 旧实现会先 `NSApplication.setAppearance(nil)` 再设窗口，那正是「一扇窗把
  // 别的窗口的系统配色带走」的来源，2026-11-28 已删除。
  assert.doesNotMatch(rust, /msg_send!\[app, setAppearance/);
  assert.match(rust, /msg_send!\[app, effectiveAppearance\]/);
  assert.match(rust, /msg_send!\[native, setAppearance: appearance\]/);
});

test('前端主题桥接通过当前窗口命令设置固定和跟随模式，不调用应用级 API', async () => {
  const calls = [];
  const context = { window: { __TAURI__: {
    core: { invoke: (name, args) => { calls.push({ name, theme: args.theme }); return Promise.resolve(); } },
    window: { getCurrentWindow: () => ({ setTheme: () => { throw new Error('不得调用应用级主题 API'); } }) },
  } } };
  const bridge = readFileSync(new URL('../src/shell/bridge.js', import.meta.url), 'utf8');
  runInNewContext(bridge.replace(/export /g, '') + '\nthis.apply = setWindowTheme;', context);
  for (const theme of ['dark', 'light', null]) await context.apply(theme);
  assert.deepEqual(calls, ['dark', 'light', null].map(theme => ({ name: 'set_window_appearance', theme })));
});


test('system 使用原生读数纠正被旧 profile 钉住的媒体查询，系统事件唤醒再次同步', async () => {
  // 页面媒体查询一直是 dark，原生侧读到的实际系统档为 light。
  // 替换桥接用单独上下文，保留真实 theme 模块的响应处理。
  let nativeChange;
  const colors = [], calls = [];
  const context = {
    ref: value => ({ value }), computed: get => ({ get value() { return get(); } }),
    window: { localStorage: { getItem: () => 'system' }, matchMedia: () => ({ matches: true, addEventListener() {} }), addEventListener: (_, cb) => { nativeChange = cb; } },
    document: { documentElement: { classList: { toggle: (_, dark) => colors.push(dark) } } },
    setWindowTheme: value => { calls.push(value); return Promise.resolve('light'); },
    reportShellTheme: () => Promise.resolve(), broadcastTheme() {}, subscribeThemeChanges() {},
  };
  runInNewContext(source.replace(/^import .*$/gm, '').replace(/export /g, '') + '\nthis.apply = applyTheme;', context);
  context.apply();
  await Promise.resolve();
  assert.equal(colors.at(-1), false);
  nativeChange();
  await Promise.resolve();
  assert.equal(calls.length, 2);
  assert.equal(colors.at(-1), false);
});


test('官网页签栏的 system 采用壳偏好，并只更新自己的视图与独立宿主', () => {
  const rust = readFileSync(new URL('../../src-tauri/src/shell/appearance.rs', import.meta.url), 'utf8');
  assert.match(rust, /matches!\(webview\.label\(\), WORKBENCH_LABEL \| "official-chat-strip"\)/);
  assert.match(rust, /if webview\.label\(\) == "official-chat-strip" \{[\s\S]*?apply_view_theme\(&webview, resolved\)\.await\?;[\s\S]*?return Ok\(resolved\);/);
  const entry = readFileSync(new URL('../../src-tauri/src/lib.rs', import.meta.url), 'utf8');
  assert.match(entry, /shell::appearance::watch_system_theme\(app\.handle\(\)\);/, '系统事件监听必须接在真实 setup');
});


test('快速切档按调用顺序下发原生外观，失败后仍会下发最新档', async () => {
  const pending = [], calls = [];
  const context = { window: { __TAURI__: {
    core: { invoke: (_, args) => { calls.push(args.theme); return new Promise((resolve, reject) => pending.push({ resolve, reject })); } },
    window: { getCurrentWindow: () => ({}) },
  } } };
  const bridge = readFileSync(new URL('../src/shell/bridge.js', import.meta.url), 'utf8');
  runInNewContext(bridge.replace(/export /g, '') + '\nthis.apply = setWindowTheme;', context);
  const first = context.apply('dark');
  const failed = first.catch(() => {});
  const last = context.apply(null);
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(calls, ['dark']);
  pending[0].reject(new Error('旧请求失败'));
  await failed;
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(calls, ['dark', null]);
  pending[1].resolve('light');
  assert.equal(await last, 'light');
});
