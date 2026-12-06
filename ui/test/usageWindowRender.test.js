// 真实渲染 UsageWindow（Vite SSR + 真实 SFC + 真实 usage store），钉住页脚的
// 来源归属：`data.tracked_files` 是**本地工作台**的会话文件数，不能挂在
// 「三方工具」页签下。源码正则只能证明「模板里出现过 v-if」，拦不住字段串用
// 或分支写反；这里按 part 渲染后直接读 DOM 文本。
//
// 同时覆盖 external 下只保留一个标题 / 一个刷新入口：外层页头已有「三方工具」
// 与刷新，内部「外部工具」标题与第二颗刷新按钮必须收起。
import assert from 'node:assert/strict';
import test, { after, before } from 'node:test';
import { createServer } from 'vite';
import vue from '@vitejs/plugin-vue';
import { createSSRApp, h } from 'vue';
import { renderToString } from 'vue/server-renderer';

// UsageWindow 的依赖链会读这些浏览器全局；与 usageExternal.test.js 同一套桩。
globalThis.window = { __TAURI__: null, navigator: { userAgent: 'node' } };
globalThis.document = {
  hidden: false,
  createElement: () => ({}),
  body: { classList: { toggle() {} } },
  documentElement: { style: {} },
};
globalThis.localStorage = { getItem: () => null, setItem: () => {} };
globalThis.getComputedStyle = () => ({ getPropertyValue: () => '' });

let server;
let UsageWindow;
let usage;

before(async () => {
  server = await createServer({
    configFile: false,
    root: 'ui',
    plugins: [vue()],
    server: { middlewareMode: true },
    appType: 'custom',
    logLevel: 'error',
  });
  usage = (await server.ssrLoadModule('/src/usage/usage.js')).usage;
  UsageWindow = (await server.ssrLoadModule('/src/usage/UsageWindow.vue')).default;
});

after(async () => {
  await server?.close();
});

function usageData() {
  return {
    days: [
      {
        date: '2026-12-01',
        tokens: 123_456,
        requests: 12,
        models: { 'openai/gpt-5': 123_456 },
      },
    ],
    today_tokens: 123_456,
    today_requests: 12,
    today_models: [{ key: 'openai/gpt-5', model: 'gpt-5', tokens: 123_456 }],
    last_scanned_at_ms: Date.UTC(2026, 11, 1, 12, 0, 0),
    tracked_files: 42,
    retention_days: 90,
    total_tokens: 123_456,
    external: [],
    external_sources: { codex: true, minimax: false, orca: false },
  };
}

const STUBBED = ['el-button', 'el-tooltip', 'el-icon', 'el-empty'];

/** 用 Element Plus 的占位组件渲染，属性原样落到 span 上，便于断言 title / class。 */
function stub() {
  return {
    inheritAttrs: false,
    setup(_, { slots, attrs }) {
      return () => h('span', attrs, slots.default ? slots.default() : []);
    },
  };
}

async function render(part) {
  usage.data = usageData();
  const app = createSSRApp(UsageWindow, { inline: true, part, autoRefresh: false });
  app.config.warnHandler = () => {};
  app.directive('loading', { getSSRProps: () => ({}) });
  for (const name of STUBBED) app.component(name, stub());
  return renderToString(app);
}

function footerOf(html) {
  const match = html.match(/<footer[\s\S]*?<\/footer>/);
  assert.ok(match, '渲染结果里必须有页脚');
  return match[0];
}

test('三方工具页脚不显示本地工作台会话数，范围与保留期收进 ⓘ tooltip', async () => {
  const html = await render('external');
  const footer = footerOf(html);
  assert.match(footer, /上次更新：/);
  assert.doesNotMatch(footer, /统计范围：|仅保留最近 90 天/, '范围与保留期说明应收敛到 ⓘ tooltip');
  assert.doesNotMatch(footer, /已统计/, 'external 页脚不许再带「已统计」那句');
  assert.doesNotMatch(footer, /42 个会话/, '本地 tracked_files=42 串进了三方工具页脚');
  assert.match(html, /按启动入口统计，每条会话只计一次/, '归因口径必须在 ⓘ tooltip 中保留');
  assert.match(html, /最多保留最近 90 天/, '90 天保留期必须在 ⓘ tooltip 中保留');
});

test('工作台页脚仍显示本地工作台会话数', async () => {
  const html = await render('workbench');
  const footer = footerOf(html);
  assert.match(footer, /上次更新：/);
  assert.match(footer, /已统计 42 个会话/, '工作台页脚被误删或换了字段');
  assert.doesNotMatch(footer, /统计范围：|仅保留最近 90 天/, '范围与保留期说明应收敛到 ⓘ tooltip');
  assert.match(html, /最多保留最近 90 天/, '工作台 ⓘ tooltip 必须保留 90 天保留期说明');
});

test('三方工具页签只有一个标题和一个刷新入口', async () => {
  const html = await render('external');
  const titles = [...html.matchAll(/class="usagewin-title"[^>]*>([\s\S]*?)<\/span>/g)].map(
    (match) => match[1].trim()
  );
  assert.deepEqual(titles, ['三方工具'], '外部页签只该有外层这一个标题');
  assert.equal(
    (html.match(/title="重新扫描会话记录"/g) || []).length,
    1,
    '外层刷新按钮必须还在'
  );
  assert.equal(
    (html.match(/title="立即重新扫描当前三方工具的最新记录"/g) || []).length,
    0,
    'external 下内部第二颗刷新按钮必须收起'
  );
  assert.doesNotMatch(html, /<h3[^>]*>(?:外部工具|三方工具)<\/h3>/, 'external 下不许再出现内部子区标题');
  assert.doesNotMatch(html, /class="usage-section-hint"/, '解释性口径不再以常驻文本行渲染');
  assert.match(html, /按启动入口统计，每条会话只计一次/, '口径提示在 ⓘ tooltip 中保留');
});
