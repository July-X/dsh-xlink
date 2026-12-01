<script setup>
// Gemini · Antigravity 会话视图：CLI 状态、会话列表、对话、权限卡与模型配置。
// 所有服务端文本（标题 / 回复 / 工具 / 权限 detail）按非可信文本插值，绝不 v-html。
import { computed, nextTick, onMounted, ref, watch } from 'vue';
import { QuestionFilled } from '@element-plus/icons-vue';
import {
  acpStore, acpStateLabel, acpSessionStatusLabel, acpToolStatusLabel,
  loadAcpStatus, loadSessions, setEnabled, chooseCliPath, clearCliPath, check, useDetectedPath,
  newSession, resumeSession, sendPrompt, stopTurn, answerPermission, setConfigOption,
  closeSession, deleteSession, setDraft,
} from './acp.js';
import { isLoading } from '../shell/loading.js';
import { confirmDialog, openExternalLink } from '../shell/notify.js';
import { tildePath } from '../shell/labels.js';

const ACP_DOC_URL = 'https://antigravity.google/docs/cli/acp/';
const ACP_DOC_LABEL = '官方安装与登录文档';
const CLI_NOTE = '本壳只启动你从 Google 官方渠道安装的 Antigravity CLI（agy），不接管登录，也不读取或保存 Google 凭据。';

const STATE_HINTS = {
  disabled: '默认关闭；开启并选择官方 CLI 后才建立连接。',
  missing: '尚未选择 CLI 路径；「重新检测」会扫描 PATH 与常见安装位置。',
  unchecked: '路径已保存，但还没有完成一次真实握手。',
  needs_login: '请先在官方 CLI 中完成登录，再点「重新检测」。',
  incompatible: '当前 CLI 与 ACP v1 不兼容。',
};

const SESSION_STATUS_NOTES = {
  opening: '正在启动官方 CLI 并建立连接。',
  idle: '连接就绪，可以发送。',
  prompting: '本轮正在回复，可以停止。',
  awaiting_permission: '等待你批准本次操作。',
  stopping: '正在停止本轮。',
  interrupted: '连接已断开；点「重新连接」恢复。',
  error: '本轮出错；错误说明在对话区。',
  incompatible: '当前 CLI 与 ACP v1 不兼容；升级 CLI 后点「重新连接」。',
  needs_login: '需要先在官方 CLI 登录。',
  cached: '本地缓存；点击恢复连接后才能发送。',
};

const ROLE_LABELS = { user: '你', agent: 'Gemini', note: '提示' };

const status = computed(() => acpStore.status);
const state = computed(() => status.value?.state || 'disabled');
const ready = computed(() => state.value === 'ready');
const view = computed(() => acpStore.view);
const sessions = computed(() => acpStore.sessions);
const statusDetail = computed(() => status.value?.detail || STATE_HINTS[state.value] || '');
const permission = computed(() => view.value?.permission || null);
// 权限请求只答一次：按下后保持禁用，直到这张卡真的从视图里消失。
const answeredRequestId = ref('');
const permissionBusy = computed(() => Boolean(
  (permission.value && answeredRequestId.value === permission.value.requestId) ||
  isLoading('acpPermission'),
));
watch(permission, (current) => {
  if (!current || current.requestId !== answeredRequestId.value) answeredRequestId.value = '';
});
const turnBusy = computed(() => ['prompting', 'awaiting_permission', 'stopping'].includes(view.value?.status));
const configBusy = computed(() => turnBusy.value);
const canType = computed(() => Boolean(view.value?.live && !view.value.readOnly));
const canSend = computed(() => canType.value && view.value?.status === 'idle' && !isLoading('acpPrompt'));
const errorLine = computed(() => acpStore.actionError || view.value?.error || '');
const turnNote = computed(() => {
  if (turnBusy.value) return '单轮在途；输入会保留为草稿，不作为后台队列。';
  if (view.value?.stopReason === 'cancelled') return '已停止';
  return '';
});
// 失败 / 中断 / 不兼容都可以显式重试（设计稿 §3：恢复失败仍可读缓存，可重试或新建）。
const canReconnect = computed(() => ['interrupted', 'error', 'incompatible', 'needs_login'].includes(view.value?.status));
const inputPlaceholder = computed(() => {
  if (!view.value) return '先新建或恢复一个会话';
  if (view.value.readOnly) return '恢复失败，仅显示本地记录';
  if (!view.value.live) return '本地缓存，恢复连接后才能发送';
  if (view.value.status === 'opening') return '正在连接官方 CLI…';
  return '输入问题；单轮在途时输入会保留为草稿';
});

const scroller = ref(null);
let pinned = true;
// 首次选择项目前明确告知：项目内容会交给 Google 服务处理（设计稿 §2.5）。
let projectNoticeShown = false;

function onScroll() {
  const el = scroller.value;
  if (!el) return;
  pinned = el.scrollHeight - el.scrollTop - el.clientHeight <= 24;
}

async function scrollToBottom() {
  await nextTick();
  const el = scroller.value;
  if (el && pinned) el.scrollTop = el.scrollHeight;
}

watch(() => view.value?.id, () => { pinned = true; });
watch(
  () => {
    const transcript = view.value?.transcript;
    const last = transcript && transcript.length ? transcript[transcript.length - 1] : null;
    return [view.value?.id, transcript?.length || 0, last?.text?.length || 0];
  },
  () => {
    scrollToBottom();
  },
  { flush: 'post' },
);

function entryRoleLabel(entry) {
  return ROLE_LABELS[entry.role] || entry.role;
}

function sessionTip(session) {
  const note = SESSION_STATUS_NOTES[session.status] || '';
  return [tildePath(session.project) || '项目未知', note].filter(Boolean).join(' · ');
}

function sessionAriaLabel(session) {
  return `${session.title || '未命名会话'}，${acpSessionStatusLabel(session.status)}；${tildePath(session.project)}`;
}

async function createSession() {
  if (!projectNoticeShown) {
    const ok = await confirmDialog(
      '使用 Gemini 前请确认',
      'Antigravity 可能读取项目内容并交给 Google 服务处理。仅选择你信任的项目；本壳只传入你提交的内容与所选工作目录。',
      '选择项目目录',
    );
    if (!ok) return;
    projectNoticeShown = true;
  }
  await newSession();
}

async function respondPermission(decision) {
  const current = permission.value;
  if (!current || answeredRequestId.value === current.requestId) return;
  answeredRequestId.value = current.requestId;
  const ok = await answerPermission(decision);
  if (!ok && permission.value?.requestId === current.requestId) answeredRequestId.value = '';
}

async function reconnect() {
  const current = view.value;
  if (!current) return;
  if (current.status === 'needs_login') await check();
  await resumeSession(current.id);
}

async function onDeleteSession() {
  const current = view.value;
  if (!current) return;
  const ok = await confirmDialog(
    '删除本地记录？',
    `只删除本壳缓存的「${current.title || '未命名会话'}」可见记录与本地会话 ID，不删除 Antigravity 官方会话，也不影响登录。`,
    '删除记录',
  );
  if (ok) await deleteSession();
}

onMounted(() => {
  // 恢复上次选中的视图不自动重连：设计稿要求隐藏或切页不得偷偷开新连接。
  loadAcpStatus();
  loadSessions();
});
</script>

<template>
  <section class="gemini-panel" aria-label="Gemini 会话">
    <div class="gemini-status" :class="{ 'is-expanded': !ready }">
      <template v-if="!ready">
        <div class="gemini-status__row">
          <span class="gemini-status__label">启用</span>
          <el-switch
            :model-value="status?.enabled === true"
            :loading="isLoading('acpEnabled')"
            :disabled="!status || isLoading('acpEnabled')"
            aria-label="启用 Gemini · Antigravity"
            @change="setEnabled"
          />
          <span class="gemini-status__state">{{ acpStateLabel(state) }}</span>
          <span v-if="status?.cliVersion" class="gemini-status__version">{{ status.cliVersion }}</span>
        </div>
        <div class="gemini-status__row">
          <span class="gemini-status__label">CLI 路径</span>
          <span class="gemini-status__path" :title="status?.cliPath || ''">
            {{ status?.cliPath ? tildePath(status.cliPath) : '未选择' }}
          </span>
          <el-button
            size="small"
            :loading="isLoading('acpChooseCli')"
            :disabled="!status?.enabled"
            @click="chooseCliPath"
          >选择</el-button>
          <el-button
            size="small"
            :loading="isLoading('acpClearCli')"
            :disabled="!status?.cliPath"
            @click="clearCliPath"
          >清除</el-button>
        </div>
        <!-- 新装的 CLI 不一定在壳的 PATH 里：检测到候选时给一键确认，不默默启动。 -->
        <div v-if="status?.candidate" class="gemini-status__row">
          <span class="gemini-status__label">检测到</span>
          <span class="gemini-status__path" :title="status.candidate">{{ tildePath(status.candidate) }}</span>
          <el-button
            size="small"
            type="primary"
            :loading="isLoading('acpDetected')"
            @click="useDetectedPath"
          >使用此路径</el-button>
        </div>
        <p v-if="statusDetail" class="gemini-status__detail">{{ statusDetail }}</p>
        <p v-if="acpStore.statusError" class="gemini-status__detail gemini-status__detail--error">{{ acpStore.statusError }}</p>
        <div class="gemini-status__actions">
          <el-button size="small" :loading="isLoading('acpCheck')" @click="check">重新检测</el-button>
          <el-button size="small" text @click="openExternalLink(ACP_DOC_URL, ACP_DOC_LABEL)">{{ ACP_DOC_LABEL }}</el-button>
          <el-tooltip placement="bottom-start" :show-after="80">
            <template #content><div class="card-info-tooltip">{{ CLI_NOTE }}</div></template>
            <el-icon class="card-info-icon" tabindex="0" :aria-label="CLI_NOTE"><QuestionFilled /></el-icon>
          </el-tooltip>
        </div>
      </template>
      <div v-else class="gemini-status__compact" :title="status?.cliPath ? tildePath(status.cliPath) : ''">
        <span class="gemini-chip gemini-chip--ready">{{ status?.cliVersion ? `可用 · ${status.cliVersion}` : '可用' }}</span>
        <el-button size="small" text :loading="isLoading('acpCheck')" @click="check">重新检测</el-button>
      </div>
    </div>

    <div class="gemini-body">
      <aside class="gemini-sidebar" aria-label="Gemini 会话列表">
        <div class="gemini-sidebar__head">
          <span class="gemini-sidebar__title">会话</span>
          <el-button
            size="small"
            type="primary"
            :loading="isLoading('acpOpen')"
            :disabled="!ready || !status?.enabled"
            @click="createSession"
          >新建会话</el-button>
        </div>
        <div v-if="sessions.length" class="page-list gemini-session-list">
          <el-tooltip
            v-for="session in sessions"
            :key="session.id"
            :content="sessionTip(session)"
            placement="right"
            :show-after="300"
          >
            <button
              type="button"
              class="gemini-session"
              :class="{ 'is-active': session.id === view?.id }"
              :aria-pressed="session.id === view?.id"
              :aria-label="sessionAriaLabel(session)"
              tabindex="0"
              :disabled="isLoading('acpOpen')"
              @click="resumeSession(session.id)"
            >
              <span class="gemini-session__title">{{ session.title || '未命名会话' }}</span>
              <span class="gemini-session__meta">{{ acpSessionStatusLabel(session.status) }}</span>
            </button>
          </el-tooltip>
        </div>
        <p v-else class="gemini-sidebar__empty">还没有会话。新建后选择项目目录即可开始。</p>
      </aside>

      <div class="gemini-main">
        <header v-if="view" class="gemini-head">
          <div class="gemini-head__text">
            <h2 class="gemini-head__title">{{ view.title || '未命名会话' }}</h2>
            <span class="gemini-chip">{{ acpSessionStatusLabel(view.status) }}</span>
            <span class="gemini-head__path" :title="view.project">{{ tildePath(view.project) }}</span>
          </div>
          <div class="gemini-head__actions">
            <el-button size="small" :loading="isLoading('acpClose')" :disabled="!view.live" @click="closeSession">关闭会话</el-button>
            <el-button size="small" type="danger" plain :loading="isLoading('acpDelete')" @click="onDeleteSession">删除本地记录</el-button>
          </div>
        </header>

        <div v-if="view?.configOptions?.length" class="gemini-config" aria-label="会话配置">
          <label v-for="option in view.configOptions" :key="option.id" class="gemini-config__item">
            <span class="gemini-config__name">
              {{ option.name }}
              <el-tooltip v-if="option.description" placement="bottom-start" :show-after="80">
                <template #content><div class="card-info-tooltip">{{ option.description }}</div></template>
                <el-icon class="card-info-icon" tabindex="0" :aria-label="option.description"><QuestionFilled /></el-icon>
              </el-tooltip>
            </span>
            <el-select
              v-if="option.kind === 'select'"
              size="small"
              class="gemini-config__select"
              :model-value="option.currentValue"
              :aria-label="option.name"
              :disabled="configBusy || isLoading('acpConfig:' + option.id)"
              @change="(value) => setConfigOption(option.id, value)"
            >
              <el-option v-for="item in option.values" :key="item.value" :label="item.name" :value="item.value" />
            </el-select>
            <el-switch
              v-else
              :model-value="option.currentValue === 'true'"
              :aria-label="option.name"
              :loading="isLoading('acpConfig:' + option.id)"
              :disabled="configBusy || isLoading('acpConfig:' + option.id)"
              @change="(value) => setConfigOption(option.id, value ? 'true' : 'false')"
            />
          </label>
        </div>

        <div ref="scroller" class="gemini-transcript" @scroll.passive="onScroll">
          <template v-if="view">
            <p v-if="!view.transcript.length" class="gemini-transcript__empty">
              {{ view.status === 'opening' ? '正在连接官方 CLI…' : '还没有对话；发送第一条消息开始。' }}
            </p>
            <template v-for="entry in view.transcript" :key="entry.id">
              <div v-if="entry.role === 'tool'" class="gemini-tool">
                <span class="gemini-tool__label">工具 · {{ entry.tool?.title || entry.text || '工具调用' }}</span>
                <span class="gemini-tool__status">{{ acpToolStatusLabel(entry.tool?.status) }}</span>
              </div>
              <article v-else class="gemini-entry" :class="'gemini-entry--' + entry.role">
                <span class="gemini-entry__role">{{ entryRoleLabel(entry) }}</span>
                <p class="gemini-entry__text">{{ entry.text }}</p>
              </article>
            </template>
          </template>
          <p v-else class="gemini-transcript__empty">
            {{ ready ? '从左侧新建会话，选择项目目录后开始。' : '启用并检测 CLI 后即可新建会话。' }}
          </p>
        </div>

        <div v-if="permission" class="gemini-permission" role="group" aria-label="权限请求">
          <div class="gemini-permission__head">
            <span class="gemini-permission__title">权限请求 · {{ permission.title }}</span>
            <span v-if="permissionBusy" class="gemini-permission__busy">处理中…</span>
          </div>
          <pre v-if="permission.detail" class="gemini-permission__detail">{{ permission.detail }}</pre>
          <div class="dialog-actions gemini-permission__actions">
            <el-button size="small" :disabled="permissionBusy" @click="respondPermission('reject')">拒绝</el-button>
            <el-button
              size="small"
              type="primary"
              :loading="permissionBusy"
              :disabled="permissionBusy"
              @click="respondPermission('allow')"
            >允许一次</el-button>
          </div>
        </div>

        <div class="gemini-composer">
          <div v-if="errorLine" class="gemini-error-row" role="alert">
            <span class="gemini-error">{{ errorLine }}</span>
            <el-button
              v-if="canReconnect"
              size="small"
              :loading="isLoading('acpOpen') || isLoading('acpCheck')"
              @click="reconnect"
            >{{ view?.status === 'needs_login' ? '重新检测' : '重新连接' }}</el-button>
          </div>
          <p v-if="view?.readOnly" class="gemini-composer__hint">恢复失败，仅显示本地记录；可重新连接后再发送。</p>
          <p v-else-if="view && !view.live" class="gemini-composer__hint">本地缓存；从会话列表恢复连接后才能发送。</p>
          <el-input
            type="textarea"
            :model-value="acpStore.draft"
            :rows="3"
            resize="none"
            :disabled="!canType"
            :placeholder="inputPlaceholder"
            aria-label="发送给 Gemini 的消息"
            @update:model-value="setDraft"
          />
          <div class="gemini-composer__actions">
            <span class="gemini-composer__meta">{{ turnNote }}</span>
            <el-button v-if="view?.status === 'stopping'" size="small" disabled>正在停止</el-button>
            <el-button
              v-else-if="view?.status === 'prompting' || view?.status === 'awaiting_permission'"
              size="small"
              type="danger"
              plain
              :loading="isLoading('acpStop')"
              @click="stopTurn"
            >停止</el-button>
            <el-button
              v-else
              size="small"
              type="primary"
              :loading="isLoading('acpPrompt')"
              :disabled="!canSend || !acpStore.draft.trim()"
              @click="sendPrompt"
            >发送</el-button>
          </div>
        </div>
      </div>
    </div>
  </section>
</template>

<style scoped>
/* 会话内嵌视图没有页头：顶部状态条 + 左侧会话列表 + 右侧对话，各自滚动。 */
.gemini-panel {
  position: absolute;
  inset: 0;
  display: flex;
  flex-direction: column;
  min-height: 0;
}

/* 会话区不在 .panel 容器里（theme.css 的 el-button 左边距清零只作用于面板内），
   按钮间距统一交给各行的 flex gap。 */
.gemini-panel :deep(.el-button) {
  margin-left: 0;
}

.gemini-status {
  flex: none;
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 8px 12px;
  border-bottom: 1px solid var(--border);
}

.gemini-status__row {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
}

.gemini-status__label {
  flex: none;
  min-width: 56px;
  color: var(--text-muted);
  font-size: var(--fs-4);
}

.gemini-status__state {
  color: var(--text-secondary);
  font-size: var(--fs-4);
}

.gemini-status__version {
  color: var(--text-muted);
  font-family: var(--font-mono);
  font-size: var(--fs-3);
}

.gemini-status__path {
  flex: 1 1 160px;
  min-width: 0;
  color: var(--text-secondary);
  font-family: var(--font-mono);
  font-size: var(--fs-4);
  overflow-wrap: anywhere;
}

.gemini-status__detail {
  margin: 0;
  color: var(--text-muted);
  font-size: var(--fs-4);
  line-height: 1.5;
}

.gemini-status__detail--error { color: var(--danger); }

.gemini-status__actions {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.gemini-status__compact {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.gemini-chip {
  flex: none;
  padding: 1px 8px;
  border: 1px solid var(--border);
  border-radius: var(--radius-control);
  color: var(--text-secondary);
  font-size: var(--fs-3);
  line-height: 1.6;
}

.gemini-chip--ready {
  border-color: var(--success);
  color: var(--success);
}

.gemini-body {
  display: grid;
  grid-template-columns: 220px minmax(0, 1fr);
  flex: 1;
  min-height: 0;
}

.gemini-sidebar {
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-height: 0;
  padding: 10px;
  border-right: 1px solid var(--border);
  overflow-y: auto;
}

.gemini-sidebar__head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.gemini-sidebar__title {
  font-size: var(--fs-5);
  font-weight: 600;
}

.gemini-sidebar__empty {
  margin: 0;
  color: var(--text-muted);
  font-size: var(--fs-4);
  line-height: 1.5;
}

.gemini-session-list {
  gap: 2px;
}

.gemini-session {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 8px;
  width: 100%;
  padding: 7px 8px;
  border: 1px solid transparent;
  border-radius: var(--radius-control);
  background: transparent;
  color: var(--text);
  font-family: inherit;
  font-size: var(--fs-4);
  text-align: left;
  cursor: pointer;
}

.gemini-session:hover { background: var(--overlay-faint); }
.gemini-session:focus-visible { outline: 2px solid var(--focus-ring); outline-offset: 2px; }
.gemini-session.is-active { background: var(--accent-fill); border-color: var(--accent-line); }
.gemini-session:disabled { opacity: 0.6; cursor: default; }

.gemini-session__title {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.gemini-session__meta {
  flex: none;
  color: var(--text-muted);
  font-size: var(--fs-3);
}

.gemini-main {
  display: flex;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
}

.gemini-head {
  flex: none;
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 8px;
  padding: 8px 12px;
  border-bottom: 1px solid var(--border-soft);
}

.gemini-head__text {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.gemini-head__title {
  margin: 0;
  font-family: var(--font-serif);
  font-size: var(--fs-6);
  font-weight: 600;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.gemini-head__path {
  min-width: 0;
  color: var(--text-muted);
  font-family: var(--font-mono);
  font-size: var(--fs-3);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.gemini-head__actions {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}

.gemini-config {
  flex: none;
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px 16px;
  padding: 6px 12px;
  border-bottom: 1px solid var(--border-soft);
}

.gemini-config__item {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}

.gemini-config__name {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  color: var(--text-secondary);
  font-size: var(--fs-4);
}

.gemini-config__select { width: 180px; }

.gemini-transcript {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding: 12px;
  overflow-y: auto;
}

.gemini-transcript__empty {
  margin: auto;
  color: var(--text-muted);
  font-size: var(--fs-5);
  text-align: center;
}

.gemini-entry {
  display: flex;
  flex-direction: column;
  gap: 3px;
  min-width: 0;
}

.gemini-entry__role {
  color: var(--text-muted);
  font-size: var(--fs-3);
}

.gemini-entry--agent .gemini-entry__role { color: var(--accent); }

.gemini-entry__text {
  margin: 0;
  color: var(--text);
  font-size: var(--fs-5);
  line-height: 1.6;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

.gemini-entry--note .gemini-entry__text { color: var(--text-muted); }

.gemini-tool {
  display: flex;
  align-items: baseline;
  gap: 8px;
  min-width: 0;
  color: var(--text-muted);
  font-size: var(--fs-4);
}

.gemini-tool__label { min-width: 0; overflow-wrap: anywhere; }
.gemini-tool__status { flex: none; color: var(--text-secondary); }

.gemini-permission {
  flex: none;
  display: flex;
  flex-direction: column;
  gap: 6px;
  margin: 0 12px 8px;
  padding: 10px 12px;
  border: 1px solid var(--warning);
  border-radius: var(--radius-control);
  background: var(--warning-fill);
}

.gemini-permission__head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.gemini-permission__title {
  color: var(--text);
  font-size: var(--fs-5);
  font-weight: 600;
}

.gemini-permission__busy {
  color: var(--text-secondary);
  font-size: var(--fs-4);
}

.gemini-permission__detail {
  max-height: 140px;
  margin: 0;
  padding: 6px 8px;
  overflow-y: auto;
  border: 1px solid var(--border);
  border-radius: var(--radius-control);
  color: var(--text-secondary);
  font-family: var(--font-mono);
  font-size: var(--fs-4);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

.gemini-permission__actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
  margin-top: 2px;
}

.gemini-composer {
  flex: none;
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 8px 12px 12px;
  border-top: 1px solid var(--border);
}

.gemini-composer__hint {
  margin: 0;
  color: var(--text-muted);
  font-size: var(--fs-4);
}

.gemini-composer__actions {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
}

.gemini-composer__meta {
  margin-right: auto;
  color: var(--text-muted);
  font-size: var(--fs-3);
}

.gemini-error-row {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.gemini-error {
  flex: 1;
  min-width: 0;
  color: var(--danger);
  font-size: var(--fs-4);
  line-height: 1.5;
  overflow-wrap: anywhere;
}
</style>
