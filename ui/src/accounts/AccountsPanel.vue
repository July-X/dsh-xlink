<script setup>
import { onMounted, onUnmounted, ref } from 'vue';
import { ArrowDown, ArrowUp, InfoFilled, Plus, Refresh, User } from '@element-plus/icons-vue';
import { confirmDialog } from '../shell/notify.js';
import { openHarnessWindow } from '../store.js';
import AddOpencodeKeyDialog from './AddOpencodeKeyDialog.vue';
import {
  accountsStore,
  addChatgptAccount,
  addOpencodeAccount,
  cancelChatgptAuthorize,
  clearAccountCooldown,
  clearOpencodeConflict,
  followAccounts,
  importCurrentOpencodeKey,
  loadAccounts,
  logoutAllChatgpt,
  reauthChatgptAccount,
  refreshChatgptCatalog,
  removeChatgptAccount,
  removeOpencodeAccount,
  setAccountPaused,
  setAutoSwitchEnabled,
  setProviderOrder,
  switchChatgptAccount,
  switchOpencodeAccount,
} from './accounts.js';

const POLICY_TIP =
  '仅在真实模型请求返回 QUOTA 错误时切换，不跨服务商、不自动改模型。' +
  '若工作台将 llm-retry 设为 always 模式且已无可用候选账号，内核仍会在原账号上退避重试。';

const REASON_LABELS = {
  'quota-switched': '额度用尽，已自动切换',
  'no-other-account': '无其他可用账号',
  'all-paused': '其余账号已暂停自动切换',
  'all-cooling-down': '其余账号均在冷却中',
  'all-reauth-required': '其余账号需要重新登录',
  'credential-conflict': 'OpenCode 凭据冲突，已暂停自动切换',
  'switch-failed': '切换账号失败，保留原账号',
  'state-save-failed': '状态保存失败，切换未完成',
};

const addOpencodeOpen = ref(false);

let dispose;
onMounted(() => {
  dispose = followAccounts();
});
onUnmounted(() => {
  dispose?.();
});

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
  const provider = res.provider === 'opencode' ? 'OpenCode' : 'ChatGPT';
  const reason = REASON_LABELS[res.reason] || res.reason;
  return `${time} · ${provider} · ${reason}`;
}

async function moveRow(provider, list, index, delta) {
  const target = index + delta;
  if (target < 0 || target >= list.length) return;
  const ids = list.map((item) => item.id);
  const [moved] = ids.splice(index, 1);
  ids.splice(target, 0, moved);
  await setProviderOrder(provider, ids);
}

async function onRemoveChatgpt(item) {
  const label = item.email || 'ChatGPT 账号';
  const hint = item.active
    ? '移除当前生效账号后，将自动顺延到下一个剩余账号（若无剩余账号则变为未登录）。'
    : '只会移除该账号的本地凭据，不影响其他账号。';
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

async function onRemoveOpencode(item) {
  const ok = await confirmDialog(
    '移除 OpenCode Key',
    `确定移除「${item.label}」（${item.maskedKey}）？`,
    '移除',
    '取消'
  );
  if (ok) await removeOpencodeAccount(item.id);
}

async function onSubmitOpencode({ label, apiKey }) {
  addOpencodeOpen.value = false;
  await addOpencodeAccount(label, apiKey);
}
</script>

<template>
  <div class="accounts-panel">
    <!-- 顶部策略卡 -->
    <div class="card accounts-banner">
      <div class="card-head">
        <h2>
          <span class="card-title-icon" aria-hidden="true"><el-icon><User /></el-icon></span>
          自动切换账号
          <el-tag size="small" type="info" effect="plain">Beta</el-tag>
          <el-tooltip placement="bottom-start" :show-after="80" :content="POLICY_TIP">
            <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="POLICY_TIP"><InfoFilled /></el-icon>
          </el-tooltip>
        </h2>
        <div class="accounts-policy-right">
          <el-button
            size="small"
            :icon="Refresh"
            :loading="accountsStore.loading"
            :disabled="accountsStore.busy"
            @click="loadAccounts"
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
      <p class="accounts-banner__desc">
        仅在真实请求返回额度耗尽（QUOTA）时按下方顺序循环切换，不跨服务商、不自动改模型。
      </p>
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
            : cap.preStep && cap.credentialsReady ? '自动切换就绪' : '仅 ChatGPT 自动切换就绪，OpenCode 缺少同步能力' }}
        </span>
      </div>
      <el-alert
        v-if="accountsStore.lastResult"
        :type="accountsStore.lastResult.reason === 'quota-switched' ? 'info' : 'warning'"
        :closable="false"
        show-icon
        :title="`最近结果：${formatResult(accountsStore.lastResult)}`"
        class="accounts-alert"
      />
      <el-alert
        v-if="accountsStore.readError || accountsStore.error || accountsStore.lastError"
        type="warning"
        :closable="false"
        show-icon
        :title="accountsStore.readError || accountsStore.error || accountsStore.lastError"
        class="accounts-alert"
      />
    </div>

    <!-- ChatGPT 卡 -->
    <div class="card accounts-card">
      <div class="card-head">
        <h2>
          ChatGPT
          <span v-if="!accountsStore.chatgpt.readError" class="accounts-count">{{ accountsStore.chatgpt.accounts.length }} 个账号</span>
          <span class="accounts-hint">下一次模型请求生效</span>
        </h2>
        <div class="accounts-head-actions">
          <el-button
            v-if="accountsStore.authorizing"
            size="small"
            type="warning"
            :loading="accountsStore.busy"
            @click="cancelChatgptAuthorize"
          >
            取消登录
          </el-button>
          <el-button
            v-else
            size="small"
            type="primary"
            :icon="Plus"
            :loading="accountsStore.busy"
            :disabled="!!accountsStore.chatgpt.readError"
            @click="addChatgptAccount"
          >
            添加账号
          </el-button>
          <el-button
            v-if="accountsStore.chatgpt.accounts.length > 0 && !accountsStore.authorizing"
            size="small"
            :disabled="accountsStore.busy"
            @click="refreshChatgptCatalog"
          >
            刷新模型列表
          </el-button>
          <el-button
            v-if="accountsStore.chatgpt.accounts.length > 0 && !accountsStore.authorizing"
            size="small"
            type="danger"
            plain
            :disabled="accountsStore.busy"
            @click="onLogoutAll"
          >
            全部退出
          </el-button>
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
            <span class="accounts-row__index">#{{ index + 1 }}</span>
            <span class="accounts-row__label" :title="item.email || 'ChatGPT 账号'">{{ item.email || 'ChatGPT 账号' }}</span>
            <el-tag v-if="item.reauthRequired" size="small" type="danger" effect="light">需重新登录</el-tag>
            <template v-else-if="item.cooldownUntil">
              <el-tag size="small" type="warning" effect="light">冷却中 · {{ formatCooldown(item.cooldownUntil) }}</el-tag>
              <el-button size="small" text type="primary" :disabled="accountsStore.busy" @click="clearAccountCooldown('chatgpt', item.id)">解除冷却</el-button>
            </template>
            <el-tag v-else-if="item.active" size="small" type="success" effect="light">当前生效</el-tag>
            <el-tag v-else-if="item.paused" size="small" type="info" effect="plain">已暂停自动</el-tag>
          </div>
          <div class="accounts-row__actions">
            <el-button size="small" text :icon="ArrowUp" :disabled="index === 0 || accountsStore.busy" title="上移" :aria-label="`将 ${item.email || 'ChatGPT 账号'} 上移`" @click="moveRow('chatgpt', accountsStore.chatgpt.accounts, index, -1)" />
            <el-button size="small" text :icon="ArrowDown" :disabled="index === accountsStore.chatgpt.accounts.length - 1 || accountsStore.busy" title="下移" :aria-label="`将 ${item.email || 'ChatGPT 账号'} 下移`" @click="moveRow('chatgpt', accountsStore.chatgpt.accounts, index, 1)" />
            <el-switch
              :model-value="!item.paused"
              size="small"
              :disabled="accountsStore.busy"
              title="是否参与自动切换"
              :aria-label="`允许 ${item.email || 'ChatGPT 账号'} 参与自动切换`"
              @change="(val) => setAccountPaused('chatgpt', item.id, !val)"
            />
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
              size="small"
              :disabled="item.active || accountsStore.busy || accountsStore.authorizing"
              @click="switchChatgptAccount(item.id)"
            >
              {{ item.active ? '使用中' : '切换' }}
            </el-button>
            <el-button
              size="small"
              type="danger"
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

    <!-- OpenCode 卡 -->
    <div class="card accounts-card">
      <div class="card-head">
        <h2>
          OpenCode
          <span v-if="!accountsStore.opencode.readError" class="accounts-count">{{ accountsStore.opencode.accounts.length }} 个账号</span>
          <span class="accounts-hint">opencode / opencode-go 共用</span>
        </h2>
        <div class="accounts-head-actions">
          <el-button
            size="small"
            type="primary"
            :icon="Plus"
            :disabled="accountsStore.busy || !!accountsStore.opencode.readError"
            @click="addOpencodeOpen = true"
          >
            添加 Key
          </el-button>
        </div>
      </div>

      <div v-if="!accountsStore.opencode.readError && accountsStore.opencode.unmanagedKeyPresent" class="accounts-alert-bar is-info">
        <span>检测到工作台当前正在使用未纳管的 OpenCode Key</span>
        <el-button size="small" type="primary" text :disabled="accountsStore.busy" @click="importCurrentOpencodeKey">
          导入为首个账号
        </el-button>
      </div>

      <div v-if="accountsStore.opencode.conflict" class="accounts-alert-bar is-warning">
        <span>凭据冲突已暂停自动切换：{{ accountsStore.opencode.conflict }}</span>
        <div class="accounts-alert-bar__actions">
          <el-button size="small" text type="primary" @click="openHarnessWindow">前往模型设置</el-button>
          <el-button size="small" text type="primary" :disabled="accountsStore.busy" @click="clearOpencodeConflict">重新检测</el-button>
        </div>
      </div>

      <div v-if="accountsStore.opencode.readError" class="accounts-alert-bar is-warning" role="alert">
        OpenCode 凭据库读取失败，请刷新重试。{{ accountsStore.opencode.readError }}
      </div>
      <div v-else-if="accountsStore.opencode.accounts.length === 0 && !accountsStore.loading" class="accounts-empty">
        尚未添加 OpenCode API Key。点击「添加 Key」加密保存，列表仅显示脱敏尾号。
      </div>

      <ul v-else class="accounts-list" role="list">
        <li
          v-for="(item, index) in accountsStore.opencode.accounts"
          :key="item.id"
          class="accounts-row"
          :class="{ 'is-active': item.active }"
        >
          <div class="accounts-row__main">
            <span class="accounts-row__index">#{{ index + 1 }}</span>
            <span class="accounts-row__label" :title="item.label">{{ item.label }}</span>
            <span class="accounts-row__mask">{{ item.maskedKey }}</span>
            <template v-if="item.cooldownUntil">
              <el-tag size="small" type="warning" effect="light">冷却中 · {{ formatCooldown(item.cooldownUntil) }}</el-tag>
              <el-button size="small" text type="primary" :disabled="accountsStore.busy" @click="clearAccountCooldown('opencode', item.id)">解除冷却</el-button>
            </template>
            <el-tag v-else-if="item.active" size="small" type="success" effect="light">当前生效</el-tag>
            <el-tag v-else-if="item.paused" size="small" type="info" effect="plain">已暂停自动</el-tag>
          </div>
          <div class="accounts-row__actions">
            <el-button size="small" text :icon="ArrowUp" :disabled="index === 0 || accountsStore.busy" title="上移" :aria-label="`将 ${item.label} 上移`" @click="moveRow('opencode', accountsStore.opencode.accounts, index, -1)" />
            <el-button size="small" text :icon="ArrowDown" :disabled="index === accountsStore.opencode.accounts.length - 1 || accountsStore.busy" title="下移" :aria-label="`将 ${item.label} 下移`" @click="moveRow('opencode', accountsStore.opencode.accounts, index, 1)" />
            <el-switch
              :model-value="!item.paused"
              size="small"
              :disabled="accountsStore.busy"
              title="是否参与自动切换"
              :aria-label="`允许 ${item.label} 参与自动切换`"
              @change="(val) => setAccountPaused('opencode', item.id, !val)"
            />
            <el-button
              size="small"
              :disabled="item.active || accountsStore.busy"
              @click="switchOpencodeAccount(item.id)"
            >
              {{ item.active ? '使用中' : '切换' }}
            </el-button>
            <el-button
              size="small"
              type="danger"
              text
              :disabled="accountsStore.busy"
              @click="onRemoveOpencode(item)"
            >
              移除
            </el-button>
          </div>
        </li>
      </ul>
    </div>

    <AddOpencodeKeyDialog
      v-model="addOpencodeOpen"
      :busy="accountsStore.busy"
      @submit="onSubmitOpencode"
    />
  </div>
</template>

<style scoped>
.accounts-panel {
  display: flex;
  flex-direction: column;
  gap: 16px;
  min-width: 0;
}

.accounts-banner__desc {
  margin: 0;
  color: var(--text-secondary);
  font-size: var(--fs-4);
  line-height: 1.5;
}

.accounts-policy-right {
  display: flex;
  align-items: center;
  gap: 10px;
}

.accounts-instances {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}

.accounts-pill {
  font-size: var(--fs-5);
  color: var(--text-secondary);
  background: transparent;
  border: 1px solid var(--border);
  border-radius: 999px;
  padding: 2px 10px;
}

.accounts-alert-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 8px 12px;
  border-radius: 6px;
  font-size: var(--fs-5);
  border: 1px solid var(--border);
}

.accounts-alert-bar__actions {
  display: flex;
  align-items: center;
  gap: 4px;
  flex: 0 0 auto;
}

.accounts-pill.is-ready {
  color: var(--success, #2a7b4c);
  border-color: var(--success, #2a7b4c);
}

.accounts-count {
  margin-left: 6px;
  font-size: var(--fs-5);
  font-weight: 400;
  color: var(--text-secondary);
}

.accounts-hint {
  margin-left: 10px;
  font-size: var(--fs-5);
  font-weight: 400;
  color: var(--text-muted, var(--text-secondary));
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
}

.accounts-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 12px 4px;
  border-top: 1px solid var(--border);
  min-width: 0;
}

.accounts-row:first-child {
  border-top: none;
}

.accounts-row__main {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  flex: 1;
  flex-wrap: wrap;
}

.accounts-row__index {
  flex: 0 0 auto;
  font-size: var(--fs-5);
  color: var(--text-secondary);
  font-variant-numeric: tabular-nums;
}

.accounts-row__label {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: var(--fs-4);
  font-weight: 500;
}

.accounts-row__mask {
  font-size: var(--fs-5);
  color: var(--text-secondary);
  font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
}

.accounts-row__actions {
  display: flex;
  align-items: center;
  gap: 6px;
  flex: 0 0 auto;
}

.accounts-row__actions :deep(.el-button + .el-button) {
  margin-left: 0;
}
</style>
