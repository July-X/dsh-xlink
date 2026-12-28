<script setup>
import { computed, onMounted, onUnmounted } from 'vue';
import { accountStore, accountText, followAccount, refreshAccount, runAccountAction } from './openaiAccount.js';
import { openAccountsTab } from '../accounts/accounts.js';
import { store } from '../store.js';
import { isLoading } from '../shell/loading.js';
import { confirmDialog } from '../shell/notify.js';

defineProps({ pluginView: { type: Object, required: true } });
const phase = computed(() => accountStore.status?.phase);
const busy = computed(() => isLoading('openaiAccountAction'));
let dispose;
onMounted(() => { dispose = followAccount(); });
onUnmounted(() => dispose?.());
</script>

<template>
  <div class="account-actions">
    <el-tooltip placement="top" effect="dark" :content="accountText()">
      <span
        class="account-status"
        :class="{ 'is-authorizing': phase === 'authorizing' }"
        role="status"
        aria-live="polite"
        :aria-label="accountText()"
        tabindex="0"
      >{{ accountText() }}</span>
    </el-tooltip>
    <span class="account-buttons">
      <el-button v-if="!accountStore.status || accountStore.readError" size="small" :loading="isLoading('openaiAccountRefresh')" :disabled="busy" @click="refreshAccount">刷新状态</el-button>
      <el-button v-if="phase === 'authorizing'" size="small" :loading="busy" @click="runAccountAction('openai_authorize_cancel')">取消登录</el-button>
      <template v-else-if="accountStore.status">
        <el-button v-if="phase !== 'authorized'" size="small" :loading="busy" :disabled="!!accountStore.readError || !pluginView.pluginSourceAvailable || !!pluginView.stateError" @click="runAccountAction('openai_authorize_start')">登录 ChatGPT</el-button>
        <el-button v-if="phase === 'authorized'" size="small" :loading="busy" :disabled="!!accountStore.readError" @click="runAccountAction('openai_catalog_refresh')">刷新模型列表</el-button>
        <el-button v-if="phase === 'authorized' || phase === 'reauth-required'" size="small" :loading="busy" :disabled="!!accountStore.readError" @click="runAccountAction('openai_logout', confirmDialog)">全部退出</el-button>
        <el-button size="small" :disabled="busy" @click="openAccountsTab(store)">管理账号</el-button>
      </template>
    </span>
    <span v-if="accountStore.readError || accountStore.error || accountStore.status?.lastError" class="account-error" role="alert">{{ accountStore.readError || accountStore.error || accountStore.status.lastError }}</span>
  </div>
</template>

<style scoped>
/* 账号状态压成一行（邮箱超长时省略号 + title），按钮横向排、gap 8；
   操作列本身已有对齐，这里不再自带上限宽度。 */
.account-actions { display: grid; gap: 2px; min-width: 0; width: 100%; justify-items: end; }
.account-status {
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--text-secondary);
  font-size: var(--fs-5);
  line-height: 1.4;
}

/* 授权进行中是行动指引，不是可省略的账号信息：允许折到第二行，保证
   「请在系统浏览器完成授权」在 200px 操作列内仍能读到；其余状态单行省略。 */
.account-status.is-authorizing {
  white-space: normal;
  overflow: visible;
  text-overflow: clip;
}
.account-buttons { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: 8px; }
.account-buttons :deep(.el-button + .el-button) { margin-left: 0; }
.account-error { max-width: 100%; color: var(--danger); font-size: var(--fs-5); overflow-wrap: anywhere; }
</style>
