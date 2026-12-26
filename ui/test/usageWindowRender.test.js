// 真实渲染 UsageWindow（Vite SSR + 真实 SFC + 真实 usage store），钉住页头的
// 更新时间与来源归属：`data.tracked_files` 是**本地工作台**的会话文件数，不能
// 挂在「三方工具」页签下。源码正则只能证明「模板里出现过 v-if」，拦不住字段
// 串用或分支写反；这里按 part 渲染后直接读 DOM 文本。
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
let usageModule;

before(async () => {
  server = await createServer({
    configFile: false,
    root: 'ui',
    plugins: [vue()],
    server: { middlewareMode: true },
    appType: 'custom',
    logLevel: 'error',
  });
  usageModule = await server.ssrLoadModule('/src/usage/usage.js');
  usage = usageModule.usage;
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

/** 三个来源的覆盖四态；默认全已安装，用例只覆盖自己关心的来源。 */
function externalCoverage(statuses) {
  const status = (source) => statuses[source] || 'not_installed';
  return [
    { source: 'codex', label: 'ChatGPT', status: status('codex'), detail: '' },
    { source: 'minimax', label: 'MiniMax', status: status('minimax'), detail: '' },
    { source: 'orca', label: 'Orca', status: status('orca'), detail: '' },
  ];
}

function externalMinimaxFixture(overrides = {}) {
  return {
    source: 'minimax',
    label: 'MiniMax',
    source_path: '',
    tracked_files: 0,
    days: [
      {
        date: '2026-12-01',
        tokens: 54_321,
        requests: 5,
        models: { 'minimax/MiniMax-M2': 54_321 },
      },
    ],
    note: null,
    coverage: externalCoverage({ codex: 'exact', minimax: 'exact', orca: 'exact' }),
    ...overrides,
  };
}

/** 页签条里的按钮文字；没有 tablist 时返回空数组。 */
function externalTabLabels(html) {
  const match = html.match(/<div[^>]*class="usage-source-tabs"[^>]*>([\s\S]*?)<\/div>/);
  if (!match) return [];
  return [...match[1].matchAll(/<button[^>]*role="tab"[^>]*>([\s\S]*?)<\/button>/g)].map((m) =>
    m[1].trim()
  );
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
  usage.data = dataOverrides === null ? null : usageData(dataOverrides);
  const app = createSSRApp(Component, props);
  app.config.warnHandler = () => {};
  app.directive('loading', { getSSRProps: () => ({}) });
  for (const name of STUBBED) app.component(name, stub());
  return renderToString(app);
}

async function render(part, dataOverrides = {}) {
  return renderComponent(UsageWindow, { inline: true, part, autoRefresh: false }, dataOverrides);
}

/** `<header class="usagewin-head">…</header>`；页头断言只看这一段，避开正文的同名文本。 */
function headerOf(html) {
  const match = html.match(/<header[^>]*class="usagewin-head"[^>]*>[\s\S]*?<\/header>/);
  assert.ok(match, '渲染结果里必须有页头');
  return match[0];
}

function pad2(value) {
  return String(value).padStart(2, '0');
}

/** 本地时区的「今天 + offset 天」指定时刻，避免用例依赖固定运行日期。 */
function dayAt(offsetDays, hour, minute, second = 0) {
  const date = new Date();
  date.setDate(date.getDate() + offsetDays);
  date.setHours(hour, minute, second, 0);
  return date;
}

/** 与页头 tooltip 相同的完整本地时间形状：`2026/12/6 18:15:06`。 */
function fullStamp(date) {
  return (
    `${date.getFullYear()}/${date.getMonth() + 1}/${date.getDate()} ` +
    `${pad2(date.getHours())}:${pad2(date.getMinutes())}:${pad2(date.getSeconds())}`
  );
}

test('页头显示精简更新时间；external 的完整信息不带会话数', async () => {
  const scanned = dayAt(0, 18, 15, 6);
  const html = await render('external', { last_scanned_at_ms: scanned.getTime() });
  assert.doesNotMatch(html, /<footer\b|class="usage-footer"/, '底部状态条必须删除');
  const head = headerOf(html);
  assert.match(head, /class="usage-updated"[^>]*>18:15 更新</, '当天扫描只显示时刻');
  assert.ok(
    head.includes(`content="上次更新：${fullStamp(scanned)}"`),
    'tooltip 必须是完整时间'
  );
  assert.ok(
    head.includes(`aria-label="上次更新：${fullStamp(scanned)}"`),
    '文本本身要有与 tooltip 一致的 aria-label'
  );
  assert.doesNotMatch(head, /已统计|42 个会话/, 'external 不带本地工作台会话数');
  assert.match(html, /按启动入口统计，每条会话只计一次/, '归因口径必须在 ⓘ tooltip 中保留');
  assert.match(html, /最多保留最近 90 天/, '90 天保留期必须在 ⓘ tooltip 中保留');
});

test('跨天更新补月日，工作台 tooltip 保留本地会话数', async () => {
  const scanned = dayAt(-1, 18, 15, 6);
  const html = await render('workbench', { last_scanned_at_ms: scanned.getTime() });
  const head = headerOf(html);
  assert.match(
    head,
    new RegExp(`>${scanned.getMonth() + 1}月${scanned.getDate()}日 18:15 更新<`),
    '不是当天时要补「月日」'
  );
  assert.ok(
    head.includes(`content="上次更新：${fullStamp(scanned)} · 已统计 42 个会话"`),
    '工作台 tooltip 必须带本地工作台会话数'
  );
  assert.doesNotMatch(html, /<footer\b|class="usage-footer"/, '底部状态条必须删除');
  assert.match(html, /最多保留最近 90 天/, '工作台 ⓘ tooltip 必须保留 90 天保留期说明');
});

test('独立窗口与非 external 页签一样带本地会话数', async () => {
  const scanned = dayAt(0, 9, 5, 0);
  const html = await renderComponent(
    UsageWindow,
    { inline: false, part: 'all', autoRefresh: false },
    { last_scanned_at_ms: scanned.getTime(), external: [externalCodexFixture()] }
  );
  const head = headerOf(html);
  assert.match(head, /class="usage-updated"[^>]*>09:05 更新</);
  assert.ok(head.includes(' · 已统计 42 个会话'), '独立窗口（all）仍显示本地会话数');
  assert.doesNotMatch(html, /<footer\b|class="usage-footer"/);
});

test('扫描中和无时间戳两种状态', async () => {
  const scanning = await render('workbench', null);
  const scanningHead = headerOf(scanning);
  assert.match(scanningHead, /class="usage-updated"[^>]*>扫描中…</, '无数据时显示扫描中');
  assert.match(scanningHead, /aria-label="正在扫描会话记录…"/);
  assert.doesNotMatch(scanning, /<footer\b|class="usage-footer"/, '扫描中也没有底部状态条');

  const untimestamped = await render('workbench', { last_scanned_at_ms: 0 });
  const untimestampedHead = headerOf(untimestamped);
  assert.match(untimestampedHead, /class="usage-updated"[^>]*>尚未更新</, '有数据无时间戳时显示尚未更新');
  assert.match(
    untimestampedHead,
    /aria-label="尚未更新 · 已统计 42 个会话"/,
    '无时间戳时 tooltip 也要有可读文案，并保留工作台会话数'
  );
  assert.match(untimestampedHead, /title="重新扫描会话记录"/, '刷新按钮仍在同一行');
});

test('更新时间纯函数：同日、跨天、跨年与完整时间', () => {
  const { formatUsageUpdatedAt, formatUsageScannedAt } = usageModule;
  const scanned = new Date(2026, 11, 6, 18, 15, 6).getTime();
  assert.equal(
    formatUsageUpdatedAt(scanned, new Date(2026, 11, 6, 23, 59).getTime()),
    '18:15 更新',
    '同一天只给时刻'
  );
  assert.equal(
    formatUsageUpdatedAt(scanned, new Date(2026, 11, 7, 0, 1).getTime()),
    '12月6日 18:15 更新',
    '跨天补月日'
  );
  assert.equal(
    formatUsageUpdatedAt(
      new Date(2027, 0, 1, 0, 5, 3).getTime(),
      new Date(2027, 0, 2, 9, 0).getTime()
    ),
    '1月1日 00:05 更新',
    '跨年也按本地日历日补月日'
  );
  assert.equal(formatUsageUpdatedAt(0), '尚未更新');
  assert.equal(formatUsageUpdatedAt(null), '尚未更新');
  assert.equal(formatUsageScannedAt(scanned), '2026/12/6 18:15:06', '完整时间不补前导零');
  assert.equal(formatUsageScannedAt(scanned + 1000), '2026/12/6 18:15:07', '秒也要逐秒推进');
  assert.equal(formatUsageScannedAt(undefined), '');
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

test('只有 MiniMax 已安装时来源页签只保留 MiniMax', async () => {
  const html = await render('external', {
    external: [externalMinimaxFixture({ coverage: externalCoverage({ minimax: 'exact' }) })],
  });
  assert.deepEqual(externalTabLabels(html), ['MiniMax'], '未安装的 ChatGPT / Orca 不应有页签按钮');
  assert.match(html, /role="tablist"/, '还有可用来源时 tablist 仍在');
});

test('三个来源都未安装：不渲染页签与统计面板，显示支持范围提示，刷新与时间范围保留', async () => {
  const html = await render('external', {
    external: [externalCodexFixture({ coverage: externalCoverage({}) })],
  });
  assert.deepEqual(externalTabLabels(html), [], '没有任何已安装来源时不渲染页签');
  assert.doesNotMatch(html, /id="usage-external-panel"/, '没有可用来源时不渲染 tabpanel');
  assert.doesNotMatch(html, /usage-overview-stats/, '没有可用来源时不渲染统计卡');
  assert.match(
    html,
    /dsh-xlink 当前只支持 ChatGPT \/ MiniMax \/ Orca 三个工具；安装后点刷新即可。/,
    '整块空态必须说明支持范围与下一步'
  );
  const head = headerOf(html);
  assert.match(head, /title="重新扫描会话记录"/, '刷新按钮仍在');
  assert.match(head, /class="usage-range-btn/, '时间范围切换仍在');
});

test('三个来源都已安装时页签保持 ChatGPT → MiniMax → Orca', async () => {
  const html = await render('external', { external: [externalCodexFixture()] });
  assert.deepEqual(externalTabLabels(html), ['ChatGPT', 'MiniMax', 'Orca'], '顺序不变');
});

test('保存的来源不可用、有可用来源时：展示层回退到第一个可用页签', async () => {
  const html = await render('external', {
    external: [externalMinimaxFixture({ coverage: externalCoverage({ minimax: 'exact' }) })],
    external_sources: { codex: true, minimax: false, orca: false },
  });
  assert.deepEqual(externalTabLabels(html), ['MiniMax']);
  assert.match(
    html,
    /id="usage-external-tab-minimax"[^>]*aria-selected="true"/,
    '第一个可用页签要成为 active 页签'
  );
  assert.match(
    html,
    /id="usage-external-tab-minimax"[^>]*tabindex="0"/,
    'roving tabindex 跟随展示层生效来源'
  );
  assert.match(
    html,
    /id="usage-external-panel"[^>]*aria-labelledby="usage-external-tab-minimax"/,
    '面板要由展示层生效来源命名'
  );
  const panel = html.slice(html.indexOf('id="usage-external-panel"'));
  assert.match(panel, /class="usage-overview-stats"/, '面板渲染的是可用来源的统计');
  assert.match(panel, /class="usage-source-chip"[^>]*>\s*MiniMax\s*</, '统计卡来源牌是 MiniMax');
});

test('各页签都可见来源覆盖 chip，套餐额度与工作台用量独立分开且三方工具正文不再渲染覆盖块', async () => {
  const html = await renderComponent(
    UsageAnalysisPanel,
    {},
    { external: [externalCodexFixture()] }
  );
  const headEnd = html.indexOf('class="page-tabs"');
  const subscriptionAt = html.indexOf('id="usage-page-panel-subscription"');
  const workbenchAt = html.indexOf('id="usage-page-panel-workbench"');
  const externalAt = html.indexOf('id="usage-page-panel-external"');
  assert.ok(
    headEnd > 0 && subscriptionAt > headEnd && workbenchAt > subscriptionAt && externalAt > workbenchAt
  );

  const headHtml = html.slice(0, headEnd);
  const subscriptionHtml = html
    .slice(subscriptionAt, workbenchAt)
    .replace(/<!--[\s\S]*?-->/g, '');
  const workbenchHtml = html.slice(workbenchAt, externalAt);
  const externalHtml = html.slice(externalAt);

  // 默认激活「套餐额度」页签；套餐额度与工作台用量内容互不混放。
  assert.match(
    html,
    /id="usage-page-tab-subscription"[^>]*aria-selected="true"/,
    '默认应激活「套餐额度」页签'
  );
  assert.match(subscriptionHtml, /套餐额度/, '套餐额度面板应渲染套餐额度卡片');
  assert.doesNotMatch(subscriptionHtml, /usagewin-title|工作台用量/, '套餐额度面板不应包含工作台用量');
  assert.match(workbenchHtml, /工作台用量/, '工作台用量面板应渲染工作台用量内容');
  assert.doesNotMatch(workbenchHtml, /class="card usage-card"/, '工作台用量面板不应包含套餐卡');
  assert.match(workbenchHtml, /display:\s*none/i, '初始状态下工作台用量面板应为隐藏');

  // 公共 chip 挂在页头（v-show tabpanel 之外），切换任意页签始终可见。
  assert.match(headHtml, /class="usage-coverage-chip"/, '公共页头必须渲染来源覆盖 chip');
  assert.match(headHtml, /来源覆盖/, 'chip 必须标明「来源覆盖」');
  assert.match(
    headHtml,
    /3 精确 · 1 仅额度/,
    'chip 摘要应只统计可见来源（精确 / 仅额度）'
  );
  assert.doesNotMatch(headHtml, /无数据|未安装/, 'chip 摘要不应计入无数据或未安装来源');
  assert.doesNotMatch(subscriptionHtml, /usage-coverage/, '套餐额度页签正文不应重复渲染来源覆盖');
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
