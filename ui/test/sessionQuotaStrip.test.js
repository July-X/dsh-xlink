import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

globalThis.window = {
  __TAURI__: {
    core: {
      invoke: () => Promise.reject(new Error('not used in unit tests')),
      Channel: class {
        onmessage = null;
      },
    },
  },
  navigator: { userAgent: 'node' },
  localStorage: {
    getItem: () => '[]',
    setItem: () => {},
  },
};
globalThis.document = {
  hidden: false,
  createElement: () => ({}),
  body: { classList: { toggle() {} } },
};
Object.defineProperty(globalThis, 'navigator', {
  configurable: true,
  value: { userAgent: 'node' },
});

const { hideProvider } = await import('../src/subscription/subscription.js');
const {
  buildSessionQuotaItems,
  compactTierLabel,
  formatAccountQuotaInline,
  formatCooldownCompact,
  formatProviderQuotaInline,
  subscriptionProviderForSwitchProvider,
} = await import('../src/subscription/sessionQuotaStrip.js');

const baseAccounts = () => ({
  enabled: false,
  usageGuard: { enabled: false, fiveHourPercent: 80, sevenDayPercent: 80 },
  minimaxCnUsageGuard: { enabled: false, fiveHourPercent: 80, sevenDayPercent: 80 },
  lastResult: null,
  chatgpt: { readError: null, activeId: null, accounts: [] },
  opencode: { readError: null, activeId: null, conflict: null, accounts: [] },
  minimaxCn: { readError: null, activeId: null, conflict: null, accounts: [] },
});

test('套餐类取数字窗口最小值，正确处理无限、缺席与无缓存错误', () => {
  const now = 1_700_000_000_000;
  const items = buildSessionQuotaItems(
    {
      providers: [
        {
          id: 'minimax_cn',
          label: 'MiniMax-CN',
          kind: 'plan',
          configured: true,
          tiers: [
            { name: '5h', remaining_percent: 61, resets_at_ms: now + 3600_000 },
            { name: 'weekly', remaining_percent: 82, resets_at_ms: now + 86400_000 },
          ],
          queried_at_ms: now - 30_000,
        },
        {
          id: 'minimax_en',
          label: 'MiniMax-EN',
          kind: 'plan',
          configured: true,
          tiers: [{ name: 'weekly', unlimited: true, remaining_percent: 0 }],
          queried_at_ms: now - 30_000,
        },
        {
          id: 'openai_codex',
          label: 'OpenAI',
          kind: 'plan',
          configured: true,
          tiers: [],
          fetch_error: '网络超时',
        },
        {
          id: 'zai_coding_cn',
          label: 'GLM-CN',
          kind: 'plan',
          configured: true,
          tiers: [],
        },
      ],
    },
    baseAccounts(),
    now,
  );

  assert.equal(items.length, 4);
  assert.equal(items[0].summaryText, '61%');
  assert.equal(items[0].summaryTone, 'normal');
  assert.equal(items[0].regionTag, 'CN');
  assert.equal(items[1].summaryText, '∞');
  assert.equal(items[1].regionTag, 'EN');
  assert.equal(items[2].summaryText, '!', '查询失败且无缓存时不能显示 0%');
  assert.equal(items[2].summaryTone, 'danger');
  assert.equal(items[2].hasWarning, true);
  assert.equal(items[3].summaryText, '-');
  assert.equal(items[3].summaryTone, 'muted');
});

test('余额类直接透传货币字符串并在不可用时标红，且只为双站 MiniMax 加地区标', () => {
  const items = buildSessionQuotaItems(
    {
      providers: [
        {
          id: 'deepseek',
          label: 'DeepSeek',
          kind: 'balance',
          configured: true,
          is_available: true,
          balances: [{ currency: 'CNY', total: '16.62', granted: '8.00', topped_up: '8.62' }],
        },
        {
          id: 'api2store',
          label: '2api',
          kind: 'balance',
          configured: true,
          is_available: false,
          balances: [{ currency: 'USD', total: '1.25' }],
        },
        {
          id: 'minimax_cn',
          label: 'MiniMax-CN',
          kind: 'plan',
          configured: true,
          tiers: [{ name: '5h', remaining_percent: 90 }],
        },
      ],
    },
    baseAccounts(),
  );

  assert.equal(items[0].summaryText, '¥16.62');
  assert.equal(items[0].summaryTone, 'normal');
  assert.equal(items[1].summaryText, '$1.25');
  assert.equal(items[1].summaryTone, 'danger');
  assert.equal(items[1].hasWarning, true);
  assert.equal(items[2].regionTag, '');
});

test('自动切换账号映射：区分 OpenCode 与 MiniMax-CN 独立阈值并计算预警档位', () => {
  const now = 1_700_000_000_000;
  const accounts = baseAccounts();
  accounts.enabled = true;
  accounts.usageGuard = { enabled: true, fiveHourPercent: 80, sevenDayPercent: 90 };
  accounts.minimaxCnUsageGuard = { enabled: true, fiveHourPercent: 70, sevenDayPercent: 85 };
  accounts.opencode = {
    readError: null,
    activeId: 'oc-1',
    conflict: null,
    accounts: [
      { id: 'oc-1', label: '主号', maskedKey: 'sk-***1111', active: true, paused: false, cooldownUntil: null },
      { id: 'oc-2', label: '备用', maskedKey: 'sk-***2222', active: false, paused: false, cooldownUntil: now + 90 * 60_000 },
    ],
  };
  accounts.minimaxCn = {
    readError: null,
    activeId: 'mm-1',
    conflict: '发现未纳管 Key',
    accounts: [
      { id: 'mm-1', label: '国内主号', maskedKey: 'mm-***aaaa', active: true, paused: false, cooldownUntil: null },
    ],
  };
  accounts.lastResult = { at: now - 1000, provider: 'opencode', reason: 'usage-threshold-switched' };

  const items = buildSessionQuotaItems(
    {
      providers: [
        {
          id: 'opencode_go',
          label: 'opencode',
          kind: 'plan',
          configured: true,
          tiers: [{ name: '5h', remaining_percent: 28 }],
        },
        {
          id: 'minimax_cn',
          label: 'MiniMax-CN',
          kind: 'plan',
          configured: true,
          tiers: [{ name: '5h', remaining_percent: 90 }],
        },
      ],
    },
    accounts,
    now,
  );

  const opencode = items[0];
  assert.equal(opencode.hasAutoSwitch, true);
  assert.equal(opencode.summaryTone, 'warning', '剩余 28% 接近 20% 提前切换线，应提前预警');
  assert.equal(opencode.tiers[0].guardRemainingThreshold, 20);
  assert.equal(opencode.accountContext.availableCount, 1);
  assert.equal(opencode.accountContext.coolingCount, 1);
  assert.equal(opencode.accountContext.accounts[1].cooldownText, '1h 30m');
  assert.equal(opencode.accountContext.lastSwitch.reasonLabel, '用量达到阈值，已提前切换');

  const minimax = items[1];
  assert.equal(minimax.summaryTone, 'danger', '凭据冲突必须升级为 danger');
  assert.equal(minimax.hasWarning, true);
  assert.equal(minimax.tiers[0].guardRemainingThreshold, 30);
});

test('已隐藏 provider 不出现在顶栏条中', () => {
  hideProvider('zai_coding_cn');
  const items = buildSessionQuotaItems(
    {
      providers: [
        { id: 'zai_coding_cn', label: 'GLM-CN', kind: 'plan', configured: true, tiers: [{ name: '5h', remaining_percent: 50 }] },
        { id: 'deepseek', label: 'DeepSeek', kind: 'balance', configured: true, balances: [{ currency: 'CNY', total: '9' }] },
      ],
    },
    baseAccounts(),
  );
  assert.deepEqual(items.map((item) => item.id), ['deepseek']);
});

test('辅助函数：cooldown 格式化与切换 provider 映射', () => {
  assert.equal(formatCooldownCompact(1000 + 30_000, 1000), '1m');
  assert.equal(formatCooldownCompact(1000 + 120 * 60_000, 1000), '2h');
  assert.equal(subscriptionProviderForSwitchProvider('chatgpt'), 'openai_codex');
  assert.equal(subscriptionProviderForSwitchProvider('opencode'), 'opencode_go');
  assert.equal(subscriptionProviderForSwitchProvider('minimax_cn'), 'minimax_cn');
  assert.equal(subscriptionProviderForSwitchProvider('unknown'), null);
});

test('formatProviderQuotaInline 返回生效账号行内已用摘要，错误或无数据时留空', () => {
  const now = 1_700_000_000_000;
  assert.equal(
    formatProviderQuotaInline({
      id: 'minimax_cn',
      kind: 'plan',
      configured: true,
      tiers: [
        { name: '5h', remaining_percent: 61, resets_at_ms: now + 3600_000 },
        { name: 'weekly', unlimited: true },
      ],
    }, now),
    '5h 已用 39% · 周无限',
  );
  assert.equal(
    formatProviderQuotaInline({
      id: 'deepseek',
      kind: 'balance',
      configured: true,
      balances: [{ currency: 'CNY', total: '12.50' }],
    }, now),
    '¥12.50',
  );
  assert.equal(
    formatProviderQuotaInline({
      id: 'opencode_go',
      kind: 'plan',
      configured: true,
      fetch_error: 'timeout',
      tiers: [{ name: '5h', remaining_percent: 50 }],
    }, now),
    '',
  );
});

test('SessionSurfacePanel 工具栏挂载 SessionQuotaStrip 且不引入 DOM tooltip', () => {
  const source = readFileSync(new URL('../src/shell/SessionSurfacePanel.vue', import.meta.url), 'utf8');
  const template = source.split('<template>')[1].split('<style')[0].replace(/<!--[\s\S]*?-->/g, '');
  const toolbar = template.match(/<header\b[^>]*>([\s\S]*?)<\/header>/)[1];
  assert.match(toolbar, /<SessionQuotaStrip\b[^>]*v-if="activeSession"/);
  assert.doesNotMatch(toolbar, /<el-tooltip\b|head-tip-icon|role="tooltip"/);
});

test('formatAccountQuotaInline 格式化多账号逐项已用额度，异常时留空', () => {
  assert.equal(
    formatAccountQuotaInline('minimax_cn', {
      id: 'mm-2',
      tiers: [
        { name: '5h', remaining_percent: 42 },
        { name: 'weekly', remaining_percent: 78 },
      ],
    }),
    '5h 已用 58% · 7d 已用 22%',
  );
  assert.equal(
    formatAccountQuotaInline('opencode_go', {
      id: 'oc-2',
      fetch_error: 'timeout',
      tiers: [{ name: '5h', remaining_percent: 50 }],
    }),
    '',
  );
});

test('多账号顶栏摘要与当前生效账号一致，并输出完整 accountQuotas', () => {
  const now = 1_700_000_000_000;
  const accounts = baseAccounts();
  accounts.enabled = true;
  accounts.minimaxCn = {
    readError: null,
    activeId: 'mm-2',
    conflict: null,
    accounts: [
      { id: 'mm-1', label: 'm1', maskedKey: 'sk-…G5I4', active: false, paused: false, cooldownUntil: null },
      { id: 'mm-2', label: 'm2', maskedKey: 'sk-…HKzY', active: true, paused: false, cooldownUntil: null },
    ],
  };
  const items = buildSessionQuotaItems(
    {
      providers: [
        {
          id: 'minimax_cn',
          label: 'MiniMax-CN',
          kind: 'plan',
          configured: true,
          tiers: [{ name: '5h', remaining_percent: 67 }],
          accounts: [
            { id: 'mm-1', label: 'm1', active: false, tiers: [{ name: '5h', remaining_percent: 67 }] },
            { id: 'mm-2', label: 'm2', active: true, tiers: [{ name: '5h', remaining_percent: 35 }] },
          ],
        },
      ],
    },
    accounts,
    now,
  );
  assert.equal(items[0].summaryText, '35%', '顶栏必须反映当前生效账号 m2 的额度');
  assert.equal(items[0].summaryTone, 'warning');
  assert.equal(items[0].accountQuotas.length, 2);
  assert.equal(items[0].accountQuotas[1].secondary, 'sk-…HKzY');
  assert.equal(items[0].accountQuotas[1].tiers[0].percent, 35);
});

test('SessionQuotaPopover 渲染完整多账号卡片、点击跳转立即隐藏并支持动效降级', () => {
  const pop = readFileSync(new URL('../src/subscription/SessionQuotaPopover.vue', import.meta.url), 'utf8');
  const strip = readFileSync(new URL('../src/subscription/SessionQuotaStrip.vue', import.meta.url), 'utf8');
  assert.match(pop, /quota-pop-shell/);
  assert.match(pop, /quota-pop-frame/);
  assert.match(pop, /\.quota-pop\s*\{[\s\S]*?background:\s*var\(--surface-raised\);/);
  assert.match(pop, /nextTick/);
  assert.doesNotMatch(pop, /mode="out-in"/);
  assert.match(pop, /quota-pop__acct-card/);
  assert.match(pop, /multiAccountQuotas/);
  assert.match(pop, /document\.addEventListener\('mouseleave'/);
  assert.match(pop, /hide_session_quota_popover/);
  assert.match(pop, /prefers-reduced-motion:\s*reduce/);
  assert.match(strip, /theme:\s*resolvedTheme\.value/);
  assert.match(strip, /pendingUsageTab\.value\s*=\s*'subscription'/);
});

test('SubscriptionUsageCard 多账号模式只展示逐账号额度，不混入切换设置控件', () => {
  const card = readFileSync(new URL('../src/subscription/SubscriptionUsageCard.vue', import.meta.url), 'utf8');
  assert.match(card, /plan-accounts-list/);
  assert.match(card, /plan-account-group/);
  assert.match(card, /plan-account-meta/);
  assert.match(card, /plan-account-tiers/);
  assert.match(card, /is-active/);
  assert.match(card, /plan-account-active/);
  assert.match(card, /当前生效/);
  assert.match(card, /备用/);
  assert.match(card, /row\.accounts/);
  assert.doesNotMatch(card, /<el-dropdown|onSwitchAccount|plan-mode-pill|plan-bar-threshold|管理账号/);
});

test('SessionQuotaStrip 点击套餐详情跳转到「套餐额度」页签', () => {
  const strip = readFileSync(new URL('../src/subscription/SessionQuotaStrip.vue', import.meta.url), 'utf8');
  assert.match(
    strip,
    /payload\.type === 'open-usage'[\s\S]{0,120}pendingUsageTab\.value = 'subscription';/
  );
});

test('compactTierLabel 缩写长分组前缀并保留短窗口名', () => {
  assert.equal(compactTierLabel('Gemini 7d'), 'Gem 7d');
  assert.equal(compactTierLabel('Gemini 5h'), 'Gem 5h');
  assert.equal(compactTierLabel('Claude/GPT 7d'), 'C/G 7d');
  assert.equal(compactTierLabel('Claude/GPT 5h'), 'C/G 5h');
  assert.equal(compactTierLabel('5h'), '5h');
  assert.equal(compactTierLabel('7d'), '7d');
  assert.equal(compactTierLabel('1mo'), '1mo');
});

test('buildSessionQuotaItems 为多窗口输出独立 slides 与语义色，单窗口/余额/错误仅输出 1 项', () => {
  const now = 1_700_000_000_000;
  const items = buildSessionQuotaItems(
    {
      providers: [
        {
          id: 'antigravity',
          label: 'Antigravity',
          kind: 'plan',
          configured: true,
          tiers: [
            { name: 'Gemini 7d', remaining_percent: 71 },
            { name: 'Gemini 5h', remaining_percent: 87 },
            { name: 'Claude/GPT 7d', remaining_percent: 13 },
            { name: 'Claude/GPT 5h', remaining_percent: 100 },
          ],
        },
        {
          id: 'minimax_cn',
          label: 'MiniMax-CN',
          kind: 'plan',
          configured: true,
          tiers: [
            { name: '5h', remaining_percent: 90 },
            { name: '7d', remaining_percent: 32 },
          ],
        },
        {
          id: 'openai_codex',
          label: 'Codex',
          kind: 'plan',
          configured: true,
          tiers: [{ name: '7d', remaining_percent: 80 }],
        },
        {
          id: 'deepseek',
          label: 'DeepSeek',
          kind: 'balance',
          configured: true,
          is_available: true,
          balances: [{ currency: 'CNY', total: '33.21' }],
        },
      ],
    },
    baseAccounts(),
    now,
  );

  assert.deepEqual(
    items[0].slides.map((s) => ({ label: s.label, value: s.value, tone: s.tone })),
    [
      { label: 'Gem 7d', value: '71%', tone: 'normal' },
      { label: 'Gem 5h', value: '87%', tone: 'normal' },
      { label: 'C/G 7d', value: '13%', tone: 'danger' },
      { label: 'C/G 5h', value: '100%', tone: 'normal' },
    ],
  );
  assert.equal(items[0].hasWarning, true, '任一窗口 danger 时芯片仍保留预警红点');
  assert.equal(items[1].slides.length, 2);
  assert.equal(items[1].slides[1].tone, 'warning');
  assert.equal(items[2].slides.length, 1);
  assert.equal(items[3].slides.length, 1);
});

test('SessionQuotaStrip 多窗口轮播包含等宽占位、纵向过渡与悬停/动效降级暂停', () => {
  const strip = readFileSync(new URL('../src/subscription/SessionQuotaStrip.vue', import.meta.url), 'utf8');
  assert.match(strip, /session-quota-chip__ticker/);
  assert.match(strip, /session-quota-chip__sizer/);
  assert.match(strip, /<Transition name="quota-slide">/);
  assert.match(strip, /hoveredProviderId\.value !== null \|\| popoverOpen\.value \|\| prefersReducedMotion\.value/);
  assert.match(strip, /reducedMotionMql\?\.removeEventListener\?\.\('change', onReducedMotionChange\)/);
  assert.match(strip, /quota-slide-enter-active/);
});
