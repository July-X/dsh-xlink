<script setup>
import { onMounted, onUnmounted, ref } from 'vue';
import { ArrowDown, ArrowUp, EditPen, InfoFilled, Plus, Refresh, User } from '@element-plus/icons-vue';
import { confirmDialog, openExternalLink } from '../shell/notify.js';
import { openHarnessWindow } from '../store.js';
import { loadSubscriptionSummary, providerLogo, refreshSubscription, subscription } from '../subscription/subscription.js';
import { formatAccountQuotaInline, formatProviderQuotaInline } from '../subscription/sessionQuotaStrip.js';
import AddOpencodeKeyDialog from './AddOpencodeKeyDialog.vue';
import {
  accountsStore,
  addChatgptAccount,
  addKeyAccount,
  cancelChatgptAuthorize,
  clearAccountCooldown,
  clearKeyConflict,
  followAccounts,
  importCurrentKey,
  loadAccounts,
  logoutAllChatgpt,
  moveRelayProvider,
  reauthChatgptAccount,
  refreshChatgptCatalog,
  removeChatgptAccount,
  removeKeyAccount,
  RELAY_DEFAULT_ROUTES,
  RELAY_PROVIDERS,
  relayCardWidthFor,
  relayDefaultEffort,
  setAccountAlias,
  setAccountPaused,
  setAutoSwitchEnabled,
  setProviderOrder,
  setRelay,
  setRelayOrder,
  setUsageGuard,
  swapRelayProviders,
  switchChatgptAccount,
  switchKeyAccount,
  startOpendesignLogin,
  pollOpendesignLogin,
  cancelOpendesignLogin,
} from './accounts.js';

const MAX_ACCOUNTS_PER_PROVIDER = 2;

const POLICY_TIP =
  '每个厂商最多配置 2 个账号。默认在请求遇到额度用尽时自动切换；开启「按用量提前切换」后，OpenCode、MiniMax 国内站与 OpenDesign 的当前号达到 5h / 7d（周）阈值就换到剩余额度最多的号，换过去的号用到额度用尽再换下一个。跨厂商接力默认关闭，开启后按顺序在额度用尽时接力到下一厂商的已配置模型；不自动改模型。';

const RELAY_TIP =
  '默认关闭。开启后，当前厂商模型额度用尽时按顺序接力到下一个已配置模型的厂商，任务结束回到环首第一个已配置模型的厂商；与账号池可用数无关，手动改模型后不再接力或切回。';

const REASON_LABELS = {
  'quota-switched': '额度用尽，已自动切换',
  'relay-switched': '额度用尽，已跨厂商接力',
  'no-other-account': '无其他可用账号',
  'all-paused': '其余账号已暂停自动切换',
  'all-cooling-down': '其余账号均在冷却中',
  'all-reauth-required': '其余账号需要重新登录',
  'credential-conflict': '凭据冲突，已暂停自动切换',
  'switch-failed': '切换账号失败，保留原账号',
  'state-save-failed': '状态保存失败，切换未完成',
  'usage-threshold-switched': '用量达到阈值，已提前切换',
  'manual-switched': '手动切换账号',
};

const PROVIDER_LABELS = {
  chatgpt: 'ChatGPT',
  opencode: 'OpenCode',
  minimax_cn: 'MiniMax-cn',
  minimaxCn: 'MiniMax-cn',
  opendesign: 'OpenDesign',
};

const RELAY_LOGO_IDS = {
  chatgpt: 'openai_codex',
  opencode: 'opencode_go',
  minimaxCn: 'minimax_cn',
  opendesign: 'opendesign',
};

const KEY_SECTIONS = [
  {
    key: 'opencode',
    provider: 'opencode',
    subscriptionId: 'opencode_go',
    watermarkKey: 'opencode',
    title: 'OpenCode',
    hint: '仅 OpenCode Go 订阅',
    addLabel: '添加 Key',
    guardStoreKey: 'usageGuard',
    guardScope: '仅 OpenCode · 需开启上方自动切换',
    guardAriaLabel: '按用量提前切换 OpenCode 账号',
    guardHint:
      '默认 80%。当前号达到阈值就换到剩余额度最多的号，换过去的号用到额度用尽再换下一个；查询失败时保留原账号。',
    thresholdLabels: ['5h ≥', '7d ≥'],
    emptyText: '尚未添加 OpenCode Go API Key。点击「添加 Key」加密保存，列表仅显示脱敏尾号。',
    unmanagedText: '检测到工作台正在使用未导入的 OpenCode Go Key',
    readErrorPrefix: 'OpenCode Go 凭据库读取失败，请刷新重试。',
    conflictPrefix: '凭据冲突已暂停自动切换',
    removeTitle: '移除 OpenCode Go Key',
    dialogTitle: '添加 OpenCode Go API Key',
    dialogDescription: '',
    labelPlaceholder: '例如：主工作区 / 备用号',
    keyPlaceholder: '输入后加密保存，不会回显明文',
  },
  {
    key: 'minimaxCn',
    provider: 'minimax_cn',
    subscriptionId: 'minimax_cn',
    watermarkKey: 'minimaxCn',
    title: 'MiniMax（国内站）',
    hint: '',
    addLabel: '添加 Key',
    guardStoreKey: 'minimaxCnUsageGuard',
    guardScope: '仅 MiniMax 国内站 · 需开启上方自动切换',
    guardAriaLabel: '按用量提前切换 MiniMax（国内站）账号',
    guardHint: '适用于 MiniMax 套餐（5h / 周限额），按量 Key 自动跳过。默认 80%；当前号达到阈值就换到剩余额度最多的号，换过去的号用到额度用尽再换下一个；查询失败时保留原账号。',
    thresholdLabels: ['5h ≥', '周 ≥'],
    emptyText:
      '尚未添加 MiniMax（国内站）API Key。点击「添加 Key」加密保存，列表仅显示脱敏尾号。',
    unmanagedText: '检测到工作台正在使用未导入的 MiniMax（国内站）Key',
    readErrorPrefix: 'MiniMax（国内站）凭据库读取失败，请刷新重试。',
    conflictPrefix: '凭据冲突已暂停自动切换',
    removeTitle: '移除 MiniMax（国内站）Key',
    dialogTitle: '添加 MiniMax（国内站）API Key',
    dialogDescription:
      '支持 MiniMax 国内站套餐（5h / 周限额）或按量 API Key；按量 Key 无法查询额度时不会影响正常对话。',
    labelPlaceholder: '例如：国内主号 / 备用号',
    keyPlaceholder: '输入后加密保存，不会回显明文',
  },
  {
    key: 'opendesign',
    provider: 'opendesign',
    subscriptionId: 'opendesign',
    watermarkKey: 'opendesign',
    title: 'OpenDesign',
    hint: 'vela 登录',
    addLabel: '连接 OpenDesign',
    guardStoreKey: 'opendesignUsageGuard',
    guardScope: '仅 OpenDesign · 需开启上方自动切换',
    guardAriaLabel: '按用量提前切换 OpenDesign 账号',
    guardHint:
      '默认 80%。Go 有 5h / 7d 窗口，Plus 及以上只有 7d；缺席窗口自动跳过。当前号达到阈值就换到剩余额度最多的号，查询失败时保留原账号。',
    thresholdLabels: ['5h ≥', '周 ≥'],
    emptyText:
      '尚未连接 OpenDesign 订阅。点击「连接 OpenDesign」走 vela 登录，授权后自动保存推理 Key 与额度凭据并加密存储。',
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

const keySections = KEY_SECTIONS;
const KEY_SECTION_BY_PROVIDER = Object.fromEntries(KEY_SECTIONS.map((section) => [section.provider, section]));

const addOpen = ref(false);
const addSection = ref(KEY_SECTIONS[0]);
const renameOpen = ref(false);
const renameTarget = ref(null);
const renameAlias = ref('');
const relayDragProvider = ref('');
const relayDropProvider = ref('');
const relayDropSide = ref('before');
const relayPointerDrag = {
  provider: '',
  pointerId: null,
  startX: 0,
  startY: 0,
  offsetX: 0,
  offsetY: 0,
  width: 0,
  height: 0,
  active: false,
  sourceEl: null,
  ghost: null,
};
const odLogin = ref({
  open: false,
  starting: false,
  flowId: '',
  userCode: '',
  activationUrl: '',
  error: '',
  expiresAtMs: 0,
  pollIntervalMs: 2000,
});
let odPollTimer = null;
let odDisposed = false;

function stopOpendesignPolling() {
  if (odPollTimer) {
    clearTimeout(odPollTimer);
    odPollTimer = null;
  }
}

function scheduleOpendesignPoll(delay) {
  stopOpendesignPolling();
  odPollTimer = setTimeout(() => {
    odPollTimer = null;
    void pollOpendesignLoginOnce();
  }, Math.max(1000, Number(delay) || 2000));
}

function cancelOpendesignLoginDialog() {
  stopOpendesignPolling();
  const flowId = odLogin.value.flowId;
  odLogin.value.flowId = '';
  odLogin.value.open = false;
  if (flowId) void cancelOpendesignLogin(flowId);
}

function onOpendesignDialogClosed() {
  stopOpendesignPolling();
  const flowId = odLogin.value.flowId;
  odLogin.value.flowId = '';
  if (flowId) void cancelOpendesignLogin(flowId);
  odLogin.value.error = '';
  odLogin.value.starting = false;
  odLogin.value.userCode = '';
  odLogin.value.activationUrl = '';
}

function odLoginErrorText(error) {
  const text = typeof error === 'string' ? error : error?.message || String(error);
  return text.replace(/^Error:\s*/, '') || 'OpenDesign 登录失败';
}

async function openOpendesignLogin() {
  if (odLogin.value.starting) return;
  stopOpendesignPolling();
  odLogin.value = {
    open: true,
    starting: true,
    flowId: '',
    userCode: '',
    activationUrl: '',
    error: '',
    expiresAtMs: 0,
    pollIntervalMs: 2000,
  };
  try {
    const res = await startOpendesignLogin();
    if (odDisposed) {
      if (res?.flowId) void cancelOpendesignLogin(res.flowId);
      return;
    }
    odLogin.value.flowId = res?.flowId || '';
    odLogin.value.userCode = res?.userCode || '';
    odLogin.value.activationUrl = res?.activationUrl || '';
    odLogin.value.expiresAtMs = Number(res?.expiresAtMs) || 0;
    odLogin.value.pollIntervalMs = Number(res?.pollIntervalMs) || 2000;
    if (!odLogin.value.flowId || !odLogin.value.userCode) {
      throw new Error('OpenDesign 登录响应缺少设备码');
    }
    scheduleOpendesignPoll(odLogin.value.pollIntervalMs);
  } catch (error) {
    odLogin.value.flowId = '';
    odLogin.value.error = odLoginErrorText(error);
  } finally {
    odLogin.value.starting = false;
  }
}

async function pollOpendesignLoginOnce() {
  const flowId = odLogin.value.flowId;
  if (!flowId) return;
  if (odLogin.value.expiresAtMs && Date.now() >= odLogin.value.expiresAtMs) {
    odLogin.value.flowId = '';
    stopOpendesignPolling();
    void cancelOpendesignLogin(flowId);
    odLogin.value.error = 'OpenDesign 授权已过期，请重新发起';
    return;
  }
  try {
    const res = await pollOpendesignLogin(flowId);
    if (odDisposed || odLogin.value.flowId !== flowId) return;
    if (res?.status === 'success') {
      odLogin.value.flowId = '';
      stopOpendesignPolling();
      odLogin.value.open = false;
      await loadAccounts();
      loadSubscriptionSummary();
      return;
    }
    scheduleOpendesignPoll(odLogin.value.pollIntervalMs);
  } catch (error) {
    if (odDisposed || odLogin.value.flowId !== flowId) return;
    odLogin.value.flowId = '';
    stopOpendesignPolling();
    odLogin.value.error = odLoginErrorText(error);
  }
}

let dispose;
onMounted(() => {
  odDisposed = false;
  dispose = followAccounts();
  loadSubscriptionSummary();
});
onUnmounted(() => {
  odDisposed = true;
  cleanupRelayPointerDrag();
  dispose?.();
  stopOpendesignPolling();
  const flowId = odLogin.value.flowId;
  if (flowId) void cancelOpendesignLogin(flowId);
});

function refreshAll() {
  loadAccounts();
  refreshSubscription();
}

function accountQuotaText(subscriptionId, item) {
  const provider = subscription.data?.providers?.find((entry) => entry.id === subscriptionId);
  if (!provider) return '';
  let raw = '';
  if (Array.isArray(provider.accounts) && provider.accounts.length > 0) {
    const matched = provider.accounts.find((entry) => entry.id === item.id);
    raw = formatAccountQuotaInline(subscriptionId, matched);
  } else {
    raw = item.active ? formatProviderQuotaInline(provider) : '';
  }
  if (!raw || !raw.includes(' 已用 ')) return raw;
  return `已用 ${raw.replaceAll(' 已用 ', ' ')}`;
}

function formatCooldown(untilMs) {
  const diff = Math.max(0, Number(untilMs) - Date.now());
  const mins = Math.ceil(diff / 60000);
  if (mins >= 60) {
    const h = Math.floor(mins / 60);
    const m = mins % 60;
    return m > 0 ? `约 ${h}h ${m}m 后恢复` : `约 ${h}h 后恢复`;
  }
  return `约 ${Math.max(1, mins)}m 后恢复`;
}

function instanceReady(cap) {
  return Boolean(cap?.kernelRequestFinish && cap?.pluginHandshake);
}

function formatResult(res) {
  if (!res) return '';
  const time = res.at ? new Date(res.at).toLocaleTimeString() : '';
  const provider = PROVIDER_LABELS[res.provider] || res.provider;
  const reason = REASON_LABELS[res.reason] || res.reason;
  return `${time} · ${provider} · ${reason}`;
}

function historyList() {
  if (Array.isArray(accountsStore.history) && accountsStore.history.length > 0) {
    return accountsStore.history;
  }
  return accountsStore.lastResult ? [accountsStore.lastResult] : [];
}

function historyTone(reason) {
  if (reason === 'quota-switched' || reason === 'usage-threshold-switched' || reason === 'relay-switched') return 'is-ok';
  if (reason === 'manual-switched') return 'is-manual';
  return 'is-warn';
}

function pad2(num) {
  return String(num).padStart(2, '0');
}

function formatHistoryTime(at) {
  if (!at) return '';
  const d = new Date(at);
  if (Number.isNaN(d.getTime())) return '';
  const now = new Date();
  const sameDay =
    d.getFullYear() === now.getFullYear()
    && d.getMonth() === now.getMonth()
    && d.getDate() === now.getDate();
  if (sameDay) {
    return `${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}`;
  }
  return `${d.getMonth() + 1}/${d.getDate()} ${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
}

function formatHistoryFullTime(at) {
  if (!at) return '';
  const d = new Date(at);
  return Number.isNaN(d.getTime()) ? '' : d.toLocaleString();
}

function resolveAccountDisplay(provider, id) {
  if (!id) return '';
  if (provider === 'chatgpt') {
    const found = accountsStore.chatgpt.accounts.find((entry) => entry.id === id);
    return found ? chatLabel(found) : '';
  }
  const section = KEY_SECTION_BY_PROVIDER[provider];
  if (!section) return '';
  const found = accountsStore[section.key]?.accounts?.find((entry) => entry.id === id);
  return found ? (found.label || found.maskedKey || '') : '';
}

function historyRoute(entry) {
  if (!entry) return '';
  if (entry.reason === 'relay-switched' && PROVIDER_LABELS[entry.from] && PROVIDER_LABELS[entry.to]) {
    return `${PROVIDER_LABELS[entry.from]} 额度用尽，已接力到 ${PROVIDER_LABELS[entry.to]}`;
  }
  const fromName = resolveAccountDisplay(entry.provider, entry.from);
  const toName = resolveAccountDisplay(entry.provider, entry.to);
  if (fromName && toName) return `${fromName} → ${toName}`;
  if (toName) return `→ ${toName}`;
  return '';
}

function chatLabel(item) {
  return item.alias || item.email || 'ChatGPT 账号';
}

function openAdd(section) {
  if (section.provider === 'opendesign') {
    void openOpendesignLogin();
    return;
  }
  addSection.value = section;
  addOpen.value = true;
}

function openRename(provider, item) {
  const isChatgpt = provider === 'chatgpt';
  const section = KEY_SECTION_BY_PROVIDER[provider];
  renameTarget.value = {
    provider,
    id: item.id,
    title: isChatgpt ? '修改 ChatGPT 账号别名' : `修改 ${section.title} 账号别名`,
    placeholder: isChatgpt ? (item.email || '输入别名') : item.maskedKey,
  };
  renameAlias.value = isChatgpt ? (item.alias || '') : (item.label || '');
  renameOpen.value = true;
}

function resetRename() {
  renameTarget.value = null;
  renameAlias.value = '';
}

async function submitRename() {
  const target = renameTarget.value;
  if (!target) return;
  const data = await setAccountAlias(target.provider, target.id, renameAlias.value);
  if (data) renameOpen.value = false;
}

function onRenameEnter(event) {
  if (event.isComposing) return;
  event.preventDefault();
  submitRename();
}

async function onUsageGuardToggle(section, enabled) {
  const guard = accountsStore[section.guardStoreKey];
  await setUsageGuard(section.provider, Boolean(enabled), guard.fiveHourPercent, guard.sevenDayPercent);
}

async function onThresholdChange(section, key, value) {
  if (!Number.isInteger(value) || value < 1 || value > 100) return;
  const guard = accountsStore[section.guardStoreKey];
  const next = { ...guard, [key]: value };
  await setUsageGuard(section.provider, next.enabled, next.fiveHourPercent, next.sevenDayPercent);
}

async function moveRow(provider, list, index, delta) {
  const target = index + delta;
  if (target < 0 || target >= list.length) return;
  const ids = list.map((item) => item.id);
  const [moved] = ids.splice(index, 1);
  ids.splice(target, 0, moved);
  await setProviderOrder(provider, ids);
}

function relayUnsupported() {
  const instances = accountsStore.instances;
  return Array.isArray(instances)
    && instances.length > 0
    && !instances.some((cap) => cap?.relay === true);
}

function relayOrderList() {
  const order = accountsStore.relay?.order;
  return Array.isArray(order) && order.length > 0 ? order : RELAY_PROVIDERS;
}

function relayTarget(key) {
  return accountsStore.relay?.targets?.[key] || null;
}

function relayProviderInfo(key) {
  return accountsStore.relay?.providers?.[key] || { catalogOk: true, catalogReason: '' };
}

function relayLogo(key) {
  const id = RELAY_LOGO_IDS[key];
  return id ? providerLogo(id) : '';
}

function relayCardClass(provider) {
  const classes = [];
  if (relayDragProvider.value === provider) classes.push('is-dragging');
  if (
    relayDropProvider.value === provider
    && relayDragProvider.value
    && relayDragProvider.value !== provider
  ) {
    classes.push(relayDropSide.value === 'after' ? 'is-drop-after' : 'is-drop-before');
  }
  return classes;
}

function relayRoute(key) {
  return RELAY_DEFAULT_ROUTES[key] || '';
}

function relayCatalog(route) {
  const list = accountsStore.relay?.catalogs?.[route];
  return Array.isArray(list) && list.length > 0 ? list : null;
}

function relayModels(key) {
  return relayCatalog(relayRoute(key));
}

function relaySelectedModel(key) {
  const target = relayTarget(key);
  const models = relayModels(key);
  if (!target?.model || !models) return null;
  return models.find((model) => model?.id === target.model) || null;
}

function relayEfforts(key) {
  const efforts = relaySelectedModel(key)?.efforts;
  return Array.isArray(efforts) ? efforts : [];
}

function relayModelLabel(model) {
  return model?.name || model?.id || '';
}

/// 卡片宽度随当前选中的模型/档位文本自适应，避免下拉框把长模型名截成省略号。
function relayCardWidth(key) {
  const models = relayModels(key);
  const target = relayTarget(key);
  const selected = target?.model && models
    ? models.find((model) => model?.id === target.model)
    : null;
  const modelLabel = models
    ? (selected ? relayModelLabel(selected) : '选择模型')
    : '模型目录不可用';
  const effort = target?.reasoningEffort
    ? relayEfforts(key).find((item) => item?.id === target.reasoningEffort)
    : null;
  return relayCardWidthFor(
    modelLabel,
    Boolean(selected),
    effort ? relayEffortLabel(key, effort) : '',
  );
}

function relayEffortLabel(key, effort) {
  const base = effort?.name || effort?.id || '';
  const defaultEffort = relaySelectedModel(key)?.defaultEffort;
  return defaultEffort && defaultEffort === effort?.id ? `${base}（默认）` : base;
}

function relayTargetsWith(key, patch) {
  const targets = { ...(accountsStore.relay?.targets || {}) };
  const next = { ...(targets[key] || {}), ...patch };
  const route = RELAY_DEFAULT_ROUTES[key] || '';
  if (!next.model || !route) {
    delete targets[key];
    return targets;
  }
  const entry = { route, model: next.model };
  if (next.reasoningEffort) entry.reasoningEffort = next.reasoningEffort;
  targets[key] = entry;
  return targets;
}

function relayPayload(overrides = {}) {
  const relay = accountsStore.relay || {};
  const enabled = overrides.enabled ?? relay.enabled === true;
  const order = (overrides.order ?? relayOrderList()).slice();
  const sourceTargets = overrides.targets ?? relay.targets ?? {};
  const targets = {};
  for (const key of RELAY_PROVIDERS) {
    const target = sourceTargets[key];
    if (!target?.model) continue;
    const route = RELAY_DEFAULT_ROUTES[key] || '';
    if (!route) continue;
    const entry = { route, model: target.model };
    if (target.reasoningEffort) entry.reasoningEffort = target.reasoningEffort;
    targets[key] = entry;
  }
  return { enabled, order, targets };
}

async function saveRelay(overrides = {}) {
  if (accountsStore.busy) return;
  const { enabled, order, targets } = relayPayload(overrides);
  await setRelay(enabled, order, targets);
}

function saveRelayOrder(order) {
  if (accountsStore.busy) return Promise.resolve();
  return setRelayOrder(order);
}

async function onRelayToggle(enabled) {
  await saveRelay({ enabled: Boolean(enabled) });
}

function createRelayGhost() {
  const source = relayPointerDrag.sourceEl;
  if (!source || typeof document === 'undefined' || !document.body) return;
  const ghost = source.cloneNode(true);
  ghost.classList.add('accounts-relay__ghost');
  ghost.classList.remove('is-dragging', 'is-drop-before', 'is-drop-after');
  ghost.removeAttribute('data-provider');
  for (const node of ghost.querySelectorAll('[id]')) node.removeAttribute('id');
  ghost.style.position = 'fixed';
  ghost.style.left = '0';
  ghost.style.top = '0';
  ghost.style.width = `${relayPointerDrag.width}px`;
  ghost.style.height = `${relayPointerDrag.height}px`;
  ghost.style.margin = '0';
  ghost.style.pointerEvents = 'none';
  ghost.style.zIndex = '1000';
  ghost.style.transition = 'none';
  ghost.style.transform = `translate3d(${relayPointerDrag.startX - relayPointerDrag.offsetX}px, ${relayPointerDrag.startY - relayPointerDrag.offsetY}px, 0)`;
  document.body.appendChild(ghost);
  relayPointerDrag.ghost = ghost;
}

function updateRelayGhost(clientX, clientY) {
  if (!relayPointerDrag.ghost) return;
  relayPointerDrag.ghost.style.transform = `translate3d(${clientX - relayPointerDrag.offsetX}px, ${clientY - relayPointerDrag.offsetY}px, 0)`;
}

function cleanupRelayPointerDrag() {
  if (typeof window !== 'undefined' && typeof window.removeEventListener === 'function') {
    window.removeEventListener('pointermove', onRelayPointerMove);
    window.removeEventListener('pointerup', onRelayPointerUp);
    window.removeEventListener('pointercancel', onRelayPointerCancel);
  }
  relayPointerDrag.ghost?.remove?.();
  relayPointerDrag.ghost = null;
  relayPointerDrag.sourceEl = null;
  relayPointerDrag.provider = '';
  relayPointerDrag.pointerId = null;
  relayPointerDrag.active = false;
  relayPointerDrag.startX = 0;
  relayPointerDrag.startY = 0;
  relayPointerDrag.offsetX = 0;
  relayPointerDrag.offsetY = 0;
  relayPointerDrag.width = 0;
  relayPointerDrag.height = 0;
  relayDragProvider.value = '';
  relayDropProvider.value = '';
  relayDropSide.value = 'before';
}

function onRelayPointerDown(provider, event) {
  if (accountsStore.busy || relayUnsupported()) return;
  if (typeof event?.button === 'number' && event.button !== 0) return;
  // 不用 HTML5 draggable：Tauri WebView 默认接管原生拖放，dragstart/drop 在实机上会被吞掉。
  // 下拉框、输入框与连线按钮保持原生交互；卡片标题/拖拽把手/空白区可拖动。
  if (event?.target?.closest?.('.el-select, .el-input, button, input, textarea, a')) return;
  const card = event?.currentTarget;
  if (
    !card?.getBoundingClientRect
    || typeof window === 'undefined'
    || typeof window.addEventListener !== 'function'
  ) return;
  if (relayPointerDrag.pointerId !== null) cleanupRelayPointerDrag();
  const rect = card.getBoundingClientRect();
  relayPointerDrag.provider = provider;
  relayPointerDrag.pointerId = event.pointerId;
  relayPointerDrag.startX = event.clientX;
  relayPointerDrag.startY = event.clientY;
  relayPointerDrag.offsetX = event.clientX - rect.left;
  relayPointerDrag.offsetY = event.clientY - rect.top;
  relayPointerDrag.width = rect.width;
  relayPointerDrag.height = rect.height;
  relayPointerDrag.sourceEl = card;
  relayPointerDrag.active = false;
  relayDragProvider.value = '';
  relayDropProvider.value = '';
  window.addEventListener('pointermove', onRelayPointerMove);
  window.addEventListener('pointerup', onRelayPointerUp);
  window.addEventListener('pointercancel', onRelayPointerCancel);
  try { event.pointerId !== undefined && card.setPointerCapture?.(event.pointerId); } catch {}
  event.preventDefault?.();
}

function onRelayPointerMove(event) {
  if (event.pointerId !== relayPointerDrag.pointerId) return;
  const dx = event.clientX - relayPointerDrag.startX;
  const dy = event.clientY - relayPointerDrag.startY;
  if (!relayPointerDrag.active) {
    if (Math.hypot(dx, dy) < 6) return;
    relayPointerDrag.active = true;
    relayDragProvider.value = relayPointerDrag.provider;
    createRelayGhost();
  }
  if (event.cancelable) event.preventDefault?.();
  updateRelayGhost(event.clientX, event.clientY);
  updateRelayDropTarget(event.clientX, event.clientY, relayPointerDrag.provider);
}

function updateRelayDropTarget(clientX, clientY, sourceProvider) {
  if (typeof document === 'undefined') return;
  const hit = document.elementFromPoint?.(clientX, clientY)?.closest?.('.accounts-relay__card');
  if (!hit || hit.dataset.provider === sourceProvider) {
    relayDropProvider.value = '';
    return;
  }
  const target = hit.dataset.provider || '';
  if (!target) {
    relayDropProvider.value = '';
    return;
  }
  const rect = hit.getBoundingClientRect();
  relayDropProvider.value = target;
  relayDropSide.value = clientX >= rect.left + rect.width / 2 ? 'after' : 'before';
}

function finishRelayPointerDrag(event, commit) {
  if (relayPointerDrag.pointerId === null) return;
  if (event && event.pointerId !== relayPointerDrag.pointerId) return;
  const source = relayPointerDrag.provider;
  const active = relayPointerDrag.active;
  if (commit && active) {
    updateRelayDropTarget(event?.clientX ?? relayPointerDrag.startX, event?.clientY ?? relayPointerDrag.startY, source);
  }
  const target = relayDropProvider.value;
  const side = relayDropSide.value;
  cleanupRelayPointerDrag();
  if (!commit || !active || !source || !target || source === target || accountsStore.busy) return;
  void saveRelayOrder(moveRelayProvider(relayOrderList(), source, target, side));
}

function onRelayPointerUp(event) {
  finishRelayPointerDrag(event, true);
}

function onRelayPointerCancel(event) {
  finishRelayPointerDrag(event, false);
}

async function swapRelayOrder(left, right) {
  if (accountsStore.busy) return;
  await saveRelayOrder(swapRelayProviders(relayOrderList(), left, right));
}

async function onRelayModelChange(key, modelId) {
  const id = typeof modelId === 'string' ? modelId.trim() : '';
  if (!id) {
    await saveRelay({ targets: relayTargetsWith(key, { model: '', reasoningEffort: '' }) });
    return;
  }
  const model = (relayModels(key) || []).find((entry) => entry?.id === id);
  await saveRelay({ targets: relayTargetsWith(key, { model: id, reasoningEffort: relayDefaultEffort(model) }) });
}

async function onRelayEffortChange(key, effortId) {
  await saveRelay({
    targets: relayTargetsWith(key, { reasoningEffort: typeof effortId === 'string' ? effortId : '' }),
  });
}

async function onRemoveChatgpt(item) {
  const label = chatLabel(item);
  const hint = item.active
    ? '移除当前生效账号后，将自动顺延到下一个剩余账号（若无剩余账号则变为未登录）。'
    : '会移除该账号的本地凭据并尝试吊销其远端授权，不影响其他账号。';
  if (await confirmDialog('移除账号', `确定移除 ${label}？${hint}`, '移除', '取消')) {
    await removeChatgptAccount(item.id);
  }
}

async function onLogoutAll() {
  const count = accountsStore.chatgpt.accounts.length;
  const ok = await confirmDialog(
    '全部退出',
    `确定退出并清空全部 ${count} 个 ChatGPT 账号的本地凭据，并尝试吊销各账号的远端授权？`,
    '全部退出',
    '取消'
  );
  if (ok) await logoutAllChatgpt(count);
}

async function onRemoveKey(section, item) {
  const ok = await confirmDialog(
    section.removeTitle,
    `确定移除「${item.label}」（${item.maskedKey}）？`,
    '移除',
    '取消'
  );
  if (ok) await removeKeyAccount(section.provider, item.id);
}

async function onSubmitAdd({ label, apiKey }) {
  const data = await addKeyAccount(addSection.value.provider, label, apiKey);
  if (!data) return;
  addOpen.value = false;
}
</script>

<template>
  <div class="accounts-panel">
    <!-- 顶部策略卡 -->
    <div
      class="card accounts-banner"
      :class="{ 'is-compact': !accountsStore.readError && !accountsStore.error && !accountsStore.lastError }"
    >
      <div class="card-head">
        <div class="accounts-policy-left">
          <h2>
            <span class="card-title-icon" aria-hidden="true"><el-icon><User /></el-icon></span>
            自动切换账号
            <el-tag size="small" type="info" effect="plain">Beta</el-tag>
            <el-tooltip placement="bottom-start" :show-after="80" :content="POLICY_TIP">
              <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="POLICY_TIP"><InfoFilled /></el-icon>
            </el-tooltip>
          </h2>
          <div class="accounts-instances">
            <span v-if="accountsStore.instances.length === 0" class="accounts-pill">
              工作台未运行，配置将在下次启动生效
            </span>
            <span
              v-for="cap in accountsStore.instances"
              :key="cap.instance"
              class="accounts-pill"
              :class="instanceReady(cap) ? 'is-ready' : 'is-unsupported'"
            >
              {{ cap.instance }} · {{ !instanceReady(cap) ? '当前内核仅支持手动切换'
                : cap.preStep && cap.credentialsReady ? '自动切换就绪' : '仅 ChatGPT 自动切换就绪，其余服务商暂不支持自动同步' }}
            </span>
          </div>
        </div>
        <div class="accounts-policy-right">
          <el-button
            size="small"
            :icon="Refresh"
            :loading="accountsStore.loading"
            :disabled="accountsStore.busy"
            @click="refreshAll"
          >
            刷新
          </el-button>
          <el-switch
            :model-value="accountsStore.enabled"
            :disabled="accountsStore.busy"
            aria-label="自动切换账号"
            @change="setAutoSwitchEnabled"
          />
        </div>
      </div>
      <div class="accounts-relay">
        <div class="accounts-relay__head">
          <div class="accounts-relay__controls">
            <el-switch
              :model-value="accountsStore.relay.enabled"
              size="small"
              :disabled="accountsStore.busy || relayUnsupported()"
              aria-label="跨厂商接力"
              @change="onRelayToggle"
            />
            <span class="accounts-relay__title">跨厂商接力</span>
            <el-tag size="small" type="info" effect="plain">Beta</el-tag>
            <el-tooltip placement="bottom-start" :show-after="80" :content="RELAY_TIP">
              <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="RELAY_TIP"><InfoFilled /></el-icon>
            </el-tooltip>
          </div>
          <span v-if="relayUnsupported()" class="accounts-relay__unsupported">
            当前内核不支持跨厂商接力，请更新内核后再开启
          </span>
          <span v-else class="accounts-relay__hint">拖拽卡片调整顺序 · 点击连线交换相邻</span>
        </div>
        <div class="accounts-relay__flow" role="list" aria-label="跨厂商接力顺序">
          <div
            v-for="(provider, index) in relayOrderList()"
            :key="provider"
            class="accounts-relay__node"
            role="listitem"
          >
            <div
              class="accounts-relay__card"
              :class="relayCardClass(provider)"
              :style="{ '--relay-card-width': relayCardWidth(provider) }"
              :data-provider="provider"
              @pointerdown="(event) => onRelayPointerDown(provider, event)"
            >
              <span
                v-if="relayLogo(provider)"
                class="accounts-relay__watermark"
                :class="`accounts-relay__watermark--${provider}`"
                aria-hidden="true"
              >
                <img class="accounts-relay__watermark-img" :src="relayLogo(provider)" alt="" />
              </span>
              <div class="accounts-relay__card-head">
                <span class="accounts-relay__grip" aria-hidden="true">⋮⋮</span>
                <span class="accounts-relay__name">{{ PROVIDER_LABELS[provider] || provider }}</span>
              </div>
              <div class="accounts-relay__config">
                <el-select
                  :model-value="relayTarget(provider)?.model || ''"
                  size="small"
                  clearable
                  filterable
                  :disabled="!relayModels(provider)"
                  :placeholder="relayModels(provider) ? '选择模型' : '模型目录不可用'"
                  :title="!relayModels(provider) ? '模型目录不可用：请启动工作台后重试' : (relaySelectedModel(provider) ? relayModelLabel(relaySelectedModel(provider)) : '')"
                  :aria-label="`${PROVIDER_LABELS[provider] || provider} 接力模型`"
                  @change="(model) => onRelayModelChange(provider, model)"
                >
                  <el-option v-for="model in relayModels(provider) || []" :key="model.id" :label="relayModelLabel(model)" :value="model.id" />
                </el-select>
                <el-select
                  v-if="relayEfforts(provider).length > 0"
                  :model-value="relayTarget(provider)?.reasoningEffort || ''"
                  size="small"
                  placeholder="思考档位"
                  :aria-label="`${PROVIDER_LABELS[provider] || provider} 思考档位`"
                  @change="(effort) => onRelayEffortChange(provider, effort)"
                >
                  <el-option v-for="effort in relayEfforts(provider)" :key="effort.id" :label="relayEffortLabel(provider, effort)" :value="effort.id" />
                </el-select>
                <span
                  v-if="relayProviderInfo(provider).catalogOk === false"
                  class="accounts-relay__warn"
                  :title="relayProviderInfo(provider).catalogReason || '目标不可用'"
                >
                  目录校验失败
                </span>
                <span v-else-if="!relayTarget(provider)?.model" class="accounts-relay__empty">未配置，不参与接力</span>
              </div>
            </div>
            <button
              v-if="index < relayOrderList().length - 1"
              type="button"
              class="accounts-relay__link"
              :disabled="accountsStore.busy"
              :title="`点击交换 ${PROVIDER_LABELS[provider] || provider} 与 ${PROVIDER_LABELS[relayOrderList()[index + 1]] || relayOrderList()[index + 1]}的顺序`"
              :aria-label="`交换 ${PROVIDER_LABELS[provider] || provider} 与 ${PROVIDER_LABELS[relayOrderList()[index + 1]] || relayOrderList()[index + 1]}的接力顺序`"
              @click="swapRelayOrder(provider, relayOrderList()[index + 1])"
            >
              <svg class="accounts-relay__link-svg" viewBox="0 0 34 12" aria-hidden="true">
                <path class="accounts-relay__link-line" d="M1 6 H29" />
                <path class="accounts-relay__link-head" d="M25 1.5 L31.5 6 L25 10.5" />
              </svg>
            </button>
          </div>
        </div>
      </div>
      <el-alert
        v-if="accountsStore.readError || accountsStore.error || accountsStore.lastError"
        type="warning"
        :closable="false"
        show-icon
        :title="accountsStore.readError || accountsStore.error || accountsStore.lastError"
        class="accounts-alert"
      />
    </div>

    <div class="accounts-layout">
      <div class="accounts-main">
        <!-- ChatGPT 卡 -->
    <div class="card accounts-card">
      <span
        v-if="providerLogo('openai_codex')"
        class="accounts-relay__watermark accounts-relay__watermark--chatgpt"
        aria-hidden="true"
      >
        <img class="accounts-relay__watermark-img" :src="providerLogo('openai_codex')" alt="" />
      </span>
      <div class="card-head">
        <h2>
          <span v-if="providerLogo('openai_codex')" class="accounts-provider-logo accounts-provider-logo--openai_codex" aria-hidden="true">
            <img class="accounts-provider-mark" :src="providerLogo('openai_codex')" alt="" />
          </span>
          ChatGPT
          <span v-if="!accountsStore.chatgpt.readError" class="accounts-count">{{ accountsStore.chatgpt.accounts.length }}/{{ MAX_ACCOUNTS_PER_PROVIDER }} 个账号</span>
          <span class="accounts-hint">下一次模型请求生效</span>
        </h2>
        <div class="accounts-head-actions">
          <el-button
            v-if="accountsStore.chatgpt.accounts.length > 0 && !accountsStore.authorizing"
            size="small"
            text
            :disabled="accountsStore.busy"
            @click="refreshChatgptCatalog"
          >
            刷新模型列表
          </el-button>
          <el-button
            v-if="accountsStore.chatgpt.accounts.length > 0 && !accountsStore.authorizing"
            class="accounts-action-danger"
            size="small"
            text
            :disabled="accountsStore.busy"
            @click="onLogoutAll"
          >
            全部退出
          </el-button>
          <el-button
            v-if="accountsStore.authorizing"
            size="small"
            type="warning"
            :loading="accountsStore.busy"
            @click="cancelChatgptAuthorize"
          >
            取消登录
          </el-button>
          <el-tooltip
            v-else
            placement="bottom-start"
            :show-after="80"
            :disabled="accountsStore.chatgpt.accounts.length < MAX_ACCOUNTS_PER_PROVIDER"
            content="每个厂商最多配置 2 个账号，请先移除现有账号后再添加"
          >
            <span :tabindex="accountsStore.chatgpt.accounts.length >= MAX_ACCOUNTS_PER_PROVIDER ? 0 : undefined">
              <el-button
                size="small"
                type="primary"
                :plain="accountsStore.chatgpt.accounts.length > 0"
                :icon="Plus"
                :loading="accountsStore.busy"
                :disabled="!!accountsStore.chatgpt.readError || accountsStore.chatgpt.accounts.length >= MAX_ACCOUNTS_PER_PROVIDER"
                :title="accountsStore.chatgpt.accounts.length >= MAX_ACCOUNTS_PER_PROVIDER ? '每个厂商最多配置 2 个账号，请先移除现有账号后再添加' : ''"
                @click="addChatgptAccount"
              >
                添加账号
              </el-button>
            </span>
          </el-tooltip>
        </div>
      </div>

      <el-alert
        v-if="accountsStore.authorizing"
        type="info"
        :closable="false"
        show-icon
        title="登录进行中，请在系统浏览器完成授权"
        class="accounts-alert"
      />

      <div v-if="accountsStore.chatgpt.readError" class="accounts-alert-bar is-warning" role="alert">
        ChatGPT 凭据库读取失败，请刷新重试。{{ accountsStore.chatgpt.readError }}
      </div>
      <div v-else-if="accountsStore.chatgpt.accounts.length === 0 && !accountsStore.loading" class="accounts-empty">
        尚未添加 ChatGPT 账号。点击「添加账号」在系统浏览器完成授权。
      </div>

      <ul v-else class="accounts-list" role="list">
        <li
          v-for="(item, index) in accountsStore.chatgpt.accounts"
          :key="item.id"
          class="accounts-row"
          :class="{ 'is-active': item.active }"
        >
          <div class="accounts-row__main">
            <div class="accounts-row__primary">
              <span class="accounts-row__index">#{{ index + 1 }}</span>
              <span class="accounts-row__label" :title="chatLabel(item)">{{ chatLabel(item) }}</span>
              <el-button
                class="accounts-row__edit"
                size="small"
                text
                :icon="EditPen"
                :disabled="accountsStore.busy || accountsStore.authorizing"
                title="修改别名"
                :aria-label="`修改 ${chatLabel(item)} 的别名`"
                @click="openRename('chatgpt', item)"
              />
              <el-tag v-if="item.reauthRequired" size="small" type="danger" effect="light">需重新登录</el-tag>
              <template v-else-if="item.cooldownUntil">
                <el-tag size="small" type="warning" effect="light">冷却中 · {{ formatCooldown(item.cooldownUntil) }}</el-tag>
                <el-button size="small" text type="primary" :disabled="accountsStore.busy" @click="clearAccountCooldown('chatgpt', item.id)">解除冷却</el-button>
              </template>
              <el-tag v-else-if="item.active" size="small" type="success" effect="light">当前生效</el-tag>
              <el-tag v-else-if="item.paused" size="small" type="info" effect="plain">已暂停自动</el-tag>
            </div>
            <div
              v-if="(item.alias && item.email) || (item.active && accountQuotaText('openai_codex', item))"
              class="accounts-row__meta"
            >
              <span v-if="item.alias && item.email" class="accounts-row__sub" :title="item.email">{{ item.email }}</span>
              <span v-if="item.active && accountQuotaText('openai_codex', item)" class="accounts-row__quota" title="当前窗口已用百分比">{{ accountQuotaText('openai_codex', item) }}</span>
            </div>
          </div>
          <div class="accounts-row__actions">
            <el-button
              v-if="item.reauthRequired"
              size="small"
              type="warning"
              plain
              :disabled="accountsStore.busy || accountsStore.authorizing"
              @click="reauthChatgptAccount(item.id)"
            >
              重新登录
            </el-button>
            <el-button
              v-if="!item.active"
              class="accounts-row__switch"
              size="small"
              :disabled="accountsStore.busy || accountsStore.authorizing"
              @click="switchChatgptAccount(item.id)"
            >
              切换
            </el-button>
            <label class="accounts-row__auto" :title="accountsStore.enabled ? '参与自动切换；关闭后仅支持手动切换' : '需先开启上方自动切换'">
              <span class="accounts-row__auto-label">自动</span>
              <el-switch
                :model-value="accountsStore.enabled && !item.paused"
                size="small"
                :disabled="accountsStore.busy || !accountsStore.enabled"
                :aria-label="`允许 ${chatLabel(item)} 参与自动切换`"
                @change="(val) => setAccountPaused('chatgpt', item.id, !val)"
              />
            </label>
            <span v-if="accountsStore.chatgpt.accounts.length > 1" class="accounts-row__reorder">
              <el-button size="small" text :icon="ArrowUp" :disabled="index === 0 || accountsStore.busy" title="上移" :aria-label="`将 ${chatLabel(item)} 上移`" @click="moveRow('chatgpt', accountsStore.chatgpt.accounts, index, -1)" />
              <el-button size="small" text :icon="ArrowDown" :disabled="index === accountsStore.chatgpt.accounts.length - 1 || accountsStore.busy" title="下移" :aria-label="`将 ${chatLabel(item)} 下移`" @click="moveRow('chatgpt', accountsStore.chatgpt.accounts, index, 1)" />
            </span>
            <el-button
              class="accounts-row__remove"
              size="small"
              text
              :disabled="accountsStore.busy || accountsStore.authorizing"
              @click="onRemoveChatgpt(item)"
            >
              移除
            </el-button>
          </div>
        </li>
      </ul>
    </div>

    <!-- OpenCode / MiniMax 国内站数据驱动账号池卡 -->
    <div
      v-for="section in keySections"
      :key="section.key"
      class="card accounts-card"
    >
      <span
        v-if="providerLogo(section.subscriptionId)"
        class="accounts-relay__watermark"
        :class="`accounts-relay__watermark--${section.watermarkKey}`"
        aria-hidden="true"
      >
        <img class="accounts-relay__watermark-img" :src="providerLogo(section.subscriptionId)" alt="" />
      </span>
      <div class="card-head">
        <h2>
          <span v-if="providerLogo(section.subscriptionId)" class="accounts-provider-logo" :class="`accounts-provider-logo--${section.subscriptionId}`" aria-hidden="true">
            <img class="accounts-provider-mark" :src="providerLogo(section.subscriptionId)" alt="" />
          </span>
          {{ section.title }}
          <span v-if="!accountsStore[section.key].readError" class="accounts-count">{{ accountsStore[section.key].accounts.length }}/{{ MAX_ACCOUNTS_PER_PROVIDER }} 个账号</span>
          <span v-if="section.hint" class="accounts-hint">{{ section.hint }}</span>
        </h2>
        <div class="accounts-head-actions">
          <el-tooltip
            placement="bottom-start"
            :show-after="80"
            :disabled="accountsStore[section.key].accounts.length < MAX_ACCOUNTS_PER_PROVIDER"
            content="每个厂商最多配置 2 个账号，请先移除现有账号后再添加"
          >
            <span :tabindex="accountsStore[section.key].accounts.length >= MAX_ACCOUNTS_PER_PROVIDER ? 0 : undefined">
              <el-button
                size="small"
                type="primary"
                :plain="accountsStore[section.key].accounts.length > 0"
                :icon="Plus"
                :disabled="accountsStore.busy || !!accountsStore[section.key].readError || accountsStore[section.key].accounts.length >= MAX_ACCOUNTS_PER_PROVIDER"
                :title="accountsStore[section.key].accounts.length >= MAX_ACCOUNTS_PER_PROVIDER ? '每个厂商最多配置 2 个账号，请先移除现有账号后再添加' : ''"
                @click="openAdd(section)"
              >
                {{ section.addLabel }}
              </el-button>
            </span>
          </el-tooltip>
        </div>
      </div>

      <div class="accounts-guard">
        <div class="accounts-guard__line">
          <div class="accounts-guard__controls">
            <el-switch
              :model-value="accountsStore[section.guardStoreKey].enabled"
              size="small"
              :disabled="accountsStore.busy"
              :aria-label="section.guardAriaLabel"
              @change="(val) => onUsageGuardToggle(section, val)"
            />
            <span class="accounts-guard__title">按用量提前切换</span>
            <el-tooltip placement="bottom-start" :show-after="80" :content="section.guardHint">
              <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="section.guardHint"><InfoFilled /></el-icon>
            </el-tooltip>
            <div class="accounts-guard__thresholds" :class="{ 'is-disabled': !accountsStore[section.guardStoreKey].enabled }">
              <label>
                <span>{{ section.thresholdLabels[0] }}</span>
                <el-input-number
                  :model-value="accountsStore[section.guardStoreKey].fiveHourPercent"
                  size="small"
                  :min="1"
                  :max="100"
                  :step="5"
                  :precision="0"
                  :disabled="!accountsStore[section.guardStoreKey].enabled || accountsStore.busy"
                  controls-position="right"
                  :aria-label="section.key === 'opendesign' ? 'OpenDesign 5 小时额度已用百分比阈值' : '5 小时额度已用百分比阈值'"
                  @change="value => onThresholdChange(section, 'fiveHourPercent', value)"
                />
                <span>%</span>
              </label>
              <label>
                <span>{{ section.thresholdLabels[1] }}</span>
                <el-input-number
                  :model-value="accountsStore[section.guardStoreKey].sevenDayPercent"
                  size="small"
                  :min="1"
                  :max="100"
                  :step="5"
                  :precision="0"
                  :disabled="!accountsStore[section.guardStoreKey].enabled || accountsStore.busy"
                  controls-position="right"
                  :aria-label="section.key === 'opendesign' ? 'OpenDesign 周额度已用百分比阈值' : section.key === 'minimaxCn' ? '周额度已用百分比阈值' : '7 天额度已用百分比阈值'"
                  @change="value => onThresholdChange(section, 'sevenDayPercent', value)"
                />
                <span>%</span>
              </label>
            </div>
          </div>
          <span v-if="!accountsStore.enabled && accountsStore[section.guardStoreKey].enabled" class="accounts-guard__scope">
            需先开启上方自动切换
          </span>
        </div>
      </div>

      <div
        v-if="!accountsStore[section.key].readError && accountsStore[section.key].unmanagedKeyPresent"
        class="accounts-alert-bar is-info"
      >
        <span>{{ section.unmanagedText }}</span>
        <el-button
          size="small"
          type="primary"
          text
          :disabled="accountsStore.busy || accountsStore[section.key].accounts.length >= MAX_ACCOUNTS_PER_PROVIDER"
          @click="importCurrentKey(section.provider)"
        >
          导入为首个账号
        </el-button>
      </div>

      <div v-if="accountsStore[section.key].conflict" class="accounts-alert-bar is-warning" role="alert">
        <span>{{ section.conflictPrefix }}：{{ accountsStore[section.key].conflict }}</span>
        <div class="accounts-alert-bar__actions">
          <el-button size="small" text type="primary" @click="openHarnessWindow">前往模型设置</el-button>
          <el-button size="small" text type="primary" :disabled="accountsStore.busy" @click="clearKeyConflict(section.provider)">重新检测</el-button>
        </div>
      </div>

      <div v-if="accountsStore[section.key].readError" class="accounts-alert-bar is-warning" role="alert">
        {{ section.readErrorPrefix }}{{ accountsStore[section.key].readError }}
      </div>
      <div v-else-if="accountsStore[section.key].accounts.length === 0 && !accountsStore.loading" class="accounts-empty">
        {{ section.emptyText }}
      </div>

      <ul v-else class="accounts-list" role="list">
        <li
          v-for="(item, index) in accountsStore[section.key].accounts"
          :key="item.id"
          class="accounts-row"
          :class="{ 'is-active': item.active }"
        >
          <div class="accounts-row__main">
            <div class="accounts-row__primary">
              <span class="accounts-row__index">#{{ index + 1 }}</span>
              <span class="accounts-row__label" :title="item.label">{{ item.label }}</span>
              <el-button
                class="accounts-row__edit"
                size="small"
                text
                :icon="EditPen"
                :disabled="accountsStore.busy"
                title="修改别名"
                :aria-label="`修改 ${item.label} 的别名`"
                @click="openRename(section.provider, item)"
              />
              <template v-if="item.cooldownUntil">
                <el-tag size="small" type="warning" effect="light">冷却中 · {{ formatCooldown(item.cooldownUntil) }}</el-tag>
                <el-button size="small" text type="primary" :disabled="accountsStore.busy" @click="clearAccountCooldown(section.provider, item.id)">解除冷却</el-button>
              </template>
              <el-tag v-else-if="item.active" size="small" type="success" effect="light">当前生效</el-tag>
              <el-tag v-else-if="item.paused" size="small" type="info" effect="plain">已暂停自动</el-tag>
            </div>
            <div
              v-if="item.maskedKey || accountQuotaText(section.subscriptionId, item)"
              class="accounts-row__meta"
            >
              <span v-if="item.maskedKey" class="accounts-row__mask">{{ item.maskedKey }}</span>
              <span v-if="accountQuotaText(section.subscriptionId, item)" class="accounts-row__quota" title="当前窗口已用百分比">{{ accountQuotaText(section.subscriptionId, item) }}</span>
            </div>
          </div>
          <div class="accounts-row__actions">
            <el-button
              v-if="!item.active"
              class="accounts-row__switch"
              size="small"
              :disabled="accountsStore.busy"
              @click="switchKeyAccount(section.provider, item.id)"
            >
              切换
            </el-button>
            <label class="accounts-row__auto" :title="accountsStore.enabled ? '参与自动切换；关闭后仅支持手动切换' : '需先开启上方自动切换'">
              <span class="accounts-row__auto-label">自动</span>
              <el-switch
                :model-value="accountsStore.enabled && !item.paused"
                size="small"
                :disabled="accountsStore.busy || !accountsStore.enabled"
                :aria-label="`允许 ${item.label} 参与自动切换`"
                @change="(val) => setAccountPaused(section.provider, item.id, !val)"
              />
            </label>
            <span v-if="accountsStore[section.key].accounts.length > 1" class="accounts-row__reorder">
              <el-button size="small" text :icon="ArrowUp" :disabled="index === 0 || accountsStore.busy" title="上移" :aria-label="`将 ${item.label} 上移`" @click="moveRow(section.provider, accountsStore[section.key].accounts, index, -1)" />
              <el-button size="small" text :icon="ArrowDown" :disabled="index === accountsStore[section.key].accounts.length - 1 || accountsStore.busy" title="下移" :aria-label="`将 ${item.label} 下移`" @click="moveRow(section.provider, accountsStore[section.key].accounts, index, 1)" />
            </span>
            <el-button
              class="accounts-row__remove"
              size="small"
              text
              :disabled="accountsStore.busy"
              @click="onRemoveKey(section, item)"
            >
              移除
            </el-button>
          </div>
        </li>
      </ul>
    </div>
      </div>

      <aside class="accounts-aside" aria-label="切换记录">
        <div class="card accounts-history">
          <div class="card-head">
            <h2>
              切换记录
              <span v-if="historyList().length > 0" class="accounts-count">{{ historyList().length }} 条</span>
            </h2>
          </div>
          <div v-if="historyList().length === 0" class="accounts-history-empty">
            <span>暂无切换记录</span>
            <span class="accounts-history-empty__hint">自动或手动切换后会记录在这里</span>
          </div>
          <ol v-else class="accounts-history-list">
            <li
              v-for="(entry, idx) in historyList()"
              :key="`${entry.at || 0}-${entry.provider || ''}-${entry.reason || ''}-${idx}`"
              class="accounts-history-item"
            >
              <div class="accounts-history-item__top">
                <span class="accounts-history-dot" :class="historyTone(entry.reason)" aria-hidden="true" />
                <span class="accounts-history-item__provider">{{ PROVIDER_LABELS[entry.provider] || entry.provider }}</span>
                <time class="accounts-history-item__time" :title="formatHistoryFullTime(entry.at)">{{ formatHistoryTime(entry.at) }}</time>
              </div>
              <div class="accounts-history-item__desc">
                <span>{{ REASON_LABELS[entry.reason] || entry.reason }}</span>
                <span v-if="historyRoute(entry)" class="accounts-history-item__route" :title="historyRoute(entry)">{{ historyRoute(entry) }}</span>
              </div>
            </li>
          </ol>
        </div>
      </aside>
    </div>

    <AddOpencodeKeyDialog
      v-model="addOpen"
      :busy="accountsStore.busy"
      :title="addSection.dialogTitle"
      :description="addSection.dialogDescription"
      :label-placeholder="addSection.labelPlaceholder"
      :key-placeholder="addSection.keyPlaceholder"
      @submit="onSubmitAdd"
    />
    <el-dialog
      v-model="renameOpen"
      :title="renameTarget?.title || '修改别名'"
      width="min(420px, 92vw)"
      append-to-body
      :close-on-click-modal="false"
      :close-on-press-escape="!accountsStore.busy"
      :show-close="!accountsStore.busy"
      @closed="resetRename"
    >
      <div class="accounts-dialog-body">
        <label class="accounts-field">
          <span>别名（最多 40 字，留空恢复默认显示）</span>
          <el-input
            v-model="renameAlias"
            maxlength="40"
            show-word-limit
            :placeholder="renameTarget?.placeholder || '输入别名'"
            @keydown.enter="onRenameEnter"
          />
        </label>
      </div>
      <template #footer>
        <el-button :disabled="accountsStore.busy" @click="renameOpen = false">取消</el-button>
        <el-button type="primary" :loading="accountsStore.busy" :disabled="accountsStore.busy" @click="submitRename">保存</el-button>
      </template>
    </el-dialog>
    <el-dialog
      v-model="odLogin.open"
      title="连接 OpenDesign"
      width="min(460px, 92vw)"
      append-to-body
      :close-on-click-modal="false"
      :close-on-press-escape="!odLogin.starting"
      :show-close="!odLogin.starting"
      @closed="onOpendesignDialogClosed"
    >
      <div class="accounts-dialog-body od-login">
        <p v-if="odLogin.starting" class="od-login__hint">正在向 OpenDesign 申请设备码…</p>
        <template v-else-if="odLogin.error">
          <el-alert :title="odLogin.error" type="warning" :closable="false" show-icon class="accounts-alert" />
          <p class="od-login__hint">如问题持续，请取消后重新发起。</p>
        </template>
        <template v-else>
          <p class="od-login__hint">已在系统浏览器打开官方授权页，请确认下方设备码完成 vela 登录：</p>
          <div class="od-login__code" aria-label="OpenDesign 设备码">{{ odLogin.userCode }}</div>
          <el-button
            v-if="odLogin.activationUrl"
            size="small"
            text
            type="primary"
            @click="openExternalLink(odLogin.activationUrl, 'OpenDesign 授权页')"
          >
            重新打开授权页
          </el-button>
          <p class="od-login__hint">
            授权完成后本窗口会自动保存订阅并刷新。凭据只保存到本机加密凭据库；Control Key 仅调用只读额度接口，不会发送给模型网关。
          </p>
        </template>
      </div>
      <template #footer>
        <el-button :disabled="odLogin.starting" @click="cancelOpendesignLoginDialog">取消</el-button>
        <el-button
          v-if="odLogin.error"
          type="primary"
          :loading="odLogin.starting"
          @click="openOpendesignLogin"
        >
          重新发起
        </el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.accounts-panel {
  display: flex;
  flex-direction: column;
  gap: 10px;
  width: 100%;
  min-width: 0;
}

.accounts-layout {
  display: grid;
  grid-template-columns: minmax(0, 1fr) 310px;
  gap: 14px;
  align-items: start;
  min-width: 0;
}

.accounts-main {
  /* 厂商卡按小卡片两列铺满，窗口较窄时退回单列。 */
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px;
  align-items: start;
  min-width: 0;
}

@media (max-width: 1240px) {
  .accounts-main {
    grid-template-columns: minmax(0, 1fr);
  }
}

.accounts-aside {
  position: sticky;
  top: 0;
  min-width: 0;
}

.accounts-banner,
.accounts-card,
.accounts-history {
  background: var(--surface-raised);
  border: 1px solid var(--border-soft);
  border-radius: var(--radius-card);
  box-shadow: none;
}

.accounts-banner {
  padding: 8px 14px;
}

.accounts-card {
  position: relative;
  isolation: isolate;
  overflow: hidden;
  padding: 10px 12px;
  gap: 8px;
  transition: border-color 0.16s ease;
}

.accounts-card > :not(.accounts-relay__watermark) {
  position: relative;
  z-index: 1;
}

.accounts-card:hover {
  border-color: var(--border);
}

.accounts-card .card-head h2 {
  flex-wrap: wrap;
  gap: 4px 6px;
  min-width: 0;
}

.accounts-history {
  padding: 10px 14px;
  gap: 8px;
}

.accounts-card .card-head,
.accounts-history .card-head {
  padding-bottom: 7px;
}

.accounts-card .card-head::before,
.accounts-history .card-head::before {
  background: var(--border-soft);
}

.accounts-history .card-head h2 {
  width: 100%;
}

.accounts-history .accounts-count {
  margin-left: auto;
}

.accounts-history-empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 4px;
  padding: 18px 10px;
  text-align: center;
  color: var(--text-secondary);
  font-size: var(--fs-4);
}

.accounts-history-empty__hint {
  color: var(--text-muted);
  font-size: var(--fs-3);
}

.accounts-history-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  max-height: 440px;
  overflow-y: auto;
  scrollbar-width: thin;
}

.accounts-history-item {
  position: relative;
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 8px 0;
  border-top: 1px solid var(--border-soft);
  min-width: 0;
}

.accounts-history-item:first-child {
  border-top: none;
  padding-top: 2px;
}

.accounts-history-item__top {
  display: flex;
  align-items: center;
  gap: 7px;
  min-width: 0;
}

.accounts-history-dot {
  flex: 0 0 auto;
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--text-muted);
}

.accounts-history-dot.is-ok {
  background: var(--success);
}

.accounts-history-dot.is-manual {
  background: var(--accent);
}

.accounts-history-dot.is-warn {
  background: var(--warning);
}

.accounts-history-item__provider {
  font-size: var(--fs-4);
  font-weight: 500;
  color: var(--text);
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.accounts-history-item__time {
  margin-left: auto;
  flex: 0 0 auto;
  font-size: var(--fs-2);
  color: var(--text-muted);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.accounts-history-item__desc {
  display: flex;
  flex-direction: column;
  gap: 2px;
  padding-left: 13px;
  font-size: var(--fs-3);
  color: var(--text-secondary);
  line-height: 1.45;
  overflow-wrap: anywhere;
}

.accounts-history-item__route {
  display: inline-block;
  width: fit-content;
  max-width: 100%;
  margin-top: 2px;
  padding: 1px 6px;
  border-radius: 4px;
  background: var(--overlay-faint);
  font-family: var(--font-mono);
  font-size: var(--fs-2);
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

@media (max-width: 920px) {
  .accounts-layout {
    grid-template-columns: minmax(0, 1fr);
    gap: 14px;
  }

  .accounts-aside {
    position: static;
  }
}

.accounts-banner.is-compact .card-head {
  padding-bottom: 0;
}

.accounts-banner.is-compact .card-head::before {
  display: none;
}

.accounts-policy-left {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px 12px;
  min-width: 0;
}

.accounts-policy-right {
  display: flex;
  align-items: center;
  gap: 10px;
}

.accounts-provider-logo {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex: none;
  width: 24px;
  height: 24px;
  border-radius: 50%;
  background: rgba(var(--logo-rgb, 46, 118, 246), 0.12);
}

html.dark .accounts-provider-logo {
  background: rgba(var(--logo-rgb, 74, 145, 255), 0.22);
}

.accounts-provider-logo--openai_codex {
  --logo-rgb: 16, 163, 127;
}

.accounts-provider-logo--minimax_cn {
  --logo-rgb: 226, 22, 126;
}

.accounts-provider-logo--opencode_go {
  --logo-rgb: 113, 113, 122;
}

.accounts-provider-mark {
  display: block;
  width: 15px;
  height: 15px;
}

html.dark .accounts-provider-logo--openai_codex .accounts-provider-mark {
  content: url("/openai-logo-dark.svg");
}

html.dark .accounts-provider-logo--opencode_go .accounts-provider-mark {
  content: url("/opencode-logo-dark.svg");
}

.accounts-guard {
  display: flex;
  flex-direction: column;
  padding: 5px 10px;
  background: var(--overlay-faint);
  border: 1px solid var(--border-soft);
  border-radius: var(--radius-control);
}

.accounts-guard__line {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px 14px;
  flex-wrap: wrap;
}

.accounts-guard__controls {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px 12px;
  min-width: 0;
}

.accounts-guard__title {
  font-size: var(--fs-4);
  font-weight: 500;
  white-space: nowrap;
}

.accounts-guard__scope {
  margin-left: auto;
  padding: 1px 8px;
  border-radius: 999px;
  background: var(--warning-fill);
  color: var(--warning);
  font-size: var(--fs-2);
  white-space: nowrap;
}

.accounts-guard__thresholds {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px 14px;
  padding-left: 8px;
  border-left: 1px solid var(--border-soft);
  font-size: var(--fs-3);
  color: var(--text-secondary);
  transition: opacity 0.14s ease;
}

.accounts-guard__thresholds.is-disabled {
  opacity: 0.45;
}

.accounts-guard__thresholds label {
  display: flex;
  align-items: center;
  gap: 5px;
  white-space: nowrap;
}

.accounts-guard :deep(.el-input-number) {
  width: 68px;
}

.accounts-relay {
  display: flex;
  flex-direction: column;
  gap: 6px;
  margin-top: 8px;
  padding: 6px 10px;
  background: var(--overlay-faint);
  border: 1px solid var(--border-soft);
  border-radius: var(--radius-control);
  min-width: 0;
}

.accounts-relay__head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 6px 12px;
}

.accounts-relay__controls {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px 10px;
  min-width: 0;
}

.accounts-relay__title {
  font-size: var(--fs-4);
  font-weight: 500;
  white-space: nowrap;
}

.accounts-relay__unsupported,
.accounts-relay__warn {
  font-size: var(--fs-3);
  color: var(--warning);
  overflow-wrap: anywhere;
}

.accounts-relay__hint {
  font-size: var(--fs-2);
  color: var(--text-muted);
  white-space: nowrap;
}

.accounts-relay__flow {
  display: flex;
  align-items: stretch;
  justify-content: flex-start;
  min-width: 0;
  padding: 2px;
}

.accounts-relay__node {
  display: flex;
  align-items: stretch;
  flex: 0 1 auto;
  min-width: 0;
}

.accounts-relay__card {
  position: relative;
  isolation: isolate;
  display: flex;
  flex: 0 0 auto;
  flex-direction: column;
  width: var(--relay-card-width, 180px);
  max-width: 100%;
  gap: 5px;
  min-width: 0;
  padding: 7px 8px;
  overflow: hidden;
  background: var(--surface);
  border: 1px solid var(--border-soft);
  border-radius: var(--radius-control);
  cursor: grab;
  transition: border-color 0.16s ease, box-shadow 0.16s ease, opacity 0.16s ease;
}

.accounts-relay__card:hover {
  border-color: var(--border);
}

.accounts-relay__card:active {
  cursor: grabbing;
}

.accounts-relay__card.is-dragging {
  border-color: var(--accent);
  opacity: 0.38;
}

.accounts-relay__ghost {
  position: fixed;
  z-index: 1000;
  margin: 0;
  opacity: 0.96;
  pointer-events: none;
  box-shadow: var(--shadow);
  cursor: grabbing;
  transition: none;
}

html.dark .accounts-relay__card {
  background-color: var(--surface-raised);
  border-color: var(--border);
}

html.dark .accounts-relay__card:hover {
  border-color: var(--accent);
}

.accounts-relay__card.is-drop-before {
  border-color: var(--accent);
  box-shadow: inset 3px 0 0 var(--accent);
}

.accounts-relay__card.is-drop-after {
  border-color: var(--accent);
  box-shadow: inset -3px 0 0 var(--accent);
}

.accounts-relay__card-head {
  position: relative;
  z-index: 1;
  display: flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
  cursor: grab;
  touch-action: none;
  user-select: none;
}

.accounts-relay__grip {
  flex: 0 0 auto;
  color: var(--text-muted);
  font-size: var(--fs-2);
  line-height: 1;
  letter-spacing: -2px;
  cursor: grab;
  user-select: none;
}

.accounts-relay__watermark {
  position: absolute;
  top: 7%;
  left: 40%;
  z-index: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  width: 68%;
  height: 86%;
  opacity: 0.22;
  pointer-events: none;
  user-select: none;
}

.accounts-relay__watermark-img {
  display: block;
  width: 100%;
  height: 100%;
  object-fit: contain;
}

html.dark .accounts-relay__watermark {
  opacity: 0.28;
}

html.dark .accounts-relay__watermark--chatgpt .accounts-relay__watermark-img {
  content: url("/openai-logo-dark.svg");
}

html.dark .accounts-relay__watermark--opencode .accounts-relay__watermark-img {
  content: url("/opencode-logo-dark.svg");
}

.accounts-relay__name {
  min-width: 0;
  overflow: hidden;
  font-size: var(--fs-4);
  font-weight: 500;
  white-space: nowrap;
  text-overflow: ellipsis;
}

.accounts-relay__config {
  position: relative;
  z-index: 1;
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}

.accounts-relay__config :deep(.el-select),
.accounts-relay__config :deep(.el-input) {
  width: 100%;
}

.accounts-relay__config .accounts-relay__warn,
.accounts-relay__empty {
  overflow: hidden;
  font-size: var(--fs-2);
  white-space: nowrap;
  text-overflow: ellipsis;
}

.accounts-relay__empty {
  color: var(--text-muted);
}

.accounts-relay__link {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  align-self: center;
  flex: 0 0 30px;
  width: 30px;
  height: 24px;
  padding: 0 3px;
  border: 0;
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
  transition: color 0.16s ease, transform 0.16s ease;
}

.accounts-relay__link:hover:not(:disabled),
.accounts-relay__link:focus-visible {
  color: var(--accent);
}

.accounts-relay__link:disabled {
  opacity: 0.45;
  cursor: default;
}

.accounts-relay__link-svg {
  width: 100%;
  height: 100%;
  overflow: visible;
}

.accounts-relay__link-line {
  fill: none;
  stroke: currentColor;
  stroke-width: 1.5;
  stroke-linecap: round;
}

.accounts-relay__link-head {
  fill: none;
  stroke: currentColor;
  stroke-width: 1.5;
  stroke-linecap: round;
  stroke-linejoin: round;
}

@media (max-width: 720px) {
  .accounts-relay__flow {
    flex-direction: column;
  }

  .accounts-relay__node {
    flex-direction: column;
    width: 100%;
    max-width: none;
  }

  .accounts-relay__card {
    width: 100%;
  }

  .accounts-relay__link {
    width: 24px;
    height: 22px;
    margin: 2px 0;
    transform: rotate(90deg);
  }
}

.accounts-instances {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}

.accounts-pill {
  font-size: var(--fs-3);
  color: var(--text-secondary);
  background: var(--overlay-faint);
  border: 1px solid var(--border-soft);
  border-radius: 999px;
  padding: 2px 10px;
}

.accounts-alert-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 10px;
  padding: 8px 12px;
  border-radius: var(--radius-control);
  font-size: var(--fs-5);
  border: 1px solid var(--border);
  overflow-wrap: anywhere;
}

.accounts-alert-bar.is-warning {
  color: var(--warning);
  background: var(--warning-fill);
  border-color: var(--warning-line);
}

.accounts-alert-bar.is-info {
  color: var(--accent);
  background: var(--accent-soft);
  border-color: var(--accent-line);
}

.accounts-alert-bar__actions {
  display: flex;
  align-items: center;
  gap: 4px;
  flex: 0 0 auto;
}

.accounts-pill.is-ready {
  color: var(--success);
  border-color: var(--success);
  background: var(--success-fill);
}

.accounts-pill.is-unsupported {
  color: var(--warning);
  border-color: var(--warning-line);
  background: var(--warning-fill);
}

.accounts-count {
  margin-left: 6px;
  padding: 1px 8px;
  border-radius: 999px;
  background: var(--overlay-faint);
  border: 1px solid var(--border-soft);
  font-size: var(--fs-2);
  font-weight: 500;
  color: var(--text-secondary);
}

.accounts-hint {
  margin-left: 8px;
  font-size: var(--fs-3);
  font-weight: 400;
  color: var(--text-muted);
}

.accounts-hint::before {
  content: "·";
  margin-right: 8px;
  color: var(--border);
}

.accounts-action-danger,
.accounts-row__remove {
  color: var(--text-muted);
  transition: color 0.14s ease;
}

.accounts-action-danger:hover:not(:disabled),
.accounts-row__remove:hover:not(:disabled),
.accounts-row__remove:focus-visible {
  color: var(--danger);
}

.accounts-head-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
}

.accounts-head-actions :deep(.el-button + .el-button) {
  margin-left: 0;
}

.accounts-alert {
  margin: 0;
}

.accounts-empty {
  padding: 20px 12px;
  text-align: center;
  color: var(--text-secondary);
  font-size: var(--fs-4);
}

.accounts-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 6px;
  border: 0;
  border-radius: 0;
  background: transparent;
  overflow: visible;
}

.accounts-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 6px 10px;
  padding: 7px 10px;
  border: 1px solid var(--border-soft);
  border-radius: var(--radius-control);
  background: var(--surface);
  min-width: 0;
  transition: background-color 0.14s ease, border-color 0.14s ease;
}

.accounts-row:hover {
  background: var(--overlay-faint);
  border-color: var(--border);
}

.accounts-row.is-active {
  background: var(--accent-soft);
  border-color: var(--accent-line);
  box-shadow: inset 3px 0 0 var(--accent);
}

.accounts-row.is-active .accounts-row__label {
  font-weight: 600;
}

.accounts-row__quota {
  padding: 1px 7px;
  border-radius: 999px;
  border: 1px solid var(--border-soft);
  background: var(--overlay-faint);
  color: var(--text-secondary);
  font-size: var(--fs-2);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.accounts-row__main {
  display: flex;
  flex-direction: row;
  align-items: center;
  flex-wrap: wrap;
  gap: 4px 10px;
  min-width: 0;
  flex: 1 1 240px;
}

.accounts-row__primary {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px 8px;
  min-width: 0;
  max-width: 100%;
}

.accounts-row__meta {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 4px 8px;
  padding-left: 0;
  min-width: 0;
  max-width: 100%;
}

.accounts-row__index {
  flex: 0 0 auto;
  min-width: 18px;
  font-family: var(--font-mono);
  font-size: var(--fs-4);
  color: var(--text-muted);
  font-variant-numeric: tabular-nums;
}

.accounts-row__label {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: var(--fs-5);
  font-weight: 500;
}

.accounts-row__mask {
  font-size: var(--fs-4);
  color: var(--text-secondary);
  font-family: var(--font-mono);
}

.accounts-row__sub {
  min-width: 0;
  max-width: 100%;
  overflow: hidden;
  font-size: var(--fs-4);
  color: var(--text-secondary);
  white-space: nowrap;
  text-overflow: ellipsis;
}

.accounts-row__edit {
  width: 22px;
  height: 22px;
  padding: 0;
  color: var(--text-muted);
  opacity: 0.62;
}

.accounts-row__auto {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  color: var(--text-muted);
  font-size: var(--fs-3);
  cursor: pointer;
  user-select: none;
  white-space: nowrap;
}

.accounts-row__reorder {
  display: inline-flex;
  align-items: center;
  opacity: 0.62;
}

.accounts-row__edit,
.accounts-row__reorder {
  transition: opacity 0.14s ease, color 0.14s ease;
}

.accounts-row:hover .accounts-row__edit,
.accounts-row:focus-within .accounts-row__edit,
.accounts-row:hover .accounts-row__reorder,
.accounts-row:focus-within .accounts-row__reorder,
.accounts-row__edit:hover {
  opacity: 1;
}

.accounts-row__edit:hover,
.accounts-row__edit:focus-visible {
  color: var(--text);
}

.accounts-row__reorder :deep(.el-button) {
  padding: 4px;
}

@media (prefers-reduced-motion: reduce) {
  .accounts-card,
  .accounts-row,
  .accounts-row__edit,
  .accounts-row__reorder,
  .accounts-row__remove,
  .accounts-guard__thresholds,
  .accounts-relay__card,
  .accounts-relay__link,
  .accounts-action-danger {
    transition: none;
  }
}

:global(.accounts-dialog-body),
:global(.accounts-field) {
  display: flex;
  flex-direction: column;
  gap: 6px;
  font-size: var(--fs-4);
  color: var(--text-secondary);
}

:global(.accounts-dialog-desc) {
  margin: 0;
  color: var(--text-secondary);
  font-size: var(--fs-4);
  line-height: 1.5;
}

:global(.od-login__hint) {
  margin: 0;
  color: var(--text-secondary);
  font-size: var(--fs-4);
  line-height: 1.5;
}

:global(.od-login__code) {
  align-self: center;
  padding: 8px 21px;
  border-radius: var(--radius-control);
  border: 1px solid var(--border-soft);
  background: var(--surface);
  color: var(--text);
  font-size: var(--fs-7);
  font-weight: 600;
  letter-spacing: 0.16em;
  font-variant-numeric: tabular-nums;
  user-select: all;
}

.accounts-row__actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  flex: 0 0 auto;
  margin-left: auto;
}

.accounts-row__actions :deep(.el-button + .el-button) {
  margin-left: 0;
}
</style>
