<script setup>
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import { AppWindow as AppWindowIcon, ArrowUpRight as ArrowUpRightIcon } from '@lucide/vue';
import { isLoading } from './loading.js';
import { setToastHost } from './notify.js';
import SessionQuotaStrip from '../subscription/SessionQuotaStrip.vue';
import {
  activeSession, activeSessionPoppedOut, visibleSessions,
  hideSessionSlot, selectSessionSurface, syncSessionSlot, toggleSessionPlacement, SESSION_PLACEMENT_LOADING,
} from './sessionSurfaces.js';

const placementLabel = computed(() => activeSessionPoppedOut.value ? '收回主窗口' : '在独立窗口打开');
const slot = ref(null);
const toolbar = ref(null);
let resizeObserver;
let overlayObserver;
let frame = 0;

function syncSlot() {
  syncSessionSlot(slot.value);
}

// 侧栏动画、下拉和提示会连续产生 class / style 变化。每帧只量一次，
// 既省掉成串的 getBoundingClientRect，也让原生层跟着动画步进而非每帧
// 多次重排。
function scheduleSlot() {
  if (frame) return;
  frame = requestAnimationFrame(() => {
    frame = 0;
    syncSlot();
  });
}

function onVisibilityChange() {
  // 文档隐藏时 rAF 不再回调：必须当场把原生层收掉，不能等下一帧。
  if (document.hidden) syncSlot();
  else scheduleSlot();
}

watch([activeSession, activeSessionPoppedOut], syncSlot, { flush: 'post' });

onMounted(() => {
  // 会话页开始显示就接管 toast：原生子 WebView 会盖住页内浮层，而
  // sessionSurfaces.js 见到相交的 .el-message 会把整个工作台藏起来。挂到工具栏
  // 这一条面板自有 chrome 上，提示看得见、工作台也不用消失。
  setToastHost(toolbar.value);
  resizeObserver = new ResizeObserver(scheduleSlot);
  resizeObserver.observe(slot.value);
  // 全局对话框、提示与下拉菜单会挂到 body，不一定是面板的子节点。
  overlayObserver = new MutationObserver(scheduleSlot);
  overlayObserver.observe(document.body, {
    subtree: true, childList: true, attributes: true, attributeFilter: ['class', 'style', 'hidden'],
  });
  window.addEventListener('resize', scheduleSlot);
  document.addEventListener('visibilitychange', onVisibilityChange);
  syncSlot();
});

onBeforeUnmount(() => {
  setToastHost(null);
  if (frame) cancelAnimationFrame(frame);
  frame = 0;
  resizeObserver?.disconnect();
  overlayObserver?.disconnect();
  window.removeEventListener('resize', scheduleSlot);
  document.removeEventListener('visibilitychange', onVisibilityChange);
  hideSessionSlot();
});
</script>

<template>
  <section class="session-panel" aria-label="会话">
    <header ref="toolbar" class="session-toolbar">
      <div class="session-picker" role="group" aria-label="已打开的会话">
        <button
          v-for="session in visibleSessions"
          :key="session.kind"
          type="button"
          class="plugin-tab"
          :aria-pressed="session.kind === activeSession?.kind"
          @click="selectSessionSurface(session.kind)"
        >
          <span v-if="session.wordmark"><span :class="session.wordmarkClass">{{ session.wordmark }}</span>{{ session.label.slice(session.wordmark.length) }}</span>
          <template v-else>{{ session.label }}</template>
        </button>
        <span v-if="!activeSession" class="session-toolbar__label">会话</span>
      </div>
      <SessionQuotaStrip v-if="activeSession" />
      <!-- 用原生 title 提示动作，避免 DOM 浮层遮挡并隐藏会话子 WebView。 -->
      <el-button
        v-if="activeSession"
        class="icon-btn"
        :title="placementLabel"
        :aria-label="placementLabel"
        :loading="isLoading(SESSION_PLACEMENT_LOADING)"
        @click="toggleSessionPlacement"
      >
        <AppWindowIcon v-if="activeSessionPoppedOut" :size="16" aria-hidden="true" />
        <ArrowUpRightIcon v-else :size="16" aria-hidden="true" />
      </el-button>
    </header>

    <div class="session-content">
      <div ref="slot" class="session-slot"></div>
      <div v-if="!activeSession" class="session-hint session-hint--empty">
        <p>暂无会话，请在概览中打开工作台或官网网页版。</p>
      </div>
      <p v-else-if="activeSessionPoppedOut" class="session-hint">{{ activeSession.label }}正在独立窗口中运行。</p>
    </div>
  </section>
</template>

<style scoped>
.session-panel {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-width: 0;
  min-height: 0;
}

.session-toolbar {
  display: flex;
  flex: none;
  align-items: stretch;
  justify-content: space-between;
  gap: 8px;
  /* 页签与全局 .plugin-tab 同为 34px，高度不再被 40px 的工具栏撑高。 */
  min-height: 34px;
  padding: 0 8px;
  border-bottom: 1px solid var(--border);
  background: var(--chrome);
}

/* notify.js 的 toast 在会话页挂在工具栏里（setToastHost）：嵌在面板里的工作台
   是原生子 WebView，页内浮层会被它整个盖住，挂在工具栏这一条 chrome 上才不用
   把工作台藏起来。默认样式是视口顶部居中的固定定位，这里落成工具栏里的窄提示。
   `:deep` 必须用：ElMessage 是运行期插进来的节点，身上没有本组件的 data-v。 */
.session-toolbar :deep(.el-message.session-notice) {
  position: static;
  flex: 0 1 auto;
  min-width: 0;
  align-self: center;
  height: 26px;
  padding: 0 10px;
  transform: none;
  border-radius: var(--radius-control);
}
.session-toolbar :deep(.session-notice .el-message__content) {
  min-width: 0;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.session-toolbar > .icon-btn {
  flex: none;
  align-self: center;
  /* 提示插在页签与「弹出」之间：toast 是追加进 DOM 的最后一个子级，把它排在
     弹出按钮之前，页签仍留在最左。 */
  order: 1;
}

.session-picker {
  display: flex;
  align-items: stretch;
  flex-wrap: nowrap;
  overflow-x: auto;
  gap: 0 4px;
  min-width: 0;
  margin-bottom: -1px;
}

/* 会话页签跟内核页签同一套读法：复用 .plugin-tab 的透明底、无边框与 2px 底线，
   工具区容器向下压 1px 盖住工具条底线，和下方会话页面共用同一条水平线。 */
.session-picker .plugin-tab {
  flex: none;
  white-space: nowrap;
  transition: color 0.14s ease, border-color 0.14s ease, background-color 0.14s ease;
}

.session-picker .plugin-tab:not([aria-pressed="true"]):hover {
  background: var(--surface-subtle);
  color: var(--text);
}

.session-picker .plugin-tab:focus-visible {
  outline-offset: -2px;
}

.session-toolbar__label {
  align-self: center;
  font-size: var(--fs-5);
  font-weight: 600;
}

.session-picker .plugin-tab[aria-pressed="true"] {
  background: var(--surface);
  border-bottom-color: var(--accent);
  color: var(--accent-strong);
}

/* 内核页签的品牌词复用全局手写字样（英文手写、中文不变），活动底线跟品牌色走。 */
.session-picker .deepseek-wordmark,
.session-picker .minimax-wordmark {
  font-size: var(--fs-6);
}

.session-picker .plugin-tab:has(.deepseek-wordmark)[aria-pressed="true"] {
  border-bottom-color: var(--brand-deepseek-text);
}

.session-picker .plugin-tab:has(.minimax-wordmark)[aria-pressed="true"] {
  border-bottom-color: var(--experimental);
}

.session-content {
  position: relative;
  flex: 1;
  min-height: 0;
}

.session-slot {
  position: absolute;
  inset: 0;
}

.session-hint {
  position: absolute;
  inset: 0;
  display: grid;
  place-items: center;
  margin: 0;
  padding: 16px;
  text-align: center;
  color: var(--text-secondary);
  font-size: var(--fs-5);
}

.session-hint--empty {
  align-content: center;
  gap: 10px;
}

.session-hint--empty p {
  margin: 0;
}
</style>
