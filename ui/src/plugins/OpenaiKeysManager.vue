<script setup>
import { computed, reactive, ref, watch } from 'vue';
import {
  Building2,
  CircleAlert,
  KeyRound,
  Link2,
  Plus,
  RefreshCw,
  ShieldCheck,
  Trash2,
  Wallet,
} from '@lucide/vue';
import {
  addOpenaiAccount,
  addOpenaiKey,
  activateOpenaiKey,
  clearOpenaiAdminKey,
  formatOpenaiCount,
  formatOpenaiMoney,
  formatOpenaiTime,
  formatOpenaiUnix,
  loadOpenaiBilling,
  loadOpenaiKeys,
  removeOpenaiAccount,
  removeOpenaiKey,
  setOpenaiAdminKey,
  setOpenaiTargetRef,
} from './openaiKeys.js';
import { openExternalLink, toastSuccess } from '../shell/notify.js';
import { startWorkbench, store } from '../store.js';

const props = defineProps({
  modelValue: { type: Boolean, default: false },
});
const emit = defineEmits(['update:modelValue']);
const OPENAI_BILLING_URL = 'https://platform.openai.com/settings/organization/billing/overview';

const visible = computed({
  get: () => props.modelValue,
  set: (value) => emit('update:modelValue', value),
});

const loading = ref(false);
const startingHost = ref(false);
const busy = ref('');
const error = ref('');
const view = ref(null);
const hostMissing = computed(() => /工作台还没有打开/.test(error.value));
const targetDraft = ref('');
const orgDraft = ref('');
const keyLabel = reactive({});
const keyValue = reactive({});
const adminValue = reactive({});
const adminOpen = reactive({});
const billing = reactive({});
const recentFilter = ref('all');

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

function accountKeys(accountId) {
  return (view.value?.keys || []).filter((key) => key.accountId === accountId);
}

function hasAdmin(account) {
  return account.adminKeyConfigured === true;
}

function billingErrorTitle(errorValue) {
  if (errorValue?.code === 'rate_limited') return 'OpenAI 管理接口暂时限流';
  if (errorValue?.code === 'local_rate_limited') return '用量查询已自动限频';
  if (errorValue?.code === 'insufficient_quota') return '组织额度或余额不足';
  if (errorValue?.code === 'admin_key_invalid') return 'Admin key 无效或没有权限';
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
  const previous = billing[accountId];
  // 局部刷新：保留上一份可用快照，按钮转 loading，数字与表格等新结果回来再替换。
  // 只有首次读取（没有 available / error）才显示整块「读取用量中…」。
  billing[accountId] = refresh && previous ? { ...previous, loading: true } : { loading: true };
  try {
    billing[accountId] = { ...(await loadOpenaiBilling(accountId, refresh)), loading: false };
  } catch (failure) {
    billing[accountId] = {
      available: true,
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
  loading.value = true;
  error.value = '';
  try {
    const next = await loadOpenaiKeys();
    view.value = next;
    targetDraft.value = next.targetRef || 'OPENAI_API_KEY';
    for (const account of next.accounts || []) {
      if (account.adminKeyConfigured) await loadBilling(account.id);
    }
  } catch (failure) {
    error.value = String(failure?.message ?? failure);
  } finally {
    loading.value = false;
  }
}

async function run(key, action) {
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
    await startWorkbench({ openWindow: false });
    if (!(store.view && store.view.kernel && store.view.kernel.running)) {
      throw new Error('当前内核没有启动成功；请查看启动日志，或到概览页重试');
    }
    await load();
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
    view.value = added.state;
    keyLabel[added.accountId] = '';
    keyValue[added.accountId] = '';
    adminValue[added.accountId] = '';
    toastSuccess('已添加组织，接下来绑定对话 API Key');
  });
}

async function removeAccount(account) {
  await run('remove-account:' + account.id, async () => {
    view.value = await removeOpenaiAccount(account.id);
    delete billing[account.id];
    toastSuccess('已删除组织');
  });
}

async function bindKey(account) {
  const key = String(keyValue[account.id] || '').trim();
  if (key === '') return;
  await run('key:' + account.id, async () => {
    const added = await addOpenaiKey(account.id, keyLabel[account.id] || '', key);
    let next = added.state;
    keyLabel[account.id] = '';
    keyValue[account.id] = '';
    if (next.activeKeyId === null) next = await activateOpenaiKey(added.keyId);
    view.value = next;
    toastSuccess('已绑定对话 API Key');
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
    await loadBilling(account.id, true);
    toastSuccess('已绑定 Admin key，正在读取该组织用量');
  });
}

async function clearAdmin(account) {
  await run('admin-clear:' + account.id, async () => {
    view.value = await clearOpenaiAdminKey(account.id);
    delete billing[account.id];
    adminOpen[account.id] = false;
    toastSuccess('已清除 Admin key，账单不再查询');
  });
}

async function saveTarget() {
  await run('target', async () => {
    view.value = await setOpenaiTargetRef(targetDraft.value.trim());
    toastSuccess('已保存模型引用');
  });
}

function refreshBilling(account) {
  return loadBilling(account.id, true);
}

watch(
  () => props.modelValue,
  (open) => {
    if (open) void load();
  },
  { immediate: true },
);
</script>

<template>
  <el-dialog
    v-model="visible"
    class="openai-keys-dialog"
    title="OpenAI API Key 管理"
    width="min(860px, calc(100vw - 32px))"
    align-center
    :close-on-click-modal="false"
    append-to-body
    destroy-on-close
  >
    <template #header>
      <div class="openai-keys-dialog-title">
        <KeyRound :size="19" aria-hidden="true" />
        <span>OpenAI API Key 管理</span>
      </div>
    </template>

    <div v-if="loading" class="openai-keys-loading">
      <el-skeleton :rows="5" animated />
    </div>
    <template v-else>
      <el-alert v-if="error" type="error" :title="error" :closable="false" show-icon class="openai-keys-alert" />

      <template v-if="view">
        <section class="openai-keys-target">
          <div class="openai-keys-target-head">
            <span class="openai-keys-target-label"><Link2 :size="15" aria-hidden="true" />当前模型引用</span>
            <el-tag size="small" :type="view.target.configured ? 'success' : 'info'">
              {{ view.target.configured ? '已配置' : '未配置' }}
            </el-tag>
            <el-tag size="small" type="info">{{ view.target.writable ? '可写' : '只读' }}</el-tag>
          </div>
          <div class="openai-keys-target-row">
            <el-input v-model="targetDraft" class="openai-keys-target-input" placeholder="OPENAI_API_KEY" spellcheck="false" />
            <el-button :loading="busy === 'target'" :disabled="targetDraft.trim() === view.targetRef" @click="saveTarget">保存</el-button>
            <el-button text :loading="loading" aria-label="刷新 Key 状态" title="刷新 Key 状态" @click="refresh">
              <RefreshCw :size="15" aria-hidden="true" />
            </el-button>
          </div>
          <p class="openai-keys-hint">与 Models 页 provider 的 apiKeyEnv 一致；切换生效 Key 在 DSH 工作台设置里完成。</p>
          <p class="openai-keys-hint">
            API 只提供组织级费用与 Token；余额、付款方式和发票请到
            <el-button link type="primary" size="small" @click="openExternalLink(OPENAI_BILLING_URL, 'OpenAI Billing')">OpenAI Billing</el-button>
            查看。
          </p>
        </section>

        <section class="openai-keys-org-section">
          <div class="openai-keys-section-head">
            <div class="openai-keys-section-title">
              <Building2 :size="16" aria-hidden="true" />
              <h3>组织</h3>
            </div>
            <div class="openai-keys-section-actions">
              <span class="openai-keys-filter-label">最近使用</span>
              <el-select v-model="recentFilter" size="small" class="openai-keys-recent-filter" aria-label="按最近使用时间筛选">
                <el-option v-for="option in RECENT_OPTIONS" :key="option.value" :label="option.label" :value="option.value" />
              </el-select>
              <div class="openai-keys-org-add">
                <el-input v-model="orgDraft" placeholder="例如：个人 / 团队 A" maxlength="80" @keyup.enter="addAccount" />
                <el-button type="primary" :loading="busy === 'add-account'" :disabled="orgDraft.trim() === ''" @click="addAccount">
                  <Plus :size="14" aria-hidden="true" />添加组织
                </el-button>
              </div>
            </div>
          </div>

          <el-empty v-if="accounts.length === 0" description="先添加组织，再绑定对话 API Key。" :image-size="38" />

          <div v-for="account in accounts" :key="account.id" class="openai-keys-org">
            <div class="openai-keys-org-head">
              <div class="openai-keys-org-name">
                <Building2 :size="15" aria-hidden="true" />
                <strong>{{ account.label }}</strong>
                <el-tag v-if="activeAccountId === account.id" type="success" size="small">生效中</el-tag>
              </div>
              <el-button v-if="accountKeys(account.id).length === 0" text type="danger" size="small" :loading="busy === 'remove-account:' + account.id" @click="removeAccount(account)">
                <Trash2 :size="13" aria-hidden="true" />删除组织
              </el-button>
            </div>

            <div class="openai-keys-block">
              <div class="openai-keys-block-title"><KeyRound :size="14" aria-hidden="true" />对话 API Key</div>
              <div v-if="accountKeys(account.id).length === 0" class="openai-keys-empty">还没有绑定对话 Key。</div>
              <div v-for="key in accountKeys(account.id)" :key="key.id" class="openai-keys-key-row">
                <span class="openai-keys-key-label">{{ key.label }}</span>
                <code class="openai-keys-code">sk-...{{ key.last4 }}</code>
                <el-tag v-if="key.active" type="success" size="small">DSH 生效中</el-tag>
                <span class="openai-keys-spacer" />
                <el-popconfirm title="删除这把对话 Key？" confirm-button-text="删除" cancel-button-text="取消" @confirm="removeKey(key)">
                  <template #reference>
                    <el-button text type="danger" size="small" :disabled="key.active" :loading="busy === 'remove-key:' + key.id">
                      <Trash2 :size="13" aria-hidden="true" />删除
                    </el-button>
                  </template>
                </el-popconfirm>
              </div>
              <div class="openai-keys-form-row">
                <el-input v-model="keyLabel[account.id]" placeholder="备注（可选）" maxlength="80" />
                <el-input v-model="keyValue[account.id]" type="password" show-password placeholder="sk-..." autocomplete="new-password" />
                <el-button type="primary" :loading="busy === 'key:' + account.id" :disabled="String(keyValue[account.id] || '').trim() === ''" @click="bindKey(account)">
                  <KeyRound :size="14" aria-hidden="true" />绑定 Key
                </el-button>
              </div>
            </div>

            <div v-if="accountKeys(account.id).length > 0" class="openai-keys-block">
              <div v-if="hasAdmin(account) || adminOpen[account.id]" class="openai-keys-block-title">
                <ShieldCheck :size="14" aria-hidden="true" />Admin key（可选，用于查看 token 用量）
              </div>
              <div v-if="hasAdmin(account)" class="openai-keys-admin-row">
                <code class="openai-keys-code">{{ account.adminKeyMasked }}</code>
                <el-tag size="small" type="success">已绑定</el-tag>
                <span class="openai-keys-spacer" />
                <el-button size="small" :loading="billing[account.id]?.loading" @click="refreshBilling(account)">
                  <RefreshCw :size="13" aria-hidden="true" />刷新用量
                </el-button>
                <el-button text type="danger" size="small" :loading="busy === 'admin-clear:' + account.id" @click="clearAdmin(account)">
                  <Trash2 :size="13" aria-hidden="true" />清除
                </el-button>
              </div>
              <div v-if="!hasAdmin(account) && !adminOpen[account.id]" class="openai-keys-admin-collapsed">
                <span class="openai-keys-admin-hint"><ShieldCheck :size="14" aria-hidden="true" />Admin key（可选，用于查看 token 用量）</span>
                <el-button v-if="!adminOpen[account.id]" text size="small" @click="adminOpen[account.id] = true">绑定 Admin key</el-button>
              </div>
              <div v-if="!hasAdmin(account) && adminOpen[account.id]" class="openai-keys-form-row">
                <el-input v-model="adminValue[account.id]" type="password" show-password placeholder="sk-admin-..." autocomplete="new-password" />
                <el-button :loading="busy === 'admin:' + account.id" :disabled="String(adminValue[account.id] || '').trim() === ''" @click="bindAdmin(account)">
                  <ShieldCheck :size="14" aria-hidden="true" />绑定 Admin key
                </el-button>
                <el-button text @click="adminOpen[account.id] = false">取消</el-button>
              </div>

              <div v-if="hasAdmin(account)" class="openai-keys-billing">
                <div v-if="billing[account.id]?.loading && !hasBillingSnapshot(account.id)" class="openai-keys-empty">读取用量中…</div>
                <div v-else-if="billing[account.id]?.error" class="openai-keys-notice" :class="{ 'openai-keys-notice--warning': ['rate_limited', 'local_rate_limited'].includes(billing[account.id].error.code) }">
                  <CircleAlert :size="16" aria-hidden="true" />
                  <div class="openai-keys-notice-text">
                    <strong>{{ billingErrorTitle(billing[account.id].error) }}</strong>
                    <span>{{ billing[account.id].error.message }}</span>
                  </div>
                </div>
                <template v-else-if="billing[account.id]?.available">
                  <div class="openai-keys-metrics">
                    <div class="openai-keys-metric"><span><Wallet :size="12" aria-hidden="true" />本月费用</span><strong>{{ formatOpenaiMoney(billing[account.id].totalCost, billing[account.id].currency) }}</strong></div>
                    <div class="openai-keys-metric"><span>Token</span><strong>{{ formatOpenaiCount(Number(billing[account.id].inputTokens || 0) + Number(billing[account.id].outputTokens || 0)) }}</strong></div>
                    <div class="openai-keys-metric"><span>请求</span><strong>{{ formatOpenaiCount(billing[account.id].requests) }}</strong></div>
                  </div>
                  <details v-if="visibleRows(account.id).length" class="openai-keys-details">
                    <summary class="openai-keys-hint">Key 明细（{{ visibleRows(account.id).length }}）</summary>
                    <div class="openai-keys-table-wrap">
                    <table class="openai-keys-table">
                      <colgroup>
                        <col style="width: 28%" />
                        <col style="width: 14%" />
                        <col style="width: 26%" />
                        <col style="width: 16%" />
                        <col style="width: 16%" />
                      </colgroup>
                      <thead>
                        <tr><th>Key</th><th>费用</th><th>Token</th><th>月度限额</th><th>最近使用</th></tr>
                      </thead>
                      <tbody>
                        <tr v-for="row in visibleRows(account.id)" :key="row.storedKeyId || row.apiKeyId || rowName(row)">
                          <td>{{ rowName(row) }}</td>
                          <td>{{ formatOpenaiMoney(row.cost, billing[account.id].currency) }}</td>
                          <td>{{ formatOpenaiCount(row.inputTokens) }} in / {{ formatOpenaiCount(row.outputTokens) }} out</td>
                          <td>{{ rowLimit(row) }}</td>
                          <td>{{ formatOpenaiUnix(row.lastUsedAt) }}</td>
                        </tr>
                      </tbody>
                    </table>
                    </div>
                  </details>
                  <div v-else class="openai-keys-empty">{{ recentFilter === 'all' ? '本月没有可显示的用量记录。' : '该时间范围内没有使用记录。' }}</div>
                  <p class="openai-keys-hint">更新于 {{ formatOpenaiTime(billing[account.id].fetchedAt) }} · 仅统计本月（UTC）</p>
                </template>
                <div v-else class="openai-keys-empty">未配置 Admin key，账单留空。</div>
              </div>
            </div>
          </div>

          <p class="openai-keys-hint openai-keys-footnote">
            Credit grants 余额 OpenAI 官方 API 不提供读取，只能在 Billing 网页查看。
          </p>
        </section>
      </template>
          <el-empty v-else :description="hostMissing ? '管理数据由当前内核的插件维护；当前内核未运行。' : '无法读取组织与 Key 状态；请确认内置插件已启用、工作台正在运行。'" :image-size="38">
            <el-button v-if="hostMissing" type="primary" :loading="startingHost" @click="startHostAndLoad">启动当前内核并管理</el-button>
            <el-button v-else @click="load">重试</el-button>
          </el-empty>
    </template>
  </el-dialog>
</template>

<style scoped>
.openai-keys-dialog {
  display: flex;
  flex-direction: column;
  max-height: 90vh;
}

.openai-keys-dialog :deep(.el-dialog__header) {
  flex: none;
  padding: 14px 18px 0;
}

.openai-keys-dialog :deep(.el-dialog__body) {
  flex: 1 1 auto;
  min-height: 0;
  overflow-y: auto;
  padding: 10px 18px 16px;
}

.openai-keys-dialog-title {
  display: flex;
  align-items: center;
  gap: 7px;
}

.openai-keys-target {
  display: grid;
  gap: 4px;
  --el-component-size: 30px;
}

.openai-keys-target-head,
.openai-keys-target-row,
.openai-keys-section-head,
.openai-keys-org-add,
.openai-keys-org-head,
.openai-keys-org-name,
.openai-keys-key-row,
.openai-keys-admin-row,
.openai-keys-form-row {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.openai-keys-target-head {
  justify-content: space-between;
}

.openai-keys-target-label,
.openai-keys-block-title,
.openai-keys-section-title {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  color: var(--text-secondary);
  font-size: var(--fs-3);
  font-weight: 600;
}

.openai-keys-target-input {
  flex: 1 1 220px;
}

.openai-keys-org-add .el-input,
.openai-keys-form-row .el-input {
  flex: 1 1 160px;
}

.openai-keys-org-add,
.openai-keys-form-row {
  gap: 6px;
}

.openai-keys-org-add {
  --el-component-size: 30px;
}

.openai-keys-hint {
  margin: 0;
  color: var(--text-muted);
  font-size: var(--fs-3);
  line-height: 1.5;
}

.openai-keys-org-section {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 8px;
  margin-top: 10px;
}

.openai-keys-section-head {
  justify-content: space-between;
  align-items: center;
}

.openai-keys-section-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
  min-width: 0;
}

.openai-keys-filter-label {
  color: var(--text-muted);
  font-size: var(--fs-2);
}

.openai-keys-recent-filter {
  width: 122px;
}

.openai-keys-section-title h3 {
  margin: 0;
  font-size: var(--fs-6);
  font-weight: 600;
}

.openai-keys-org {
  display: grid;
  gap: 6px;
  width: 100%;
  min-width: 0;
  box-sizing: border-box;
  padding: 8px 10px;
  border: 1px solid var(--border-soft);
  border-radius: 8px;
  background: var(--surface-subtle);
  --el-component-size: 30px;
}

.openai-keys-org-head {
  padding-bottom: 4px;
  border-bottom: 1px solid var(--border-soft);
}

.openai-keys-block {
  display: grid;
  gap: 4px;
}

.openai-keys-code {
  color: var(--text-secondary);
  font-family: var(--font-mono);
  font-size: var(--fs-3);
}

.openai-keys-spacer {
  flex: 1;
}

.openai-keys-empty {
  color: var(--text-muted);
  font-size: var(--fs-3);
}

.openai-keys-notice {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding: 8px 10px;
  border: 1px solid var(--danger);
  border-radius: 6px;
  color: var(--danger);
  font-size: var(--fs-3);
  line-height: 1.5;
}

.openai-keys-notice--warning {
  border-color: var(--warning);
  color: var(--warning);
}

.openai-keys-admin-collapsed {
  display: flex;
  align-items: center;
  gap: 4px;
  flex-wrap: wrap;
  min-width: 0;
}

.openai-keys-admin-hint {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  color: var(--text-muted);
  font-size: var(--fs-3);
}

.openai-keys-admin-collapsed .el-button {
  margin-left: auto;
}

.openai-keys-notice-text {
  display: grid;
  gap: 2px;
  min-width: 0;
}

.openai-keys-billing {
  display: grid;
  gap: 6px;
}

.openai-keys-metrics {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 4px;
}

.openai-keys-metric {
  display: grid;
  gap: 2px;
  padding: 5px 7px;
  border: 1px solid var(--border-soft);
  border-radius: 6px;
}

.openai-keys-metric span {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  color: var(--text-secondary);
  font-size: var(--fs-2);
}

.openai-keys-metric strong {
  font-size: var(--fs-4);
  font-weight: 600;
}

.openai-keys-table-wrap {
  overflow-x: auto;
}

.openai-keys-table {
  width: 100%;
  min-width: 620px;
  table-layout: fixed;
  border-collapse: collapse;
  font-size: var(--fs-3);
}

.openai-keys-table th,
.openai-keys-table td {
  padding: 5px 6px;
  text-align: left;
  border-bottom: 1px solid var(--border-soft);
}

.openai-keys-table th {
  color: var(--text-secondary);
  font-weight: 500;
}

@media (max-width: 720px) {
  .openai-keys-section-head {
    align-items: stretch;
    flex-direction: column;
  }

  .openai-keys-form-row {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    align-items: stretch;
  }
}
</style>
