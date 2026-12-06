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
let UsageAnalysisPanel;
let UsageWindow;
let ExternalCoverage;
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
  UsageAnalysisPanel = (await server.ssrLoadModule('/src/usage/UsageAnalysisPanel.vue')).default;
  UsageWindow = (await server.ssrLoadModule('/src/usage/UsageWindow.vue')).default;
  ExternalCoverage = (await server.ssrLoadModule('/src/usage/ExternalCoverage.vue')).default;
});

after(async () => {
  await server?.close();
});

function fullCoverageFixture() {
  return [
    {
      source: 'codex',
      label: 'ChatGPT',
      status: 'exact',
      detail: '检测到 Codex 数据目录：C:\\Users\\zxx\\.codex；读取本机会话，Orca 启动的会话归 Orca 页签。',
    },
    {
      source: 'minimax',
      label: 'MiniMax',
      status: 'exact',
      detail: '检测到 MiniMax 用量库：C:\\Users\\zxx\\.minimax\\v2\\sqlite\\runtime-state.sqlite；含 Orca 启动的 mcode。',
    },
    {
      source: 'orca',
      label: 'Orca',
      status: 'exact',
      detail: '检测到 Orca 用量账：C:\\Users\\zxx\\AppData\\Roaming\\orca\\orca-opencode-usage.json。',
    },
    {
      source: 'gemini',
      label: 'Gemini',
      status: 'quota_only',
      detail: '检测到 Antigravity 数据：C:\\Users\\zxx\\bin\\agy.exe；只有套餐额度，没有逐会话 token。',
    },
    {
      source: 'copilot',
      label: 'Copilot',
      status: 'no_data',
      detail: '检测到 Copilot 数据路径：~/.copilot；尚未接入本机用量记录。',
    },
    {
      source: 'claude',
      label: 'Claude',
      status: 'not_installed',
      detail: '未检测到 Claude Code 数据路径：~/.claude。',
    },
  ];
}

function usageData(overrides = {}) {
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
    ...overrides,
  };
}

function externalCodexFixture(overrides = {}) {
  return {
    source: 'codex',
    label: 'ChatGPT',
    source_path: 'C:\\Users\\zxx\\.codex',
    tracked_files: 37,
    days: [
      {
        date: '2026-12-01',
        tokens: 98_765,
        requests: 9,
        models: { 'openai/gpt-5': 98_765 },
      },
    ],
    note: '已按启动入口排除 16 个由 Orca 启动的 Codex 会话（归 Orca 页签）。',
    coverage: fullCoverageFixture(),
    ...overrides,
  };
}

const STUBBED = [
  'el-button',
  'el-tooltip',
  'el-icon',
  'el-empty',
  'el-alert',
  'el-tag',
  'el-switch',
  'el-skeleton',
];

/** 用 Element Plus 的占位组件渲染，属性原样落到 span 上，便于断言 title / class。 */
function stub() {
  return {
    inheritAttrs: false,
    setup(_, { slots, attrs }) {
      return () => h('span', attrs, slots.default ? slots.default() : []);
    },
  };
}

async function renderComponent(Component, props = {}, dataOverrides = {}) {
  usage.data = usageData(dataOverrides);
  const app = createSSRApp(Component, props);
  app.config.warnHandler = () => {};
  app.directive('loading', { getSSRProps: () => ({}) });
  for (const name of STUBBED) app.component(name, stub());
  return renderToString(app);
}

async function render(part, dataOverrides = {}) {
  return renderComponent(UsageWindow, { inline: true, part, autoRefresh: false }, dataOverrides);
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

test('两个页签都可见来源覆盖 chip，且三方工具正文不再渲染覆盖块', async () => {
  const html = await renderComponent(
    UsageAnalysisPanel,
    {},
    { external: [externalCodexFixture()] }
  );
  const headEnd = html.indexOf('class="page-tabs"');
  const workbenchAt = html.indexOf('id="usage-page-panel-workbench"');
  const externalAt = html.indexOf('id="usage-page-panel-external"');
  assert.ok(headEnd > 0 && workbenchAt > headEnd && externalAt > workbenchAt);

  const headHtml = html.slice(0, headEnd);
  const workbenchHtml = html.slice(workbenchAt, externalAt);
  const externalHtml = html.slice(externalAt);

  // 公共 chip 挂在页头（两个 v-show tabpanel 之外），切换任意页签始终可见。
  assert.match(headHtml, /class="usage-coverage-chip"/, '公共页头必须渲染来源覆盖 chip');
  assert.match(headHtml, /来源覆盖/, 'chip 必须标明「来源覆盖」');
  assert.match(
    headHtml,
    /3 精确 · 1 仅额度/,
    'chip 摘要应只统计可见来源（精确 / 仅额度）'
  );
  assert.doesNotMatch(headHtml, /无数据|未安装/, 'chip 摘要不应计入无数据或未安装来源');
  assert.doesNotMatch(workbenchHtml, /usage-coverage/, '工作台页签正文不应重复渲染来源覆盖');
  assert.doesNotMatch(externalHtml, /usage-coverage/, '三方工具页签正文不应再渲染来源覆盖块');

  // 独立窗口模式下，chip 出现在页头刷新按钮附近，仍不出现在外部正文中。
  const standaloneHtml = await renderComponent(
    UsageWindow,
    { inline: false, part: 'all', autoRefresh: false },
    { external: [externalCodexFixture()] }
  );
  const winHead = standaloneHtml.slice(0, standaloneHtml.indexOf('</header>'));
  const winMain = standaloneHtml.slice(standaloneHtml.indexOf('<main'));
  assert.match(winHead, /class="usage-coverage-chip"/, '独立窗口页头应渲染来源覆盖 chip');
  assert.match(winHead, /3 精确 · 1 仅额度/, '独立窗口 chip 摘要也只统计可见来源');
  assert.doesNotMatch(winMain, /usage-coverage/, '独立窗口正文不再渲染来源覆盖块');
});

test('来源覆盖 popover 只列有数据的来源并保留精确合计说明与 ⓘ，不含 Copilot/Claude/缺口', async () => {
  const html = await renderComponent(ExternalCoverage, { items: fullCoverageFixture() });
  assert.match(html, /class="usage-coverage-chip"/);
  assert.match(html, /3 精确 · 1 仅额度/);
  assert.match(html, /class="usage-coverage-popover"/);
  assert.match(html, /仅精确来源计入合计/, 'popover 顶部须保留仅精确来源计入合计说明');
  assert.match(html, /按启动入口统计，每条会话只计一次/, 'popover 顶部须保留 ⓘ tooltip 说明');

  // 只展示状态为「精确」或「仅额度」的四个有数据来源。
  assert.match(html, /ChatGPT[\s\S]*?精确[\s\S]*?（计入合计）/);
  assert.match(html, /MiniMax[\s\S]*?精确[\s\S]*?（桌面端与 mcode CLI）/);
  assert.match(html, /Orca[\s\S]*?精确[\s\S]*?（Orca 内各 agent 用量）/);
  assert.match(html, /Gemini[\s\S]*?仅额度[\s\S]*?（只有套餐额度，没有逐会话用量）/);

  // 不再显示无数据（Copilot）、未安装（Claude）与底部缺口行。
  assert.doesNotMatch(
    html,
    /Copilot|Claude|无数据|未安装|缺口：|usage-coverage-missing/,
    'popover 不应包含 Copilot、Claude、无数据/未安装状态或底部缺口行'
  );
});

test('无可见来源时隐藏整个来源覆盖 chip', async () => {
  const invisibleOnly = [
    { source: 'copilot', label: 'Copilot', status: 'no_data', detail: '~/.copilot' },
    { source: 'claude', label: 'Claude', status: 'not_installed', detail: '~/.claude' },
  ];

  const directHtml = await renderComponent(ExternalCoverage, { items: invisibleOnly });
  assert.doesNotMatch(
    directHtml,
    /usage-coverage-chip|usage-coverage-popover|来源覆盖/,
    '只有无数据/未安装来源时，ExternalCoverage 不应渲染 chip 或 popover'
  );

  const emptyHtml = await renderComponent(ExternalCoverage, { items: [] });
  assert.doesNotMatch(
    emptyHtml,
    /usage-coverage-chip|usage-coverage-popover|来源覆盖/,
    '覆盖列表为空时不应渲染 chip'
  );

  const panelHtml = await renderComponent(
    UsageAnalysisPanel,
    {},
    { external: [externalCodexFixture({ coverage: invisibleOnly })] }
  );
  assert.doesNotMatch(
    panelHtml,
    /usage-coverage-chip|usage-coverage-popover/,
    '无可见来源时，用量分析页公共页头应隐藏整个来源覆盖 chip'
  );

  const standaloneHtml = await renderComponent(
    UsageWindow,
    { inline: false, part: 'all', autoRefresh: false },
    { external: [externalCodexFixture({ coverage: invisibleOnly })] }
  );
  assert.doesNotMatch(
    standaloneHtml,
    /usage-coverage-chip|usage-coverage-popover/,
    '无可见来源时，独立窗口页头也应隐藏整个来源覆盖 chip'
  );
});

test('渲染结果不含本机路径、内部文件名、会话文件数与归因实现说明', async () => {
  const dirtyExternal = [externalCodexFixture()];
  const panelHtml = await renderComponent(UsageAnalysisPanel, {}, { external: dirtyExternal });
  const externalTabHtml = await render('external', { external: dirtyExternal });

  const forbidden = [
    /C:\\Users\\|C:\/Users\//i,
    /\.codex\b/i,
    /runtime-state\.sqlite/i,
    /orca-opencode-usage\.json/i,
    /agy\.exe/i,
    /~\/\.copilot|\.copilot\b/i,
    /~\/\.claude|\.claude\b/i,
    /37\s*个会话文件|个会话文件/,
    /已按启动入口排除|由\s*Orca\s*启动的\s*Codex\s*会话/,
  ];
  for (const [label, html] of [
    ['UsageAnalysisPanel', panelHtml],
    ['UsageWindow(external)', externalTabHtml],
  ]) {
    for (const pattern of forbidden) {
      assert.doesNotMatch(html, pattern, `${label} 渲染结果不应包含技术细节：${pattern}`);
    }
  }

  // 真正的异常/未匹配提示（如未找到会话）经清洗后仍正常显示，不连同被吞掉。
  const warningHtml = await render('external', {
    external: [
      externalCodexFixture({
        note: '已按启动入口排除 16 个由 Orca 启动的 Codex 会话（归 Orca 页签）。 Orca 账中有 2 个 Codex 会话在本机原生账中未找到（可能已被清理或不在 90 天窗口），未排除。',
      }),
    ],
  });
  assert.doesNotMatch(warningHtml, /已按启动入口排除/);
  assert.match(warningHtml, /Orca 账中有 2 个 Codex 会话在本机原生账中未找到/);
});
