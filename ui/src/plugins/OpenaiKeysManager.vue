<script setup>
import { computed, reactive, ref, shallowReactive, watch } from 'vue';
import {
  Activity,
  Building2,
  ChevronRight,
  CircleAlert,
  Cpu,
  ExternalLink,
  KeyRound,
  Link2,
  Plus,
  RefreshCw,
  RotateCcw,
  ShieldCheck,
  Trash2,
  Wallet,
} from '@lucide/vue';
import { InfoFilled } from '@element-plus/icons-vue';
import {
  addOpenaiAccount,
  addOpenaiKey,
  activateOpenaiKey,
  clearOpenaiAdminKey,
  formatOpenaiCount,
  formatOpenaiKeyMask,
  formatOpenaiMoney,
  formatOpenaiTime,
  formatOpenaiUnix,
  loadOpenaiBilling,
  loadOpenaiKeys,
  removeOpenaiAccount,
  removeOpenaiKey,
  renameOpenaiAccount,
  restoreOriginalOpenaiKey,
  setOpenaiAdminKey,
} from './openaiKeys.js';
import { openExternalLink, toastSuccess } from '../shell/notify.js';
import { isLoading } from '../shell/loading.js';
import { openHarnessWindow, startWorkbench } from '../store.js';

const props = defineProps({
  modelValue: { type: Boolean, default: false },
});
const emit = defineEmits(['update:modelValue']);
const OPENAI_BILLING_URL = 'https://platform.openai.com/settings/organization/billing/overview';
const TARGET_TIP =
  '凭据引用（apiKeyEnv）是固定的，改不了。「可写」只表示这里能换 Key。';

const visible = computed({
  get: () => props.modelValue,
  set: (value) => emit('update:modelValue', value),
});

const loading = ref(false);
const refreshing = ref(false);
const startingHost = ref(false);
const busy = ref('');
const error = ref('');
const view = ref(null);
const hostMissing = computed(() => /工作台还没有打开/.test(error.value));
const orgDraft = ref('');
const addOrgOpen = ref(false);
const renameDraft = ref(null);
const selectedAccountId = ref('');
watch(selectedAccountId, () => { renameDraft.value = null; });
const keyLabel = reactive({});
const keyValue = reactive({});
const keyFormOpen = reactive({});
const adminValue = reactive({});
const adminOpen = reactive({});
const adminReplaceOpen = reactive({});
const billing = shallowReactive({});
const recentFilter = ref('all');
let loadSeq = 0;

const RECENT_OPTIONS = [
  { value: 'all', label: '全部时间' },
  { value: 'today', label: '今天' },
  { value: 'yesterday', label: '昨天' },
  { value: 'week', label: '本周至今' },
  { value: 'month', label: '本月至今' },
  { value: '7', label: '最近 7 天' },
  { value: '14', label: '最近 14 天' },
  { value: '30', label: '最近 30 天' },
  { value: '90', label: '最近 90 天' },
];

function recentRange(value) {
  if (value === 'all') return null;
  const now = new Date();
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const day = 86_400_000;
  if (value === 'today') return { from: today, to: null };
  if (value === 'yesterday') return { from: today - day, to: today };
  if (value === 'week') {
    const mondayOffset = (new Date(today).getDay() + 6) % 7;
    return { from: today - mondayOffset * day, to: null };
  }
  if (value === 'month') return { from: new Date(now.getFullYear(), now.getMonth(), 1).getTime(), to: null };
  const days = Number(value);
  return Number.isFinite(days) ? { from: today - (days - 1) * day, to: null } : null;
}

function visibleRows(accountId) {
  const rows = billing[accountId]?.rows || [];
  const range = recentRange(recentFilter.value);
  if (range === null) return rows;
  return rows.filter((row) => {
    const usedAt = Number(row.lastUsedAt) * 1000;
    return Number.isFinite(usedAt) && usedAt >= range.from && (range.to === null || usedAt < range.to);
  });
}

const accounts = computed(() => view.value?.accounts || []);
const activeKey = computed(() => view.value?.keys?.find((key) => key.active) || null);
const activeAccountId = computed(() => activeKey.value?.accountId || '');
const activeAccount = computed(() =>
  accounts.value.find((account) => account.id === activeAccountId.value) || null,
);
const selectedAccount = computed(() =>
  accounts.value.find((account) => account.id === selectedAccountId.value)
  || activeAccount.value
  || accounts.value[0]
  || null,
);
const visibleAccounts = computed(() => (selectedAccount.value ? [selectedAccount.value] : []));

function syncSelectedAccount(state) {
  const list = state?.accounts || [];
  if (list.some((account) => account.id === selectedAccountId.value)) return;
  const activeAcct = state?.keys?.find((key) => key.active)?.accountId || '';
  selectedAccountId.value = list.some((account) => account.id === activeAcct)
    ? activeAcct
    : (list[0]?.id || '');
}

function selectAccount(accountId) {
  selectedAccountId.value = accountId;
  const account = accounts.value.find((entry) => entry.id === accountId);
  if (account && hasAdmin(account) && !hasBillingSnapshot(accountId) && !billing[accountId]?.loading) {
    void loadBilling(accountId);
  }
}

function onOrgTabKeydown(event) {
  const list = accounts.value;
  if (list.length === 0) return;
  const buttons = Array.from(event.currentTarget.querySelectorAll('[role="tab"]'));
  const index = buttons.indexOf(event.target);
  if (index < 0) return;
  let next = -1;
  if (event.key === 'ArrowRight') next = (index + 1) % list.length;
  else if (event.key === 'ArrowLeft') next = (index - 1 + list.length) % list.length;
  else if (event.key === 'Home') next = 0;
  else if (event.key === 'End') next = list.length - 1;
  if (next < 0) return;
  event.preventDefault();
  selectAccount(list[next].id);
  buttons[next]?.focus();
}

function accountKeys(accountId) {
  return (view.value?.keys || []).filter((key) => key.accountId === accountId);
}

function hasAdmin(account) {
  return account.adminKeyConfigured === true;
}

function isKeyFormVisible(accountId) {
  return accountKeys(accountId).length === 0 || keyFormOpen[accountId] === true;
}

function billingErrorTitle(errorValue) {
  if (errorValue?.code === 'rate_limited') return 'OpenAI 管理接口暂时限流';
  if (errorValue?.code === 'local_rate_limited') return '用量查询已自动限频';
  if (errorValue?.code === 'insufficient_quota') return '组织额度或余额不足';
  if (errorValue?.code === 'admin_key_invalid') return 'Admin key 无效，或没有读用量的权限';
  return '用量读取失败';
}

function rowName(row) {
  const base = row.label || row.redactedValue || row.apiKeyId || '未归属';
  if (row.match === 'ambiguous') return base + '（后缀重复）';
  if (row.match === 'unmatched') return base + '（未匹配）';
  return base;
}

function rowLimit(row) {
  return row.spendLimit ? formatOpenaiMoney(row.spendLimit.amount, row.spendLimit.currency) : '—';
}

async function loadBilling(accountId, refresh = false) {
  if (!visible.value) return;
  const previous = billing[accountId];
  // 局部刷新：保留上一份可用快照，按钮转 loading，数字与表格等新结果回来再替换。
  // 只有首次读取（没有 available / error）才显示整块「读取用量中…」。
  const pending = refresh && previous ? { ...previous, loading: true } : { loading: true };
  billing[accountId] = pending;
  try {
    const result = await loadOpenaiBilling(accountId, refresh);
    if (billing[accountId] !== pending) return;
    // 限流/失败时保留上次数字，只把错误单独显示；整块替换会让刷新失败看起来像没数据。
    billing[accountId] = result.error && previous?.available
      ? { ...previous, loading: false, error: result.error }
      : { ...result, loading: false };
  } catch (failure) {
    if (billing[accountId] !== pending) return;
    // 没有上次数字时不给 available：否则界面会把「读取失败」画成「本月费用 0.00 美元」。
    billing[accountId] = {
      ...(previous?.available ? previous : {}),
      loading: false,
      error: { code: 'rpc_failed', message: String(failure?.message ?? failure) },
    };
  }
}

function hasBillingSnapshot(accountId) {
  const current = billing[accountId];
  return Boolean(current && (current.available || current.error));
}

async function load() {
  const seq = ++loadSeq;
  const initial = view.value === null;
  if (initial) loading.value = true;
  else refreshing.value = true;
  error.value = '';
  try {
    const next = await loadOpenaiKeys();
    if (seq !== loadSeq) return;
    view.value = next;
    syncSelectedAccount(next);
    loading.value = false;
    // 打开弹窗只显示上次成功的快照，不自动查询：一次刷新最多 4 个管理请求，
    // 和别的管理客户端共用每分钟 30 次额度，否则只是打开弹窗就弹限流警告。
    for (const [id, snapshot] of Object.entries(next.billingSnapshots || {})) {
      if (billing[id] === undefined) billing[id] = { available: true, ...snapshot, loading: false };
    }
  } catch (failure) {
    if (seq !== loadSeq) return;
    const message = String(failure?.message ?? failure);
    error.value = message;
    if (/工作台还没有打开/.test(message)) {
      view.value = null;
    }
  } finally {
    if (seq === loadSeq) {
      loading.value = false;
      refreshing.value = false;
    }
  }
}

async function run(key, action) {
  if (busy.value) return;
  busy.value = key;
  error.value = '';
  try {
    await action();
  } catch (failure) {
    error.value = String(failure?.message ?? failure);
  } finally {
    busy.value = '';
  }
}

async function refresh() {
  await load();
}

// 管理数据只由当前内核的插件 Host 持有。壳不复制一组状态、也不直接改
// `.credentials.yaml`；这里给一个明确的启动入口，用户不用先去概览页手动
// 启动工作台。
async function startHostAndLoad() {
  startingHost.value = true;
  error.value = '';
  try {
    if (await startWorkbench({ openWindow: false })) {
      if (visible.value) await load();
    } else {
      error.value = '工作台还没有打开；请查看启动日志后重试';
    }
  } catch (failure) {
    error.value = String(failure?.message ?? failure);
  } finally {
    startingHost.value = false;
  }
}

async function addAccount() {
  const label = orgDraft.value.trim();
  if (label === '') return;
  await run('add-account', async () => {
    const added = await addOpenaiAccount(label);
    orgDraft.value = '';
    addOrgOpen.value = false;
    view.value = added.state;
    selectedAccountId.value = added.accountId;
    keyLabel[added.accountId] = '';
    keyValue[added.accountId] = '';
    keyFormOpen[added.accountId] = true;
    adminValue[added.accountId] = '';
    toastSuccess('已添加组织，接下来绑定对话 API Key');
  });
}

async function renameAccount(account) {
  const label = renameDraft.value?.trim();
  if (!label || label === account.label || refreshing.value) return;
  await run('rename-account', async () => {
    view.value = await renameOpenaiAccount(account.id, label);
    renameDraft.value = null;
    toastSuccess('已修改组织名称');
  });
}

async function removeAccount(account) {
  await run('remove-account:' + account.id, async () => {
    view.value = await removeOpenaiAccount(account.id);
    delete billing[account.id];
    delete keyFormOpen[account.id];
    delete adminOpen[account.id];
    delete adminReplaceOpen[account.id];
    syncSelectedAccount(view.value);
    if (selectedAccount.value && hasAdmin(selectedAccount.value) && !hasBillingSnapshot(selectedAccount.value.id) && !billing[selectedAccount.value.id]?.loading) {
      void loadBilling(selectedAccount.value.id);
    }
    toastSuccess('已删除组织');
  });
}

async function bindKey(account) {
  const key = String(keyValue[account.id] || '').trim();
  if (key === '') return;
  await run('key:' + account.id, async () => {
    const added = await addOpenaiKey(account.id, keyLabel[account.id] || '', key);
    view.value = added.state;
    keyLabel[account.id] = '';
    keyValue[account.id] = '';
    keyFormOpen[account.id] = false;
    // 「第一把」是**这个组织**的第一把：`state.keys` 是所有组织的 Key，
    // 别的组织先绑过 Key 时这里就永远不是 1，首把不会自动生效。
    const accountKeyCount = added.state.keys.filter((row) => row.accountId === account.id).length;
    if (accountKeyCount === 1 && added.state.target.writable) {
      view.value = await activateOpenaiKey(added.keyId);
    }
    toastSuccess('已绑定对话 API Key');
  });
}

async function selectKey(key) {
  if (key.active || !view.value?.target?.writable) return;
  await run('activate-key:' + key.id, async () => {
    view.value = await activateOpenaiKey(key.id);
    toastSuccess(`已切换生效 Key：${key.label}`);
  });
}

async function restoreOriginal() {
  await run('restore-original', async () => {
    view.value = await restoreOriginalOpenaiKey();
    toastSuccess('已恢复接入前的原 Key');
  });
}

async function removeKey(key) {
  await run('remove-key:' + key.id, async () => {
    view.value = await removeOpenaiKey(key.id);
    toastSuccess('已删除 Key');
  });
}

async function bindAdmin(account) {
  const key = String(adminValue[account.id] || '').trim();
  if (key === '') return;
  await run('admin:' + account.id, async () => {
    view.value = await setOpenaiAdminKey(account.id, key);
    adminValue[account.id] = '';
    adminOpen[account.id] = false;
    adminReplaceOpen[account.id] = false;
    await loadBilling(account.id, true);
    toastSuccess('已绑定 Admin key，正在读取该组织用量');
  });
}

async function clearAdmin(account) {
  await run('admin-clear:' + account.id, async () => {
    view.value = await clearOpenaiAdminKey(account.id);
    delete billing[account.id];
    adminOpen[account.id] = false;
    adminReplaceOpen[account.id] = false;
    toastSuccess('已清除 Admin key，账单不再查询');
  });
}

function refreshBilling(account) {
  return loadBilling(account.id, true);
}

watch(
  () => props.modelValue,
  (open) => {
    if (open) {
      void load();
    } else {
      loadSeq += 1;
      for (const id of Object.keys(billing)) delete billing[id];
      addOrgOpen.value = false;
      renameDraft.value = null;
    }
  },
  { immediate: true },
);
</script>

<template>
  <el-dialog
    v-model="visible"
    class="ok-dialog"
    title="OpenAI API Key 管理"
    width="min(860px, calc(100vw - 32px))"
    align-center
    :close-on-click-modal="false"
    append-to-body
    destroy-on-close
  >
    <template #header>
      <div class="ok-row">
        <span class="ok-badge" aria-hidden="true"><KeyRound :size="16" /></span>
        <div class="ok-col is-xs">
          <span class="ok-kpi ok-serif">OpenAI API Key 管理</span>
          <span class="ok-muted">对话 Key 按组织分组，当前生效哪把可以随时切</span>
        </div>
      </div>
    </template>

    <div v-if="loading && !view">
      <p class="ok-muted" role="status">正在连接 OpenAI API Key 插件…</p>
      <el-skeleton :rows="5" animated />
    </div>
    <div v-else class="ok-col">
      <el-alert
        v-if="error && !(hostMissing && !view)"
        type="error"
        :title="error"
        closable
        show-icon
        @close="error = ''"
      />

      <template v-if="view">
        <section class="ok-card ok-col">
          <div class="ok-row ok-status-row">
            <div class="ok-row">
              <span class="ok-dot" :class="{ 'is-on': !!activeKey }" aria-hidden="true" />
              <span class="ok-muted">当前生效</span>
              <template v-if="activeKey">
                <strong class="ok-lbl">{{ activeAccount ? activeAccount.label + ' · ' : '' }}{{ activeKey.label }}</strong>
                <code class="ok-code">sk-...{{ activeKey.last4 }}</code>
                <el-button v-if="activeAccount && selectedAccount && activeAccount.id !== selectedAccount.id" link type="primary" size="small" @click="selectAccount(activeAccount.id)">定位</el-button>
              </template>
              <template v-else-if="view.target?.configured">
                <span class="ok-sec">外部已有凭据</span>
                <code v-if="view.target?.masked" class="ok-code">{{ formatOpenaiKeyMask(view.target.masked) }}</code>
              </template>
              <span v-else class="ok-muted">未指定生效 Key</span>

              <el-popconfirm
                v-if="view.original?.configured"
                :title="'恢复接入前的原 Key（' + view.original.masked + '）？'"
                confirm-button-text="恢复"
                cancel-button-text="取消"
                @confirm="restoreOriginal"
              >
                <template #reference>
                  <el-button text size="small" :loading="busy === 'restore-original'" :disabled="Boolean(busy)" :title="'原 Key：' + view.original.masked">
                    <RotateCcw :size="13" aria-hidden="true" />恢复原 Key
                  </el-button>
                </template>
              </el-popconfirm>
            </div>

            <div class="ok-row">
              <span class="ok-row ok-box ok-pill">
                <Link2 :size="13" aria-hidden="true" />
                <span class="ok-muted">固定引用</span>
                <code class="ok-code">{{ view.targetRef }}</code>
              </span>
              <el-tag size="small" :type="view.target.configured ? 'success' : 'info'" effect="plain">
                {{ view.target.configured ? '已配置' : '未配置' }}
              </el-tag>
              <el-tag size="small" type="info" effect="plain">{{ view.target.writable ? '可写' : '只读' }}</el-tag>
              <el-tooltip placement="top" effect="dark" :content="TARGET_TIP">
                <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="TARGET_TIP">
                  <InfoFilled />
                </el-icon>
              </el-tooltip>
              <el-button text size="small" :loading="refreshing" :disabled="Boolean(busy)" aria-label="刷新 Key 状态" title="刷新 Key 状态" @click="refresh">
                <RefreshCw :size="14" aria-hidden="true" />
              </el-button>
            </div>
          </div>

          <div class="ok-sep ok-col is-xs">
            <p class="ok-sec ok-muted">
              <strong>配置模型：</strong>工作台「设置 → 模型 → 第三方模型提供商」选
              <code class="ok-code">openai</code>，填一把有效的对话 Key，配置好模型保存。
            </p>
            <div class="ok-row">
              <el-button size="small" type="primary" plain :loading="isLoading('openHarness')" @click="openHarnessWindow">去工作台配置 OpenAI 模型</el-button>
              <span class="ok-muted">只有一把 Key 的话，在模型页保存后就能直接用，不用在这里再绑。</span>
            </div>
            <p class="ok-sec ok-muted">
              <strong>切换并对话：</strong>在工作台「设置 → OpenAI API Key」选好 Key，回会话里用 OpenAI 模型。换 Key 从下一次请求生效。
            </p>
            <p class="ok-muted">
              API 只给到组织级的费用和 Token；余额、付款方式、发票去
              <el-button link type="primary" size="small" @click="openExternalLink(OPENAI_BILLING_URL, 'OpenAI Billing')">
                <ExternalLink :size="12" aria-hidden="true" />OpenAI Billing
              </el-button>
              查看。
            </p>
          </div>
        </section>

        <section class="ok-orgs ok-col">
          <div v-if="accounts.length > 0" class="ok-tabs-bar">
            <div class="page-tabs ok-tabs" role="tablist" aria-label="组织页签" @keydown="onOrgTabKeydown($event)">
              <button
                v-for="account in accounts"
                :key="account.id"
                type="button"
                role="tab"
                class="plugin-tab ok-tab-btn"
                :class="{ 'is-active': selectedAccount?.id === account.id }"
                :aria-selected="selectedAccount?.id === account.id"
                :tabindex="selectedAccount?.id === account.id ? 0 : -1"
                @click="selectAccount(account.id)"
              >
                <span v-if="activeAccountId === account.id" class="ok-dot is-on" aria-hidden="true" />
                <span>{{ account.label }}</span>
              </button>
            </div>
            <el-button text size="small" @click="addOrgOpen = !addOrgOpen">
              <Plus :size="13" aria-hidden="true" />{{ addOrgOpen ? '收起' : '添加组织' }}
            </el-button>
          </div>

          <div v-if="addOrgOpen || accounts.length === 0" class="ok-form-box">
            <div class="ok-row ok-form">
              <el-input v-model="orgDraft" placeholder="新组织名称，例如：个人 / 团队 A" maxlength="80" @keyup.enter="addAccount" />
              <el-button type="primary" :loading="busy === 'add-account'" :disabled="orgDraft.trim() === ''" @click="addAccount">
                <Plus :size="14" aria-hidden="true" />添加组织
              </el-button>
              <el-button v-if="accounts.length > 0" text @click="addOrgOpen = false">取消</el-button>
            </div>
          </div>

          <div v-if="accounts.length === 0" class="ok-form-box ok-col">
            <strong class="ok-lbl">管理多把 Key</strong>
            <div class="ok-sec ok-col">
              <div class="ok-row"><span class="ok-step">1</span><span>先加一个组织分组，比如「个人」或「工作团队」。</span></div>
              <div class="ok-row"><span class="ok-step">2</span><span>绑定用于对话的 API Key，之后可随时切当前生效的那把。</span></div>
              <div class="ok-row"><span class="ok-step">3</span><span>想看费用再绑组织的 Admin key，费用、Token 和请求数在本地就能读。</span></div>
            </div>
          </div>

          <div
            v-for="account in visibleAccounts"
            :key="account.id"
            role="tabpanel"
            :aria-label="account.label"
            class="ok-card ok-col ok-org"
            :class="{ 'is-on': activeAccountId === account.id }"
          >
            <div class="ok-row ok-spread ok-org-hd">
              <div class="ok-row ok-org-name">
                <Building2 :size="15" aria-hidden="true" />
                <strong>{{ account.label }}</strong>
                <el-tag v-if="activeAccountId === account.id" type="success" size="small">生效中</el-tag>
              </div>

              <div class="ok-row">
                <el-button v-if="renameDraft === null" text size="small" :disabled="Boolean(busy)" @click="renameDraft = account.label">重命名</el-button>
                <el-popconfirm
                  v-if="accountKeys(account.id).length === 0"
                  title="删除这个组织？"
                  confirm-button-text="删除"
                  cancel-button-text="取消"
                  @confirm="removeAccount(account)"
                >
                  <template #reference>
                    <el-button text type="danger" size="small" :loading="busy === 'remove-account:' + account.id" :disabled="Boolean(busy)">
                      <Trash2 :size="13" aria-hidden="true" />删除组织
                    </el-button>
                  </template>
                </el-popconfirm>
                <el-tooltip v-else content="请先删除该组织下的所有对话 Key 后再删除组织" placement="top">
                  <span>
                    <el-button text type="danger" size="small" disabled><Trash2 :size="13" aria-hidden="true" />删除组织</el-button>
                  </span>
                </el-tooltip>
              </div>
            </div>

            <form v-if="renameDraft !== null" class="ok-row ok-form ok-form-box" @submit.prevent="renameAccount(account)">
              <el-input v-model="renameDraft" aria-label="组织名称" maxlength="80" :disabled="Boolean(busy)" />
              <el-button native-type="submit" type="primary" :loading="busy === 'rename-account'" :disabled="Boolean(busy) || refreshing || !renameDraft.trim() || renameDraft.trim() === account.label">保存名称</el-button>
              <el-button text :disabled="Boolean(busy)" @click="renameDraft = null">取消</el-button>
            </form>

            <div class="ok-col">
              <div class="ok-row ok-spread">
                <strong class="ok-row ok-sec"><KeyRound :size="14" aria-hidden="true" />对话 API Key</strong>
                <el-button v-if="accountKeys(account.id).length > 0" text size="small" @click="keyFormOpen[account.id] = !keyFormOpen[account.id]">
                  <Plus :size="13" aria-hidden="true" />{{ keyFormOpen[account.id] ? '收起' : '绑定 Key' }}
                </el-button>
              </div>

              <div v-if="accountKeys(account.id).length === 0" class="ok-muted">
                这个组织还没有对话 Key。{{
                  view.target?.writable
                    ? '绑第一把会自动设为当前生效。'
                    : '绑第一把只存入列表；当前凭据引用只读，暂时不能设为生效。'
                }}
              </div>

              <div v-if="accountKeys(account.id).length > 0" class="ok-col is-xs">
                <div v-for="key in accountKeys(account.id)" :key="key.id" class="ok-row ok-box ok-key" :class="{ 'is-on': key.active }">
                  <span class="ok-dot" :class="{ 'is-on': key.active }" aria-hidden="true" />
                  <span class="ok-lbl">{{ key.label }}</span>
                  <code class="ok-code">sk-...{{ key.last4 }}</code>
                  <el-tag v-if="key.active" type="success" size="small">DSH 生效中</el-tag>
                  <span class="ok-grow" />
                  <el-tooltip v-if="!key.active" :disabled="Boolean(view.target?.writable)" content="当前凭据引用只读，无法写入；请先在 Models 设置中检查" placement="top">
                    <span>
                      <el-button size="small" :disabled="!view.target?.writable || Boolean(busy)" :loading="busy === 'activate-key:' + key.id" @click="selectKey(key)">
                        设为生效
                      </el-button>
                    </span>
                  </el-tooltip>
                  <el-tooltip :disabled="!key.active" content="当前生效中，请先切换到其他 Key 再删除" placement="top">
                    <span>
                      <el-popconfirm title="删除这把对话 Key？" confirm-button-text="删除" cancel-button-text="取消" :disabled="key.active" @confirm="removeKey(key)">
                        <template #reference>
                          <el-button text type="danger" size="small" :disabled="key.active || Boolean(busy)" :loading="busy === 'remove-key:' + key.id">
                            <Trash2 :size="13" aria-hidden="true" />删除
                          </el-button>
                        </template>
                      </el-popconfirm>
                    </span>
                  </el-tooltip>
                </div>
              </div>

              <div v-if="isKeyFormVisible(account.id)" class="ok-form-box">
                <div class="ok-row ok-form">
                  <el-input v-model="keyLabel[account.id]" placeholder="备注，例如：日常主力" maxlength="80" />
                  <el-input v-model="keyValue[account.id]" type="password" show-password placeholder="sk-..." autocomplete="new-password" @keyup.enter="bindKey(account)" />
                  <el-button type="primary" :loading="busy === 'key:' + account.id" :disabled="String(keyValue[account.id] || '').trim() === ''" @click="bindKey(account)">
                    <KeyRound :size="14" aria-hidden="true" />绑定 Key
                  </el-button>
                  <el-button v-if="accountKeys(account.id).length > 0" text @click="keyFormOpen[account.id] = false">取消</el-button>
                </div>
              </div>
            </div>

            <div v-if="accountKeys(account.id).length > 0" class="ok-col ok-sep">
              <strong v-if="hasAdmin(account) || adminOpen[account.id]" class="ok-row ok-sec">
                <ShieldCheck :size="14" aria-hidden="true" />Admin key · 查用量
              </strong>
              <div v-if="hasAdmin(account)" class="ok-row">
                <code class="ok-code">{{ account.adminKeyMasked }}</code>
                <el-tag size="small" type="success" effect="plain">已绑定</el-tag>
                <span class="ok-grow" />
                <el-button size="small" :loading="billing[account.id]?.loading" @click="refreshBilling(account)">
                  <RefreshCw :size="13" aria-hidden="true" />刷新用量
                </el-button>
                <el-button text size="small" @click="adminReplaceOpen[account.id] = !adminReplaceOpen[account.id]">
                  {{ adminReplaceOpen[account.id] ? '收起' : '更换' }}
                </el-button>
                <el-popconfirm title="清除该组织的 Admin key？清除后不再查这个组织的用量。" confirm-button-text="清除" cancel-button-text="取消" @confirm="clearAdmin(account)">
                  <template #reference>
                    <el-button text type="danger" size="small" :loading="busy === 'admin-clear:' + account.id" :disabled="Boolean(busy)">
                      <Trash2 :size="13" aria-hidden="true" />清除
                    </el-button>
                  </template>
                </el-popconfirm>
              </div>
              <div v-if="hasAdmin(account) && adminReplaceOpen[account.id]" class="ok-form-box">
                <div class="ok-row ok-form">
                  <el-input v-model="adminValue[account.id]" type="password" show-password placeholder="输入新的 sk-admin-..." autocomplete="new-password" @keyup.enter="bindAdmin(account)" />
                  <el-button type="primary" :loading="busy === 'admin:' + account.id" :disabled="String(adminValue[account.id] || '').trim() === ''" @click="bindAdmin(account)">
                    <ShieldCheck :size="14" aria-hidden="true" />更新 Admin key
                  </el-button>
                  <el-button text @click="adminReplaceOpen[account.id] = false">取消</el-button>
                </div>
              </div>
              <div v-if="!hasAdmin(account) && !adminOpen[account.id]" class="ok-row ok-spread">
                <span class="ok-row ok-muted"><ShieldCheck :size="14" aria-hidden="true" />Admin key · 查用量</span>
                <el-button text size="small" @click="adminOpen[account.id] = true">绑定 Admin key</el-button>
              </div>
              <div v-if="!hasAdmin(account) && adminOpen[account.id]" class="ok-form-box">
                <div class="ok-row ok-form">
                  <el-input v-model="adminValue[account.id]" type="password" show-password placeholder="sk-admin-..." autocomplete="new-password" @keyup.enter="bindAdmin(account)" />
                  <el-button type="primary" :loading="busy === 'admin:' + account.id" :disabled="String(adminValue[account.id] || '').trim() === ''" @click="bindAdmin(account)">
                    <ShieldCheck :size="14" aria-hidden="true" />绑定 Admin key
                  </el-button>
                  <el-button text @click="adminOpen[account.id] = false">取消</el-button>
                </div>
              </div>

              <div v-if="hasAdmin(account)" class="ok-col">
                <div
                  v-if="billing[account.id]?.error"
                  class="ok-notice"
                  :class="{ 'is-warn': ['rate_limited', 'local_rate_limited'].includes(billing[account.id].error.code) }"
                >
                  <CircleAlert :size="16" aria-hidden="true" />
                  <div class="ok-col is-xs">
                    <strong>{{ billingErrorTitle(billing[account.id].error) }}</strong>
                    <span>{{ billing[account.id].error.message }}</span>
                    <el-button
                      v-if="billing[account.id].error.code === 'insufficient_quota'"
                      link
                      type="primary"
                      size="small"
                      @click="openExternalLink(OPENAI_BILLING_URL, 'OpenAI Billing')"
                    >
                      前往 OpenAI Billing 查看
                    </el-button>
                  </div>
                </div>
                <div v-if="billing[account.id]?.loading && !hasBillingSnapshot(account.id)" class="ok-muted">读取用量中…</div>
                <template v-if="billing[account.id]?.available">
                  <div class="ok-metrics" :class="{ 'is-busy': billing[account.id]?.loading }">
                    <div class="ok-box ok-col is-xs">
                      <span class="ok-row ok-muted"><Wallet :size="12" aria-hidden="true" />本月费用</span>
                      <strong class="ok-kpi">{{ formatOpenaiMoney(billing[account.id].totalCost, billing[account.id].currency) }}</strong>
                    </div>
                    <div class="ok-box ok-col is-xs">
                      <span class="ok-row ok-muted"><Cpu :size="12" aria-hidden="true" />Token</span>
                      <strong class="ok-kpi">{{ formatOpenaiCount(Number(billing[account.id].inputTokens || 0) + Number(billing[account.id].outputTokens || 0)) }}</strong>
                      <small class="ok-kpi-sub">输入 {{ formatOpenaiCount(billing[account.id].inputTokens) }} · 输出 {{ formatOpenaiCount(billing[account.id].outputTokens) }}</small>
                    </div>
                    <div class="ok-box ok-col is-xs">
                      <span class="ok-row ok-muted"><Activity :size="12" aria-hidden="true" />请求</span>
                      <strong class="ok-kpi">{{ formatOpenaiCount(billing[account.id].requests) }}</strong>
                    </div>
                  </div>
                  <p v-if="billing[account.id]?.mappingError" class="ok-muted">
                    项目 Key 元数据读取受限（{{ billing[account.id].mappingError }}），明细暂按 Key ID 展示。
                  </p>
                  <details v-if="visibleRows(account.id).length" class="openai-keys-details">
                    <summary class="ok-row ok-sum">
                      <ChevronRight :size="14" class="ok-chev" aria-hidden="true" />
                      <span>Key 明细（{{ visibleRows(account.id).length }}）</span>
                    </summary>
                    <div class="ok-twrap">
                      <table class="ok-tbl">
                        <colgroup>
                          <col style="width: 28%" />
                          <col style="width: 14%" />
                          <col style="width: 26%" />
                          <col style="width: 16%" />
                          <col style="width: 16%" />
                        </colgroup>
                        <thead>
                          <tr>
                            <th>Key</th>
                            <th class="is-num">费用</th>
                            <th>Token</th>
                            <th class="is-num">月度限额</th>
                            <th class="is-num">最近使用</th>
                          </tr>
                        </thead>
                        <tbody>
                          <tr v-for="row in visibleRows(account.id)" :key="row.storedKeyId || row.apiKeyId || rowName(row)">
                            <td>{{ rowName(row) }}</td>
                            <td class="is-num">{{ formatOpenaiMoney(row.cost, billing[account.id].currency) }}</td>
                            <td>{{ formatOpenaiCount(row.inputTokens) }} in / {{ formatOpenaiCount(row.outputTokens) }} out</td>
                            <td class="is-num">{{ rowLimit(row) }}</td>
                            <td class="is-num">{{ formatOpenaiUnix(row.lastUsedAt) }}</td>
                          </tr>
                        </tbody>
                      </table>
                    </div>
                  </details>
                  <div v-else class="ok-muted">{{ recentFilter === 'all' ? '本月没有可显示的用量记录。' : '该时间范围内没有使用记录。' }}</div>
                  <div class="ok-row ok-spread">
                    <p class="ok-muted">更新于 {{ formatOpenaiTime(billing[account.id].fetchedAt) }} · 仅统计本月（UTC）</p>
                    <div class="ok-row">
                      <span class="ok-muted">最近使用时间</span>
                      <el-select v-model="recentFilter" size="small" class="ok-filter" aria-label="按最近使用时间筛选">
                        <el-option v-for="option in RECENT_OPTIONS" :key="option.value" :label="option.label" :value="option.value" />
                      </el-select>
                    </div>
                  </div>
                </template>
                <div v-else-if="!billing[account.id]?.loading && !billing[account.id]?.error" class="ok-muted">
                  还没有读取这个组织的用量；点上方「刷新用量」读取。
                </div>
              </div>
            </div>
          </div>

        </section>
      </template>
      <el-empty
        v-else
        :description="hostMissing ? '管理数据在内核插件里，当前内核没跑。' : '读不到组织和 Key 状态，确认内置插件已启用、工作台正在运行。'"
        :image-size="38"
      >
        <el-button v-if="hostMissing" type="primary" :loading="startingHost" @click="startHostAndLoad">启动当前内核并管理</el-button>
        <el-button v-else @click="load">重试</el-button>
      </el-empty>
    </div>
  </el-dialog>
</template>

<style scoped>
:global(.el-dialog.ok-dialog) { display: flex; flex-direction: column; height: min(800px, calc(100dvh - 32px)); }
:global(.ok-dialog > .el-dialog__header) { flex: none; margin-right: 0; padding: 14px 18px 10px; border-bottom: 1px solid var(--border-soft); }
:global(.ok-dialog > .el-dialog__body) { flex: 1 1 auto; min-height: 0; overflow-y: auto; scrollbar-gutter: stable; padding: 12px 18px 16px; font-size: var(--fs-3); }
.ok-row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; min-width: 0; }
.ok-spread { justify-content: space-between; }
/* 顶部状态块固定两行：当前生效一行、固定引用一行。切组织页签时右侧的
   「定位」按钮出现与否不再把固定引用挤到另一行，整块的位置和高度保持不变。 */
.ok-status-row { flex-direction: column; align-items: stretch; }
.ok-grow { flex: 1 1 200px; }
.ok-col { display: grid; gap: 8px; min-width: 0; }
.ok-col.is-xs { gap: 4px; }
.ok-badge, .ok-step {
  display: inline-grid; place-items: center; flex: none; width: 26px; height: 26px;
  border: 1px solid var(--accent-line); border-radius: var(--radius-control); background: var(--accent-soft); color: var(--accent);
}
.ok-step { width: 20px; height: 20px; border-radius: 999px; font-size: var(--fs-2); font-weight: 600; }
.ok-serif { font-family: var(--font-serif); font-weight: 600; }
.ok-kpi { font-size: var(--fs-8); font-weight: 600; }
.ok-card { padding: 12px 14px; border: 1px solid var(--border-soft); border-radius: 8px; background: var(--surface-subtle); --el-component-size: 30px; }
.ok-org.is-on { box-shadow: inset 3px 0 0 var(--success); }
.ok-org-hd { padding-bottom: 6px; border-bottom: 1px solid var(--border-soft); }
.ok-org-name strong { font-size: var(--fs-6); overflow-wrap: anywhere; }
.ok-lbl { font-size: var(--fs-5); font-weight: 500; overflow-wrap: anywhere; }
.ok-sec { color: var(--text-secondary); font-size: var(--fs-4); }
.ok-muted { margin: 0; color: var(--text-muted); }
.ok-dot { flex: none; width: 7px; height: 7px; border-radius: 999px; background: var(--text-muted); }
.ok-dot.is-on { background: var(--success); }
.ok-box, .openai-keys-details { border: 1px solid var(--border-soft); border-radius: var(--radius-control); background: var(--surface-raised); padding: 8px 12px; }
.ok-pill { padding: 2px 7px; gap: 5px; }
.ok-sep { padding-top: 7px; border-top: 1px solid var(--border-soft); }
.ok-tabs-bar { display: flex; align-items: center; gap: 8px; border-bottom: 1px solid var(--border); }
.ok-tabs { flex: 1; min-width: 0; overflow-x: auto; border-bottom: 0; }
.ok-tab-btn { flex: none; white-space: nowrap; gap: 6px; padding: 0 10px; }
.ok-form-box { padding: 10px 12px; border: 1px dashed var(--border); border-radius: var(--radius-control); background: var(--surface); }
.ok-key:hover { border-color: var(--border); }
.ok-key.is-on { border-color: var(--success); background: var(--success-fill); }
.ok-form .el-input { flex: 1 1 160px; }
.ok-code { color: var(--text-secondary); font-family: var(--font-mono); overflow-wrap: anywhere; }
.ok-notice {
  display: flex; align-items: flex-start; gap: 8px; padding: 9px 11px; border: 1px solid var(--danger-line);
  border-radius: var(--radius-control); background: var(--danger-fill); color: var(--danger);
}
.ok-notice.is-warn { border-color: var(--warning-line); background: var(--warning-fill); color: var(--warning); }
.ok-metrics { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 8px; transition: opacity 0.18s ease; }
.ok-metrics.is-busy { opacity: 0.6; }
.ok-metrics, .ok-tbl { font-variant-numeric: tabular-nums; }
.ok-kpi-sub { color: var(--text-muted); font-size: var(--fs-2); }
.openai-keys-details { padding: 0; overflow: hidden; }
.ok-sum { padding: 7px 10px; color: var(--text-secondary); font-weight: 500; cursor: pointer; list-style: none; user-select: none; }
.ok-sum::-webkit-details-marker { display: none; }
.ok-sum:hover, .ok-tbl tbody tr:hover { background: var(--overlay-faint); }
.ok-chev { transition: transform 0.16s ease; }
.openai-keys-details[open] .ok-chev { transform: rotate(90deg); }
.ok-twrap { overflow-x: auto; border-top: 1px solid var(--border-soft); }
.ok-tbl { width: 100%; min-width: 620px; table-layout: fixed; border-collapse: collapse; }
.ok-tbl th, .ok-tbl td { padding: 6px 10px; text-align: left; border-bottom: 1px solid var(--border-soft); }
.ok-tbl tr:last-child td { border-bottom: 0; }
.ok-tbl th { color: var(--text-secondary); font-weight: 500; }
.ok-tbl .is-num { text-align: right; }
.ok-filter { width: 122px; }
@media (max-width: 720px) {
  .ok-spread { align-items: stretch; flex-direction: column; }
  .ok-metrics, .ok-form { display: grid; grid-template-columns: minmax(0, 1fr); align-items: stretch; }
}
</style>
