// 真实渲染 SessionQuotaPopover（Vite SSR + 真实 SFC），钉住多账号卡片、逐账号
// 错误与动作失败提示：浮窗模板有二十来个分支，源码正则拦不住字段串用或分支写反。
// 快照是组件内部状态（另一扇窗口里靠事件推送），SSR 不跑 onMounted，所以用一个
// 测试专用的 Vite 插件把初始快照换成固定数据。
import assert from 'node:assert/strict';
import test, { after, before } from 'node:test';
import { createServer } from 'vite';
import vue from '@vitejs/plugin-vue';
import { createSSRApp } from 'vue';
import { renderToString } from 'vue/server-renderer';

globalThis.window = { __TAURI__: null, navigator: { userAgent: 'node' } };
globalThis.document = {
  hidden: false,
  createElement: () => ({}),
  body: { classList: { toggle() {} } },
  documentElement: { style: {} },
};
globalThis.localStorage = { getItem: () => null, setItem: () => {} };
globalThis.getComputedStyle = () => ({ getPropertyValue: () => '' });

const SNAPSHOT_ANCHOR = 'const snapshot = shallowRef(null);';
const injectSnapshot = {
  name: 'inject-popover-snapshot',
  transform(code, id) {
    if (!id.includes('SessionQuotaPopover.vue') || !code.includes(SNAPSHOT_ANCHOR)) return null;
    return code.replace(
      SNAPSHOT_ANCHOR,
      'const snapshot = shallowRef(globalThis.__POPOVER_SNAPSHOT__ ?? null);'
    );
  },
};

let server;
let SessionQuotaPopover;

before(async () => {
  server = await createServer({
    configFile: false,
    root: 'ui',
    plugins: [vue(), injectSnapshot],
    server: { middlewareMode: true },
    appType: 'custom',
    logLevel: 'error',
  });
  SessionQuotaPopover = (await server.ssrLoadModule('/src/subscription/SessionQuotaPopover.vue')).default;
});

after(async () => {
  await server?.close();
});

async function render(snapshot) {
  globalThis.__POPOVER_SNAPSHOT__ = snapshot;
  try {
    return await renderToString(createSSRApp(SessionQuotaPopover));
  } finally {
    delete globalThis.__POPOVER_SNAPSHOT__;
  }
}

function tier(percent, guardRemainingThreshold = null) {
  return {
    name: '5h',
    fullName: '5 小时限额',
    unlimited: false,
    missing: false,
    percent,
    usedPercent: 100 - percent,
    level: percent < 40 ? 'danger' : 'normal',
    countdown: '2h',
    countdownTitle: '2 小时后重置',
    resetLabel: '2h 后重置',
    tip: `已用 ${100 - percent}% · 剩余 ${percent}%`,
    guardRemainingThreshold,
  };
}

function account(id, name, extra = {}) {
  return {
    id,
    name,
    secondary: `sk-…${id}`,
    active: false,
    paused: false,
    reauthRequired: false,
    coolingDown: false,
    cooldownText: '',
    ...extra,
  };
}

function multiAccountItem() {
  const accounts = [
    account('mm-1', 'm1', { coolingDown: true, cooldownText: '30m' }),
    account('mm-2', 'm2', { active: true }),
    account('mm-3', 'm3'),
  ];
  return {
    id: 'minimax_cn',
    label: 'MiniMax-CN',
    kind: 'plan',
    logo: '/minimax-logo.svg',
    regionTag: 'CN',
    summaryText: '35%',
    summaryTone: 'warning',
    hasWarning: false,
    hasAutoSwitch: true,
    stateText: null,
    isAvailable: true,
    unavailableMessage: '',
    queriedAt: '2 分钟前',
    queriedCompact: '2min',
    // 多账号模式下顶层额度不该再画一遍：给一个独有的百分比，断言它不出现。
    tiers: [tier(99)],
    balances: [],
    accountContext: {
      poolProvider: 'minimax_cn',
      autoSwitchEnabled: true,
      usageGuard: { enabled: true, fiveHourPercent: 80, sevenDayPercent: 80 },
      conflict: null,
      readError: null,
      totalCount: 3,
      availableCount: 2,
      coolingCount: 1,
      activeAccount: accounts[1],
      accounts,
      lastSwitch: { reasonLabel: '用量达到阈值，已提前切换' },
    },
    accountQuotas: [
      { ...accounts[0], label: 'm1', errorText: null, tiers: [tier(80, 20)] },
      { ...accounts[1], label: 'm2', errorText: null, tiers: [tier(35, 20)] },
      { ...accounts[2], label: 'm3', errorText: '网络超时', tiers: [] },
    ],
  };
}

test('多账号：逐账号额度、冷却、查询失败与动作失败提示各就各位', async () => {
  const html = await render({
    item: multiAccountItem(),
    refreshing: false,
    busy: false,
    error: '切换账号失败：目标账号不存在',
  });
  assert.match(html, /quota-pop__acct-card/, '快照没有注入进组件');
  assert.match(html, /MiniMax-CN/);
  assert.match(html, /2min/);
  assert.match(html, /刷新 MiniMax-CN 额度/);
  assert.match(html, /切换账号失败：目标账号不存在/);
  assert.match(html, /2\/3 可用/);
  assert.match(html, /1 冷却中/);
  assert.match(html, /自动切换已开/);
  assert.match(html, /5h ≥ 80% · 周 ≥ 80% 提前切换/);
  assert.match(html, /最近：用量达到阈值，已提前切换/);
  assert.match(html, /quota-pop__acct-name[^>]*>\s*m1\s*</);
  assert.match(html, /quota-pop__acct-name[^>]*>\s*m2\s*</);
  assert.match(html, /quota-pop__acct-name[^>]*>\s*m3\s*</);
  assert.match(html, /quota-pop__tag is-warning[^>]*>\s*30m\s*</);
  assert.match(html, /解除冷却/);
  assert.match(html, /quota-pop__tag is-ok[^>]*>\s*当前生效\s*</);
  assert.match(html, /切换/);
  assert.match(html, /剩余 80%/);
  assert.match(html, /（已用 20%）/);
  assert.match(html, /剩余 35%/);
  assert.match(html, /（已用 65%）/);
  assert.match(html, /提前切换线：剩余 20%/);
  assert.match(html, /quota-pop__acct-err[^>]*>\s*网络超时\s*</);
  assert.doesNotMatch(html, /剩余 99%/, '多账号模式不该再画顶层额度');
  assert.match(html, /管理账号/);
  assert.match(html, /套餐详情/);
});

test('周额度耗尽（status=2 剩余 0%）时仍渲染周限额行与 0% 进度条', async () => {
  const item = multiAccountItem();
  const accounts = item.accountContext.accounts;
  item.accountQuotas = [
    {
      ...accounts[0],
      label: 'm1',
      errorText: null,
      tiers: [
        tier(100),
        {
          ...tier(0, 20),
          name: 'weekly',
          fullName: '周限额',
          countdown: '6d',
          countdownTitle: '6 天后重置',
          resetLabel: '6d 后重置',
        },
      ],
    },
    { ...accounts[1], label: 'm2', errorText: null, tiers: [tier(40)] },
  ];
  const html = await render({ item, refreshing: false, busy: false, error: '' });
  assert.match(html, /周限额/, '耗尽的周额度不能从账号卡消失');
  assert.match(html, /剩余 0%/);
  assert.match(html, /（已用 100%）/);
  assert.match(html, /6d 后重置/);
});

test('单账号：状态提示与顶层额度渲染，没有账号池区块', async () => {
  const item = multiAccountItem();
  item.id = 'deepseek';
  item.label = 'DeepSeek';
  item.regionTag = '';
  item.accountContext = null;
  item.accountQuotas = [];
  item.stateText = '凭据失效';
  item.tiers = [tier(73)];
  item.queriedCompact = '';
  const html = await render({ item, refreshing: true, busy: false, error: '' });
  assert.match(html, /DeepSeek/);
  assert.match(html, /查询中/);
  assert.match(html, /quota-pop__alert is-warning[^>]*>\s*凭据失效\s*</);
  assert.match(html, /剩余 73%/);
  assert.doesNotMatch(html, /quota-pop__accounts/);
  assert.doesNotMatch(html, /切换账号失败/);
});

test('快照未到：显示加载占位', async () => {
  const html = await render(null);
  assert.match(html, /正在加载额度详情/);
});
