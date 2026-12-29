<script setup>
// 工作台顶栏 compact token 剩余用量条（Orca 风格）：
// 复用 subscription.js 与 accounts.js 状态；hover 详情走独立无边框浮窗，
// 避免原生子 WebView 遮挡或触发 hideSessionSlot() 把工作台清空。
import { computed, onBeforeUnmount, onMounted, shallowRef, useTemplateRef, watch } from 'vue';
import { RefreshCw } from '@lucide/vue';
import { invoke, listen } from '../shell/bridge.js';
import { resolvedTheme } from '../shell/theme.js';
import { store } from '../store.js';
import {
  accountsStore,
  clearAccountCooldown,
  followAccounts,
  openAccountsTab,
  pendingUsageTab,
  switchChatgptAccount,
  switchKeyAccount,
} from '../accounts/accounts.js';
import {
  isProviderRefreshing,
  loadSubscriptionSummary,
  refreshSubscription,
  refreshSubscriptionProvider,
  subscription,
  syncSubscriptionAfterAccountChange,
} from './subscription.js';
import {
  buildSessionQuotaItems,
  subscriptionProviderForSwitchProvider,
} from './sessionQuotaStrip.js';

const OPEN_DELAY_MS = 100;
const CLOSE_DELAY_MS = 180;
const POLL_INTERVAL_MS = 5 * 60_000;
const SWITCH_PULSE_MS = 2200;
const CAROUSEL_INTERVAL_MS = 3500;

const stripEl = useTemplateRef('stripEl');
const hoveredProviderId = shallowRef(null);
const justSwitchedId = shallowRef(null);
const popoverOpen = shallowRef(false);
const popoverInside = shallowRef(false);
const lastAnchor = shallowRef(null);
const carouselTick = shallowRef(0);
const prefersReducedMotion = shallowRef(false);
let keyboardTrigger = null;
let pushSeq = 0;

let openTimer = null;
let closeTimer = null;
let pulseTimer = null;
let pollTimer = null;
let carouselTimer = null;
let reducedMotionMql = null;
let disposeAccounts;
// 挂载时读回的是持久化的上次切换（可能几天前），只对挂载之后的新切换闪烁。
let lastSeenSwitchAt = Date.now();
let disposed = false;
const unlisteners = [];

const items = computed(() => buildSessionQuotaItems(subscription.data, accountsStore));
const visible = computed(() => items.value.length > 0);
const isRefreshingAll = computed(() => subscription.loading || subscription.initialLoading);
const hoveredItem = computed(() => items.value.find((entry) => entry.id === hoveredProviderId.value) ?? null);
const hasCarousel = computed(() => items.value.some((entry) => Array.isArray(entry.slides) && entry.slides.length > 1));
const carouselPaused = computed(() => hoveredProviderId.value !== null || popoverOpen.value || prefersReducedMotion.value);

function syncCarouselTimer() {
  if (carouselTimer) {
    clearInterval(carouselTimer);
    carouselTimer = null;
  }
  if (!hasCarousel.value || carouselPaused.value || disposed) return;
  carouselTimer = setInterval(() => {
    if (!document.hidden) carouselTick.value += 1;
  }, CAROUSEL_INTERVAL_MS);
}

function onReducedMotionChange(event) {
  prefersReducedMotion.value = Boolean(event?.matches);
}

function activeSlide(entry) {
  const slides = entry.slides;
  if (!Array.isArray(slides) || slides.length === 0) {
    return { key: 'summary', label: '', fullLabel: '', value: entry.summaryText, tone: entry.summaryTone };
  }
  if (slides.length === 1) return slides[0];
  return slides[carouselTick.value % slides.length];
}

function registerListener(event, handler) {
  let pending;
  try {
    pending = listen(event, handler);
  } catch {
    return;
  }
  if (!pending) return;
  Promise.resolve(pending)
    .then((off) => {
      if (typeof off !== 'function') return;
      if (disposed) off();
      else unlisteners.push(off);
    })
    .catch(() => {});
}

function clearTimers() {
  if (openTimer) clearTimeout(openTimer);
  if (closeTimer) clearTimeout(closeTimer);
  openTimer = null;
  closeTimer = null;
}

function popoverPayload(target) {
  return {
    item: target,
    openSeq: pushSeq,
    keyboardId: keyboardTrigger?.id ?? null,
    focusFirst: keyboardTrigger ? keyboardTrigger.focusFirst !== false : false,
    refreshing: isProviderRefreshing(target.id) || subscription.loading,
    busy: accountsStore.busy,
    error: accountsStore.error,
  };
}

function currentStripRect() {
  const rect = stripEl.value?.getBoundingClientRect();
  if (!rect) return null;
  return {
    x: rect.left,
    y: rect.top,
    width: rect.width,
    height: rect.height,
  };
}

function pushPopover(target, anchor, updateOnly = false) {
  if (!target || !anchor || disposed) return;
  const seq = updateOnly ? pushSeq : ++pushSeq;
  popoverOpen.value = true;
  // 刷新数据不改变鼠标所在区域。
  if (!updateOnly) popoverInside.value = false;
  invoke('show_session_quota_popover', {
    request: {
      anchor,
      updateOnly,
      stripRect: currentStripRect(),
      theme: resolvedTheme.value,
      state: popoverPayload(target),
    },
  }).catch(() => {
    if (!disposed && !updateOnly && seq === pushSeq && hoveredProviderId.value === target.id) {
      hidePopoverNow();
    }
  });
}

function hidePopoverNow(force = false, restoreFocus = false) {
  clearTimers();
  ++pushSeq;
  keyboardTrigger = null;
  hoveredProviderId.value = null;
  popoverInside.value = false;
  if (!popoverOpen.value && !force) return;
  popoverOpen.value = false;
  invoke('hide_session_quota_popover', restoreFocus ? { restoreFocus: true } : undefined).catch(() => {});
}

function scheduleHide() {
  if (keyboardTrigger) return;
  if (closeTimer) clearTimeout(closeTimer);
  closeTimer = setTimeout(() => {
    closeTimer = null;
    if (!popoverInside.value) hidePopoverNow();
  }, CLOSE_DELAY_MS);
}

function onChipEnter(entry, event) {
  const isClick = event.type === 'click';
  // 原生按钮的 Enter、空格与辅助技术激活产生 detail=0 的 click。
  const keyboard = isClick && event.detail === 0;
  if (isClick) {
    if (keyboardTrigger && hoveredProviderId.value === entry.id) {
      hidePopoverNow(true, keyboard);
      return;
    }
    clearTimers();
    const rect = event.currentTarget?.getBoundingClientRect();
    if (!rect) return;
    const anchor = {
      x: rect.left,
      y: rect.top,
      width: rect.width,
      height: rect.height,
    };
    hoveredProviderId.value = entry.id;
    lastAnchor.value = anchor;
    keyboardTrigger = {
      id: String(performance.now()),
      button: event.currentTarget,
      restoreFocus: keyboard,
      focusFirst: keyboard,
    };
    pushPopover(entry, anchor);
    return;
  }
  if (keyboardTrigger) return;
  clearTimers();
  const rect = event.currentTarget?.getBoundingClientRect();
  if (!rect) return;
  const anchor = {
    x: rect.left,
    y: rect.top,
    width: rect.width,
    height: rect.height,
  };
  hoveredProviderId.value = entry.id;
  lastAnchor.value = anchor;
  if (popoverOpen.value) {
    pushPopover(entry, anchor);
    return;
  }
  openTimer = setTimeout(() => {
    openTimer = null;
    const current = hoveredItem.value;
    if (current && lastAnchor.value) pushPopover(current, lastAnchor.value);
  }, OPEN_DELAY_MS);
}

function onChipLeave() {
  if (openTimer) {
    clearTimeout(openTimer);
    openTimer = null;
  }
  scheduleHide();
}

// 主窗内的点击落在芯片外就收起；芯片自身的点击由 onChipEnter 处理固定/切换。
function onDocumentPointerDown(event) {
  if (!popoverOpen.value) return;
  if (event.target?.closest?.('.session-quota-chip')) return;
  hidePopoverNow();
}

function onRefreshAll() {
  refreshSubscription();
}

function chipTitle(entry) {
  if (Array.isArray(entry.slides) && entry.slides.length > 1) {
    const detail = entry.slides.map((s) => (s.fullLabel || s.label ? `${s.fullLabel || s.label} ${s.value}` : s.value)).join('，');
    return `${entry.label} 剩余 ${detail}`;
  }
  return `${entry.label} 剩余 ${entry.summaryText}`;
}

function flashSwitchedProvider(result) {
  if (!result || !result.at || result.at <= lastSeenSwitchAt) return;
  lastSeenSwitchAt = result.at;
  if (result.reason !== 'quota-switched' && result.reason !== 'usage-threshold-switched') return;
  const subId = subscriptionProviderForSwitchProvider(result.provider);
  if (!subId) return;
  justSwitchedId.value = subId;
  if (pulseTimer) clearTimeout(pulseTimer);
  pulseTimer = setTimeout(() => {
    pulseTimer = null;
    if (justSwitchedId.value === subId) justSwitchedId.value = null;
  }, SWITCH_PULSE_MS);
}

async function onPopoverAction(event) {
  const payload = event?.payload;
  if (!payload || !payload.type) return;
  if (payload.type === 'refresh-provider' && payload.providerId) {
    await refreshSubscriptionProvider(payload.providerId);
    return;
  }
  if (payload.type === 'switch-account' && payload.poolProvider && payload.accountId) {
    if (payload.poolProvider === 'chatgpt') {
      await switchChatgptAccount(payload.accountId);
    } else {
      await switchKeyAccount(payload.poolProvider, payload.accountId);
    }
    await syncSubscriptionAfterAccountChange();
    return;
  }
  if (payload.type === 'clear-cooldown' && payload.poolProvider && payload.accountId) {
    await clearAccountCooldown(payload.poolProvider, payload.accountId);
    return;
  }
  if (payload.type === 'open-accounts') {
    hidePopoverNow(true, Boolean(keyboardTrigger));
    openAccountsTab(store);
    return;
  }
  if (payload.type === 'open-usage') {
    hidePopoverNow(true, Boolean(keyboardTrigger));
    pendingUsageTab.value = 'subscription';
    store.activePanel = 'usage';
  }
}

watch(
  () => store.activePanel,
  (panel) => {
    if (panel !== 'sessions') hidePopoverNow();
  },
);

function onVisibilityChange() {
  if (document.hidden) {
    hidePopoverNow();
    return;
  }
  loadSubscriptionSummary();
}

watch(
  [items, () => subscription.refreshingIds.length, () => subscription.loading, () => accountsStore.busy],
  () => {
    if (!popoverOpen.value || !lastAnchor.value) return;
    if (!hoveredItem.value) return hidePopoverNow();
    pushPopover(hoveredItem.value, lastAnchor.value, true);
  },
);

watch(
  () => accountsStore.lastResult,
  (result) => {
    flashSwitchedProvider(result);
  },
);

watch([hasCarousel, carouselPaused], () => {
  syncCarouselTimer();
}, { immediate: true });

onMounted(() => {
  if (typeof window !== 'undefined' && typeof window.matchMedia === 'function') {
    reducedMotionMql = window.matchMedia('(prefers-reduced-motion: reduce)');
    prefersReducedMotion.value = Boolean(reducedMotionMql?.matches);
    reducedMotionMql?.addEventListener?.('change', onReducedMotionChange);
  }
  syncCarouselTimer();
  loadSubscriptionSummary();
  disposeAccounts = followAccounts();
  registerListener('account-switch-changed', () => {
    syncSubscriptionAfterAccountChange();
  });
  registerListener('openai-account-changed', () => {
    syncSubscriptionAfterAccountChange();
  });
  registerListener('session-quota-popover-hover', (event) => {
    if (!popoverOpen.value || keyboardTrigger) return;
    const inside = Boolean(event?.payload?.inside);
    popoverInside.value = inside;
    if (inside) {
      if (closeTimer) {
        clearTimeout(closeTimer);
        closeTimer = null;
      }
    } else {
      scheduleHide();
    }
  });
  registerListener('session-quota-popover-hidden', (event) => {
    const seq = event?.payload?.openSeq;
    if (seq != null && seq !== pushSeq) return;
    if ((event?.payload?.keyboardId ?? null) !== (keyboardTrigger?.id ?? null)) return;
    const trigger = keyboardTrigger;
    keyboardTrigger = null;
    clearTimers();
    popoverOpen.value = false;
    popoverInside.value = false;
    hoveredProviderId.value = null;
    if (event?.payload?.restoreFocus && trigger?.restoreFocus && store.activePanel === 'sessions') {
      trigger?.button.focus({ preventScroll: true });
    }
  });
  registerListener('session-quota-popover-action', onPopoverAction);
  document.addEventListener('pointerdown', onDocumentPointerDown, true);
  pollTimer = setInterval(() => {
    if (!document.hidden) loadSubscriptionSummary();
  }, POLL_INTERVAL_MS);
  document.addEventListener('visibilitychange', onVisibilityChange);
});

onBeforeUnmount(() => {
  disposed = true;
  clearTimers();
  if (pulseTimer) clearTimeout(pulseTimer);
  if (pollTimer) clearInterval(pollTimer);
  if (carouselTimer) clearInterval(carouselTimer);
  pulseTimer = null;
  pollTimer = null;
  carouselTimer = null;
  reducedMotionMql?.removeEventListener?.('change', onReducedMotionChange);
  reducedMotionMql = null;
  disposeAccounts?.();
  for (const off of unlisteners.splice(0)) {
    try {
      Promise.resolve(off()).catch(() => {});
    } catch {
      // 监听器可能已被 WebView 提前拆掉。
    }
  }
  document.removeEventListener('visibilitychange', onVisibilityChange);
  document.removeEventListener('pointerdown', onDocumentPointerDown, true);
  hidePopoverNow(true);
});
</script>

<template>
  <div v-if="visible" ref="stripEl" class="session-quota-strip" role="region" aria-label="模型剩余用量">
    <span class="session-quota-strip__label">剩余</span>
    <button
      v-for="entry in items"
      :key="entry.id"
      type="button"
      class="session-quota-chip"
      :class="[
        `is-${activeSlide(entry).tone}`,
        {
          'is-hovered': hoveredProviderId === entry.id && popoverOpen,
          'is-just-switched': justSwitchedId === entry.id,
        },
      ]"
      :aria-label="chipTitle(entry)"
      aria-haspopup="dialog"
      :aria-expanded="hoveredProviderId === entry.id && popoverOpen"
      @click="onChipEnter(entry, $event)"
      @keydown.esc="hidePopoverNow()"
      @pointerenter="onChipEnter(entry, $event)"
      @pointerleave="onChipLeave"
    >
      <span
        v-if="entry.logo"
        class="session-quota-chip__logo"
        :class="`session-quota-chip__logo--${entry.id}`"
        aria-hidden="true"
      >
        <img class="session-quota-chip__mark" :src="entry.logo" alt="" />
      </span>
      <span v-if="entry.regionTag" class="session-quota-chip__region">{{ entry.regionTag }}</span>
      <span v-if="entry.slides && entry.slides.length > 1" class="session-quota-chip__ticker">
        <span
          v-for="s in entry.slides"
          :key="`sz-${s.key}`"
          class="session-quota-chip__sizer"
          aria-hidden="true"
        >
          <span v-if="s.label" class="session-quota-chip__slide-label">{{ s.label }}</span>
          <span class="session-quota-chip__val">{{ s.value }}</span>
        </span>
        <Transition name="quota-slide">
          <span :key="activeSlide(entry).key" class="session-quota-chip__slide">
            <span v-if="activeSlide(entry).label" class="session-quota-chip__slide-label">{{ activeSlide(entry).label }}</span>
            <span class="session-quota-chip__val">{{ activeSlide(entry).value }}</span>
          </span>
        </Transition>
      </span>
      <span v-else class="session-quota-chip__val">{{ activeSlide(entry).value }}</span>
      <span
        v-if="entry.hasWarning"
        class="session-quota-chip__dot is-warn"
        aria-hidden="true"
      ></span>
      <span
        v-else-if="entry.hasAutoSwitch"
        class="session-quota-chip__dot is-auto"
        aria-hidden="true"
      ></span>
    </button>
    <button
      type="button"
      class="session-quota-strip__refresh"
      :disabled="isRefreshingAll"
      title="刷新剩余用量"
      aria-label="刷新剩余用量"
      @click="onRefreshAll"
    >
      <RefreshCw :size="13" :class="{ 'is-spin': isRefreshingAll }" aria-hidden="true" />
    </button>
  </div>
</template>

<style scoped>
.session-quota-strip {
  display: flex;
  align-items: center;
  flex: 0 1 auto;
  min-width: 0;
  margin-right: auto;
  margin-left: 6px;
  padding-left: 10px;
  gap: 2px;
  border-left: 1px solid var(--border-soft);
  overflow-x: auto;
  scrollbar-width: none;
}

.session-quota-strip::-webkit-scrollbar {
  display: none;
}

.session-quota-strip__label {
  flex: none;
  margin-right: 4px;
  color: var(--text-muted);
  font-size: var(--fs-2);
  white-space: nowrap;
}

.session-quota-chip {
  position: relative;
  display: inline-flex;
  align-items: center;
  flex: none;
  gap: 4px;
  height: 26px;
  padding: 0 7px;
  border: none;
  border-radius: var(--radius-control);
  background: transparent;
  color: var(--text);
  font-size: var(--fs-3);
  font-weight: 500;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
  cursor: pointer;
  transition: background-color 0.14s ease, color 0.14s ease, transform 0.12s ease;
}

.session-quota-chip:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -2px;
}

.session-quota-chip:hover,
.session-quota-chip.is-hovered {
  background: var(--overlay-soft);
  transform: translateY(-0.5px);
}

.session-quota-chip:active {
  transform: scale(0.98);
}

.session-quota-chip.is-warning .session-quota-chip__val {
  color: var(--warning);
}

.session-quota-chip.is-danger .session-quota-chip__val {
  color: var(--danger);
}

.session-quota-chip.is-muted .session-quota-chip__val {
  color: var(--text-muted);
}

.session-quota-chip.is-just-switched {
  background: var(--accent-soft);
  animation: session-quota-pulse 0.9s ease;
}

.session-quota-chip__logo {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex: none;
  width: 15px;
  height: 15px;
}

.session-quota-chip__mark {
  display: block;
  width: 14px;
  height: 14px;
}

html.dark .session-quota-chip__logo--openai_codex .session-quota-chip__mark {
  content: url("/openai-logo-dark.svg");
}

html.dark .session-quota-chip__logo--opencode_go .session-quota-chip__mark {
  content: url("/opencode-logo-dark.svg");
}

.session-quota-chip__region {
  color: var(--text-muted);
  font-size: var(--fs-1);
  line-height: 1;
}

.session-quota-chip__ticker {
  position: relative;
  display: inline-grid;
  align-items: center;
  height: 18px;
  overflow: hidden;
}

.session-quota-chip__sizer {
  grid-area: 1 / 1;
  display: inline-flex;
  align-items: baseline;
  gap: 3px;
  height: 0;
  visibility: hidden;
  pointer-events: none;
  white-space: nowrap;
}

.session-quota-chip__slide {
  grid-area: 1 / 1;
  display: inline-flex;
  align-items: baseline;
  justify-content: flex-end;
  gap: 3px;
  line-height: 18px;
  white-space: nowrap;
}

.session-quota-chip__slide-label {
  color: var(--text-muted);
  font-size: var(--fs-1);
  font-weight: 500;
  line-height: 1;
}

.quota-slide-enter-active,
.quota-slide-leave-active {
  transition: transform 0.24s cubic-bezier(0.22, 1, 0.36, 1), opacity 0.2s ease;
}

.quota-slide-enter-from {
  opacity: 0;
  transform: translateY(7px);
}

.quota-slide-leave-to {
  opacity: 0;
  transform: translateY(-7px);
}

.session-quota-chip__dot {
  flex: none;
  width: 5px;
  height: 5px;
  border-radius: 50%;
}

.session-quota-chip__dot.is-auto {
  background: var(--success);
  opacity: 0.8;
}

.session-quota-chip__dot.is-warn {
  background: var(--danger);
  animation: session-quota-breathe 2.2s ease-in-out infinite;
}

.session-quota-strip__refresh {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex: none;
  width: 24px;
  height: 24px;
  margin-left: 2px;
  padding: 0;
  border: none;
  border-radius: var(--radius-control);
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
  transition: background-color 0.14s ease, color 0.14s ease;
}

.session-quota-strip__refresh:hover:not(:disabled) {
  background: var(--overlay-soft);
  color: var(--text);
}

.session-quota-strip__refresh:disabled {
  opacity: 0.55;
  cursor: default;
}

.is-spin {
  animation: session-quota-spin 0.8s linear infinite;
}

@keyframes session-quota-spin {
  from {
    transform: rotate(0deg);
  }
  to {
    transform: rotate(360deg);
  }
}

@keyframes session-quota-breathe {
  0%,
  100% {
    opacity: 1;
  }
  50% {
    opacity: 0.45;
  }
}

@keyframes session-quota-pulse {
  0% {
    box-shadow: 0 0 0 0 var(--accent-line);
  }
  100% {
    box-shadow: 0 0 0 6px transparent;
  }
}

@media (prefers-reduced-motion: reduce) {
  .session-quota-chip,
  .session-quota-strip__refresh,
  .quota-slide-enter-active,
  .quota-slide-leave-active {
    transition: none;
  }
  .session-quota-chip.is-just-switched,
  .session-quota-chip__dot.is-warn,
  .is-spin {
    animation: none;
  }
}
</style>
