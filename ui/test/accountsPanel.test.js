import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { registerHooks } from 'node:module';
import * as Vue from 'vue';

const require = createRequire(import.meta.url);
const { parse, compileScript } = require(require.resolve('@vue/compiler-sfc', { paths: [require.resolve('vue')] }));
const { compile } = require(require.resolve('@vue/compiler-dom', { paths: [require.resolve('vue')] }));
const { renderToString } = require(require.resolve('@vue/server-renderer', { paths: [require.resolve('vue')] }));

const emptyDashboard = () => ({
  enabled: false,
  usageGuard: { enabled: false, fiveHourPercent: 80, sevenDayPercent: 80 },
  minimaxCnUsageGuard: { enabled: false, fiveHourPercent: 80, sevenDayPercent: 80 },
  instances: [],
  lastResult: null,
  chatgpt: { activeId: null, accounts: [] },
  opencode: { activeId: null, conflict: null, unmanagedKeyPresent: false, accounts: [] },
  minimaxCn: { activeId: null, conflict: null, unmanagedKeyPresent: false, accounts: [] },
  opendesign: { activeId: null, conflict: null, unmanagedKeyPresent: false, accounts: [] },
  opendesignUsageGuard: { enabled: false, fiveHourPercent: 80, sevenDayPercent: 80 },
});

let invoke = async (command) => {
  if (command === 'openai_account_status') return { phase: 'signed-out', email: null, lastError: null, accountCount: 0 };
  return emptyDashboard();
};
let listen = async () => () => {};
globalThis.window = {
  __TAURI__: {
    core: { invoke: (...args) => invoke(...args) },
    event: { listen: (...args) => listen(...args) },
  },
};
globalThis.document = { createElement: () => ({}), body: { classList: { toggle() {} } } };

const {
  accountsStore,
  followAccounts,
  addChatgptAccount,
  loadAccounts,
  setAutoSwitchEnabled,
  addOpencodeAccount,
  switchOpencodeAccount,
  addKeyAccount,
  switchKeyAccount,
  removeKeyAccount,
  importCurrentKey,
  clearKeyConflict,
  setAccountAlias,
  setUsageGuard,
  setRelay,
  setRelayOrder,
  normalizeRelay,
  defaultRelay,
  moveRelayProvider,
  swapRelayProviders,
  relayCardWidthFor,
  relayDefaultEffort,
  logoutAllChatgpt,
  switchChatgptAccount,
  removeChatgptAccount,
  openAccountsTab,
  pendingUsageTab,
  startOpendesignLogin,
  pollOpendesignLogin,
  cancelOpendesignLogin,
} = await import('../src/accounts/accounts.js');

test('openAccountsTab 切到用量页并标记 accounts 目标页签', () => {
  const store = { activePanel: 'plugins' };
  openAccountsTab(store);
  assert.equal(store.activePanel, 'usage');
  assert.equal(pendingUsageTab.value, 'accounts');
  pendingUsageTab.value = null;
});

test('accountsStore 加载 dashboard、切换自动开关及 OpenCode / MiniMax-CN 操作', async () => {
  const calls = [];
  const guards = {
    opencode: { enabled: false, fiveHourPercent: 80, sevenDayPercent: 80 },
    minimax: { enabled: false, fiveHourPercent: 80, sevenDayPercent: 80 },
  };
  invoke = async (command, args) => {
    calls.push([command, args]);
    if (command === 'openai_account_status') {
      return { phase: 'authorized', email: 'a***@example.com', lastError: null, accountCount: 1 };
    }
    if (command === 'account_switch_set_usage_guard') {
      guards[args.provider === 'minimax_cn' ? 'minimax' : 'opencode'] = {
        enabled: args.enabled,
        fiveHourPercent: args.fiveHourPercent,
        sevenDayPercent: args.sevenDayPercent,
      };
    }
    return {
      enabled: command === 'account_switch_set_enabled' ? args.enabled : false,
      usageGuard: guards.opencode,
      minimaxCnUsageGuard: guards.minimax,
      instances: [{ instance: 'dsh/default', kernelRequestFinish: true, pluginHandshake: true }],
      lastResult: null,
      chatgpt: {
        activeId: 'u1',
        accounts: [{ id: 'u1', email: 'a***@example.com', active: true, paused: false, cooldownUntil: null, reauthRequired: false }],
      },
      opencode: {
        activeId: command === 'key_account_switch' && args.provider === 'opencode' ? args.id : 'oc-1',
        conflict: null,
        unmanagedKeyPresent: false,
        accounts: [{ id: 'oc-1', label: '主号', maskedKey: 'sk-…1111', active: true, paused: false, cooldownUntil: null }],
      },
      minimaxCn: {
        activeId: 'mmcn-1',
        conflict: command === 'account_switch_clear_conflict' && args.provider === 'minimax_cn'
          ? null
          : '旧冲突',
        unmanagedKeyPresent: true,
        accounts: [{ id: 'mmcn-1', label: '国内主号', maskedKey: 'sk-…9999', active: true, paused: false, cooldownUntil: null }],
      },
    };
  };

  await loadAccounts();
  assert.equal(accountsStore.chatgpt.accounts.length, 1);
  assert.equal(accountsStore.opencode.accounts.length, 1);
  assert.equal(accountsStore.minimaxCn.accounts.length, 1);
  assert.equal(accountsStore.minimaxCn.activeId, 'mmcn-1');
  assert.equal(accountsStore.minimaxCn.unmanagedKeyPresent, true);
  assert.equal(accountsStore.minimaxCn.conflict, '旧冲突');
  assert.equal(accountsStore.minimaxCn.readError, null);
  assert.deepEqual(accountsStore.history, []);

  const fallbackInvoke = invoke;
  invoke = async (command) => {
    if (command === 'openai_account_status') {
      return { phase: 'signed-out', email: null, lastError: null, accountCount: 0 };
    }
    return {
      ...emptyDashboard(),
      lastResult: { at: 100, provider: 'minimax_cn', from: 'mmcn-1', to: 'mmcn-2', reason: 'usage-threshold-switched' },
    };
  };
  await loadAccounts();
  assert.equal(accountsStore.history.length, 1);
  assert.equal(accountsStore.history[0].reason, 'usage-threshold-switched');
  invoke = async (command) => {
    if (command === 'openai_account_status') {
      return { phase: 'signed-out', email: null, lastError: null, accountCount: 0 };
    }
    return {
      ...emptyDashboard(),
      history: [{ at: 200, provider: 'opencode', from: 'oc-1', to: 'oc-2', reason: 'manual-switched' }],
    };
  };
  await loadAccounts();
  assert.equal(accountsStore.history.length, 1);
  assert.equal(accountsStore.history[0].provider, 'opencode');
  invoke = fallbackInvoke;
  await loadAccounts();

  await setAutoSwitchEnabled(true);
  assert.equal(accountsStore.enabled, true);

  await addOpencodeAccount('备用', 'sk-secret-2222');
  await switchOpencodeAccount('oc-1');
  await addKeyAccount('minimax_cn', '国内备用', 'sk-mm-2222');
  await switchKeyAccount('minimax_cn', 'mmcn-1');
  await removeKeyAccount('minimax_cn', 'mmcn-2');
  await importCurrentKey('minimax_cn');
  await setAccountAlias('minimax_cn', 'mmcn-1', '国内备用号');
  await clearKeyConflict('minimax_cn');
  assert.equal(accountsStore.minimaxCn.conflict, null);
  await logoutAllChatgpt(3);
  await setUsageGuard('opencode', true, 75, 85);
  assert.deepEqual(accountsStore.usageGuard, { enabled: true, fiveHourPercent: 75, sevenDayPercent: 85 });
  await setUsageGuard('minimax_cn', true, 70, 90);
  assert.deepEqual(accountsStore.usageGuard, { enabled: true, fiveHourPercent: 75, sevenDayPercent: 85 });
  assert.deepEqual(accountsStore.minimaxCnUsageGuard, { enabled: true, fiveHourPercent: 70, sevenDayPercent: 90 });
  await setAccountAlias('chatgpt', 'u1', '工作号');
  assert.ok(calls.some(([cmd]) => cmd === 'account_switch_set_enabled'));
  assert.ok(calls.some(([cmd, args]) =>
    cmd === 'key_account_add' && args?.provider === 'opencode' && args.label === '备用'));
  assert.ok(calls.some(([cmd, args]) =>
    cmd === 'key_account_add' && args?.provider === 'minimax_cn' && args.label === '国内备用' && args.apiKey === 'sk-mm-2222'));
  assert.ok(calls.some(([cmd, args]) =>
    cmd === 'key_account_switch' && args?.provider === 'minimax_cn' && args.id === 'mmcn-1'));
  assert.ok(calls.some(([cmd, args]) =>
    cmd === 'key_account_remove' && args?.provider === 'minimax_cn' && args.id === 'mmcn-2'));
  assert.ok(calls.some(([cmd, args]) =>
    cmd === 'key_account_import_current' && args?.provider === 'minimax_cn'));
  assert.ok(calls.some(([cmd, args]) =>
    cmd === 'account_switch_set_alias' && args?.provider === 'minimax_cn' && args.id === 'mmcn-1' && args.alias === '国内备用号'));
  assert.ok(calls.some(([cmd, args]) =>
    cmd === 'account_switch_clear_conflict' && args?.provider === 'minimax_cn'));
  assert.ok(calls.some(([cmd, args]) =>
    cmd === 'openai_logout' && args?.expectedAccountCount === 3));
  assert.ok(calls.some(([cmd, args]) =>
    cmd === 'account_switch_set_usage_guard'
      && args?.provider === 'opencode' && args.enabled === true && args.fiveHourPercent === 75 && args.sevenDayPercent === 85));
  assert.ok(calls.some(([cmd, args]) =>
    cmd === 'account_switch_set_usage_guard'
      && args?.provider === 'minimax_cn' && args.enabled === true && args.fiveHourPercent === 70 && args.sevenDayPercent === 90));
  assert.ok(calls.some(([cmd, args]) =>
    cmd === 'account_switch_set_alias'
      && args?.provider === 'chatgpt' && args.id === 'u1' && args.alias === '工作号'));
  assert.match(readFileSync('ui/src/accounts/AccountsPanel.vue', 'utf8'),
    /const count = accountsStore\.chatgpt\.accounts\.length[\s\S]*logoutAllChatgpt\(count\)/);
});

test('accountsStore 归一 relay 配置，setRelay 提交完整 enabled/order/targets', async () => {
  const calls = [];
  const targets = {
    chatgpt: { route: 'xlink-openai-chatgpt', model: 'gpt-5', reasoningEffort: 'high' },
    opencode: { route: 'opencode-go', model: 'kimi-k2' },
    minimaxCn: { route: 'minimax-cn', model: 'minimax-m2' },
  };
  invoke = async (command, args) => {
    calls.push([command, args]);
    if (command === 'openai_account_status') {
      return { phase: 'signed-out', email: null, lastError: null, accountCount: 0 };
    }
    if (command === 'account_switch_set_relay') {
      return {
        ...emptyDashboard(),
        relay: {
          enabled: args.enabled,
          order: args.order,
          targets: args.targets,
          providers: {
            chatgpt: { catalogOk: true, catalogReason: '' },
            opencode: { catalogOk: false, catalogReason: '模型不在目录' },
            minimaxCn: { catalogOk: true, catalogReason: '' },
          },
          catalogs: {
            'opencode-go': [{ id: 'm1', name: 'Model 1', efforts: [{ id: 'low', name: '低' }], defaultEffort: 'low' }],
          },
        },
      };
    }
    return {
      ...emptyDashboard(),
      relay: {
        enabled: true,
        order: ['minimaxCn', 'opencode'],
        targets,
        providers: {
          chatgpt: { catalogOk: true, catalogReason: '' },
          opencode: { catalogOk: false, catalogReason: '模型不在目录' },
          minimaxCn: { catalogOk: true },
        },
        catalogs: {
          'minimax-cn': [],
          'opencode-go': [{
            id: 'kimi-k2',
            name: 'Kimi K2',
            efforts: [{ id: 'low', name: '低' }, { id: 'high', name: '高' }],
            defaultEffort: 'high',
          }],
        },
      },
    };
  };

  await loadAccounts();
  assert.equal(accountsStore.relay.enabled, true);
  assert.deepEqual(accountsStore.relay.order, ['minimaxCn', 'opencode', 'chatgpt', 'opendesign']);
  assert.deepEqual(accountsStore.relay.targets, targets);
  assert.equal(accountsStore.relay.providers.opencode.catalogOk, false);
  assert.equal(accountsStore.relay.providers.opencode.catalogReason, '模型不在目录');
  assert.equal(accountsStore.relay.providers.minimaxCn.catalogOk, true);
  assert.deepEqual(accountsStore.relay.catalogs['opencode-go'][0].efforts, [
    { id: 'low', name: '低' }, { id: 'high', name: '高' },
  ]);
  assert.equal(accountsStore.relay.catalogs['opencode-go'][0].defaultEffort, 'high');
  assert.deepEqual(accountsStore.relay.catalogs['minimax-cn'], []);

  const order = ['opencode', 'minimaxCn', 'chatgpt'];
  const savedTargets = {
    opencode: { route: 'opencode-go', model: 'kimi-k2', reasoningEffort: 'high' },
    minimaxCn: { route: 'minimax-cn', model: 'minimax-m2' },
  };
  await setRelay(true, order, savedTargets);
  const relayCall = calls.find(([command]) => command === 'account_switch_set_relay');
  assert.deepEqual(relayCall[1], { enabled: true, order, targets: savedTargets });
  assert.deepEqual(accountsStore.relay.targets, savedTargets);

  invoke = async (command) => {
    if (command === 'openai_account_status') {
      return { phase: 'signed-out', email: null, lastError: null, accountCount: 0 };
    }
    return emptyDashboard();
  };
  await loadAccounts();
  assert.deepEqual(accountsStore.relay, defaultRelay());
  assert.equal(accountsStore.relay.enabled, false);
  assert.deepEqual(accountsStore.relay.order, ['chatgpt', 'opencode', 'minimaxCn', 'opendesign']);
  assert.deepEqual(accountsStore.relay.targets, {});
  assert.equal(accountsStore.relay.providers.chatgpt.catalogOk, true);
  assert.deepEqual(accountsStore.relay.catalogs, {});

  const normalized = normalizeRelay({
    enabled: true,
    order: ['bad', 'opencode', 'opencode'],
    targets: { chatgpt: { model: 'x' }, opencode: { route: '', model: '  ' } },
    providers: { chatgpt: { catalogOk: false, catalogReason: '失效' } },
  });
  assert.deepEqual(normalized.order, ['opencode', 'chatgpt', 'minimaxCn', 'opendesign']);
  assert.deepEqual(normalized.targets, { chatgpt: { route: 'xlink-openai-chatgpt', model: 'x' } });
  assert.deepEqual(normalized.providers.chatgpt, { catalogOk: false, catalogReason: '失效' });
  assert.deepEqual(normalized.providers.opencode, { catalogOk: true, catalogReason: '' });
  const migrated = normalizeRelay({
    targets: { opencode: { route: 'opencode', model: 'kimi-k2' } },
  });
  assert.deepEqual(migrated.targets.opencode, { route: 'opencode-go', model: 'kimi-k2' }, '旧 Zen 路线归一到 opencode-go');
  assert.deepEqual(
    moveRelayProvider(['chatgpt', 'opencode', 'minimaxCn', 'opendesign'], 'opendesign', 'opencode', 'before'),
    ['chatgpt', 'opendesign', 'opencode', 'minimaxCn'],
  );
  assert.deepEqual(
    moveRelayProvider(['chatgpt', 'opencode', 'minimaxCn', 'opendesign'], 'chatgpt', 'minimaxCn', 'after'),
    ['opencode', 'minimaxCn', 'chatgpt', 'opendesign'],
  );
  assert.deepEqual(moveRelayProvider(['a', 'b'], 'a', 'a'), ['a', 'b']);
  assert.deepEqual(moveRelayProvider(['a', 'b'], 'a', 'missing'), ['a', 'b']);
  assert.deepEqual(swapRelayProviders(['chatgpt', 'opencode', 'minimaxCn'], 'chatgpt', 'opencode'), ['opencode', 'chatgpt', 'minimaxCn']);
});

test('接力卡片宽度随模型文本自适应，长名称不被截断', () => {
  const compact = parseInt(relayCardWidthFor('选择模型'), 10);
  const normal = parseInt(relayCardWidthFor('DeepSeek V4.1 Flash 1214', true), 10);
  const long = parseInt(relayCardWidthFor('deepseek-v4.1-flash-eco-1214', true), 10);
  assert.equal(compact, 168);
  assert.ok(normal > compact);
  assert.ok(long > normal);
  assert.ok(relayCardWidthFor('x'.repeat(100), true) === '300px', '超长名称封顶避免撑爆布局');
  assert.ok(long <= 300);
});

test('接力顺序本地即时生效并串行落盘，连续交换只落盘最后一次，失败会回滚', async () => {
  const previous = invoke;
  let release;
  const calls = [];
  try {
    invoke = async (command, args = {}) => {
      if (command === 'openai_account_status') {
        return { phase: 'signed-out', email: null, lastError: null, accountCount: 0 };
      }
      if (command === 'account_switch_state_get') {
        return {
          ...emptyDashboard(),
          relay: {
            enabled: true,
            order: ['chatgpt', 'opencode', 'minimaxCn', 'opendesign'],
            providers: {},
            catalogs: {},
          },
        };
      }
      if (command === 'account_switch_set_relay_order') {
        calls.push(args.order.slice());
        if (calls.length === 1) {
          await new Promise((resolve) => { release = resolve; });
        }
        if (args.order[0] === 'fail') throw new Error('磁盘已满');
        return args.order.slice();
      }
      return emptyDashboard();
    };
    await loadAccounts();
    const first = setRelayOrder(['opencode', 'chatgpt', 'minimaxCn', 'opendesign']);
    assert.deepEqual(
      accountsStore.relay.order,
      ['opencode', 'chatgpt', 'minimaxCn', 'opendesign'],
      '不等待后端即可移动卡片',
    );
    const second = setRelayOrder(['minimaxCn', 'chatgpt', 'opencode', 'opendesign']);
    assert.deepEqual(accountsStore.relay.order, ['minimaxCn', 'chatgpt', 'opencode', 'opendesign']);
    await new Promise((resolve) => setImmediate(resolve));
    release();
    await Promise.all([first, second]);
    assert.deepEqual(calls.at(-1), ['minimaxCn', 'chatgpt', 'opencode', 'opendesign'], '只落盘最新顺序');

    await setRelayOrder(['fail', 'chatgpt', 'opencode', 'minimaxCn']);
    assert.deepEqual(accountsStore.relay.order, ['minimaxCn', 'chatgpt', 'opencode', 'opendesign'], '保存失败回滚');
    assert.match(accountsStore.error, /更新跨厂商接力失败/);
    accountsStore.error = '';
  } finally {
    invoke = previous;
    await loadAccounts();
  }
});

test('接力顺序保存前与保存途中返回的旧 dashboard 快照都不覆盖乐观顺序', async () => {
  const previous = invoke;
  const oldOrder = ['chatgpt', 'opencode', 'minimaxCn', 'opendesign'];
  const newOrder = ['opencode', 'chatgpt', 'minimaxCn', 'opendesign'];
  const dashboardWithOrder = (order) => ({
    ...emptyDashboard(),
    relay: { enabled: true, order: order.slice(), providers: {}, catalogs: {} },
  });
  let stateRead = 0;
  let releaseHeldRead;
  let heldReadStarted;
  const heldReadGate = new Promise((resolve) => { heldReadStarted = resolve; });
  let releaseSave;
  let saveStarted;
  let saveGate = new Promise((resolve) => { saveStarted = resolve; });
  let holdSave = false;
  try {
    invoke = async (command, args = {}) => {
      if (command === 'openai_account_status') {
        return { phase: 'signed-out', email: null, lastError: null, accountCount: 0 };
      }
      if (command === 'account_switch_state_get') {
        stateRead += 1;
        if (stateRead === 1) return dashboardWithOrder(oldOrder);
        if (stateRead === 2) {
          heldReadStarted();
          return new Promise((resolve) => { releaseHeldRead = () => resolve(dashboardWithOrder(oldOrder)); });
        }
        if (stateRead === 3) return dashboardWithOrder(oldOrder);
        return dashboardWithOrder(newOrder);
      }
      if (command === 'account_switch_set_relay_order') {
        const saved = args.order.slice();
        if (holdSave) {
          await new Promise((resolve) => { saveStarted(); releaseSave = resolve; });
        }
        return saved;
      }
      return emptyDashboard();
    };
    await loadAccounts();
    assert.deepEqual(accountsStore.relay.order, oldOrder);

    // 旧快照读取先发出，setRelayOrder 保存完成后它才迟到返回。
    const staleLoad = loadAccounts();
    await heldReadGate;
    await setRelayOrder(newOrder);
    assert.deepEqual(accountsStore.relay.order, newOrder);
    releaseHeldRead();
    await staleLoad;
    assert.deepEqual(accountsStore.relay.order, newOrder, '迟到的旧快照不得回退已保存顺序');

    // 保存链在途时发起的读取拿到旧顺序，也不能覆盖乐观顺序。
    holdSave = true;
    saveGate = new Promise((resolve) => { saveStarted = resolve; });
    const saving = setRelayOrder(newOrder);
    await saveGate;
    await loadAccounts();
    assert.deepEqual(accountsStore.relay.order, newOrder, '保存途中到达的旧快照不得覆盖乐观顺序');
    releaseSave();
    await saving;
    assert.deepEqual(accountsStore.relay.order, newOrder);
  } finally {
    invoke = previous;
    await loadAccounts();
  }
});

test('保存途中发起的读取在保存完成后返回：旧顺序不回退，刷新到的账号仍然应用', async () => {
  const previous = invoke;
  const oldOrder = ['chatgpt', 'opencode', 'minimaxCn', 'opendesign'];
  const newOrder = ['opencode', 'chatgpt', 'minimaxCn', 'opendesign'];
  const account = (id) => ({ id, label: id, maskedKey: 'sk-…0000', active: false, paused: false, cooldownUntil: null });
  const dashboardWith = (order, ids) => ({
    ...emptyDashboard(),
    relay: { enabled: true, order: order.slice(), providers: {}, catalogs: {} },
    opencode: { activeId: null, conflict: null, unmanagedKeyPresent: false, accounts: ids.map(account) },
  });
  let stateRead = 0;
  let releaseHeldRead;
  let releaseSave;
  let saveStarted;
  try {
    invoke = async (command, args = {}) => {
      if (command === 'openai_account_status') {
        return { phase: 'signed-out', email: null, lastError: null, accountCount: 0 };
      }
      if (command === 'account_switch_state_get') {
        stateRead += 1;
        if (stateRead === 1) return dashboardWith(oldOrder, ['oc-1']);
        // 第二次读取在保存途中发出：它拿到的是保存前的旧顺序，但已经能看到新账号。
        if (stateRead === 2) {
          return new Promise((resolve) => {
            releaseHeldRead = () => resolve(dashboardWith(oldOrder, ['oc-1', 'oc-2']));
          });
        }
        return dashboardWith(newOrder, ['oc-1', 'oc-2']);
      }
      if (command === 'account_switch_set_relay_order') {
        const saved = args.order.slice();
        await new Promise((resolve) => { saveStarted(); releaseSave = resolve; });
        return saved;
      }
      return emptyDashboard();
    };
    await loadAccounts();
    assert.deepEqual(accountsStore.opencode.accounts.map((entry) => entry.id), ['oc-1']);

    const saving = setRelayOrder(newOrder);
    await new Promise((resolve) => { saveStarted = resolve; });
    const inFlightRead = loadAccounts();
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(typeof releaseHeldRead, 'function', '读取应已在途中');

    releaseSave();
    await saving;
    releaseHeldRead();
    await inFlightRead;
    assert.deepEqual(accountsStore.relay.order, newOrder, '保存完成后才返回的旧顺序快照不得回退顺序');
    assert.deepEqual(
      accountsStore.opencode.accounts.map((entry) => entry.id),
      ['oc-1', 'oc-2'],
      '这次读取没有被作废，新账号必须出现',
    );
    assert.equal(accountsStore.loading, false);

    await loadAccounts();
    assert.deepEqual(accountsStore.relay.order, newOrder, '保存后新发起的读取仍以服务端顺序为准');
  } finally {
    invoke = previous;
    await loadAccounts();
  }
});

test('保存途中发起的 dashboard 动作在保存完成后返回：旧顺序不回退，动作结果仍然应用', async () => {
  const previous = invoke;
  const oldOrder = ['chatgpt', 'opencode', 'minimaxCn', 'opendesign'];
  const newOrder = ['opencode', 'chatgpt', 'minimaxCn', 'opendesign'];
  const dashboardWith = (order, enabled) => ({
    ...emptyDashboard(),
    enabled,
    relay: { enabled: true, order: order.slice(), providers: {}, catalogs: {} },
  });
  let releaseAction;
  let releaseSave;
  let saveStarted;
  try {
    invoke = async (command, args = {}) => {
      if (command === 'openai_account_status') {
        return { phase: 'signed-out', email: null, lastError: null, accountCount: 0 };
      }
      if (command === 'account_switch_state_get') return dashboardWith(oldOrder, false);
      if (command === 'account_switch_set_relay_order') {
        const saved = args.order.slice();
        await new Promise((resolve) => { saveStarted(); releaseSave = resolve; });
        return saved;
      }
      if (command === 'account_switch_set_enabled') {
        // 动作在保存落盘前取快照，响应故意拖到保存完成之后。
        return new Promise((resolve) => {
          releaseAction = () => resolve(dashboardWith(oldOrder, args.enabled));
        });
      }
      return emptyDashboard();
    };
    await loadAccounts();
    const saving = setRelayOrder(newOrder);
    await new Promise((resolve) => { saveStarted = resolve; });
    const acting = setAutoSwitchEnabled(true);
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(typeof releaseAction, 'function', '动作应已在途中');

    releaseSave();
    await saving;
    releaseAction();
    await acting;
    assert.equal(accountsStore.enabled, true, '动作结果仍然应用');
    assert.deepEqual(accountsStore.relay.order, newOrder, '动作响应里的旧顺序不得回退接力顺序');
  } finally {
    invoke = previous;
    await loadAccounts();
  }
});

test('改序前发起的读取在保存完成后返回：旧顺序不回退，但这轮刷新不会被丢掉', async () => {
  const previous = invoke;
  const oldOrder = ['chatgpt', 'opencode', 'minimaxCn', 'opendesign'];
  const newOrder = ['opencode', 'chatgpt', 'minimaxCn', 'opendesign'];
  const account = (id) => ({ id, label: id, maskedKey: 'sk-…0000', active: false, paused: false, cooldownUntil: null });
  const dashboardWith = (order, ids) => ({
    ...emptyDashboard(),
    relay: { enabled: true, order: order.slice(), providers: {}, catalogs: {} },
    opencode: { activeId: null, conflict: null, unmanagedKeyPresent: false, accounts: ids.map(account) },
  });
  let stateRead = 0;
  let releaseHeldRead;
  try {
    invoke = async (command) => {
      if (command === 'openai_account_status') {
        return { phase: 'signed-out', email: null, lastError: null, accountCount: 0 };
      }
      if (command === 'account_switch_state_get') {
        stateRead += 1;
        if (stateRead === 1) return dashboardWith(oldOrder, ['oc-1']);
        if (stateRead === 2) {
          return new Promise((resolve) => {
            releaseHeldRead = () => resolve(dashboardWith(oldOrder, ['oc-1', 'oc-2']));
          });
        }
        return dashboardWith(newOrder, ['oc-1', 'oc-2']);
      }
      if (command === 'account_switch_set_relay_order') return ['opencode', 'chatgpt', 'minimaxCn', 'opendesign'];
      return emptyDashboard();
    };
    await loadAccounts();
    const inFlightRead = loadAccounts();
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(typeof releaseHeldRead, 'function', '读取应已在途中');

    await setRelayOrder(newOrder);
    releaseHeldRead();
    await inFlightRead;
    assert.deepEqual(accountsStore.relay.order, newOrder, '迟到的旧顺序快照不得回退已保存顺序');
    assert.deepEqual(
      accountsStore.opencode.accounts.map((entry) => entry.id),
      ['oc-1', 'oc-2'],
      '改序不应丢掉正在进行的账号刷新，新账号必须出现',
    );
  } finally {
    invoke = previous;
    await loadAccounts();
  }
});

test('OpenDesign 登录命令透传 flowId，dashboard 归一 OpenDesign 段落与用量保护', async () => {
  const calls = [];
  const previous = invoke;
  invoke = async (command, args = {}) => {
    calls.push([command, args]);
    if (command === 'openai_account_status') {
      return { phase: 'signed-out', email: null, lastError: null, accountCount: 0 };
    }
    if (command === 'opendesign_login_start') {
      return {
        flowId: 'dev-1',
        userCode: 'ABC123',
        activationUrl: 'https://open-design.ai/cloud/cli/activate?deviceId=dev-1&userCode=ABC123',
        expiresAtMs: 123,
        pollIntervalMs: 2000,
      };
    }
    if (command === 'opendesign_login_poll') return { status: 'pending' };
    if (command === 'opendesign_login_cancel') return {};
    return {
      ...emptyDashboard(),
      opendesignUsageGuard: { enabled: true, fiveHourPercent: 60, sevenDayPercent: 70 },
      opendesign: {
        activeId: 'od-1',
        conflict: null,
        unmanagedKeyPresent: false,
        accounts: [{ id: 'od-1', label: 'OpenDesign · ws', maskedKey: 'sk-…abcd', active: true, paused: false, cooldownUntil: null }],
      },
    };
  };
  try {
    await loadAccounts();
    assert.equal(accountsStore.opendesign.accounts.length, 1);
    assert.equal(accountsStore.opendesign.activeId, 'od-1');
    assert.deepEqual(accountsStore.opendesignUsageGuard, { enabled: true, fiveHourPercent: 60, sevenDayPercent: 70 });
    const start = await startOpendesignLogin();
    assert.equal(start.flowId, 'dev-1');
    assert.deepEqual(await pollOpendesignLogin('dev-1'), { status: 'pending' });
    await cancelOpendesignLogin('dev-1');
    assert.deepEqual(
      calls.filter(([command]) => command.startsWith('opendesign_')),
      [
        ['opendesign_login_start', {}],
        ['opendesign_login_poll', { flowId: 'dev-1' }],
        ['opendesign_login_cancel', { flowId: 'dev-1' }],
      ]
    );
  } finally {
    invoke = previous;
  }
});

test('relayDefaultEffort 优先默认档位，其次第一个档位，无档位列表留空', () => {
  assert.equal(relayDefaultEffort({ defaultEffort: 'high', efforts: [{ id: 'low' }, { id: 'high' }] }), 'high');
  assert.equal(relayDefaultEffort({ efforts: [{ id: 'low' }, { id: 'high' }] }), 'low');
  assert.equal(relayDefaultEffort({ efforts: [] }), '');
  assert.equal(relayDefaultEffort({}), '');
});

test('动作中卸载并重新挂载，成功和失败都释放忙碌状态且能再次操作', async () => {
  for (const command of ['account_switch_set_enabled', 'openai_authorize_start']) {
    let finish;
    let calls = 0;
    invoke = async name => {
      if (name !== command) return emptyDashboard();
      calls++;
      if (calls > 1) return emptyDashboard();
      return new Promise((resolve, reject) => {
        finish = () => command === 'openai_authorize_start' ? reject(new Error('denied')) : resolve(emptyDashboard());
      });
    };
    const run = command === 'openai_authorize_start' ? addChatgptAccount : () => setAutoSwitchEnabled(true);
    const dispose = followAccounts();
    const pending = run();
    assert.equal(accountsStore.busy, true);
    dispose();
    const disposeAgain = followAccounts();
    await run();
    assert.equal(calls, 1);
    finish();
    await pending;
    assert.equal(accountsStore.busy, false);
    await run();
    assert.equal(calls, 2);
    disposeAgain();
    assert.equal(accountsStore.loading, false);
  }
});

test('busy 期间到达的账号变更事件在动作结束后补刷一次，已卸载时不补刷', async () => {
  const handlers = new Map();
  listen = async (event, callback) => {
    handlers.set(event, callback);
    return () => {};
  };
  let calls = [];
  let finishAction;
  invoke = async (command) => {
    calls.push(command);
    if (command === 'account_switch_set_enabled') {
      return new Promise((resolve) => {
        finishAction = () => resolve(emptyDashboard());
      });
    }
    if (command === 'openai_account_status') {
      return { phase: 'signed-out', email: null, lastError: null, accountCount: 0 };
    }
    return emptyDashboard();
  };

  const dispose = followAccounts();
  await new Promise((resolve) => setImmediate(resolve));
  calls = [];

  const pending = setAutoSwitchEnabled(true);
  assert.equal(accountsStore.busy, true);
  await handlers.get('openai-account-changed')();
  await handlers.get('account-switch-changed')();
  assert.deepEqual(calls, ['account_switch_set_enabled'], 'busy 期间不能立即读取');
  finishAction();
  await pending;
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(calls.filter((command) => command === 'account_switch_state_get').length, 1,
    '动作结束后应补刷一次权威状态');
  assert.equal(calls.filter((command) => command === 'openai_account_status').length, 1);

  calls = [];
  let finishSecond;
  invoke = async (command) => {
    calls.push(command);
    if (command === 'account_switch_set_enabled') {
      return new Promise((resolve) => {
        finishSecond = () => resolve(emptyDashboard());
      });
    }
    return emptyDashboard();
  };
  const pendingSecond = setAutoSwitchEnabled(true);
  await handlers.get('openai-account-changed')();
  dispose();
  finishSecond();
  await pendingSecond;
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(calls, ['account_switch_set_enabled'], '已卸载的面板不再补刷');
  listen = async () => () => {};
  invoke = async (command) => {
    if (command === 'openai_account_status') {
      return { phase: 'signed-out', email: null, lastError: null, accountCount: 0 };
    }
    return emptyDashboard();
  };
});

test('添加 OpenCode Key：busy 回车不提交、失败保留弹窗输入、成功关闭并清空', async (t) => {
  const icons = ['ArrowDown', 'ArrowUp', 'EditPen', 'InfoFilled', 'Plus', 'Refresh', 'User'];
  const iconsStub = 'const Icon = () => null;\n' + icons.map((name) => `export const ${name} = Icon;`).join('\n') + '\n';
  const stubs = {
    '/ui/src/store.js': 'export function openHarnessWindow() {}\n',
    '/ui/src/shell/notify.js': 'export async function confirmDialog() { return true; }\nexport function openExternalLink() {}\nexport function formatActionError(a, b) { return String(b || a); }\nexport function toastActionError() {}\n',
  };
  const hook = registerHooks({
    load(url, context, next) {
      const path = url.replaceAll('\\', '/');
      if (path.endsWith('.vue')) {
        const { descriptor } = parse(readFileSync(new URL(url), 'utf8'), { filename: url });
        return {
          format: 'module',
          shortCircuit: true,
          source: compileScript(descriptor, { id: url, inlineTemplate: true }).content,
        };
      }
      if (path.includes('@element-plus/icons-vue')) {
        return { format: 'module', shortCircuit: true, source: iconsStub };
      }
      for (const [suffix, source] of Object.entries(stubs)) {
        if (path.endsWith(suffix)) return { format: 'module', shortCircuit: true, source };
      }
      return next(url, context);
    },
  });
  t.after(() => hook.deregister());

  const Panel = (await import('../src/accounts/AccountsPanel.vue')).default;
  const create = (tag, text) => ({ tag, text, children: [], props: {} });
  const remove = (node) => {
    if (!node.parent) return;
    node.parent.children.splice(node.parent.children.indexOf(node), 1);
    node.parent = null;
  };
  const renderer = Vue.createRenderer({
    createElement: create,
    createText: (text) => create(null, text),
    createComment: () => create(null),
    insert(node, parent, anchor) {
      remove(node);
      parent.children.splice(anchor ? parent.children.indexOf(anchor) : parent.children.length, 0, node);
      node.parent = parent;
    },
    remove,
    parentNode: (node) => node.parent,
    nextSibling: (node) => node.parent?.children[node.parent.children.indexOf(node) + 1],
    setText: (node, text) => { node.text = text; },
    setElementText: (node, text) => { node.text = text; node.children = []; },
    patchProp: (node, name, _, value) => { node.props[name] = value; },
  });
  const root = create('root');
  const app = renderer.createApp({ render: () => Vue.h(Panel) });
  for (const tag of [
    'el-icon', 'el-button', 'el-input', 'el-select', 'el-option', 'el-switch',
    'el-tag', 'el-tooltip', 'el-alert', 'el-input-number',
  ]) {
    const control = (attrs, { slots }) => Vue.h(tag, attrs, slots.default?.());
    control.inheritAttrs = false;
    app.component(tag, control);
  }
  const dialog = (attrs, { slots }) => (attrs.modelValue ?? attrs['model-value'])
    ? Vue.h('el-dialog', attrs, [...(slots.default?.() ?? []), ...(slots.footer?.() ?? [])])
    : null;
  dialog.inheritAttrs = false;
  app.component('el-dialog', dialog);
  app.mount(root);
  t.after(() => app.unmount());

  const walk = (node) => [node, ...node.children.flatMap(walk)];
  const textOf = (node) => walk(node).map((item) => item.text ?? '').join('');
  const buttonWith = (label) => walk(root).find(
    (node) => node.tag === 'el-button' && textOf(node).includes(label),
  );
  const dialogOpen = () => walk(root).some((node) => node.tag === 'el-dialog');
  const dialogInputs = () => {
    const dialog = walk(root).find((node) => node.tag === 'el-dialog');
    return dialog ? walk(dialog).filter((node) => node.tag === 'el-input') : [];
  };

  const successDashboard = {
    ...emptyDashboard(),
    opencode: {
      activeId: 'oc-new',
      conflict: null,
      unmanagedKeyPresent: false,
      accounts: [{ id: 'oc-new', label: '备用', maskedKey: 'sk-…2222', active: true, paused: false, cooldownUntil: null }],
    },
  };
  let addCalls = 0;
  let addArgs = null;
  let addMode = 'pending';
  let rejectAdd;
  const settle = () => new Promise((resolve) => setImmediate(resolve));
  listen = async () => () => {};
  invoke = async (command, args) => {
    if (command === 'openai_account_status') {
      return { phase: 'signed-out', email: null, lastError: null, accountCount: 0 };
    }
    if (command === 'key_account_add') {
      addCalls += 1;
      addArgs = args;
      if (addMode === 'pending') {
        return new Promise((resolve, reject) => {
          rejectAdd = () => reject(new Error('disk full'));
        });
      }
      return successDashboard;
    }
    return emptyDashboard();
  };
  await loadAccounts();
  await Vue.nextTick();

  buttonWith('添加 Key').props.onClick();
  await Vue.nextTick();
  assert.ok(dialogOpen(), '点击添加 Key 应打开弹窗');
  const inputs = dialogInputs();
  assert.equal(inputs.length, 2);
  inputs[0].props['onUpdate:modelValue']('备用');
  inputs[1].props['onUpdate:modelValue']('sk-secret-2222');
  await Vue.nextTick();

  const pendingSave = buttonWith('保存').props.onClick();
  assert.equal(accountsStore.busy, true);
  await Vue.nextTick();
  assert.equal(buttonWith('保存').props.disabled, true, 'busy 时保存按钮必须禁用');
  const apiInput = dialogInputs()[1];
  apiInput.props.onKeydown({ key: 'Enter', isComposing: false, preventDefault() {} });
  await settle();
  assert.equal(addCalls, 1, 'busy 时回车不得重复提交');
  assert.deepEqual(addArgs, { provider: 'opencode', label: '备用', apiKey: 'sk-secret-2222' });

  rejectAdd();
  await pendingSave;
  await settle();
  await Vue.nextTick();
  assert.equal(accountsStore.busy, false);
  assert.ok(dialogOpen(), '新增失败时必须保持弹窗打开');
  assert.equal(dialogInputs()[1].props.modelValue, 'sk-secret-2222');
  assert.match(accountsStore.error, /disk full/);

  addMode = 'success';
  await buttonWith('保存').props.onClick();
  await settle();
  await Vue.nextTick();
  assert.equal(addCalls, 2);
  assert.equal(dialogOpen(), false, '新增成功后关闭弹窗');
  buttonWith('添加 Key').props.onClick();
  await Vue.nextTick();
  const reopened = dialogInputs();
  assert.equal(reopened[0].props.modelValue, '', '关闭后清空备注');
  assert.equal(reopened[1].props.modelValue, '', '关闭后清空 API Key');
  listen = async () => () => {};
  invoke = async (command) => {
    if (command === 'openai_account_status') {
      return { phase: 'signed-out', email: null, lastError: null, accountCount: 0 };
    }
    return emptyDashboard();
  };
});

test('switch/remove 返回 AccountsView 时保留 authorizing，busy 跳过动作不额外读取', async () => {
  const accountsView = {
    authorizing: true,
    lastError: null,
    activeId: 'u2',
    accounts: [{ id: 'u2', email: 'b***@example.com', active: true, reauthRequired: false }],
  };
  for (const [command, action] of [
    ['openai_account_switch', switchChatgptAccount],
    ['openai_account_remove', removeChatgptAccount],
  ]) {
    let releaseLoad = null;
    invoke = async (name) => {
      if (name === command) return accountsView;
      if (name === 'account_switch_state_get') return emptyDashboard();
      if (name === 'openai_account_status') {
        return new Promise((resolve) => {
          releaseLoad = () => resolve({ phase: 'authorizing', email: null, lastError: null, accountCount: 1 });
        });
      }
      return emptyDashboard();
    };
    accountsStore.authorizing = false;
    const pending = action('u2');
    for (let i = 0; i < 4 && !releaseLoad; i += 1) await new Promise((resolve) => setImmediate(resolve));
    assert.equal(accountsStore.authorizing, true, `${command} 的 AccountsView 不得把 authorizing 覆盖成 false`);
    releaseLoad();
    await pending;
    assert.equal(accountsStore.authorizing, true);
  }

  const calls = [];
  let finishAction;
  invoke = async (command) => {
    calls.push(command);
    if (command === 'account_switch_set_enabled') {
      return new Promise((resolve) => { finishAction = () => resolve(emptyDashboard()); });
    }
    if (command === 'openai_account_status') {
      return { phase: 'signed-out', email: null, lastError: null, accountCount: 0 };
    }
    return emptyDashboard();
  };
  const pending = setAutoSwitchEnabled(true);
  calls.length = 0;
  assert.equal(accountsStore.busy, true);
  await switchChatgptAccount('u2');
  await removeChatgptAccount('u2');
  await logoutAllChatgpt(1);
  assert.deepEqual(calls, [], 'busy 跳过时不得再发动作或后续 loadAccounts()');
  finishAction();
  await pending;
  invoke = async (command) => {
    if (command === 'openai_account_status') {
      return { phase: 'signed-out', email: null, lastError: null, accountCount: 0 };
    }
    return emptyDashboard();
  };
});

test('账号面板字号层级、语义状态样式与窄窗换行规则保持完整', () => {
  const panel = readFileSync('ui/src/accounts/AccountsPanel.vue', 'utf8');
  const style = panel.slice(panel.indexOf('<style scoped>'));
  const rule = (selector) => {
    const match = new RegExp(`(?:^|\\n)\\s*${selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}\\s*\\{([^}]*)\\}`).exec(style);
    assert.ok(match, `找不到规则 ${selector}`);
    return match[1];
  };
  assert.match(rule('.accounts-row__label'), /font-size:\s*var\(--fs-5\)/);
  assert.match(rule('.accounts-row__sub'), /font-size:\s*var\(--fs-4\)/);
  assert.match(rule('.accounts-row__sub'), /min-width:\s*0;/);
  assert.match(rule('.accounts-row__sub'), /max-width:\s*100%;/);
  assert.match(rule('.accounts-row__sub'), /overflow:\s*hidden;/);
  assert.match(rule('.accounts-row__sub'), /text-overflow:\s*ellipsis;/);
  assert.match(rule('.accounts-row__index'), /font-size:\s*var\(--fs-4\)/);
  assert.match(rule('.accounts-row__mask'), /font-size:\s*var\(--fs-4\)/);
  assert.match(rule('.accounts-pill'), /font-size:\s*var\(--fs-3\)/);
  assert.match(rule('.accounts-row'), /flex-wrap:\s*wrap;/);
  assert.match(rule('.accounts-alert-bar'), /flex-wrap:\s*wrap;/);
  assert.match(rule('.accounts-alert-bar'), /overflow-wrap:\s*anywhere;/);
  assert.match(rule('.accounts-alert-bar.is-warning'), /background:\s*var\(--warning-fill\)/);
  assert.match(rule('.accounts-alert-bar.is-info'), /background:\s*var\(--accent-soft\)/);
  assert.match(rule('.accounts-pill.is-unsupported'), /color:\s*var\(--warning\)/);
  assert.match(rule('.accounts-row.is-active'), /background:\s*var\(--accent-soft\)/);
  assert.doesNotMatch(rule('.accounts-panel'), /max-width:/, '全屏时页面必须铺满可用宽度，不能再带固定上限');
  assert.match(rule('.accounts-main'), /grid-template-columns:\s*repeat\(2,\s*minmax\(0,\s*1fr\)\);/);
  assert.match(style, /@media\s*\(max-width:\s*1240px\)[\s\S]*?\.accounts-main\s*\{[\s\S]*?grid-template-columns:\s*minmax\(0,\s*1fr\);/);
  assert.doesNotMatch(rule('.accounts-card'), /position:\s*relative;|isolation:\s*isolate;|overflow:\s*hidden;/, '下方厂商账号卡不放半透明 logo 水印');
  assert.match(rule('.accounts-relay__watermark'), /left:\s*40%;/);
  assert.match(rule('.accounts-relay__watermark'), /opacity:\s*0\.22;/);
  assert.match(rule('.accounts-list'), /background:\s*transparent;/);
  assert.match(rule('.accounts-list'), /gap:\s*6px;/);
  assert.match(rule('.accounts-row'), /border:\s*1px solid var\(--border-soft\);/);
  assert.match(rule('.accounts-row'), /border-radius:\s*var\(--radius-control\);/);
  assert.match(rule('.accounts-layout'), /grid-template-columns:\s*minmax\(0,\s*1fr\)\s*310px;/);
  assert.match(style, /@media\s*\(max-width:\s*920px\)[\s\S]*?\.accounts-layout\s*\{[\s\S]*?grid-template-columns:\s*minmax\(0,\s*1fr\);/);
  assert.match(panel, /providerLogo\('openai_codex'\)/);
  assert.match(panel, /accounts-guard__controls/);
});

test('账号面板细节保持冲突告警、IME 回车忽略、整数阈值与远端吊销口径', () => {
  const panel = readFileSync('ui/src/accounts/AccountsPanel.vue', 'utf8');
  assert.match(panel, /class="accounts-alert-bar is-warning" role="alert"/);
  assert.match(panel, /function onRenameEnter\(event\) \{\s*if \(event\.isComposing\) return;\s*event\.preventDefault\(\);\s*submitRename\(\);\s*\}/);
  assert.match(panel, /@keydown\.enter="onRenameEnter"/);
  assert.doesNotMatch(panel, /@keydown\.enter\.prevent="submitRename"/);
  assert.equal((panel.match(/:precision="0"/g) || []).length, 2);
  assert.match(panel, /会移除该账号的本地凭据并尝试吊销其远端授权，不影响其他账号。/);
  const mask = /\.accounts-row__mask\s*\{([^}]*)\}/.exec(panel);
  assert.ok(mask);
  assert.match(mask[1], /font-family:\s*var\(--font-mono\)/);
  const ready = /\.accounts-pill\.is-ready\s*\{([^}]*)\}/.exec(panel);
  assert.ok(ready);
  assert.doesNotMatch(ready[1], /#[0-9a-f]{3,8}/i, 'is-ready 不应再带回退色值');
});

test('AccountsPanel 模板渲染策略卡、ChatGPT、OpenCode 与 MiniMax-CN 分组及异常态', async () => {
  const keySections = [
    {
      key: 'opencode',
      provider: 'opencode',
      subscriptionId: 'opencode_go',
      title: 'OpenCode',
      hint: '仅 OpenCode Go 订阅',
      addLabel: '添加 Key',
      guardStoreKey: 'usageGuard',
      guardScope: '仅 OpenCode · 需开启上方自动切换',
      guardAriaLabel: '按用量提前切换 OpenCode 账号',
      guardHint: '默认 80%。只读已用百分比，不做 1mo 阈值；查询失败或数据不可用时保留原账号，仍由 QUOTA 兜底。',
      thresholdLabels: ['5h 已用达到', '7d 已用达到'],
      emptyText: '尚未添加 OpenCode API Key。点击「添加 Key」加密保存，列表仅显示脱敏尾号。',
      unmanagedText: '检测到工作台当前正在使用未纳管的 OpenCode Key',
      readErrorPrefix: 'OpenCode 凭据库读取失败，请刷新重试。',
      conflictPrefix: '凭据冲突已暂停自动切换',
      removeTitle: '移除 OpenCode Key',
      dialogTitle: '添加 OpenCode API Key',
      dialogDescription: '',
      labelPlaceholder: '例如：主工作区 / 备用号',
      keyPlaceholder: '输入后加密保存，不会回显明文',
    },
    {
      key: 'minimaxCn',
      provider: 'minimax_cn',
      subscriptionId: 'minimax_cn',
      title: 'MiniMax（国内站）',
      hint: 'minimax-cn',
      addLabel: '添加 Key',
      guardStoreKey: 'minimaxCnUsageGuard',
      guardScope: '仅 MiniMax 国内站 · 需开启上方自动切换',
      guardAriaLabel: '按用量提前切换 MiniMax（国内站）账号',
      guardHint: 'MiniMax Token Plan 5h / 周限额，按量 Key 自动跳过。默认 80%；查询失败静默降级，仍由 QUOTA 兜底。',
      thresholdLabels: ['5h 已用达到', '周已用达到'],
      emptyText: '尚未添加 MiniMax（国内站）API Key。点击「添加 Key」加密保存，列表仅显示脱敏尾号。',
      unmanagedText: '检测到工作台当前正在使用未纳管的 MiniMax（国内站）Key',
      readErrorPrefix: 'MiniMax（国内站）凭据库读取失败，请刷新重试。',
      conflictPrefix: '凭据冲突已暂停自动切换',
      removeTitle: '移除 MiniMax（国内站）Key',
      dialogTitle: '添加 MiniMax（国内站）API Key',
      dialogDescription: '使用 MINIMAX_CN_API_KEY 对应的国内站 Token Plan（5h / 周限额）或按量 Key；按量 Key 查询失败时静默降级，不影响正常请求。',
      labelPlaceholder: '例如：国内主号 / 备用号',
      keyPlaceholder: '输入后加密保存，不会回显明文',
    },
    {
      key: 'opendesign',
      provider: 'opendesign',
      subscriptionId: 'opendesign',
      title: 'OpenDesign',
      hint: 'vela 登录',
      addLabel: '连接 OpenDesign',
      guardStoreKey: 'opendesignUsageGuard',
      guardScope: '仅 OpenDesign · 需开启上方自动切换',
      guardAriaLabel: '按用量提前切换 OpenDesign 账号',
      guardHint: '默认 80%。Go 有 5h / 7d 窗口，Plus 及以上只有 7d；缺席窗口自动跳过。',
      thresholdLabels: ['5h ≥', '周 ≥'],
      emptyText: '尚未连接 OpenDesign 订阅。点击「连接 OpenDesign」走 vela 登录，授权后自动保存推理 Key 与额度凭据并加密存储。',
      unmanagedText: '',
      readErrorPrefix: 'OpenDesign 凭据库读取失败，请刷新重试。',
      conflictPrefix: '凭据冲突已暂停自动切换',
      removeTitle: '移除 OpenDesign 订阅',
      dialogTitle: '连接 OpenDesign',
      dialogDescription: '',
      labelPlaceholder: '',
      keyPlaceholder: '',
    },
  ];
  const { descriptor } = parse(readFileSync('ui/src/accounts/AccountsPanel.vue', 'utf8'));
  const { code } = compile(descriptor.template.content, {
    mode: 'function',
    prefixIdentifiers: true,
    isCustomElement: (tag) => tag !== 'el-dialog',
  });
  const render = new Function('Vue', code)(Vue);

  const renderPanel = (sections = {}, overrides = {}) => {
    const app = Vue.createSSRApp({
      render,
      data: () => ({
        ...overrides,
        POLICY_TIP: 'tip',
        RELAY_TIP: 'tip',
        MAX_ACCOUNTS_PER_PROVIDER: 2,
        Refresh: 'Refresh',
        Plus: 'Plus',
        ArrowUp: 'ArrowUp',
        ArrowDown: 'ArrowDown',
        keySections,
        addOpen: false,
        addSection: keySections[0],
        accountsStore: {
          loading: false,
          busy: false,
          enabled: true,
          usageGuard: { enabled: true, fiveHourPercent: 80, sevenDayPercent: 80 },
          minimaxCnUsageGuard: { enabled: true, fiveHourPercent: 70, sevenDayPercent: 90 },
          instances: [{ instance: 'dsh/default', kernelRequestFinish: true, pluginHandshake: true, preStep: true, credentialsReady: false }],
          lastResult: { at: Date.now(), provider: 'chatgpt', reason: 'quota-switched' },
          history: [
            { at: Date.now(), provider: 'minimax_cn', from: 'mmcn-1', to: 'mmcn-2', reason: 'usage-threshold-switched' },
          ],
          authorizing: false,
          readError: '',
          error: '',
          lastError: '',
          chatgpt: {
            accounts: [
              { id: 'u1', email: 'a***@example.com', active: true, paused: false, cooldownUntil: null, reauthRequired: false },
              { id: 'u2', email: 'b***@example.com', alias: '备用号', active: false, paused: false, cooldownUntil: Date.now() + 3600_000, reauthRequired: false },
            ],
          },
          opencode: {
            conflict: 'OPENCODE_API_KEY env override',
            unmanagedKeyPresent: true,
            accounts: [{ id: 'oc-1', label: '主号', maskedKey: 'sk-…a9f2', active: true, paused: false, cooldownUntil: null }],
          },
          minimaxCn: {
            conflict: 'MINIMAX_CN_API_KEY 冲突',
            unmanagedKeyPresent: true,
            accounts: [{ id: 'mmcn-1', label: '国内主号', maskedKey: 'sk-…mm99', active: true, paused: false, cooldownUntil: null }],
          },
          opendesignUsageGuard: { enabled: false, fiveHourPercent: 80, sevenDayPercent: 80 },
          opendesign: { activeId: null, conflict: null, unmanagedKeyPresent: false, accounts: [] },
          relay: {
            enabled: false,
            order: ['chatgpt', 'opencode', 'minimaxCn', 'opendesign'],
            targets: {},
            providers: {
              chatgpt: { catalogOk: true, catalogReason: '' },
              opencode: { catalogOk: true, catalogReason: '' },
              minimaxCn: { catalogOk: true, catalogReason: '' },
              opendesign: { catalogOk: true, catalogReason: '' },
            },
            catalogs: {},
          },
          ...sections,
        },
        instanceReady: (cap) => Boolean(cap.kernelRequestFinish && cap.pluginHandshake),
        formatResult: () => '14:22 · ChatGPT · 额度用尽，已自动切换',
        formatCooldown: () => '约 1h 后恢复',
        loadAccounts() {},
        refreshAll() {},
        setAutoSwitchEnabled() {},
        addChatgptAccount() {},
        cancelChatgptAuthorize() {},
        refreshChatgptCatalog() {},
        onLogoutAll() {},
        reauthChatgptAccount() {},
        switchChatgptAccount() {},
        onRemoveChatgpt() {},
        clearAccountCooldown() {},
        moveRow() {},
        relayUnsupported() {
          const instances = this.accountsStore.instances;
          return Array.isArray(instances)
            && instances.length > 0
            && !instances.some((cap) => cap?.relay === true);
        },
        relayOrderList() {
          const order = this.accountsStore.relay?.order;
          return Array.isArray(order) && order.length > 0 ? order : ['chatgpt', 'opencode', 'minimaxCn', 'opendesign'];
        },
        relayTarget(key) {
          return this.accountsStore.relay?.targets?.[key] || null;
        },
        relayProviderInfo(key) {
          return this.accountsStore.relay?.providers?.[key]
            || { catalogOk: true, catalogReason: '' };
        },
        relayLogo(key) {
          const id = { chatgpt: 'openai', opencode: 'opencode', minimaxCn: 'minimax', opendesign: 'opendesign' }[key];
          return id ? `/${id}-logo.svg` : '';
        },
        relayCardWidth() { return '180px'; },
        relayCardClass() { return ''; },
        relayRoute(key) {
          return { chatgpt: 'xlink-openai-chatgpt', opencode: 'opencode-go', minimaxCn: 'minimax-cn', opendesign: 'xlink-opendesign' }[key] || '';
        },
        relayCatalog(route) {
          const list = this.accountsStore.relay?.catalogs?.[route];
          return Array.isArray(list) && list.length > 0 ? list : null;
        },
        relayModels(key) {
          return this.relayCatalog(this.relayRoute(key));
        },
        relaySelectedModel(key) {
          const target = this.relayTarget(key);
          const models = this.relayModels(key);
          if (!target?.model || !models) return null;
          return models.find((model) => model?.id === target.model) || null;
        },
        relayEfforts(key) {
          const efforts = this.relaySelectedModel(key)?.efforts;
          return Array.isArray(efforts) ? efforts : [];
        },
        relayModelLabel(model) {
          return model?.name || model?.id || '';
        },
        relayEffortLabel(key, effort) {
          const base = effort?.name || effort?.id || '';
          const defaultEffort = this.relaySelectedModel(key)?.defaultEffort;
          return defaultEffort && defaultEffort === effort?.id ? `${base}（默认）` : base;
        },
        onRelayToggle() {},
        onRelayPointerDown() {},
        onRelayPointerMove() {},
        onRelayPointerUp() {},
        onRelayPointerCancel() {},
        swapRelayOrder() {},
        onRelayModelChange() {},
        onRelayEffortChange() {},
        setAccountPaused() {},
        importCurrentKey() {},
        openHarnessWindow() {},
        clearKeyConflict() {},
        switchKeyAccount() {},
        removeKeyAccount() {},
        addKeyAccount() {},
        openAdd() {},
        onSubmitAdd() {},
        onRemoveKey() {},
        openRename() {},
        resetRename() {},
        submitRename() {},
        onRenameEnter() {},
        onUsageGuardToggle() {},
        onThresholdChange() {},
        EditPen: 'EditPen',
        renameOpen: false,
        renameTarget: null,
        renameAlias: '',
        odLogin: { open: false, starting: false, flowId: '', userCode: '', activationUrl: '', error: '', expiresAtMs: 0, pollIntervalMs: 2000 },
        openOpendesignLogin() {},
        cancelOpendesignLoginDialog() {},
        onOpendesignDialogClosed() {},
        PROVIDER_LABELS: {
          chatgpt: 'ChatGPT',
          opencode: 'OpenCode',
          minimax_cn: 'MiniMax-cn',
          minimaxCn: 'MiniMax-cn',
          opendesign: 'OpenDesign',
        },
        REASON_LABELS: {
          'quota-switched': '额度用尽，已自动切换',
          'relay-switched': '额度用尽，已跨厂商接力',
          'usage-threshold-switched': '用量达到阈值，已提前切换',
          'manual-switched': '手动切换账号',
        },
        historyList() {
          if (Array.isArray(this.accountsStore.history) && this.accountsStore.history.length > 0) {
            return this.accountsStore.history;
          }
          return this.accountsStore.lastResult ? [this.accountsStore.lastResult] : [];
        },
        historyTone: (reason) => (
          reason === 'quota-switched' || reason === 'usage-threshold-switched' || reason === 'relay-switched'
            ? 'is-ok'
            : reason === 'manual-switched'
              ? 'is-manual'
              : 'is-warn'
        ),
        formatHistoryTime: () => '14:32:38',
        formatHistoryFullTime: () => '2026/12/26 14:32:38',
        historyRoute(entry) {
          if (entry?.reason === 'relay-switched'
            && this.PROVIDER_LABELS[entry.from]
            && this.PROVIDER_LABELS[entry.to]) {
            return `${this.PROVIDER_LABELS[entry.from]} 额度用尽，已接力到 ${this.PROVIDER_LABELS[entry.to]}`;
          }
          return entry?.from && entry?.to ? `${entry.from} → ${entry.to}` : '';
        },
        chatLabel: (item) => item.alias || item.email || 'ChatGPT 账号',
        providerLogo: (id) => (id ? `/${id}.svg` : null),
        accountQuotaText: (_id, item) => (item.active ? '5h 已用 33%' : ''),
        ...overrides,
      }),
    });
    app.component('el-dialog', (attrs, { slots }) => Vue.h('el-dialog', attrs, [...(slots.default?.() ?? []), ...(slots.footer?.() ?? [])]));
    return renderToString(app);
  };
  const html = await renderPanel();
  assert.match(html, /自动切换账号/);
  assert.doesNotMatch(html, /accounts-banner__desc/, '顶部策略栏不应再重复常驻说明段落');
  assert.doesNotMatch(html, /最近结果：/, '顶部策略栏不再显示最近结果横幅，切换记录统一归右栏');
  assert.match(html, /accounts-banner is-compact/, '有切换记录但无报错时顶部策略栏应保持紧凑单行');
  assert.match(html, /class="accounts-layout"/);
  assert.match(html, /class="accounts-main"/);
  assert.match(html, /class="accounts-aside"/);
  const accountRegion = html.slice(html.indexOf('accounts-layout'));
  assert.doesNotMatch(accountRegion, /accounts-relay__watermark/, '下方厂商账号卡不放 logo 半透明水印');
  for (const key of ['chatgpt', 'opencode', 'minimaxCn', 'opendesign']) {
    assert.equal(
      (html.match(new RegExp(`accounts-relay__watermark--${key}`, 'g')) || []).length,
      1,
      `仅上方接力卡带 ${key} 水印`,
    );
  }
  assert.match(html, /class="card accounts-history"/);
  assert.match(html, /切换记录/);
  assert.match(html, /用量达到阈值，已提前切换/);
  assert.match(html, /mmcn-1 → mmcn-2/);
  assert.match(html, /14:32:38/);
  assert.match(html, /仅 ChatGPT 自动切换就绪，其余服务商暂不支持自动同步/);
  assert.match(html, /a\*\*\*@example\.com/);
  assert.match(html, /冷却中/);
  assert.match(html, /解除冷却/);
  assert.match(html, /sk-…a9f2/);
  assert.match(html, /aria-label="将 a\*\*\*@example\.com 上移"/);
  assert.match(html, /aria-label="允许 主号 参与自动切换"/);
  assert.doesNotMatch(html, /aria-label="将 主号 上移"/, '单账号不应渲染无效排序箭头');
  assert.match(html, /accounts-row__auto-label[^>]*>自动</, '行内自动切换开关应带「自动」文字标签');
  assert.doesNotMatch(html, /使用中/, '激活行已展示「当前生效」标签，右侧不再重复渲染禁用态「使用中」按钮');
  assert.match(html, /导入为首个账号/);
  assert.match(html, /凭据冲突已暂停自动切换/);
  assert.match(html, /按用量提前切换/);
  assert.match(html, /默认 80%/);
  assert.match(html, /aria-label="5 小时额度已用百分比阈值"/);
  assert.equal((html.match(/aria-label="5 小时额度已用百分比阈值"/g) || []).length, 2, '仅已开启用量保护的厂商显示阈值输入');
  assert.match(html, /aria-label="7 天额度已用百分比阈值"/);
  assert.match(html, /aria-label="周额度已用百分比阈值"/);
  assert.doesNotMatch(html, /OpenDesign 5 小时额度已用百分比阈值/, 'OpenDesign 未开启用量保护时不渲染阈值');
  assert.doesNotMatch(html, /OpenDesign 周额度已用百分比阈值/);
  assert.match(html, /备用号/);
  assert.match(html, /aria-label="修改 备用号 的别名"/);
  assert.match(html, /MiniMax（国内站）/);
  assert.match(html, /minimax-cn/);
  assert.match(html, /国内主号/);
  assert.match(html, /sk-…mm99/);
  assert.match(html, /aria-label="按用量提前切换 MiniMax（国内站）账号"/);
  assert.match(html, /aria-label="允许 国内主号 参与自动切换"/);
  assert.match(html, /MiniMax Token Plan 5h \/ 周限额，按量 Key 自动跳过/);
  assert.match(html, /检测到工作台当前正在使用未纳管的 MiniMax（国内站）Key/);
  assert.match(html, /凭据冲突已暂停自动切换：MINIMAX_CN_API_KEY 冲突/);
  assert.match(html, /2\/2 个账号/);
  assert.match(html, /1\/2 个账号/);
  assert.match(html, /连接 OpenDesign/);
  assert.match(html, /尚未连接 OpenDesign 订阅/);
  const odDialogHtml = await renderPanel({}, {
    odLogin: { open: true, starting: false, flowId: 'dev-1', userCode: 'ABC123', activationUrl: 'https://open-design.ai/cloud/cli/activate', error: '', expiresAtMs: 0, pollIntervalMs: 2000 },
  });
  assert.match(odDialogHtml, /ABC123/);
  assert.match(odDialogHtml, /Control Key 仅调用只读额度接口/);
  const odErrorHtml = await renderPanel({}, {
    odLogin: { open: true, starting: false, flowId: '', userCode: '', activationUrl: '', error: 'OpenDesign 授权被拒绝', expiresAtMs: 0, pollIntervalMs: 2000 },
  });
  assert.match(odErrorHtml, /OpenDesign 授权被拒绝/);
  assert.match(html, /title="每个厂商最多配置 2 个账号，请先移除现有账号后再添加"/);
  assert.match(html, /跨厂商接力/);
  assert.match(html, /aria-label="跨厂商接力"/);
  assert.match(html, /当前内核不支持跨厂商接力，请更新内核后再开启/);
  assert.equal((html.match(/未配置，不参与接力/g) || []).length, 4, '默认四个厂商都未配置模型');
  assert.match(html, /模型目录不可用/, '目录缺失时显示禁用占位而不是手输输入框');
  assert.doesNotMatch(html, /placeholder="模型 ID"/);
  const unsupportedRelaySwitch = html.match(/<el-switch(?=[^>]*aria-label="跨厂商接力")[^>]*>/)?.[0] ?? '';
  assert.match(unsupportedRelaySwitch, /\sdisabled/, '当前内核缺少 relay 能力时应禁用接力开关');

  const relayHtml = await renderPanel({
    instances: [{ instance: 'dsh/default', kernelRequestFinish: true, pluginHandshake: true, relay: true }],
    relay: {
      enabled: true,
      order: ['opencode', 'chatgpt', 'minimaxCn', 'opendesign'],
      targets: {
        opencode: { route: 'opencode-go', model: 'm1', reasoningEffort: 'high' },
        chatgpt: { route: 'xlink-openai-chatgpt', model: 'gpt-5', reasoningEffort: 'high' },
        opendesign: { route: 'xlink-opendesign', model: 'deepseek-v4.1-flash', reasoningEffort: 'off' },
      },
      providers: {
        chatgpt: { catalogOk: true, catalogReason: '' },
        opencode: { catalogOk: false, catalogReason: '模型不在目录' },
        minimaxCn: { catalogOk: true, catalogReason: '' },
        opendesign: { catalogOk: true, catalogReason: '' },
      },
      catalogs: {
        'opencode-go': [{
          id: 'm1',
          name: '模型一',
          efforts: [{ id: 'low', name: '低' }, { id: 'high', name: '高' }],
          defaultEffort: 'high',
        }],
        'xlink-openai-chatgpt': [{
          id: 'gpt-5',
          name: 'GPT-5',
          efforts: [{ id: 'high', name: '高' }],
          defaultEffort: 'high',
        }],
        'xlink-opendesign': [{
          id: 'deepseek-v4.1-flash',
          name: 'DeepSeek V4.1 Flash 1214',
          efforts: [{ id: 'off', name: 'Off' }, { id: 'high', name: 'High' }],
          defaultEffort: 'off',
        }],
      },
    },
    history: [{ at: Date.now(), provider: 'chatgpt', from: 'chatgpt', to: 'opencode', reason: 'relay-switched' }],
  });
  const relaySwitch = relayHtml.match(/<el-switch(?=[^>]*aria-label="跨厂商接力")[^>]*>/)?.[0] ?? '';
  assert.match(relaySwitch, /model-value="true"/);
  assert.doesNotMatch(relaySwitch, /\sdisabled/);
  assert.doesNotMatch(relayHtml, /当前内核不支持跨厂商接力/);
  const relayStart = relayHtml.indexOf('accounts-relay__flow');
  const relayEnd = relayHtml.indexOf('accounts-layout', relayStart);
  const relayList = relayStart >= 0 ? relayHtml.slice(relayStart, relayEnd > relayStart ? relayEnd : undefined) : '';
  assert.ok(relayList.includes('OpenCode'));
  assert.ok(relayList.indexOf('OpenCode') < relayList.indexOf('ChatGPT'));
  assert.ok(relayList.indexOf('ChatGPT') < relayList.indexOf('MiniMax-cn'), '接力厂商按 relay.order 渲染');
  assert.doesNotMatch(relayList, /MiniMax（国内站）/, '接力区显示 MiniMax-cn');
  assert.doesNotMatch(relayHtml, /可用账号/, '接力卡片不显示账号可用数');
  assert.match(relayHtml, /accounts-relay__flow/);
  assert.match(relayHtml, /data-provider="opencode"/, '卡片携带厂商 key 供指针拖动命中');
  assert.doesNotMatch(relayHtml, /draggable="true"/, '不依赖 Tauri WebView 会拦截的 HTML5 drag/drop');
  assert.match(relayHtml, /accounts-relay__watermark--opencode/);
  assert.match(relayHtml, /accounts-relay__watermark--chatgpt/);
  assert.match(relayHtml, /accounts-relay__watermark--opendesign/);
  assert.doesNotMatch(relayHtml, /accounts-relay__logo-img/, '标志不再挤在卡头，改为半透明水印');
  assert.match(relayHtml, /aria-label="交换 OpenCode 与 ChatGPT的接力顺序"/);
  assert.match(relayHtml, /aria-label="交换 ChatGPT 与 MiniMax-cn的接力顺序"/);
  assert.match(relayHtml, /--relay-card-width/, '卡片宽度由所选模型文本自适应');
  assert.doesNotMatch(relayHtml, /将接力 OpenCode 上移/);
  assert.match(relayHtml, /目录校验失败/);
  assert.match(relayHtml, /title="模型不在目录"/);
  assert.doesNotMatch(relayHtml, /aria-label="OpenCode 接力路由"/, 'OpenCode 路由固定为 opencode-go，不再给路线下拉');
  assert.doesNotMatch(relayHtml, /label="opencode"/);
  assert.match(relayHtml, /aria-label="OpenCode 接力模型"/);
  assert.match(relayHtml, /aria-label="OpenCode 思考档位"/);
  assert.match(relayHtml, /label="模型一"/);
  assert.match(relayHtml, /label="GPT-5"/);
  assert.match(relayHtml, /label="低"/);
  assert.equal((relayHtml.match(/label="高（默认）"/g) || []).length, 2, '默认档位应标记 defaultEffort');
  assert.equal((relayHtml.match(/未配置，不参与接力/g) || []).length, 1, '已配置厂商不再显示未配置提示');
  assert.ok(relayList.includes('OpenDesign'), '接力列表展示 OpenDesign');
  assert.match(relayHtml, /aria-label="OpenDesign 接力模型"/);
  assert.match(relayHtml, /aria-label="OpenDesign 思考档位"/);
  assert.match(relayHtml, /label="DeepSeek V4\.1 Flash 1214"/);
  assert.match(relayHtml, /label="Off（默认）"/);
  assert.match(relayHtml, /label="High"/);
  assert.match(relayHtml, /额度用尽，已跨厂商接力/);
  assert.match(relayHtml, /ChatGPT 额度用尽，已接力到 OpenCode/);
  assert.match(relayHtml, /accounts-history-dot is-ok/);

  const emptyHistoryHtml = await renderPanel({ history: [], lastResult: null, readError: '', error: '', lastError: '' });
  assert.match(emptyHistoryHtml, /accounts-banner is-compact/, '无结果与告警时策略栏应进入紧凑单行模式');
  assert.match(emptyHistoryHtml, /暂无切换记录/, '无切换记录时右栏应显示空态提示');
  const rowSwitch = (source, label) =>
    source.match(new RegExp(`<el-switch(?=[^>]*aria-label="允许 ${label} 参与自动切换")[^>]*>`))?.[0] ?? '';
  assert.match(rowSwitch(html, '国内主号'), /model-value="true"/, '全局自动切换开启时行内开关显示为开启');
  const globalOffHtml = await renderPanel({ enabled: false });
  for (const label of ['备用号', '主号', '国内主号']) {
    const off = rowSwitch(globalOffHtml, label);
    assert.match(off, /model-value="false"/, `全局自动切换关闭时 ${label} 的行内开关不应显示为开启`);
    assert.match(off, /\sdisabled/, `全局自动切换关闭时 ${label} 的行内开关应禁用`);
  }
  assert.match(globalOffHtml, /title="需先开启上方自动切换"/, '全局自动切换关闭时行内开关应说明原因');
  assert.match(readFileSync('ui/src/accounts/AccountsPanel.vue', 'utf8'),
    /return `已用 \$\{raw\.replaceAll\(' 已用 ', ' '\)\}`/,
    '行内额度文本应精简重复的「已用」');
  const panelSource = readFileSync('ui/src/accounts/AccountsPanel.vue', 'utf8');
  assert.match(panelSource, /@pointerdown=/);
  assert.match(panelSource, /window\.addEventListener\('pointermove'/);
  assert.match(panelSource, /elementFromPoint/);
  assert.doesNotMatch(panelSource, /draggable="true"|@dragstart=|@drop=/, 'HTML5 拖拽在 WebView2 原生拖动接管下不可用');
  assert.match(panelSource, /\.accounts-relay__watermark \{[^}]*left: 40%[^}]*height: 86%[^}]*opacity: 0\.22/);
  assert.doesNotMatch(panelSource, /\.accounts-relay__watermark \{[^}]*transform:/, '水印不靠 transform 居中，避免 SVG 合成发虚');
  assert.match(panelSource, /html\.dark \.accounts-relay__watermark \{\s+opacity: 0\.28/);
  assert.match(panelSource, /relayCardWidthFor\(/);
  assert.match(panelSource, /openai-logo-dark\.svg/);
  assert.match(panelSource, /opencode-logo-dark\.svg/);
  assert.match(panelSource, /swapRelayOrder\(provider/);
  assert.doesNotMatch(panelSource, /placeholder="模型 ID"/, '模型必须来自目录下拉，不再手输');
  assert.doesNotMatch(panelSource, /onRelayFieldChange/, '手输字段处理应删除');
  assert.doesNotMatch(panelSource, /relayRouteOptions|onRelayRouteChange/, 'OpenCode 固定 opencode-go，不再提供路由选择');

  for (const provider of ['chatgpt', 'opencode', 'minimaxCn']) {
    const data = emptyDashboard();
    data[provider].readError = '钥匙串不可用';
    invoke = async () => data;
    await loadAccounts();
    const failed = await renderPanel({ [provider]: accountsStore[provider] });
    assert.match(failed, /凭据库读取失败.*钥匙串不可用/);
    assert.doesNotMatch(failed, /尚未添加|0 个账号/);
    assert.match(failed, provider === 'chatgpt' ? /sk-…a9f2/ : /example\.com/);
  }
  invoke = async () => emptyDashboard();
  await loadAccounts();
  assert.equal(accountsStore.opencode.readError, null);
  assert.equal(accountsStore.minimaxCn.readError, null);
});

test('MiniMax-CN 卡片独立用量保护、添加、切换、移除、重命名、导入与冲突清理接线', async (t) => {
  const icons = ['ArrowDown', 'ArrowUp', 'EditPen', 'InfoFilled', 'Plus', 'Refresh', 'User'];
  const iconsStub = 'const Icon = () => null;\n' + icons.map((name) => `export const ${name} = Icon;`).join('\n') + '\n';
  const stubs = {
    '/ui/src/store.js': 'export function openHarnessWindow() {}\n',
    '/ui/src/shell/notify.js': 'export async function confirmDialog() { return true; }\nexport function openExternalLink() {}\nexport function formatActionError(a, b) { return String(b || a); }\nexport function toastActionError() {}\n',
  };
  const hook = registerHooks({
    load(url, context, next) {
      const path = url.replaceAll('\\', '/');
      if (path.endsWith('.vue')) {
        const { descriptor } = parse(readFileSync(new URL(url), 'utf8'), { filename: url });
        return {
          format: 'module',
          shortCircuit: true,
          source: compileScript(descriptor, { id: url, inlineTemplate: true }).content,
        };
      }
      if (path.includes('@element-plus/icons-vue')) {
        return { format: 'module', shortCircuit: true, source: iconsStub };
      }
      for (const [suffix, source] of Object.entries(stubs)) {
        if (path.endsWith(suffix)) return { format: 'module', shortCircuit: true, source };
      }
      return next(url, context);
    },
  });
  t.after(() => hook.deregister());

  const Panel = (await import('../src/accounts/AccountsPanel.vue')).default;
  const create = (tag, text) => ({ tag, text, children: [], props: {} });
  const remove = (node) => {
    if (!node.parent) return;
    node.parent.children.splice(node.parent.children.indexOf(node), 1);
    node.parent = null;
  };
  const renderer = Vue.createRenderer({
    createElement: create,
    createText: (text) => create(null, text),
    createComment: () => create(null),
    insert(node, parent, anchor) {
      remove(node);
      parent.children.splice(anchor ? parent.children.indexOf(anchor) : parent.children.length, 0, node);
      node.parent = parent;
    },
    remove,
    parentNode: (node) => node.parent,
    nextSibling: (node) => node.parent?.children[node.parent.children.indexOf(node) + 1],
    setText: (node, text) => { node.text = text; },
    setElementText: (node, text) => { node.text = text; node.children = []; },
    patchProp: (node, name, _, value) => { node.props[name] = value; },
  });
  const root = create('root');
  const app = renderer.createApp({ render: () => Vue.h(Panel) });
  for (const tag of [
    'el-icon', 'el-button', 'el-input', 'el-select', 'el-option', 'el-switch',
    'el-tag', 'el-tooltip', 'el-alert', 'el-input-number',
  ]) {
    const control = (attrs, { slots }) => Vue.h(tag, attrs, slots.default?.());
    control.inheritAttrs = false;
    app.component(tag, control);
  }
  const dialog = (attrs, { slots }) => (attrs.modelValue ?? attrs['model-value'])
    ? Vue.h('el-dialog', attrs, [...(slots.default?.() ?? []), ...(slots.footer?.() ?? [])])
    : null;
  dialog.inheritAttrs = false;
  app.component('el-dialog', dialog);
  app.mount(root);
  t.after(() => app.unmount());

  const settle = () => new Promise((resolve) => setImmediate(resolve));
  const walk = (node) => [node, ...node.children.flatMap(walk)];
  const textOf = (node) => walk(node).map((item) => item.text ?? '').join('');
  const buttonWith = (label, index = 0) => walk(root)
    .filter((node) => node.tag === 'el-button' && textOf(node).includes(label))[index];

  const calls = [];
  const makeDashboard = (overrides = {}) => ({
    ...emptyDashboard(),
    minimaxCnUsageGuard: { enabled: false, fiveHourPercent: 80, sevenDayPercent: 80 },
    minimaxCn: {
      activeId: 'mmcn-1',
      conflict: '国内站冲突',
      unmanagedKeyPresent: true,
      accounts: [
        { id: 'mmcn-1', label: '国内主号', maskedKey: 'sk-…9999', active: true, paused: false, cooldownUntil: null },
        { id: 'mmcn-2', label: '国内备用', maskedKey: 'sk-…8888', active: false, paused: false, cooldownUntil: null },
      ],
      ...overrides.minimaxCn,
    },
    ...(overrides.minimaxCnUsageGuard ? { minimaxCnUsageGuard: overrides.minimaxCnUsageGuard } : {}),
  });
  let dashboard = makeDashboard();
  invoke = async (command, args) => {
    calls.push([command, args]);
    if (command === 'openai_account_status') {
      return { phase: 'signed-out', email: null, lastError: null, accountCount: 0 };
    }
    if (command === 'key_account_add') {
      return makeDashboard({
        minimaxCn: {
          activeId: 'mmcn-1',
          conflict: null,
          unmanagedKeyPresent: false,
          accounts: [
            { id: 'mmcn-1', label: '国内主号', maskedKey: 'sk-…9999', active: true, paused: false, cooldownUntil: null },
            { id: 'mmcn-new', label: args.label, maskedKey: 'sk-…7777', active: false, paused: false, cooldownUntil: null },
          ],
        },
      });
    }
    if (command === 'account_switch_set_usage_guard') {
      dashboard = makeDashboard({
        minimaxCnUsageGuard: {
          enabled: args.enabled,
          fiveHourPercent: args.fiveHourPercent,
          sevenDayPercent: args.sevenDayPercent,
        },
      });
      return dashboard;
    }
    if (command === 'account_switch_clear_conflict') {
      dashboard = makeDashboard({ minimaxCn: { ...dashboard.minimaxCn, conflict: null } });
      return dashboard;
    }
    if (command === 'opendesign_login_start') {
      return {
        flowId: 'dev-1',
        userCode: 'ABC123',
        activationUrl: 'https://open-design.ai/cloud/cli/activate?deviceId=dev-1&userCode=ABC123',
        expiresAtMs: Date.now() + 60_000,
        pollIntervalMs: 60_000,
      };
    }
    if (command === 'opendesign_login_cancel') return {};
    return dashboard;
  };

  await loadAccounts();
  await Vue.nextTick();
  assert.match(textOf(root), /MiniMax（国内站）/);
  assert.match(textOf(root), /国内主号/);
  assert.match(textOf(root), /检测到工作台正在使用未导入的 MiniMax（国内站）Key/);
  assert.match(textOf(root), /凭据冲突已暂停自动切换：国内站冲突/);

  // 独立用量保护开关与阈值按 minimax_cn 保存
  const miniThreshold = () => walk(root).filter((node) => node.tag === 'el-input-number'
    && node.props['aria-label'] === '5 小时额度已用百分比阈值').at(-1);
  assert.equal(walk(root).filter((node) => node.tag === 'el-input-number').length, 0, '关闭用量保护时默认隐藏阈值输入');
  const miniGuard = walk(root).find((node) => node.tag === 'el-switch'
    && node.props['aria-label'] === '按用量提前切换 MiniMax（国内站）账号');
  await miniGuard.props.onChange(true);
  await settle();
  await Vue.nextTick();
  assert.ok(miniThreshold(), '开启用量保护后才显示阈值输入');
  assert.ok(calls.some(([cmd, args]) => cmd === 'account_switch_set_usage_guard'
    && args?.provider === 'minimax_cn' && args.enabled === true
    && args.fiveHourPercent === 80 && args.sevenDayPercent === 80));
  await miniThreshold().props.onChange(65);
  await settle();
  await Vue.nextTick();
  assert.ok(calls.some(([cmd, args]) => cmd === 'account_switch_set_usage_guard'
    && args?.provider === 'minimax_cn' && args.enabled === true
    && args.fiveHourPercent === 65 && args.sevenDayPercent === 80));

  // 导入当前 Key 与冲突清理都带 provider minimax_cn
  await buttonWith('导入为首个账号').props.onClick();
  await settle();
  await Vue.nextTick();
  assert.ok(calls.some(([cmd, args]) => cmd === 'key_account_import_current' && args?.provider === 'minimax_cn'));
  await buttonWith('重新检测').props.onClick();
  await settle();
  await Vue.nextTick();
  assert.ok(calls.some(([cmd, args]) => cmd === 'account_switch_clear_conflict' && args?.provider === 'minimax_cn'));

  // 切换 / 移除 / 重命名
  await buttonWith('切换').props.onClick();
  await settle();
  await Vue.nextTick();
  assert.ok(calls.some(([cmd, args]) => cmd === 'key_account_switch'
    && args?.provider === 'minimax_cn' && args.id === 'mmcn-2'));
  const removeBtn = buttonWith('移除');
  await removeBtn.props.onClick();
  await settle();
  await Vue.nextTick();
  assert.ok(calls.some(([cmd, args]) => cmd === 'key_account_remove'
    && args?.provider === 'minimax_cn' && args.id === 'mmcn-1'));
  const renameButton = walk(root).find((node) => node.tag === 'el-button'
    && node.props['aria-label'] === '修改 国内主号 的别名');
  await renameButton.props.onClick();
  await Vue.nextTick();
  const renameDialog = walk(root).find((node) => node.tag === 'el-dialog');
  const renameInputs = walk(renameDialog).filter((node) => node.tag === 'el-input');
  renameInputs.at(-1).props['onUpdate:modelValue']('国内主号改名');
  await Vue.nextTick();
  await buttonWith('保存').props.onClick();
  await settle();
  await Vue.nextTick();
  assert.ok(calls.some(([cmd, args]) => cmd === 'account_switch_set_alias'
    && args?.provider === 'minimax_cn' && args.id === 'mmcn-1' && args.alias === '国内主号改名'));

  // 添加弹窗动态标题/说明/占位符，提交带 provider minimax_cn
  await buttonWith('添加 Key', 1).props.onClick();
  await Vue.nextTick();
  const addDialog = walk(root).find((node) => node.tag === 'el-dialog');
  assert.equal(addDialog?.props.title, '添加 MiniMax（国内站）API Key');
  assert.match(textOf(root), /支持 MiniMax 国内站套餐（5h \/ 周限额）或按量 API Key/);
  const addInputs = walk(addDialog).filter((node) => node.tag === 'el-input');
  addInputs[0].props['onUpdate:modelValue']('国内新号');
  addInputs[1].props['onUpdate:modelValue']('sk-mm-new-7777');
  await Vue.nextTick();
  await buttonWith('保存').props.onClick();
  await settle();
  await Vue.nextTick();
  assert.ok(calls.some(([cmd, args]) => cmd === 'key_account_add'
    && args?.provider === 'minimax_cn' && args.label === '国内新号' && args.apiKey === 'sk-mm-new-7777'));

  // OpenDesign「连接」走 vela 设备码弹窗，展示 userCode，取消会通知后端清理待定登录。
  const connectBtn = buttonWith('连接 OpenDesign');
  assert.ok(connectBtn, 'OpenDesign 卡片提供「连接 OpenDesign」按钮');
  await connectBtn.props.onClick();
  await settle();
  await Vue.nextTick();
  assert.match(textOf(root), /ABC123/);
  assert.ok(calls.some(([cmd]) => cmd === 'opendesign_login_start'));
  const odCancelBtn = buttonWith('取消');
  assert.ok(odCancelBtn, 'OpenDesign 登录弹窗提供取消按钮');
  await odCancelBtn.props.onClick();
  await settle();
  await Vue.nextTick();
  assert.ok(calls.some(([cmd, args]) => cmd === 'opendesign_login_cancel' && args?.flowId === 'dev-1'));
});
