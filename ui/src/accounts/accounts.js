// AI 账号管理与自动切换状态。这里不读取、保存或返回任何令牌 / 明文 Key。
import { reactive, ref } from 'vue';
import { invoke, listen } from '../shell/bridge.js';

export const pendingUsageTab = ref(null);

export function openAccountsTab(store) {
  pendingUsageTab.value = 'accounts';
  if (store) store.activePanel = 'usage';
}

const defaultKeySection = () => ({
  readError: null,
  activeId: null,
  conflict: null,
  unmanagedKeyPresent: false,
  accounts: [],
});

const defaultUsageGuard = () => ({ enabled: false, fiveHourPercent: 80, sevenDayPercent: 80 });

export const accountsStore = reactive({
  loading: false,
  busy: false,
  error: '',
  readError: '',
  enabled: false,
  instances: [],
  lastResult: null,
  history: [],
  authorizing: false,
  lastError: '',
  usageGuard: defaultUsageGuard(),
  minimaxCnUsageGuard: defaultUsageGuard(),
  chatgpt: { readError: null, activeId: null, accounts: [] },
  opencode: defaultKeySection(),
  minimaxCn: defaultKeySection(),
});

let readRevision = 0;
let pendingAction = null;
const accountFollowers = new Set();

function flushPendingAccountRefresh() {
  if (accountsStore.busy) return;
  let pending = false;
  for (const follower of accountFollowers) {
    if (follower.disposed) {
      accountFollowers.delete(follower);
      continue;
    }
    if (follower.pendingRefresh) {
      follower.pendingRefresh = false;
      pending = true;
    }
  }
  if (pending) void loadAccounts();
}

function normalizeUsageGuard(guard) {
  return {
    enabled: guard?.enabled === true,
    fiveHourPercent: Number.isInteger(guard?.fiveHourPercent) ? guard.fiveHourPercent : 80,
    sevenDayPercent: Number.isInteger(guard?.sevenDayPercent) ? guard.sevenDayPercent : 80,
  };
}

function normalizeKeySection(section) {
  return {
    readError: section?.readError ?? null,
    activeId: section?.activeId ?? null,
    conflict: section?.conflict ?? null,
    unmanagedKeyPresent: Boolean(section?.unmanagedKeyPresent),
    accounts: Array.isArray(section?.accounts) ? section.accounts : [],
  };
}

function applyDashboard(data) {
  accountsStore.enabled = Boolean(data?.enabled);
  accountsStore.instances = Array.isArray(data?.instances) ? data.instances : [];
  accountsStore.lastResult = data?.lastResult ?? null;
  accountsStore.history = Array.isArray(data?.history)
    ? data.history
    : (data?.lastResult ? [data.lastResult] : []);
  accountsStore.usageGuard = normalizeUsageGuard(data?.usageGuard);
  accountsStore.minimaxCnUsageGuard = normalizeUsageGuard(data?.minimaxCnUsageGuard);
  accountsStore.chatgpt = {
    readError: data?.chatgpt?.readError ?? null,
    activeId: data?.chatgpt?.activeId ?? null,
    accounts: Array.isArray(data?.chatgpt?.accounts) ? data.chatgpt.accounts : [],
  };
  accountsStore.opencode = normalizeKeySection(data?.opencode);
  accountsStore.minimaxCn = normalizeKeySection(data?.minimaxCn);
}

function applyStatus(status) {
  if (!status) return;
  // AccountsView 用 authorizing 布尔字段，AccountStatus 用 phase 字符串。
  accountsStore.authorizing = typeof status.authorizing === 'boolean'
    ? status.authorizing
    : status.phase === 'authorizing';
  accountsStore.lastError = status.lastError || '';
}

export async function loadAccounts() {
  const ticket = ++readRevision;
  accountsStore.loading = true;
  try {
    // 重新挂载时等前一个动作落定，避免读取尚未提交的状态。
    if (pendingAction) await pendingAction;
    if (ticket !== readRevision) return;
    const [dashboard, status] = await Promise.all([
      invoke('account_switch_state_get'),
      invoke('openai_account_status').catch(() => null),
    ]);
    if (ticket !== readRevision) return;
    applyDashboard(dashboard);
    if (status) applyStatus(status);
    accountsStore.readError = '';
  } catch (error) {
    if (ticket === readRevision) {
      accountsStore.readError = `读取账号状态失败：${error}；请重试或查看日志`;
    }
  } finally {
    if (ticket === readRevision) accountsStore.loading = false;
  }
}

function runAction(label, fn, apply) {
  if (accountsStore.busy) return;
  ++readRevision;
  accountsStore.loading = false;
  accountsStore.busy = true;
  accountsStore.error = '';
  pendingAction = (async () => {
    try {
      const data = await fn();
      if (data) apply(data);
      return data;
    } catch (error) {
      accountsStore.error = `${label}失败：${error}；请重试或查看日志`;
    } finally {
      pendingAction = null;
      accountsStore.busy = false;
      flushPendingAccountRefresh();
    }
  })();
  return pendingAction;
}

const runDashboardAction = (label, fn) => runAction(label, fn, applyDashboard);
const runChatgptStatusAction = (label, fn) => runAction(label, fn, applyStatus);

export const setAutoSwitchEnabled = (enabled) =>
  runDashboardAction('切换自动开关', () => invoke('account_switch_set_enabled', { enabled }));

export const setProviderOrder = (provider, ids) =>
  runDashboardAction('调整顺序', () => invoke('account_switch_set_order', { provider, ids }));

export const setAccountPaused = (provider, id, paused) =>
  runDashboardAction('更新暂停状态', () => invoke('account_switch_set_paused', { provider, id, paused }));

export const clearAccountCooldown = (provider, id) =>
  runDashboardAction('解除冷却', () => invoke('account_switch_clear_cooldown', { provider, id }));

export const clearKeyConflict = (provider) =>
  runDashboardAction('重新检测', () => invoke('account_switch_clear_conflict', { provider }));

export const clearOpencodeConflict = () => clearKeyConflict('opencode');

export const setUsageGuard = (provider, enabled, fiveHourPercent, sevenDayPercent) =>
  runDashboardAction('更新用量切换阈值', () =>
    invoke('account_switch_set_usage_guard', { provider, enabled, fiveHourPercent, sevenDayPercent }));

export const setAccountAlias = (provider, id, alias) =>
  runDashboardAction('修改别名', () => invoke('account_switch_set_alias', { provider, id, alias }));

export const addChatgptAccount = () =>
  runChatgptStatusAction('添加账号', () => invoke('openai_authorize_start'));

export const cancelChatgptAuthorize = () =>
  runChatgptStatusAction('取消登录', () => invoke('openai_authorize_cancel'));

export const reauthChatgptAccount = (sub) =>
  runChatgptStatusAction('重新登录', () => invoke('openai_account_reauth_start', { sub }));

async function runChatgptStatusActionAndReload(label, fn) {
  if (accountsStore.busy) return;
  const res = await runChatgptStatusAction(label, fn);
  await loadAccounts();
  return res;
}

export const switchChatgptAccount = (sub) =>
  runChatgptStatusActionAndReload('切换账号', () => invoke('openai_account_switch', { sub }));

export const removeChatgptAccount = (sub) =>
  runChatgptStatusActionAndReload('移除账号', () => invoke('openai_account_remove', { sub }));

export const refreshChatgptCatalog = () =>
  runChatgptStatusAction('刷新模型列表', () => invoke('openai_catalog_refresh'));

export const logoutAllChatgpt = (expectedAccountCount) =>
  runChatgptStatusActionAndReload('全部退出', () =>
    invoke('openai_logout', { expectedAccountCount }));

const KEY_PROVIDER_LABELS = {
  opencode: 'OpenCode',
  minimax_cn: 'MiniMax-CN',
};

function keyProviderLabel(provider) {
  return KEY_PROVIDER_LABELS[provider] || provider;
}

export const addKeyAccount = (provider, label, apiKey) =>
  runDashboardAction(`添加 ${keyProviderLabel(provider)} Key`, () =>
    invoke('key_account_add', { provider, label, apiKey }));

export const switchKeyAccount = (provider, id) =>
  runDashboardAction(`切换 ${keyProviderLabel(provider)} 账号`, () =>
    invoke('key_account_switch', { provider, id }));

export const removeKeyAccount = (provider, id) =>
  runDashboardAction(`移除 ${keyProviderLabel(provider)} 账号`, () =>
    invoke('key_account_remove', { provider, id }));

export const importCurrentKey = (provider) =>
  runDashboardAction(`导入 ${keyProviderLabel(provider)} 当前 Key`, () =>
    invoke('key_account_import_current', { provider }));

export const addOpencodeAccount = (label, apiKey) =>
  addKeyAccount('opencode', label, apiKey);

export const switchOpencodeAccount = (id) => switchKeyAccount('opencode', id);

export const removeOpencodeAccount = (id) => removeKeyAccount('opencode', id);

export const importCurrentOpencodeKey = () => importCurrentKey('opencode');

export function followAccounts() {
  const follower = { disposed: false, pendingRefresh: false };
  accountFollowers.add(follower);
  const offs = [];
  const refresh = () => {
    if (follower.disposed) return;
    if (accountsStore.busy) {
      follower.pendingRefresh = true;
      return;
    }
    return loadAccounts();
  };
  for (const event of ['openai-account-changed', 'account-switch-changed']) {
    listen(event, refresh)
      .then((off) => {
        if (follower.disposed) off?.();
        else offs.push(off);
      })
      .catch(() => {
        // 监听异常不阻断面板展示，用户可点刷新。
      });
  }
  loadAccounts();
  return () => {
    if (follower.disposed) return;
    follower.disposed = true;
    accountFollowers.delete(follower);
    for (const off of offs) off?.();
    ++readRevision;
    accountsStore.loading = false;
  };
}
