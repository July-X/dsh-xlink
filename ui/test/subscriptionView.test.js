// 套餐用量的纯展示函数：配色档位、余额行、收起态摘要、错误收集与时间
// 标签。查询与缓存决策都在 Rust 侧（subscription.rs），前端保证把状态摆对、
// 失败不被渲染成「0 余额 / 0%」。
import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import * as Vue from 'vue';

const require = createRequire(import.meta.url);
const { parse } = require(require.resolve('@vue/compiler-sfc', { paths: [require.resolve('vue')] }));
const { compile } = require(require.resolve('@vue/compiler-dom', { paths: [require.resolve('vue')] }));
const { renderToString } = require(require.resolve('@vue/server-renderer', { paths: [require.resolve('vue')] }));

// 编译真实组件中的额度行，不复制模板：数据层单测无法发现 v-else 误落到无限额度。
// 2026-10-28：原概览页的套餐卡整体迁到「用量分析」页的
// `ui/src/subscription/SubscriptionUsageCard.vue`，判据改读那份组件。
async function renderUsageCardTiers(tiers) {
  const { descriptor } = parse(readFileSync(new URL('../src/subscription/SubscriptionUsageCard.vue', import.meta.url), 'utf8'));
  const template = descriptor.template;
  function findTier(node) {
    if (node.props?.some((prop) => prop.name === 'class' && prop.value?.content === 'plan-tier-col')) return node;
    for (const child of node.children || []) {
      const found = findTier(child);
      if (found) return found;
    }
  }
  const node = findTier(template.ast);
  assert.ok(node, '用量分析页的套餐卡额度行必须存在');
  const { code } = compile(node.loc.source, {
    mode: 'function', comments: false, prefixIdentifiers: true, isCustomElement: () => true,
  });
  const render = new Function('Vue', code)(Vue);
  // 行模板会读 `row.provider.id`（Antigravity 的分组行加宽），fixture 要给全。
  return renderToString(
    Vue.createSSRApp({ data: () => ({ row: { tiers, provider: { id: 'fixture' } } }), render }),
  );
}

const core = {
  invoke() {
    return Promise.reject(new Error('not used in these tests'));
  },
  Channel: class {
    onmessage = null;
  },
};

globalThis.window = { __TAURI__: { core }, navigator: { userAgent: 'node' } };
globalThis.document = {
  hidden: false,
  createElement: () => ({}),
  body: { classList: { toggle() {} } },
};
Object.defineProperty(globalThis, 'navigator', {
  configurable: true,
  value: { userAgent: 'node' },
});

const {
  percentLevel,
  currencySymbol,
  balanceRow,
  unavailableText,
  providerStateText,
  providerShortState,
  collectErrors,
  errorLivesInPartitionTip,
  tierRow,
  tierFullName,
  planTierRows,
  queriedAtLabel,
  providerView,
  subscription,
  failurePromptPending,
  markFailurePrompted,
  isProviderHidden,
  hideProvider,
} = await import('../src/subscription/subscription.js');
const { countdownLabel, countdownFullLabel, relativeTimeLabel, relativeAgeCompact } = await import('../src/shell/labels.js');

test('用量分析页套餐卡真实模板：缺失窗口只显示「-」，不显示无限额度或进度条', async () => {
  const html = await renderUsageCardTiers(planTierRows({ id: 'openai_codex', tiers: [] }));
  assert.ok(html.includes('>-<'), `缺席窗口应是「-」，实际：${html}`);
  assert.ok(!html.includes('无限周额度'));
  assert.ok(!html.includes('plan-bar'));
  assert.ok(!html.includes('100%'));
});

test('用量分析页套餐卡真实模板：明确 unlimited 的窗口仍显示无限额度', async () => {
  const html = await renderUsageCardTiers([{ name: '7d', unlimited: true, missing: false }]);
  assert.ok(html.includes('无限周额度'));
  assert.ok(!html.includes('>-<'));
});

// 2026-11-10 用户截图指出套餐行太高：已用读数不再常驻第二行，收进 title / tooltip；
// 行内只保留「剩余 X%」。这条同时钉两件事：可见行不出现「已用」，数据仍在提示里。
test('用量分析页套餐卡真实模板：已用收进 tooltip，行内只留剩余', async () => {
  const rows = planTierRows({ id: 'minimax_cn', kind: 'plan', tiers: [{ name: '5h', remaining_percent: 73.2, resets_at_ms: null }] });
  const html = await renderUsageCardTiers(rows);
  assert.ok(!html.includes('>已用'), `行内不该再渲染已用行，实际：${html}`);
  assert.ok(html.includes('73%'), '剩余仍是行内主数字');
  assert.ok(html.includes('已用 27% · 剩余 73%'), '已用仍在 title / tooltip 里');
  // 无限额度与缺席窗口没有百分比，不能渲染出「已用 null%」这类东西。
  const empty = await renderUsageCardTiers(planTierRows({ id: 'openai_codex', kind: 'plan', tiers: [] }));
  assert.ok(!empty.includes('已用'));
});

// 2026-11-10 用户要求右侧时间列改成各厂商控制台常见的「Resets in 4h22m」，
// 不再重复窗口名（左侧 5h / 7d 已经写了）。renderUsageCardTiers 只渲染内容列，
// 这条按源码钉模板接线与文案。
test('用量分析页套餐卡真实模板：重置列写「… 后重置」', () => {
  const source = readFileSync(new URL('../src/subscription/SubscriptionUsageCard.vue', import.meta.url), 'utf8');
  const template = source.slice(source.indexOf('<template>'), source.indexOf('<style'));
  assert.match(template, /\{\{ resetText\(tier\) \}\}/, '时间列必须走 resetText');
  assert.doesNotMatch(template, /<template v-if="tier\.countdown"> · /, '右侧不再重复窗口名');
  assert.match(source, /return `\$\{tier\.countdown\} 后重置`/, '有倒计时时写 后重置');
  assert.match(source, /if \(!tier\.countdown\) return '-';/, '缺席窗口显示 -');
});

test('首次加载在途时先给骨架（initialLoading），请求完成后再收起', async () => {
  const { loadSubscriptionSummary } = await import('../src/subscription/subscription.js');
  const previousInvoke = window.__TAURI__.core.invoke;
  const previousData = subscription.data;
  const previousLoadedAt = subscription.loadedAt;
  const previousErrors = subscription.errors;
  const previousLoading = subscription.initialLoading;
  let finish;
  let started;
  const startedPromise = new Promise((resolve) => {
    started = resolve;
  });
  window.__TAURI__.core.invoke = (command) => {
    if (command !== 'get_subscription_usage') return Promise.reject(new Error('unexpected'));
    return new Promise((resolve) => {
      finish = resolve;
      started();
    });
  };
  subscription.data = null;
  subscription.errors = [];
  subscription.loadedAt = 0;
  subscription.initialLoading = false;
  try {
    const pending = loadSubscriptionSummary();
    await startedPromise;
    assert.equal(subscription.initialLoading, true, '请求在途时卡片必须能画骨架');
    finish({ codex_usage_enabled: false, providers: [] });
    await pending;
    assert.equal(subscription.initialLoading, false, '数据回来（或失败）后必须收起骨架');
    assert.ok(subscription.data, '视图要落地');
  } finally {
    window.__TAURI__.core.invoke = previousInvoke;
    subscription.data = previousData;
    subscription.loadedAt = previousLoadedAt;
    subscription.errors = previousErrors;
    subscription.initialLoading = previousLoading;
  }
});

test('显式开关只保存许可并强制查询额度；等待期间清掉旧账号数字，其他厂商不变', async () => {
  const { setCodexUsageEnabled, refreshSubscriptionProvider } = await import('../src/subscription/subscription.js');
  const previousInvoke = window.__TAURI__.core.invoke;
  const previousData = subscription.data;
  const previousEnabled = subscription.codexUsageEnabled;
  const calls = [];
  let finish;
  let started;
  const fetching = new Promise((resolve) => { started = resolve; });
  const oldOpenai = { id: 'openai_codex', label: 'OpenAI', configured: true, kind: 'plan', tiers: [{ name: '5h', remaining_percent: 99 }], queried_at_ms: 1 };
  const deepseek = { id: 'deepseek', label: 'DeepSeek', configured: true, kind: 'balance', balances: [{ total: '10' }] };
  subscription.data = { codex_usage_enabled: false, providers: [oldOpenai, deepseek] };
  window.__TAURI__.core.invoke = (command, args) => {
    calls.push([command, args]);
    if (command === 'set_codex_usage_enabled') return Promise.resolve(args.enabled);
    if (command === 'get_subscription_usage') {
      started();
      return new Promise((resolve) => { finish = resolve; });
    }
    throw new Error('不应触碰模型登录或 Codex 凭据写入');
  };
  try {
    const saving = setCodexUsageEnabled(true);
    await fetching;
    assert.equal(subscription.codexUsageEnabled, true);
    assert.deepEqual(providerView('openai_codex').tiers, []);
    assert.equal(providerView('openai_codex').queried_at_ms, null);
    assert.equal(providerView('deepseek').balances[0].total, '10');
    finish({ codex_usage_enabled: true, providers: [{ ...oldOpenai, label: 'Codex 额度', tiers: [{ name: '5h', remaining_percent: 93 }] }] });
    await saving;
    assert.equal(providerView('openai_codex').tiers[0].remaining_percent, 93);
    assert.deepEqual(calls, [
      ['set_codex_usage_enabled', { enabled: true }],
      ['get_subscription_usage', { provider: 'openai_codex', force: true }],
    ]);
    // 即使跨窗事件没送达，单分区刷新也必须同步后端的许可状态。
    window.__TAURI__.core.invoke = () => Promise.resolve({ codex_usage_enabled: false, providers: [oldOpenai] });
    await refreshSubscriptionProvider('openai_codex');
    assert.equal(subscription.codexUsageEnabled, false);
  } finally {
    window.__TAURI__.core.invoke = previousInvoke;
    subscription.data = previousData;
    subscription.codexUsageEnabled = previousEnabled;
  }
});

test('跨窗切换发生在旧请求途中时，丢弃旧来源结果并在完成后重新查询', async () => {
  const { refreshSubscription, syncCodexUsageConsent } = await import('../src/subscription/subscription.js');
  const previousInvoke = window.__TAURI__.core.invoke;
  const previousData = subscription.data;
  const previousEnabled = subscription.codexUsageEnabled;
  const pending = [];
  const provider = { id: 'openai_codex', configured: true, kind: 'plan', tiers: [{ name: '5h', remaining_percent: 99 }] };
  subscription.data = { codex_usage_enabled: false, providers: [provider] };
  subscription.codexUsageEnabled = false;
  window.__TAURI__.core.invoke = () => new Promise((resolve) => pending.push(resolve));
  try {
    const oldRequest = refreshSubscription();
    const changed = syncCodexUsageConsent(true);
    assert.deepEqual(providerView('openai_codex').tiers, []);
    pending[0]({ codex_usage_enabled: false, providers: [provider] });
    await oldRequest;
    assert.equal(subscription.codexUsageEnabled, true, '旧请求不得把开关退回关闭');
    assert.deepEqual(providerView('openai_codex').tiers, [], '旧来源的 99% 不得重新出现');
    assert.equal(pending.length, 2, '必须重新查一次新来源');
    pending[1]({ codex_usage_enabled: true, providers: [{ ...provider, tiers: [{ name: '5h', remaining_percent: 72 }] }] });
    await changed;
    assert.equal(providerView('openai_codex').tiers[0].remaining_percent, 72);
  } finally {
    window.__TAURI__.core.invoke = previousInvoke;
    subscription.data = previousData;
    subscription.codexUsageEnabled = previousEnabled;
  }
});

test('percentLevel 按剩余百分比三档配色（≥70 绿 / 40–69.99 橙 / <39.99 红）', () => {
  assert.equal(percentLevel(100), 'ok');
  assert.equal(percentLevel(73.2), 'ok');
  assert.equal(percentLevel(70), 'ok');
  assert.equal(percentLevel(69.9), 'warning');
  assert.equal(percentLevel(40), 'warning');
  assert.equal(percentLevel(39.9), 'danger');
  assert.equal(percentLevel(0), 'danger');
  assert.equal(percentLevel(undefined), 'danger', '非数字按最危险档处理');
});

test('currencySymbol 映射币种，未知币种退回代码', () => {
  assert.equal(currencySymbol('CNY'), '¥');
  assert.equal(currencySymbol('USD'), '$');
  assert.equal(currencySymbol('EUR'), 'EUR ');
  assert.equal(currencySymbol(''), '');
});

test('balanceRow 把总额与赠金 / 充值分开列（DeepSeek 三个字段口径不同）', () => {
  const row = balanceRow({ currency: 'CNY', total: '16.64', granted: '4.64', topped_up: '12.00' });
  assert.equal(row.main, '余额：¥16.64');
  assert.equal(row.detail, '赠金 ¥4.64 · 充值 ¥12.00', '赠金与充值必须分别标出');
  assert.equal(row.tip, '总余额 ¥16.64 ＝ 赠金（未过期）：¥4.64 ＋ 充值：¥12.00');
});

test('balanceRow 金额只透传不运算：缺字段不补零，只有充值时也照常显示', () => {
  const onlyTopped = balanceRow({ currency: 'USD', total: '5.21', granted: null, topped_up: '5.21' });
  assert.equal(onlyTopped.main, '余额：$5.21');
  assert.equal(onlyTopped.detail, '充值 $5.21', '赠金缺失就只列充值，不补 0');
  assert.equal(onlyTopped.tip, '总余额 $5.21 ＝ 充值：$5.21');
  // 两项都缺（接口只给总额）→ 明细行留空，hover 明确说明而不是编一个 0。
  const bare = balanceRow({ currency: 'CNY', total: '88.00' });
  assert.equal(bare.main, '余额：¥88.00');
  assert.equal(bare.detail, '');
  assert.equal(bare.tip, '总余额 ¥88.00（暂无赠金与充值明细）');
  // 零值也照常透传展示（0.00 是接口给的事实，不当作「没有」）。
  assert.equal(balanceRow({ currency: 'CNY', total: '0.00', granted: '0.00', topped_up: '0.00' }).detail, '赠金 ¥0.00 · 充值 ¥0.00');
  assert.equal(balanceRow(null), null);
});

test('余额不可用的提示按 provider 语义区分，不把「密钥停用」读成「余额不足」', () => {
  // DeepSeek 的 balance 接口说的是账户余额不足。
  assert.equal(unavailableText({ id: 'deepseek' }), '余额不足，无法发起调用');
  // 2api.store /v1/usage 的 isAvailable=false 来自 is_active / isValid：
  // 密钥被停用或过期，余额数字可能还在但调用已经不能发起。
  assert.equal(unavailableText({ id: 'api2store' }), '密钥已停用或已过期，无法发起调用');
  assert.equal(unavailableText(null), '余额不足，无法发起调用', '缺省走通用余额文案');
});

test('providerStateText 只承载完整错误文案（横幅用）', () => {
  assert.equal(
    providerStateText({ configured: true, fetch_error: '查询失败（网络不可达或超时）' }),
    '查询失败（网络不可达或超时）'
  );
  assert.equal(
    providerStateText({ configured: true, credential_status: 'expired', error: '凭据无效（HTTP 401）' }),
    '凭据无效（HTTP 401）'
  );
  assert.equal(
    providerStateText({ configured: true, kind: 'plan', tiers: [] }),
    null,
    '「暂无额度数据」是状态词不是错误，不进横幅'
  );
  assert.equal(providerStateText({ configured: true, kind: 'plan', tiers: [{ remaining_percent: 50 }] }), null);
  assert.equal(providerStateText(null), null);
});

test('providerShortState 输出 2–6 字短状态词（摘要 / 分区小字用）', () => {
  assert.equal(providerShortState({ configured: true, fetch_error: '查询失败（…长文案…）' }), '查询失败');
  assert.equal(providerShortState({ configured: true, credential_status: 'expired', error: '…' }), '授权失效');
  assert.equal(providerShortState({ configured: true, error: '业务错误（1004）：…' }), '查询异常');
  assert.equal(providerShortState({ configured: true, kind: 'plan', tiers: [] }), '暂无额度数据');
  assert.equal(providerShortState({ configured: true, kind: 'plan', tiers: [{ remaining_percent: 50 }] }), null);
  assert.equal(providerShortState({ configured: false, kind: null, tiers: [] }), null);
  assert.equal(providerShortState(null), null);
});

test('collectErrors 汇总 provider 级错误，成功时为空', () => {
  assert.deepEqual(collectErrors({ providers: [{ id: 'a', configured: true, kind: 'plan', tiers: [1] }] }), []);
  const errors = collectErrors({
    providers: [
      { id: 'a', label: 'A', configured: true, fetch_error: '网络不可达' },
      { id: 'b', label: 'B', configured: false },
    ],
  });
  assert.deepEqual(errors, ['A：网络不可达']);
});

test('openai 的完整错误不进横幅，改挂分区 tooltip（errorLivesInPartitionTip）', () => {
  const siwc = '查询 GPT 套餐余额需要 Codex 的认证凭据……';
  const view = {
    providers: [
      { id: 'openai_codex', label: 'OpenAI', configured: true, error: siwc },
      { id: 'deepseek', label: 'DeepSeek', configured: true, fetch_error: '网络不可达' },
    ],
  };
  assert.deepEqual(collectErrors(view), ['DeepSeek：网络不可达'], '横幅不再被 OpenAI 的长解释占满');
  assert.equal(errorLivesInPartitionTip('openai_codex'), true);
  assert.equal(errorLivesInPartitionTip('deepseek'), false);
  // tooltip 内容取完整状态文案（providerStateText），短状态仍是「查询异常」。
  assert.equal(providerStateText(view.providers[0]), siwc);
  assert.equal(providerShortState(view.providers[0]), '查询异常');
});

test('providerStateText 覆盖三类失败态：本次失败 / 凭据失效 / 业务错误', () => {
  assert.equal(providerStateText({ fetch_error: '网络不可达' }), '网络不可达');
  assert.equal(providerStateText({ credential_status: 'expired' }), '授权已失效');
  assert.equal(providerStateText({ error: '业务错误（1004）' }), '业务错误（1004）');
  assert.equal(providerStateText({ credential_status: 'valid' }), null);
  assert.equal(providerStateText({}), null);
  assert.equal(providerStateText(null), null);
});

test('查不到数据时提示隐藏：hideProvider 被记住、collectErrors 不再提及、成功自动恢复', async () => {
  const failing = {
    providers: [
      { id: 'deepseek', label: 'DeepSeek', configured: true, fetch_error: '凭据无效（HTTP 401）' },
      { id: 'minimax-cn', label: 'MiniMax-CN', configured: true, kind: 'plan', tiers: [{ remaining_percent: 50 }] },
    ],
  };
  // 配了 key 但失败 → 需要提示；提示过 / 已隐藏 / 未配置 → 不再提示。
  assert.equal(failurePromptPending(failing.providers[0]), true);
  assert.equal(failurePromptPending(failing.providers[1]), false);
  assert.equal(failurePromptPending({ id: 'x', configured: false, fetch_error: 'x' }), false);
  markFailurePrompted('deepseek');
  assert.equal(failurePromptPending(failing.providers[0]), false, '本会话内不重复打扰');

  hideProvider('deepseek');
  assert.equal(isProviderHidden('deepseek'), true);
  assert.deepEqual(
    collectErrors(failing),
    [],
    '隐藏后错误横幅不再提及（分区本身也不再渲染）'
  );

  // 查询成功（换 key 后拿到数据）→ 自动恢复显示，横幅口径同时恢复。
  const previousInvoke = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = () =>
    Promise.resolve({
      providers: [
        {
          id: 'deepseek',
          label: 'DeepSeek',
          configured: true,
          kind: 'balance',
          balances: [{ currency: 'CNY', total: '9.90' }],
          queried_at_ms: 1,
        },
      ],
    });
  try {
    const { refreshSubscription } = await import('../src/subscription/subscription.js');
    await refreshSubscription();
    assert.equal(isProviderHidden('deepseek'), false, '查询成功后自动恢复显示');
    assert.deepEqual(subscription.errors, []);
    assert.equal(providerView('deepseek').balances[0].total, '9.90');
  } finally {
    window.__TAURI__.core.invoke = previousInvoke;
  }
});

test('tierRow 对无限周额度输出 ♾️ 标记，不产进度数据', () => {
  const row = tierRow({ name: 'weekly', unlimited: true, remaining_percent: 100 }, Date.now());
  assert.equal(row.name, '7d');
  assert.equal(row.unlimited, true);
  assert.equal(row.percent, null);
  assert.equal(row.usedPercent, null, '无限额度没有已用读数');
  assert.equal(row.tip, '无限周额度');
});

test('tierRow 产出档位 / 倒计时 / 双向口径 tooltip', () => {
  const now = 1_761_308_400_000;
  const row = tierRow({ name: '5h', remaining_percent: 73.2, resets_at_ms: now + 3 * 3600_000 + 47 * 60_000 }, now);
  assert.equal(row.name, '5h');
  assert.equal(row.percent, 73);
  assert.equal(row.level, 'ok');
  assert.equal(row.countdown, '3h47m');
  assert.equal(row.countdownTitle, '3 小时 47 分后重置');
  assert.equal(row.usedPercent, 27, '已用读数与剩余互补，供和厂商自己的界面比对');
  assert.equal(row.tip, '已用 27% · 剩余 73%');
  const expired = tierRow({ name: 'weekly', remaining_percent: 5, resets_at_ms: now - 1000 }, now);
  assert.equal(expired.countdown, '已重置');
  assert.equal(expired.level, 'danger');
});

test('queriedAtLabel 只对成功查询过的时间出文案', () => {
  assert.equal(queriedAtLabel(null), null);
  assert.equal(queriedAtLabel({ queried_at_ms: 0 }), null);
  assert.equal(queriedAtLabel({ queried_at_ms: Date.now() - 30_000 }), '刚刚');
  assert.equal(queriedAtLabel({ queried_at_ms: Date.now() - 5 * 60_000 }), '5 分钟前');
});

test('countdownLabel / relativeTimeLabel 的时间口径', () => {
  assert.equal(countdownLabel(0), '已重置');
  assert.equal(countdownLabel(-5), '已重置');
  assert.equal(countdownLabel(59 * 60_000), '59m');
  assert.equal(countdownLabel(3 * 3600_000 + 47 * 60_000), '3h47m');
  assert.equal(countdownLabel(4 * 86_400_000 + 11 * 3600_000), '4d11h');
  assert.equal(countdownFullLabel(4 * 86_400_000 + 11 * 3600_000), '4 天 11 小时后重置');
  assert.equal(countdownFullLabel(45 * 60_000), '45 分钟后重置');
  assert.equal(relativeTimeLabel(0), '');
  const now = Date.now();
  assert.equal(relativeAgeCompact(now - 30_000), '<1min');
  assert.equal(relativeAgeCompact(now - 12 * 60_000), '12min');
  assert.equal(relativeAgeCompact(now - 3 * 3600_000), '3h');
  assert.equal(relativeAgeCompact(now - 2 * 86_400_000), '2d');
});

test('providerView 从共享状态取视图，失败路径不清空 data（keep-last-good）', async () => {
  const { refreshSubscription } = await import('../src/subscription/subscription.js');
  const previousInvoke = window.__TAURI__.core.invoke;
  // bridge.invoke 每次调用都读 core.invoke 属性，替换即生效。
  window.__TAURI__.core.invoke = () => Promise.reject(new Error('网络断了'));
  subscription.data = {
    providers: [{ id: 'deepseek', configured: true, kind: 'balance', balances: [{ currency: 'CNY', total: '1.00' }] }],
  };
  subscription.errors = [];
  assert.equal(providerView('deepseek').balances[0].total, '1.00');
  // 模拟一次失败的强制刷新：data 保持不变，errors 落文案。
  await refreshSubscription();
  assert.deepEqual(subscription.errors, ['查询套餐用量失败：网络断了。已保留上次结果，可点击刷新重试']);
  assert.equal(providerView('deepseek').balances[0].total, '1.00', '失败绝不能清空旧数据');
  window.__TAURI__.core.invoke = previousInvoke;
});

// OpenAI 的 5h 窗口可能整个不返回（跨应用共享额度）。缺席的窗口必须**占位**
// 并显示「-」，既不能少一行让人误读成「这个套餐只有周窗口」，也不能
// 补成 100%（那是把「没测到」说成「还很空」）。
test('OpenAI 缺席的窗口占位为「-」，绝不补成 100%', () => {
  const onlyWeekly = {
    id: 'openai_codex',
    kind: 'plan',
    tiers: [{ name: '7d', remaining_percent: 40, resets_at_ms: null }],
  };
  const rows = planTierRows(onlyWeekly);
  assert.deepEqual(
    rows.map((row) => row.name),
    ['5h', '7d'],
    '窗口顺序固定 5h → 7d，缺席的 5h 仍占第一行'
  );
  const missing = rows.find((row) => row.name === '5h');
  assert.equal(missing.missing, true);
  assert.equal(missing.percent, null, '缺席窗口不得有百分比');
  assert.equal(missing.countdown, null);
});

test('OpenAI 两个窗口都在时不补占位', () => {
  const rows = planTierRows({
    id: 'openai_codex',
    kind: 'plan',
    tiers: [
      { name: '5h', remaining_percent: 75, resets_at_ms: null },
      { name: '7d', remaining_percent: 40, resets_at_ms: null },
    ],
  });
  assert.equal(rows.length, 2);
  assert.ok(rows.every((row) => row.missing === undefined));
});

test('非 OpenAI 的 provider 不补占位（无周限额套餐的 7d 缺席不是「暂无数据」）', () => {
  const rows = planTierRows({
    id: 'minimax_cn',
    kind: 'plan',
    tiers: [{ name: '5h', remaining_percent: 50, resets_at_ms: null }],
  });
  assert.deepEqual(
    rows.map((row) => row.name),
    ['5h']
  );
});

// opencode（厂商）Go 套餐的三个窗口（滚动 5 小时 / 周 / 月）由 Rust 侧直接给出短名，
// 前端只原样透出并把全名交给共享表。`1mo` 不在 `tierRow` 的旧映射里，漏了
// 全名映射的后果只是独立窗口显示成「1mo」——不报任何错，所以钉住。
test('opencode 的三窗口短名原样透出，独立窗口的全名来自共享表', () => {
  assert.equal(tierRow({ name: '5h', remaining_percent: 99 }).name, '5h');
  assert.equal(tierRow({ name: '1mo', remaining_percent: 42 }).percent, 42);
  assert.equal(tierFullName('5h'), '5 小时限额');
  assert.equal(tierFullName('7d'), '周限额');
  assert.equal(tierFullName('1mo'), '月限额');
  assert.equal(tierFullName('__未登记__'), '__未登记__', '未登记的短名原样透出，不编一个名字');
  // 三窗口缺席时不补占位：opencode 的窗口是固定语义的三档，缺席就是服务端没给。
  const rows = planTierRows({
    id: 'opencode_go',
    kind: 'plan',
    tiers: [{ name: '5h', remaining_percent: 50, resets_at_ms: null }],
  });
  assert.deepEqual(
    rows.map((row) => row.name),
    ['5h']
  );
});

// opencode 的公开容量端点只给**整数**百分比，而且可能比它自家界面晚一拍：
// 2026-10-13 真机实测，同一分钟它家界面 weekly 已经是 `1% used`，端点给的却是
// `0`；23 分钟后同一把 Key 再打，端点也变成 `1`（四种请求头形状返回逐字节相同，
// 差别只在时间）。这个差值会原样出现在卡上，所以 tooltip 必须当场解释，
// 免得下一个人去改解析。
test('opencode 的整数百分比差值挂在 tooltip 上，别的厂商不带这句话', () => {
  const rows = planTierRows({ id: 'opencode_go', kind: 'plan', tiers: [{ name: '7d', remaining_percent: 100, resets_at_ms: null }] });
  assert.equal(rows[0].usedPercent, 0);
  assert.match(rows[0].tip, /^已用 0% · 剩余 100%。服务商仅提供整数百分比/);
  const others = planTierRows({ id: 'minimax_cn', kind: 'plan', tiers: [{ name: '5h', remaining_percent: 100, resets_at_ms: null }] });
  assert.equal(others[0].tip, '已用 0% · 剩余 100%', '只有 opencode 那条精度差要解释');
});

// --- 厂商标志 ---------------------------------------------------------------

test('每个登记了标志的 provider 都有真文件，圆形底色也真的定义了', async () => {
  const { PROVIDER_LOGOS, providerLogo } = await import('../src/subscription/subscription.js');
  const { existsSync } = await import('node:fs');
  const { fileURLToPath } = await import('node:url');
  const publicDir = fileURLToPath(new URL('../public/', import.meta.url));
  const card = readFileSync(new URL('../src/subscription/SubscriptionUsageCard.vue', import.meta.url), 'utf8');

  const ids = Object.keys(PROVIDER_LOGOS);
  assert.ok(ids.length >= 4, `至少要有四个厂商（DeepSeek / MiniMax / OpenAI / 智谱），实际 ${ids.length}`);

  for (const id of ids) {
    const path = PROVIDER_LOGOS[id];
    assert.ok(path.startsWith('/'), `${id} 的标志必须是根相对路径，实际 ${path}`);
    assert.ok(
      existsSync(publicDir + path.slice(1)),
      `${id} 的标志 ${path} 不在 ui/public 里——取不到时页面上是一块白砖，且没有任何报错`
    );
    // 路径查表与色相是两个清单，只补一处就是「有图没底色」或「有底色没图」。
    // 同一个 id 可能出现在好几条规则里（openai_codex 既有暗色换图、又有色相），
    // 同一家的两个 id 还可能共用一条逗号分隔的规则（minimax_cn / minimax_en），
    // 所以判据是「**至少有一条** `.plan-provider-logo--<id>` 规则体里定义了
    // `--logo-rgb`」，而不是「id 后面紧跟 `{`」。
    const hasHue = [...card.matchAll(new RegExp(`\\.plan-provider-logo--${id}\\b`, 'g'))].some((m) => {
      const open = card.indexOf('{', m.index);
      if (open < 0) return false;
      const close = card.indexOf('}', open);
      return card.slice(open, close).includes('--logo-rgb:');
    });
    assert.ok(hasHue, `${id} 登记了标志却没有对应的圆形底色相（SubscriptionUsageCard.vue 缺 .plan-provider-logo--${id} 的 --logo-rgb）`);
    assert.equal(providerLogo(id), path);
  }
  assert.equal(providerLogo('__没登记的__'), null, '未登记的 provider 必须返回 null 而不是抛错');
});

test('标志本体用 currentColor 的 provider 在暗色主题有第二份，否则会渲染成黑色', async () => {
  const { PROVIDER_LOGOS } = await import('../src/subscription/subscription.js');
  const { existsSync } = await import('node:fs');
  const { fileURLToPath } = await import('node:url');
  const publicDir = fileURLToPath(new URL('../public/', import.meta.url));
  const card = readFileSync(new URL('../src/subscription/SubscriptionUsageCard.vue', import.meta.url), 'utf8');

  // 这两家的原文件都是 `fill="currentColor"`（品牌本身就是黑白），经 <img src>
  // 引用时没有宿主元素可继承，会解析成黑色：暗色主题的深色 chip 底上直接看不见。
  const needsDark = { openai_codex: 'openai-logo-dark.svg', opencode_go: 'opencode-logo-dark.svg' };
  for (const [id, darkFile] of Object.entries(needsDark)) {
    // 只看 `<svg` 之后的本体：来源注释里本来就要写明「原文件用的是 currentColor」，
    // 拿整份文件去搜会把自己的说明当成命中（判据纪律：注释里的话不算命中）。
    const source = readFileSync(publicDir + PROVIDER_LOGOS[id].slice(1), 'utf8');
    const svg = source.slice(source.indexOf('<svg'));
    assert.ok(svg.length > 0, `${id} 标志文件里应该有 <svg> 根元素`);
    assert.ok(!svg.includes('currentColor'), `${id} 标志的图形本体不该还留着 currentColor`);
    assert.ok(
      new RegExp(`html\\.dark [^{]*\\.plan-provider-logo--${id}[^{]*\\{[^}]*content:\\s*url\\("/${darkFile}"\\)`).test(card),
      `SubscriptionUsageCard.vue 必须有 ${id} 在 html.dark 下的换图规则`
    );
    assert.ok(existsSync(publicDir + darkFile), `${id} 的暗色版本必须真的存在`);
  }
});

test('OpenDesign 套餐卡与独立窗口展示档位名和钱包余额', () => {
  const card = readFileSync(new URL('../src/subscription/SubscriptionUsageCard.vue', import.meta.url), 'utf8');
  const win = readFileSync(new URL('../src/subscription/SubscriptionWindow.vue', import.meta.url), 'utf8');
  assert.match(card, /row\.provider\.plan_name/, '套餐卡应展示 OpenDesign 档位名');
  assert.match(win, /row\.provider\.plan_name/, '独立窗口应展示 OpenDesign 档位名');
  assert.match(card, /\(provider\.balances \|\| \[\]\)\.map/, 'plan provider 的钱包余额也进入套餐卡');
  assert.match(win, /\(provider\.balances \|\| \[\]\)\.map/, 'plan provider 的钱包余额也进入独立窗口');
  assert.match(card, /plan-balance-block/);
  assert.match(win, /sub-balance-list/);
});

async function renderQuotaCard(row) {
  const { descriptor } = parse(readFileSync(new URL('../src/subscription/SubscriptionUsageCard.vue', import.meta.url), 'utf8'));
  function findQuota(node) {
    const className = node.props?.find((prop) => prop.name === 'class')?.value?.content || '';
    if (typeof className === 'string' && className.includes('plan-provider--plan')) return node;
    for (const child of node.children || []) {
      const found = findQuota(child);
      if (found) return found;
    }
  }
  const node = findQuota(descriptor.template.ast);
  assert.ok(node, '用量分析页的套餐额度卡必须存在');
  const { code } = compile(node.loc.source, {
    mode: 'function', comments: false, prefixIdentifiers: true, isCustomElement: () => true,
  });
  const render = new Function('Vue', code)(Vue);
  const app = Vue.createSSRApp({
    data: () => ({
      quotaRows: [row],
      providerLogo: () => null,
      agePillTitle: () => '',
      isProviderRefreshing: () => false,
      onRefreshProvider() {},
      resetText: () => '',
    }),
    render,
  });
  app.component('PartitionErrorTip', { render: () => null });
  return renderToString(app);
}

test('OpenDesign 双账号套餐卡仍显示钱包余额', async () => {
  const tier = { name: '5h', percent: 80, level: 'ok', tip: '', countdown: '', countdownTitle: '', missing: false, unlimited: false };
  const html = await renderQuotaCard({
    provider: { id: 'opendesign', label: 'OpenDesign', plan_name: 'Pro', is_available: true },
    tiers: [],
    accounts: [
      { id: 'od-1', label: '主号', active: true, tiers: [tier], shortState: '', errorText: '' },
      { id: 'od-2', label: '备号', active: false, tiers: [tier], shortState: '', errorText: '' },
    ],
    balances: [{ label: '余额', total: '$12.34', parts: ['赠金 $1.00'], tip: '钱包余额' }],
    queriedCompact: '刚刚',
  });
  assert.ok(html.includes('2 个账号'), html);
  assert.ok(html.includes('余额'), `双账号卡片应仍渲染钱包余额，实际：${html}`);
  assert.ok(html.includes('$12.34'), html);
});
