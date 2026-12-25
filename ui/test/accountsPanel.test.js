import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import * as Vue from 'vue';

const require = createRequire(import.meta.url);
const { parse } = require(require.resolve('@vue/compiler-sfc', { paths: [require.resolve('vue')] }));
const { compile } = require(require.resolve('@vue/compiler-dom', { paths: [require.resolve('vue')] }));
const { renderToString } = require(require.resolve('@vue/server-renderer', { paths: [require.resolve('vue')] }));

const emptyDashboard = () => ({
  enabled: false,
  usageGuard: { enabled: false, fiveHourPercent: 80, sevenDayPercent: 80 },
  instances: [],
  lastResult: null,
  chatgpt: { activeId: null, accounts: [] },
  opencode: { activeId: null, conflict: null, unmanagedKeyPresent: false, accounts: [] },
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
  setAccountAlias,
  setUsageGuard,
  logoutAllChatgpt,
  openAccountsTab,
  pendingUsageTab,
} = await import('../src/accounts/accounts.js');

test('openAccountsTab 切到用量页并标记 accounts 目标页签', () => {
  const store = { activePanel: 'plugins' };
  openAccountsTab(store);
  assert.equal(store.activePanel, 'usage');
  assert.equal(pendingUsageTab.value, 'accounts');
  pendingUsageTab.value = null;
});

test('accountsStore 加载 dashboard、切换自动开关及 OpenCode 操作', async () => {
  const calls = [];
  invoke = async (command, args) => {
    calls.push([command, args]);
    if (command === 'openai_account_status') {
      return { phase: 'authorized', email: 'a***@example.com', lastError: null, accountCount: 1 };
    }
    return {
      enabled: command === 'account_switch_set_enabled' ? args.enabled : false,
      usageGuard: command === 'account_switch_set_usage_guard'
        ? args
        : { enabled: false, fiveHourPercent: 80, sevenDayPercent: 80 },
      instances: [{ instance: 'dsh/default', kernelRequestFinish: true, pluginHandshake: true }],
      lastResult: null,
      chatgpt: {
        activeId: 'u1',
        accounts: [{ id: 'u1', email: 'a***@example.com', active: true, paused: false, cooldownUntil: null, reauthRequired: false }],
      },
      opencode: {
        activeId: command === 'opencode_account_switch' ? args.id : 'oc-1',
        conflict: null,
        unmanagedKeyPresent: false,
        accounts: [{ id: 'oc-1', label: '主号', maskedKey: 'sk-…1111', active: true, paused: false, cooldownUntil: null }],
      },
    };
  };

  await loadAccounts();
  assert.equal(accountsStore.chatgpt.accounts.length, 1);
  assert.equal(accountsStore.opencode.accounts.length, 1);

  await setAutoSwitchEnabled(true);
  assert.equal(accountsStore.enabled, true);

  await addOpencodeAccount('备用', 'sk-secret-2222');
  await switchOpencodeAccount('oc-1');
  await logoutAllChatgpt(3);
  await setUsageGuard(true, 75, 85);
  assert.deepEqual(accountsStore.usageGuard, { enabled: true, fiveHourPercent: 75, sevenDayPercent: 85 });
  await setAccountAlias('chatgpt', 'u1', '工作号');
  assert.ok(calls.some(([cmd]) => cmd === 'account_switch_set_enabled'));
  assert.ok(calls.some(([cmd]) => cmd === 'opencode_account_add'));
  assert.ok(calls.some(([cmd]) => cmd === 'opencode_account_switch'));
  assert.ok(calls.some(([cmd, args]) =>
    cmd === 'openai_logout' && args?.expectedAccountCount === 3));
  assert.ok(calls.some(([cmd, args]) =>
    cmd === 'account_switch_set_usage_guard'
      && args?.enabled === true && args.fiveHourPercent === 75 && args.sevenDayPercent === 85));
  assert.ok(calls.some(([cmd, args]) =>
    cmd === 'account_switch_set_alias'
      && args?.provider === 'chatgpt' && args.id === 'u1' && args.alias === '工作号'));
  assert.match(readFileSync('ui/src/accounts/AccountsPanel.vue', 'utf8'),
    /const count = accountsStore\.chatgpt\.accounts\.length[\s\S]*logoutAllChatgpt\(count\)/);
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

test('AccountsPanel 模板渲染策略卡、ChatGPT 与 OpenCode 分组及异常态', async () => {
  const { descriptor } = parse(readFileSync('ui/src/accounts/AccountsPanel.vue', 'utf8'));
  const { code } = compile(descriptor.template.content, {
    mode: 'function',
    prefixIdentifiers: true,
    isCustomElement: () => true,
  });
  const render = new Function('Vue', code)(Vue);

  const renderPanel = (sections = {}) => renderToString(
    Vue.createSSRApp({
      render,
      data: () => ({
        POLICY_TIP: 'tip',
        Refresh: 'Refresh',
        Plus: 'Plus',
        ArrowUp: 'ArrowUp',
        ArrowDown: 'ArrowDown',
        addOpencodeOpen: false,
        accountsStore: {
          loading: false,
          busy: false,
          enabled: true,
          usageGuard: { enabled: true, fiveHourPercent: 80, sevenDayPercent: 80 },
          instances: [{ instance: 'dsh/default', kernelRequestFinish: true, pluginHandshake: true, preStep: true, credentialsReady: false }],
          lastResult: { at: Date.now(), provider: 'chatgpt', reason: 'quota-switched' },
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
          ...sections,
        },
        instanceReady: (cap) => Boolean(cap.kernelRequestFinish && cap.pluginHandshake),
        formatResult: () => '14:22 · ChatGPT · 额度用尽，已自动切换',
        formatCooldown: () => '约 1h 后恢复',
        loadAccounts() {},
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
        setAccountPaused() {},
        importCurrentOpencodeKey() {},
        openHarnessWindow() {},
        clearOpencodeConflict() {},
        switchOpencodeAccount() {},
        onRemoveOpencode() {},
        onSubmitOpencode() {},
        EditPen: 'EditPen',
        renameOpen: false,
        renameTarget: null,
        renameAlias: '',
        chatLabel: (item) => item.alias || item.email || 'ChatGPT 账号',
        openRename() {},
        resetRename() {},
        submitRename() {},
        onUsageGuardToggle() {},
        onThresholdChange() {},
      }),
    })
  );
  const html = await renderPanel();
  assert.match(html, /自动切换账号/);
  assert.match(html, /仅 ChatGPT 自动切换就绪，OpenCode 缺少同步能力/);
  assert.match(html, /额度用尽，已自动切换/);
  assert.match(html, /a\*\*\*@example\.com/);
  assert.match(html, /冷却中/);
  assert.match(html, /解除冷却/);
  assert.match(html, /sk-…a9f2/);
  assert.match(html, /aria-label="将 a\*\*\*@example\.com 上移"/);
  assert.match(html, /aria-label="允许 主号 参与自动切换"/);
  assert.match(html, /导入为首个账号/);
  assert.match(html, /凭据冲突已暂停自动切换/);
  assert.match(html, /按用量提前切换/);
  assert.match(html, /默认 80%/);
  assert.match(html, /备用号/);
  assert.match(html, /aria-label="修改 备用号 的别名"/);
  for (const provider of ['chatgpt', 'opencode']) {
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
});
