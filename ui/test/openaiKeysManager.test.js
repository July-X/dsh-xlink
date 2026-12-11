import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import { runInNewContext } from 'node:vm';

const src = (name) => readFileSync(fileURLToPath(new URL('../src/plugins/' + name, import.meta.url)), 'utf8');

test('首次配置在同一个动作里启停；取消和停机失败不会启用，启动失败只重试启动', async () => {
  const storeSource = readFileSync(new URL('../src/store.js', import.meta.url), 'utf8');
  const start = storeSource.slice(storeSource.indexOf('export function startWorkbench'), storeSource.indexOf('export async function stopWorkbench')).replace('export ', '');
  const actions = src('openaiKeys.js');
  const prepare = actions.slice(actions.indexOf('export function prepareOpenaiKeys'), actions.indexOf('function rpc')).replace('export ', '');
  const plugin = { id: 'openai-keys', requestedEnabled: false };
  const store = { view: { kernel: { running: false } }, starting: false };
  const calls = [];
  let running, confirmed, failure;
  const noop = () => {};
  const run = runInNewContext(start + prepare + 'prepareOpenaiKeys', {
    store,
    withLoading: (_key, task) => task(),
    withExclusive: (task) => task(),
    confirmDialog: async () => { calls.push('confirm'); return confirmed; },
    progress: { resetLog: noop, set: noop, hide: noop, fail: (message) => calls.push(message) },
    makeChannel: noop, clearLiveEvents: noop, setLastRunId: noop, toastSuccess: noop,
    toastActionError: noop, showLogs: noop, lastRunning: null,
    refreshAll: async () => { store.view.kernel.running = running; },
    invoke: async (command) => { calls.push(command); },
    ipcCall: async (command) => {
      calls.push(command);
      if (command === failure) throw new Error('操作失败');
      if (command === 'get_status') return { kernel: { running } };
      if (command === 'stop_kernel') running = false;
      if (command === 'start_kernel') return { running: running = true };
    },
    setBuiltinEnabled: async () => {
      calls.push('enable');
      if (failure === 'enable') throw new Error('操作失败');
      plugin.requestedEnabled = true;
    },
    loadBuiltinStatus: noop,
  });

  running = true;
  confirmed = false;
  assert.equal(await run(plugin), false);
  assert.deepEqual(calls.splice(0), ['get_status', 'confirm']);

  confirmed = true;
  failure = 'stop_kernel';
  assert.equal(await run(plugin), false);
  assert.deepEqual(calls.splice(0), ['get_status', 'confirm', 'stop_kernel', '停止工作台失败：操作失败']);
  assert.equal(plugin.requestedEnabled, false);

  failure = 'start_kernel';
  assert.equal(await run(plugin), false);
  assert.deepEqual(calls.splice(0), ['get_status', 'confirm', 'stop_kernel', 'enable', 'start_kernel', '启动失败：操作失败']);
  assert.equal(plugin.requestedEnabled, true);

  failure = undefined;
  assert.equal(await run(plugin), true);
  assert.deepEqual(calls.splice(0), ['start_kernel', 'resolve_harness_url']);
  assert.equal(await run(plugin), true);
  assert.deepEqual(calls.splice(0), []);

  plugin.requestedEnabled = false;
  running = false;
  failure = 'enable';
  assert.equal(await run(plugin), false);
  assert.deepEqual(calls.splice(0), ['get_status', 'enable', '启用插件失败：操作失败']);
  failure = undefined;
  assert.equal(await run(plugin), true);
  assert.deepEqual(calls, ['get_status', 'enable', 'start_kernel', 'resolve_harness_url']);
});

test('OpenAI Key 的组织/Key/Admin 管理入口在壳插件页', () => {
  const panel = src('PluginsPanel.vue');
  assert.match(panel, /import OpenaiKeysManager from '\.\/OpenaiKeysManager\.vue'/);
  assert.match(panel, /<OpenaiKeysManager v-model="openaiKeysOpen" \/>/);
  assert.match(panel, /builtin\.id === 'openai-keys'/);
  assert.match(panel, /if \(await prepareOpenaiKeys\(builtin\)\) openaiKeysOpen\.value = true/);
  assert.match(panel, /@click="openOpenaiKeys\(builtin\)"[^>]*>[^<]*启用并配置/);
  assert.match(src('OpenaiKeysManager.vue'), /@click="openHarnessWindow">去工作台配置 OpenAI 模型/);
});

test('管理对话框先添加组织，再绑定对话 Key，最后才提示 Admin key 和用量', () => {
  const dialog = src('OpenaiKeysManager.vue');
  const template = dialog.slice(dialog.indexOf('<template>'));
  const org = template.indexOf('添加组织');
  const key = template.indexOf('绑定 Key');
  const admin = template.indexOf('Admin key · 查用量');
  const billing = template.indexOf('API 只给到组织级的费用和 Token');
  const usage = template.indexOf('本月费用');
  assert.ok(org >= 0 && key > org, '组织入口必须早于对话 Key 绑定');
  assert.ok(admin > key, 'Admin key 必须在对话 Key 之后出现');
  assert.ok(billing < admin, '费用口径说明放在弹窗顶部');
  assert.ok(usage > admin, '用量统计必须在 Admin key 之后');
  assert.match(dialog, /v-if="accountKeys\(account\.id\)\.length > 0"/);
  assert.match(dialog, /addOpenaiKey\(/);
  assert.match(dialog, /setOpenaiAdminKey\(/);
  assert.match(dialog, /loadOpenaiBilling\(/);
});

test('管理对话框尺寸不随内容变化，窄窗/缩放时在内部滚动', () => {
  const dialog = src('OpenaiKeysManager.vue');
  assert.match(dialog, /align-center/);
  assert.match(dialog, /width="min\(860px, calc\(100vw - 32px\)\)"/);
  assert.match(dialog, /:global\(\.el-dialog\.ok-dialog\)\s*\{[^}]*; height: min\(\d+px, calc\(100dvh - \d+px\)\)/);
  const body = dialog.match(/:global\(\.ok-dialog > \.el-dialog__body\)\s*\{([^}]+)\}/)?.[1] ?? '';
  assert.match(body, /overflow-y: auto/);
  assert.match(body, /min-height: 0/);
  assert.match(body, /scrollbar-gutter: stable/);
  assert.match(dialog, /@media \(max-width: 720px\)/);
});

test('外部凭据预览压缩长掩码，保留已有前缀和末尾辨识字符', async () => {
  // openaiKeys.js 加载桌面桥时会读取 window；这里只测纯展示格式。
  globalThis.window = {};
  try {
    const { formatOpenaiKeyMask } = await import('../src/plugins/openaiKeys.js');
    assert.equal(formatOpenaiKeyMask('sk-proj-' + '•'.repeat(256) + 'ABCD'), 'sk-proj-…ABCD');
    assert.equal(formatOpenaiKeyMask('••••'), '…');
    assert.equal(formatOpenaiKeyMask('sk-…1234'), 'sk-…1234');
  } finally {
    delete globalThis.window;
  }
});

test('组织用独立卡片；Admin key 未绑定时默认折叠', () => {
  const dialog = src('OpenaiKeysManager.vue');
  assert.match(dialog, /border-radius: 8px/);
  assert.match(dialog, /background: var\(--surface-subtle\)/);
  assert.match(dialog, /const adminOpen = reactive/);
  assert.match(dialog, /adminOpen\[account\.id\] = true/);
  assert.match(dialog, /v-if="!hasAdmin\(account\) && adminOpen\[account\.id\]"/);
});

test('对话框由内核按钮带着 true 首次挂载时也会立即读取状态', () => {
  const dialog = src('OpenaiKeysManager.vue');
  assert.match(dialog, /watch\([\s\S]*?\{ immediate: true \}/);
});

test('刷新用量是局部刷新：保留旧快照，只在按钮上转 loading', () => {
  const dialog = src('OpenaiKeysManager.vue');
  assert.match(dialog, /const previous = billing\[accountId\]/);
  assert.match(dialog, /refresh && previous \? \{ \.\.\.previous, loading: true \}/);
  assert.match(dialog, /function hasBillingSnapshot\(accountId\)/);
  assert.match(dialog, /billing\[account\.id\]\?\.loading && !hasBillingSnapshot\(account\.id\)/);
});

test('按最近使用时间筛选用量表，并保持紧凑的卡片密度', () => {
  const dialog = src('OpenaiKeysManager.vue');
  assert.match(dialog, /const recentFilter = ref\('all'\)/);
  assert.match(dialog, /最近 30 天/);
  assert.match(dialog, /visibleRows\(account\.id\)/);
  assert.match(dialog, /--el-component-size: 30px/);
  assert.match(dialog, /<details v-if="visibleRows\(account\.id\)\.length" class="openai-keys-details">/);
  assert.doesNotMatch(dialog, /<details[^>]*\bopen\b/);
  assert.match(dialog, /API 只给到组织级的费用和 Token/);
});

test('内核未运行时给出启动当前内核的入口，而不是死路', () => {
  const dialog = src('OpenaiKeysManager.vue');
  const store = readFileSync(fileURLToPath(new URL('../src/store.js', import.meta.url)), 'utf8');
  assert.match(dialog, /工作台还没有打开/);
  assert.match(dialog, /startHostAndLoad/);
  assert.match(dialog, /启动当前内核并管理/);
  assert.match(dialog, /startWorkbench/);
  assert.match(dialog, /openWindow: false/);
  assert.match(store, /resolve_harness_url/);
});

test('管理动作只经 Tauri 的 openai_keys_rpc，不在前端存 Key', () => {
  const actions = src('openaiKeys.js');
  assert.match(actions, /invoke\('openai_keys_rpc'/);
  assert.match(actions, /rpc\('addAccount'/);
  assert.match(actions, /rpc\('renameAccount', \{ accountId, label \}\)/);
  assert.match(actions, /rpc\('addKey'/);
  assert.match(actions, /rpc\('setAdminKey'/);
  assert.doesNotMatch(actions, /localStorage/);
  assert.doesNotMatch(actions, /sessionStorage/);
});

test('工作台“打开管理面板”会切到插件页并直接打开 OpenAI Key 管理', () => {
  const client = readFileSync(
    fileURLToPath(new URL('../../plugins/openai-keys/client/client.js', import.meta.url)),
    'utf8',
  );
  const app = readFileSync(fileURLToPath(new URL('../src/App.vue', import.meta.url)), 'utf8');
  const panel = src('PluginsPanel.vue');
  assert.match(client, /invoke\("open_openai_keys_manager"\)/);
  assert.match(app, /open-openai-keys-manager/);
  assert.match(app, /store\.activePanel = 'plugins'/);
  assert.match(app, /openaiKeysRequested\.value = true/);
  assert.match(panel, /watch\(openaiKeysRequested/);
  assert.match(panel, /openaiKeysOpen\.value = true/);
});

test('刷新当前组织的 Key 状态不会丢掉另一个组织正在加载的用量', async () => {
  const dialog = src('OpenaiKeysManager.vue');
  const selection = dialog.slice(dialog.indexOf('function selectAccount'), dialog.indexOf('function onOrgTabKeydown'));
  const loading = dialog.slice(dialog.indexOf('async function loadBilling'), dialog.indexOf('async function run('));
  const accounts = [{ id: 'A', adminKeyConfigured: true }, { id: 'B', adminKeyConfigured: true }];
  const selectedAccountId = { value: 'A' };
  const billing = {};
  const pending = new Map();
  const { selectAccount, load } = runInNewContext(
    'let loadSeq = 0;\n' + selection + loading + '\n({selectAccount, load})',
    {
      accounts: { value: accounts }, selectedAccountId, billing,
      hasAdmin: (account) => account.adminKeyConfigured,
      selectedAccount: { get value() { return accounts.find((account) => account.id === selectedAccountId.value); } },
      visible: { value: true }, loading: {}, refreshing: {}, error: {}, view: { value: {} },
      syncSelectedAccount() {}, loadOpenaiKeys: async () => ({}),
      loadOpenaiBilling: (id) => new Promise((resolve) => pending.set(id, resolve)),
    },
  );

  selectAccount('B');
  selectAccount('A');
  await load();
  pending.get('A')({ available: true, totalCost: 5 });
  pending.get('B')({ available: true, totalCost: 7 });
  await new Promise((resolve) => setImmediate(resolve));
  pending.delete('B');
  selectAccount('B');
  assert.equal(billing.B.loading, false);
  assert.equal(billing.B.totalCost, 7);
  assert.equal(pending.has('B'), false);
});

test('管理面板支持直接切换生效 Key 与恢复原 Key，破坏性动作带二次确认', () => {
  const dialog = src('OpenaiKeysManager.vue');
  const actions = src('openaiKeys.js');
  assert.match(actions, /export function restoreOriginalOpenaiKey\(/);
  assert.match(actions, /rpc\('restoreOriginal'\)/);
  assert.match(dialog, /async function selectKey\(key\)/);
  assert.match(dialog, /设为生效/);
  assert.match(dialog, /async function restoreOriginal\(/);
  assert.match(dialog, /恢复原 Key/);
  assert.match(dialog, /@confirm="removeAccount\(account\)"/);
  assert.match(dialog, /@confirm="clearAdmin\(account\)"/);
  assert.match(dialog, /@confirm="restoreOriginal"/);
});

test('顶部展示固定引用并引导配置模型和切换 Key，不提供引用编辑', () => {
  const dialog = src('OpenaiKeysManager.vue');
  const template = dialog.slice(dialog.indexOf('<template>'), dialog.indexOf('<style')).replace(/<!--[\s\S]*?-->/g, '');
  assert.match(template, /固定引用[\s\S]*?\{\{ view\.targetRef \}\}/);
  assert.match(template, /设置 → 模型 → 第三方模型提供商」选\s*<code[^>]*>openai<\/code>/);
  assert.match(template, /设置 → OpenAI API Key」选好 Key，回会话里用 OpenAI 模型/);
  assert.doesNotMatch(template, /修改引用|保存引用|v-model="target/);
  assert.doesNotMatch(src('openaiKeys.js'), /rpc\('setTargetRef'/);
});

test('切组织页签不挪动顶部状态块：固定引用固定占第二行，定位按钮不再挤动它', () => {
  const dialog = src('OpenaiKeysManager.vue');
  // 状态行改成竖排：当前生效一行、固定引用一行。「定位」按钮只在别的组织时出现，
  // 但它不再参与行的换行判断，所以整块的位置和高度在页签之间保持不变。
  assert.match(dialog, /class="ok-row ok-status-row"/);
  assert.match(dialog, /\.ok-status-row \{[^}]*flex-direction: column/);
});

test('已有 Key 组织的绑定表单默认折叠', () => {
  const dialog = src('OpenaiKeysManager.vue');
  assert.match(dialog, /const keyFormOpen = reactive\(\{\}\)/);
  assert.match(dialog, /function isKeyFormVisible\(accountId\)/);
  assert.match(dialog, /return accountKeys\(accountId\)\.length === 0 \|\| keyFormOpen\[accountId\] === true/);
  assert.match(dialog, /v-if="isKeyFormVisible\(account\.id\)" class="ok-form-box"/);
});

test('多个组织采用 Tab 页签切换并按选中组织按需读取账单', () => {
  const dialog = src('OpenaiKeysManager.vue');
  assert.match(dialog, /const selectedAccountId = ref\(''\)/);
  assert.match(dialog, /const visibleAccounts = computed/);
  assert.match(dialog, /role="tablist"/);
  assert.match(dialog, /role="tab"/);
  assert.match(dialog, /role="tabpanel"/);
  assert.match(dialog, /v-for="account in visibleAccounts"/);
  assert.match(dialog, /function selectAccount\(accountId\)/);
  assert.match(dialog, /selectedAccountId\.value = added\.accountId/);
});

test('打开管理弹窗不自动查询用量，只显示上次成功快照并保留失败前数据', () => {
  const dialog = src('OpenaiKeysManager.vue');
  const load = dialog.slice(dialog.indexOf('async function load()'), dialog.indexOf('async function run('));
  assert.match(load, /next\.billingSnapshots/);
  assert.doesNotMatch(load, /loadBilling\(/);
  assert.match(src('openaiKeys.js'), /rpc\('state', \{ billingSnapshots: true \}\)/);
  // 刷新失败时保留上一次数字，只把错误单独显示。
  assert.match(dialog, /result\.error && previous\?\.available/);
  assert.match(dialog, /还没有读取这个组织的用量/);
});

test('弹窗打开时用主机快照填充用量且不发请求；刷新限流时旧数字还在', async () => {
  const dialog = src('OpenaiKeysManager.vue');
  const body = dialog.slice(dialog.indexOf('async function loadBilling'), dialog.indexOf('async function run('));
  const accounts = [{ id: 'A', adminKeyConfigured: true }];
  const billing = {};
  const calls = [];
  let resolveBilling;
  let rejectBilling;
  const { load, loadBilling } = runInNewContext(
    'let loadSeq = 0;\n' + body + '\n({load, loadBilling})',
    {
      accounts: { value: accounts },
      selectedAccountId: { value: 'A' },
      billing,
      visible: { value: true },
      loading: {}, refreshing: {}, error: {},
      view: { value: null },
      loadOpenaiKeys: async () => ({
        accounts,
        billingSnapshots: { A: { totalCost: 3, rows: [{ cost: 3 }], fetchedAt: '2026-12-11T00:00:00Z' } },
      }),
      loadOpenaiBilling: (id, refresh) => {
        calls.push([id, refresh]);
        return new Promise((resolve, reject) => { resolveBilling = resolve; rejectBilling = reject; });
      },
      syncSelectedAccount() {},
      hasAdmin: (account) => account.adminKeyConfigured,
    },
  );

  await load();
  assert.deepEqual(calls, []);
  assert.equal(billing.A.totalCost, 3);
  assert.equal(billing.A.rows.length, 1);

  const pending = loadBilling('A', true);
  assert.deepEqual(calls, [['A', true]]);
  resolveBilling({ available: true, error: { code: 'rate_limited', message: '限流' } });
  await pending;
  assert.equal(billing.A.totalCost, 3);
  assert.equal(billing.A.loading, false);
  assert.equal(billing.A.error.code, 'rate_limited');

  const failed = loadBilling('A', true);
  rejectBilling(new Error('工作台断线'));
  await failed;
  assert.equal(billing.A.totalCost, 3);
  assert.equal(billing.A.error.code, 'rpc_failed');
});

test('绑第一把按组织计数自动生效：别的组织已有 Key 时也算第一把', async () => {
  const dialog = src('OpenaiKeysManager.vue');
  const body = dialog.slice(dialog.indexOf('async function bindKey'), dialog.indexOf('async function selectKey'));
  const calls = [];
  const { bindKey } = runInNewContext(
    body + '\n({bindKey})',
    {
      keyValue: { A: 'sk-test-12345678' },
      keyLabel: { A: '' },
      keyFormOpen: { A: false },
      view: { value: null },
      addOpenaiKey: async (accountId) => {
        calls.push(['add', accountId]);
        return {
          keyId: 'key-new',
          state: {
            target: { writable: true },
            // 另一个组织已经有一把：总数是 2，但这个组织这把是第一把。
            keys: [{ id: 'key-old', accountId: 'B' }, { id: 'key-new', accountId: 'A' }],
          },
        };
      },
      activateOpenaiKey: async (keyId) => {
        calls.push(['activate', keyId]);
        return { activeKeyId: keyId };
      },
      toastSuccess() {},
      run: async (_key, action) => { await action(); },
    },
  );

  await bindKey({ id: 'A' });
  assert.deepEqual(calls, [['add', 'A'], ['activate', 'key-new']], '这个组织的第一把要自动生效');
  assert.match(dialog, /当前凭据引用只读，暂时不能设为生效/, '凭据只读时文案要改口');
});

test('查询作废时显示原因，不显示成「还没有读取这个组织的用量」', async () => {
  const dialog = src('OpenaiKeysManager.vue');
  const body = dialog.slice(dialog.indexOf('async function loadBilling'), dialog.indexOf('async function run('));
  const accounts = [{ id: 'A', adminKeyConfigured: true }];
  const billing = {};
  let resolveBilling;
  const { loadBilling } = runInNewContext(
    'let loadSeq = 0;\n' + body + '\n({loadBilling})',
    {
      accounts: { value: accounts },
      selectedAccountId: { value: 'A' },
      billing,
      visible: { value: true },
      loading: {}, refreshing: {}, error: {},
      view: { value: null },
      loadOpenaiBilling: () => new Promise((resolve) => { resolveBilling = resolve; }),
      syncSelectedAccount() {},
      hasAdmin: (account) => account.adminKeyConfigured,
    },
  );

  const pending = loadBilling('A', true);
  resolveBilling({ available: false, reason: 'billing_changed', error: { code: 'billing_changed', message: '组织配置变了' } });
  await pending;
  assert.equal(billing.A.error.code, 'billing_changed', '作废原因要显示成错误');
  assert.notEqual(billing.A.available, true);
  // 空态那段只在「没有错误」时出现：有错误时不能再说「还没有读取」。
  assert.match(dialog, /v-else-if="!billing\[account\.id\]\?\.loading && !billing\[account\.id\]\?\.error"/);
});

test('首次刷新失败且没有上次数字时不显示成 0 美元', async () => {
  const dialog = src('OpenaiKeysManager.vue');
  const body = dialog.slice(dialog.indexOf('async function loadBilling'), dialog.indexOf('async function run('));
  const accounts = [{ id: 'A', adminKeyConfigured: true }];
  const billing = {};
  let rejectBilling;
  const { loadBilling } = runInNewContext(
    'let loadSeq = 0;\n' + body + '\n({loadBilling})',
    {
      accounts: { value: accounts },
      selectedAccountId: { value: 'A' },
      billing,
      visible: { value: true },
      loading: {}, refreshing: {}, error: {},
      view: { value: null },
      loadOpenaiBilling: () => new Promise((resolve, reject) => { rejectBilling = reject; }),
      syncSelectedAccount() {},
      hasAdmin: (account) => account.adminKeyConfigured,
    },
  );

  const failed = loadBilling('A', true);
  rejectBilling(new Error('工作台断线'));
  await failed;
  assert.notEqual(billing.A.available, true, '没有上次数字时不能标成可用，否则界面画成 0.00 美元');
  assert.equal(billing.A.error.code, 'rpc_failed');
});
