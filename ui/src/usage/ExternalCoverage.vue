<script setup>
// 页面级「来源覆盖」紧凑入口：在页头右侧展示一目了然的覆盖率摘要，
// 点击或悬停弹出 popover 列出各来源的用户语言状态与缺口，不再占三方工具正文。
import { computed, onUnmounted, ref, shallowRef, useId, watch } from 'vue';
import { InfoFilled } from '@element-plus/icons-vue';
import { coverageMissingSummary, coverageSummary, normalizeCoverage } from './usage.js';

const COVERAGE_TIP =
  '按启动入口统计，每条会话只计一次。仅标为「精确」的来源计入合计，其余或未列出的来源未计入。';

const props = defineProps({
  items: { type: Array, default: () => [] },
});

const rows = computed(() => normalizeCoverage(props.items));
const summaryText = computed(() => coverageSummary(rows.value));
const missingText = computed(() => coverageMissingSummary(rows.value));

const rootEl = ref(null);
const pinned = shallowRef(false);
const hovered = shallowRef(false);
const popoverOpen = computed(() => pinned.value || hovered.value);
const popoverId = `usage-coverage-popover-${useId()}`;

let closeTimer = null;

function clearCloseTimer() {
  if (closeTimer !== null) {
    clearTimeout(closeTimer);
    closeTimer = null;
  }
}

function onPointerEnter() {
  clearCloseTimer();
  hovered.value = true;
}

function onPointerLeave() {
  clearCloseTimer();
  closeTimer = setTimeout(() => {
    hovered.value = false;
    closeTimer = null;
  }, 120);
}

function togglePinned() {
  pinned.value = !pinned.value;
  if (!pinned.value) hovered.value = false;
}

function closePopover() {
  clearCloseTimer();
  pinned.value = false;
  hovered.value = false;
}

function onDocumentPointerDown(event) {
  if (rootEl.value && rootEl.value.contains(event.target)) return;
  closePopover();
}

watch(pinned, (isPinned) => {
  if (typeof document === 'undefined' || typeof document.addEventListener !== 'function') return;
  if (isPinned) {
    document.addEventListener('pointerdown', onDocumentPointerDown);
  } else {
    document.removeEventListener('pointerdown', onDocumentPointerDown);
  }
});

onUnmounted(() => {
  clearCloseTimer();
  if (typeof document !== 'undefined' && typeof document.removeEventListener === 'function') {
    document.removeEventListener('pointerdown', onDocumentPointerDown);
  }
});
</script>

<template>
  <div
    v-if="rows.length"
    ref="rootEl"
    class="usage-coverage"
    @mouseenter="onPointerEnter"
    @mouseleave="onPointerLeave"
    @keydown.escape="closePopover"
  >
    <button
      type="button"
      class="usage-coverage-chip"
      aria-haspopup="dialog"
      :aria-expanded="popoverOpen ? 'true' : 'false'"
      :aria-controls="popoverId"
      @click="togglePinned"
    >
      <span class="usage-coverage-chip-title">来源覆盖</span>
      <span v-if="summaryText" class="usage-coverage-chip-summary">{{ summaryText }}</span>
    </button>

    <section
      v-show="popoverOpen"
      :id="popoverId"
      class="usage-coverage-popover"
      aria-label="来源覆盖"
    >
      <div class="usage-coverage-head">
        <span class="usage-coverage-title">来源覆盖</span>
        <el-tooltip placement="bottom-start" :show-after="80" :content="COVERAGE_TIP">
          <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="COVERAGE_TIP"><InfoFilled /></el-icon>
        </el-tooltip>
        <span class="usage-coverage-note">仅精确来源计入合计</span>
      </div>
      <ul class="usage-coverage-list">
        <li
          v-for="row in rows"
          :key="row.source || row.label"
          class="usage-coverage-item"
          :class="'coverage-' + row.status"
        >
          <span class="usage-coverage-name">{{ row.label }}</span>
          <span class="usage-coverage-status">{{ row.statusLabel }}</span>
          <span v-if="row.detail" class="usage-coverage-detail">（{{ row.detail }}）</span>
        </li>
      </ul>
      <p v-if="missingText" class="usage-coverage-missing">
        缺口：{{ missingText }}
      </p>
    </section>
  </div>
</template>

<style scoped>
.usage-coverage {
  position: relative;
  display: inline-flex;
  align-items: center;
  flex: none;
}
.usage-coverage-chip {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  min-height: 28px;
  padding: 3px 10px;
  border: 1px solid var(--border);
  border-radius: var(--radius-control);
  background: var(--surface-subtle);
  color: var(--text-secondary);
  font-family: var(--font-ui);
  font-size: var(--fs-4);
  line-height: 1.3;
  cursor: pointer;
}
.usage-coverage-chip:hover {
  border-color: var(--control-border);
  color: var(--text);
}
.usage-coverage-chip:focus-visible {
  outline: 2px solid var(--focus-ring);
  outline-offset: 2px;
}
.usage-coverage-chip-title {
  color: var(--text);
  font-weight: 600;
  white-space: nowrap;
}
.usage-coverage-chip-summary {
  white-space: nowrap;
}
.usage-coverage-popover {
  position: absolute;
  top: calc(100% + 6px);
  right: 0;
  z-index: 40;
  width: max-content;
  min-width: 280px;
  max-width: min(420px, calc(100vw - 32px));
  padding: 10px 12px;
  border: 1px solid var(--border);
  border-radius: var(--radius-card);
  background: var(--surface-raised);
  box-shadow: var(--el-box-shadow-light);
}
.usage-coverage-popover::before {
  content: '';
  position: absolute;
  left: 0;
  right: 0;
  top: -8px;
  height: 8px;
}
.usage-coverage-head {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  margin-bottom: 8px;
}
.usage-coverage-title {
  font-size: var(--fs-5);
  font-weight: 600;
  color: var(--text);
}
.usage-coverage-note {
  margin-left: auto;
  font-size: var(--fs-4);
  color: var(--text-secondary);
}
.usage-coverage-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
  margin: 0;
  padding: 0;
  list-style: none;
}
.usage-coverage-item {
  display: flex;
  align-items: baseline;
  flex-wrap: wrap;
  gap: 2px 6px;
  min-width: 0;
  font-size: var(--fs-4);
  color: var(--text-secondary);
}
.usage-coverage-name {
  color: var(--text);
  font-weight: 600;
}
.usage-coverage-status {
  padding: 0 5px;
  border: 1px solid var(--border-soft);
  border-radius: 999px;
  line-height: 15px;
  white-space: nowrap;
}
.usage-coverage-detail {
  color: var(--text-secondary);
}
.coverage-exact .usage-coverage-status {
  color: var(--success);
  border-color: var(--success);
}
.coverage-quota_only .usage-coverage-status {
  color: var(--warning);
  border-color: var(--warning);
}
.coverage-no_data .usage-coverage-status {
  color: var(--text-secondary);
  border-style: dashed;
}
.coverage-not_installed .usage-coverage-status {
  color: var(--text-muted);
  border-style: dashed;
}
.usage-coverage-missing {
  margin: 8px 0 0;
  padding-top: 6px;
  border-top: 1px solid var(--border-soft);
  color: var(--text-secondary);
  font-size: var(--fs-4);
  line-height: 1.5;
}
</style>
