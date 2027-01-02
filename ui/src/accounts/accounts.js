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

export const RELAY_PROVIDERS = ['chatgpt', 'opencode', 'minimaxCn', 'opendesign'];
export const RELAY_DEFAULT_ROUTES = {
  chatgpt: 'xlink-openai-chatgpt',
  opencode: 'opencode-go',
  minimaxCn: 'minimax-cn',
  opendesign: 'xlink-opendesign',
};

export const defaultRelay = () => ({
  enabled: false,
  order: [...RELAY_PROVIDERS],
  targets: {},
  providers: {
    chatgpt: { catalogOk: true, catalogReason: '' },
    opencode: { catalogOk: true, catalogReason: '' },
    minimaxCn: { catalogOk: true, catalogReason: '' },
    opendesign: { catalogOk: true, catalogReason: '' },
  },
  catalogs: {},
});

export function relayDefaultEffort(model) {
  if (typeof model?.defaultEffort === 'string' && model.defaultEffort) return model.defaultEffort;
  const first = Array.isArray(model?.efforts)
    ? model.efforts.find((effort) => typeof effort?.id === 'string' && effort.id)
    : null;
  return first ? first.id : '';
}

function relayTextUnits(text) {
  let units = 0;
  for (const ch of String(text || '')) {
    units += (ch.codePointAt(0) ?? 0) > 0xff ? 2 : 1;
  }
  return units;
}

/// 接力卡片的宽度随当前选中文本自适应：长模型名不截断，短名称保持紧凑。
export function relayCardWidthFor(modelLabel, hasSelection = false, effortLabel = '') {
  let units = relayTextUnits(modelLabel) + (hasSelection ? 2.5 : 0);
  if (effortLabel) units = Math.max(units, relayTextUnits(effortLabel) + 2);
  const width = Math.round(78 + units * 6.6);
  return `${Math.max(168, Math.min(300, width))}px`;
}

function normalizeRelayOrder(order) {
  const result = [];
  if (Array.isArray(order)) {
    for (const key of order) {
      if (RELAY_PROVIDERS.includes(key) && !result.includes(key)) result.push(key);
    }
  }
  for (const key of RELAY_PROVIDERS) {
    if (!result.includes(key)) result.push(key);
  }
  return result;
}

function normalizeRelayTarget(key, target) {
  if (!target || typeof target !== 'object') return null;
  const model = typeof target.model === 'string' ? target.model.trim() : '';
  // 每个厂商的接力路由固定（OpenCode 只接 opencode-go 订阅）；旧状态里的
  // opencode Zen 路由在这里归一到 opencode-go。
  const route = RELAY_DEFAULT_ROUTES[key] || '';
  if (!model || !route) return null;
  const reasoningEffort = typeof target.reasoningEffort === 'string' && target.reasoningEffort.trim()
    ? target.reasoningEffort.trim()
    : undefined;
  return { route, model, ...(reasoningEffort ? { reasoningEffort } : {}) };
}

function normalizeRelayProvider(info) {
  return {
    catalogOk: info?.catalogOk !== false,
    catalogReason: typeof info?.catalogReason === 'string' ? info.catalogReason : '',
  };
}

/// 把接力顺序里的 `source` 移到 `target` 前/后；与账号状态无关。
export function moveRelayProvider(order, source, target, side = 'before') {
  const next = Array.isArray(order) ? order.slice() : [];
  if (!source || !target || source === target) return next;
  const from = next.indexOf(source);
  const to = next.indexOf(target);
  if (from < 0 || to < 0) return next;
  next.splice(from, 1);
  const anchor = next.indexOf(target);
  next.splice(anchor + (side === 'after' ? 1 : 0), 0, source);
  return next;
}

/// 点击两张卡片之间的连线：交换相邻厂商的顺序。
export function swapRelayProviders(order, left, right) {
  const next = Array.isArray(order) ? order.slice() : [];
  const i = next.indexOf(left);
  const j = next.indexOf(right);
  if (i < 0 || j < 0 || i === j) return next;
  [next[i], next[j]] = [next[j], next[i]];
  return next;
}

export function normalizeRelay(relay) {
  const targets = {};
  const providers = {};
  for (const key of RELAY_PROVIDERS) {
    const target = normalizeRelayTarget(key, relay?.targets?.[key]);
    if (target) targets[key] = target;
    providers[key] = normalizeRelayProvider(relay?.providers?.[key]);
  }
  const catalogs = {};
  if (relay?.catalogs && typeof relay.catalogs === 'object') {
    for (const [route, models] of Object.entries(relay.catalogs)) {
      if (Array.isArray(models)) catalogs[route] = models;
    }
  }
  return {
    enabled: relay?.enabled === true,
    order: normalizeRelayOrder(relay?.order),
    targets,
    providers,
    catalogs,
  };
}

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
  opendesignUsageGuard: defaultUsageGuard(),
  relay: defaultRelay(),
  chatgpt: { readError: null, activeId: null, accounts: [] },
  opencode: defaultKeySection(),
  minimaxCn: defaultKeySection(),
  opendesign: defaultKeySection(),
});

let readRevision = 0;
let pendingAction = null;
let relayOrderRevision = 0;
let relayOrderSaveChain = Promise.resolve();
let relayOrderSaved = null;
let relayOrderInFlight = 0;
// 本地改序和保存链每次落定时自增。读取/动作发起时记下它，返回时对不上就说明顺序快照
// 可能是改序前或保存前的旧值；同时保存链在途期间到达的顺序一律不接受。
let relayOrderEpoch = 0;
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

function applyDashboard(data, relayEpoch = relayOrderEpoch) {
  accountsStore.enabled = Boolean(data?.enabled);
  accountsStore.instances = Array.isArray(data?.instances) ? data.instances : [];
  accountsStore.lastResult = data?.lastResult ?? null;
  accountsStore.history = Array.isArray(data?.history)
    ? data.history
    : (data?.lastResult ? [data.lastResult] : []);
  accountsStore.usageGuard = normalizeUsageGuard(data?.usageGuard);
  accountsStore.minimaxCnUsageGuard = normalizeUsageGuard(data?.minimaxCnUsageGuard);
  accountsStore.opendesignUsageGuard = normalizeUsageGuard(data?.opendesignUsageGuard);
  const relay = normalizeRelay(data?.relay);
  if (relayOrderInFlight > 0 || relayEpoch !== relayOrderEpoch) {
    // 保存链在途，或快照发起后顺序发生过本地改动/保存落定：只保留本地顺序，其余账号数据照常应用。
    relay.order = accountsStore.relay ? accountsStore.relay.order.slice() : relay.order;
  } else {
    relayOrderSaved = relay.order.slice();
  }
  accountsStore.relay = relay;
  accountsStore.chatgpt = {
    readError: data?.chatgpt?.readError ?? null,
    activeId: data?.chatgpt?.activeId ?? null,
    accounts: Array.isArray(data?.chatgpt?.accounts) ? data.chatgpt.accounts : [],
  };
  accountsStore.opencode = normalizeKeySection(data?.opencode);
  accountsStore.minimaxCn = normalizeKeySection(data?.minimaxCn);
  accountsStore.opendesign = normalizeKeySection(data?.opendesign);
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
  const relayEpoch = relayOrderEpoch;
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
    applyDashboard(dashboard, relayEpoch);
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
  const relayEpoch = relayOrderEpoch;
  accountsStore.loading = false;
  accountsStore.busy = true;
  accountsStore.error = '';
  pendingAction = (async () => {
    try {
      const data = await fn();
      if (data) apply(data, relayEpoch);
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

export const setRelay = (enabled, order, targets) =>
  runDashboardAction('更新跨厂商接力', () =>
    invoke('account_switch_set_relay', { enabled, order, targets }));

/// 接力顺序先本地生效，再通过轻量命令后台串行落盘；连续交换只落盘最后一次。
/// 失败时回滚到最后一次确认保存的顺序，不走会等待完整 dashboard 的 busy 流程。
/// 不改 readRevision：进行中的读取仍要应用账号等其它数据，只有旧顺序由 relayOrderEpoch 拦下。
export function setRelayOrder(order) {
  const next = Array.isArray(order) ? order.slice() : [];
  if (!accountsStore.relay) return Promise.resolve(next);
  const initialFallback = relayOrderSaved
    ? relayOrderSaved.slice()
    : accountsStore.relay.order.slice();
  accountsStore.relay.order = next;
  relayOrderEpoch += 1;
  const revision = ++relayOrderRevision;
  relayOrderInFlight += 1;
  relayOrderSaveChain = relayOrderSaveChain.catch(() => {}).then(async () => {
    try {
      if (revision !== relayOrderRevision) return;
      try {
        const saved = await invoke('account_switch_set_relay_order', { order: next });
        const normalized = Array.isArray(saved) ? saved : next;
        relayOrderSaved = normalized.slice();
        if (revision === relayOrderRevision && accountsStore.relay) {
          accountsStore.relay.order = normalized;
          accountsStore.error = '';
        }
      } catch (error) {
        if (revision === relayOrderRevision && accountsStore.relay) {
          accountsStore.relay.order = relayOrderSaved
            ? relayOrderSaved.slice()
            : initialFallback;
          accountsStore.error = `更新跨厂商接力失败：${error}；请重试或查看日志`;
        }
      }
    } finally {
      relayOrderInFlight -= 1;
      relayOrderEpoch += 1;
    }
  });
  return relayOrderSaveChain;
}

// OpenDesign vela 设备码登录：开始返回 userCode/授权页，轮询成功时后端已落盘账号。
export const startOpendesignLogin = () => invoke('opendesign_login_start');
export const pollOpendesignLogin = (flowId) => invoke('opendesign_login_poll', { flowId });
export const cancelOpendesignLogin = (flowId) =>
  flowId ? invoke('opendesign_login_cancel', { flowId }).catch(() => {}) : Promise.resolve();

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
  opendesign: 'OpenDesign',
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
