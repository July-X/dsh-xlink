<script setup>
// 会话顶栏 token 剩余用量悬浮详情窗（独立无边框 WebviewWindow，浮在原生子 WebView 之上）。
// 本窗口只拿到最小只读/缩放/隐藏权限，所有写操作与跳转通过事件回传主窗口执行。
import { computed, nextTick, onBeforeUnmount, onMounted, shallowRef, useTemplateRef, watch } from 'vue';
import { RefreshCw, ArrowRight } from '@lucide/vue';
import { emit, invoke, listen } from '../shell/bridge.js';

const rootEl = useTemplateRef('rootEl');
const snapshot = shallowRef(null);
let resizeObserver;
let unlistenUpdate;
let frame = 0;

const item = computed(() => snapshot.value?.item ?? null);
const refreshing = computed(() => Boolean(snapshot.value?.refreshing));
const busy = computed(() => Boolean(snapshot.value?.busy));
const actionError = computed(() => snapshot.value?.error || '');
const accountContext = computed(() => item.value?.accountContext ?? null);
const multiAccountQuotas = computed(() =>
  (item.value?.accountQuotas?.length ?? 0) >= 2 ? item.value.accountQuotas : []
);
// 统一渲染结构：多账号模式每卡带各自进度条，单账号/余额模式走底部紧凑列表。
const accountEntries = computed(() => {
  if (multiAccountQuotas.value.length) return multiAccountQuotas.value;
  const list = accountContext.value?.accounts || [];
  if (list.length <= 1) return [];
  return list.map((acct) => ({
    id: acct.id,
    label: acct.name,
    secondary: acct.secondary,
    active: acct.active,
    paused: acct.paused,
    reauthRequired: acct.reauthRequired,
    coolingDown: acct.coolingDown,
    cooldownText: acct.cooldownText,
    errorText: null,
    tiers: [],
  }));
});
const hasMultiTiers = computed(() => multiAccountQuotas.value.length > 0);

const guardSummary = computed(() => {
  const ctx = accountContext.value;
  if (!ctx?.autoSwitchEnabled || !ctx.usageGuard?.enabled) return '';
  const unit = item.value?.id === 'minimax_cn' ? '周' : '7d';
  return `5h ≥ ${ctx.usageGuard.fiveHourPercent}% · ${unit} ≥ ${ctx.usageGuard.sevenDayPercent}% 提前切换`;
});

const queriedLabel = computed(() => {
  if (!item.value) return '';
  if (refreshing.value) return '查询中';
  return item.value.queriedCompact || '尚未查询';
});

function emitAction(type, extra = {}) {
  if (!item.value) return;
  emit('session-quota-popover-action', {
    type,
    providerId: item.value.id,
    poolProvider: accountContext.value?.poolProvider ?? null,
    ...extra,
  });
}

function sendHeight() {
  if (!rootEl.value || !item.value) return;
  const height = Math.ceil(rootEl.value.getBoundingClientRect().height) + 2;
  if (height > 2) {
    invoke('resize_session_quota_popover', { height, providerId: item.value.id }).catch(() => {});
  }
}

function scheduleHeight() {
  if (frame) return;
  frame = requestAnimationFrame(() => {
    frame = 0;
    sendHeight();
  });
}

function onPointerEnter() {
  emit('session-quota-popover-hover', { inside: true });
}

function onPointerLeave() {
  emit('session-quota-popover-hover', { inside: false });
}

// 窗口激活由壳负责。只在新一轮键盘打开时放置 DOM 焦点，鼠标点击固定或数据刷新不能打断当前焦点。
watch(() => snapshot.value?.keyboardId, (id) => {
  if (id && snapshot.value?.focusFirst !== false) {
    rootEl.value?.querySelector('button:enabled')?.focus();
  }
}, { flush: 'post' });

function onKeydown(event) {
  if (event.key === 'Escape') {
    event.preventDefault();
    invoke('hide_session_quota_popover', { restoreFocus: Boolean(snapshot.value?.keyboardId) }).catch(() => {});
    return;
  }
  if (event.key !== 'Tab' || !snapshot.value?.keyboardId) return;
  const controls = [...rootEl.value.querySelectorAll('button:enabled')];
  const index = controls.indexOf(document.activeElement);
  if (index < 0 || (event.shiftKey ? index === 0 : index === controls.length - 1)) {
    event.preventDefault();
    controls.at(event.shiftKey ? -1 : 0)?.focus();
  }
}

onMounted(async () => {
  try {
    unlistenUpdate = await listen('session-quota-popover-update', async (event) => {
      if (event?.payload) snapshot.value = event.payload;
      await nextTick();
      sendHeight();
    });
  } catch {
    // 监听失败不阻断已取得的快照展示。
  }
  try {
    const initial = await invoke('get_session_quota_popover_state');
    if (initial && !snapshot.value) snapshot.value = initial;
  } catch {
    // 初始快照尚未写入时等待事件推送。
  }
  if (rootEl.value && typeof ResizeObserver !== 'undefined') {
    resizeObserver = new ResizeObserver(scheduleHeight);
    resizeObserver.observe(rootEl.value);
  }
  window.addEventListener('keydown', onKeydown);
  document.addEventListener('mouseleave', onPointerLeave);
  if (snapshot.value?.item) {
    await nextTick();
    sendHeight();
  }
});

onBeforeUnmount(() => {
  if (frame) cancelAnimationFrame(frame);
  frame = 0;
  resizeObserver?.disconnect();
  window.removeEventListener('keydown', onKeydown);
  document.removeEventListener('mouseleave', onPointerLeave);
  if (typeof unlistenUpdate === 'function') unlistenUpdate();
});
</script>

<template>
  <div
    class="quota-pop-shell"
    role="dialog"
    :aria-label="item?.label || '套餐额度详情'"
    @pointerenter="onPointerEnter"
    @pointerleave="onPointerLeave"
  >
    <div ref="rootEl" class="quota-pop-stage">
      <div class="quota-pop-frame">
        <div class="quota-pop">
      <div v-if="item" :key="item.id" class="quota-pop__inner">
        <header class="quota-pop__head">
          <span class="quota-pop__brand">
            <span
              v-if="item.logo"
              class="quota-pop__logo"
              :class="`quota-pop__logo--${item.id}`"
              aria-hidden="true"
            >
              <img class="quota-pop__mark" :src="item.logo" alt="" />
            </span>
            <span class="quota-pop__title">{{ item.label }}</span>
            <span v-if="item.regionTag" class="quota-pop__region">{{ item.regionTag }}</span>
          </span>
          <span class="quota-pop__head-right">
            <span class="quota-pop__age" :title="item.queriedAt ? `上次更新：${item.queriedAt}` : '尚未获取到数据'">
              {{ queriedLabel }}
            </span>
            <button
              type="button"
              class="quota-pop__icon-btn"
              :disabled="refreshing"
              :title="`刷新 ${item.label} 额度`"
              :aria-label="`刷新 ${item.label} 额度`"
              @click="emitAction('refresh-provider')"
            >
              <RefreshCw :size="13" :class="{ 'is-spin': refreshing }" aria-hidden="true" />
            </button>
          </span>
        </header>

        <div v-if="actionError" class="quota-pop__alert is-danger" role="alert">{{ actionError }}</div>

        <div v-if="item.stateText && !hasMultiTiers" class="quota-pop__alert is-warning" role="alert">
          {{ item.stateText }}
        </div>

        <!-- 单账号 / 余额顶部区块 -->
        <section v-if="!hasMultiTiers && item.kind === 'plan' && item.tiers.length" class="quota-pop__section">
          <div v-for="tier in item.tiers" :key="tier.name" class="quota-pop__tier">
            <div class="quota-pop__tier-top">
              <span class="quota-pop__tier-name">{{ tier.fullName }}</span>
              <span v-if="tier.missing" class="quota-pop__muted" :title="tier.tip">暂无数据</span>
              <span v-else-if="tier.unlimited" class="quota-pop__tier-val">无限额度</span>
              <span v-else class="quota-pop__tier-val" :title="tier.tip">
                剩余 {{ tier.percent }}% <span class="quota-pop__used">（已用 {{ tier.usedPercent }}%）</span>
              </span>
            </div>
            <div v-if="!tier.missing && !tier.unlimited" class="quota-pop__bar-wrap">
              <div class="quota-pop__bar">
                <i class="quota-pop__bar-fill" :class="`level-${tier.level}`" :style="{ width: `${tier.percent}%` }"></i>
              </div>
              <span v-if="tier.guardRemainingThreshold !== null" class="quota-pop__guard-tick" :style="{ left: `${tier.guardRemainingThreshold}%` }" :title="`提前切换线：剩余 ${tier.guardRemainingThreshold}%`"></span>
            </div>
            <div v-if="tier.resetLabel && tier.resetLabel !== '-'" class="quota-pop__reset" :title="tier.countdownTitle">{{ tier.resetLabel }}</div>
          </div>
        </section>

        <section v-else-if="!hasMultiTiers && item.kind === 'balance' && item.balances.length" class="quota-pop__section">
          <div v-for="(bal, index) in item.balances" :key="index" class="quota-pop__balance" :title="bal.tip">
            <div class="quota-pop__balance-main">
              <span class="quota-pop__muted">{{ bal.label }}</span>
              <strong class="quota-pop__balance-total">{{ bal.total }}</strong>
            </div>
            <div v-if="bal.detail" class="quota-pop__balance-detail">{{ bal.detail }}</div>
          </div>
          <div v-if="!item.isAvailable && item.unavailableMessage" class="quota-pop__alert is-danger">
            {{ item.unavailableMessage }}
          </div>
        </section>

        <!-- 统一账号池元信息 -->
        <section v-if="accountContext" class="quota-pop__accounts" :class="{ 'is-plain': hasMultiTiers }">
          <div class="quota-pop__accounts-head">
            <span class="quota-pop__accounts-title">
              账号池
              <span class="quota-pop__muted">
                {{ accountContext.availableCount }}/{{ accountContext.totalCount }} 可用
                <template v-if="accountContext.coolingCount > 0">· {{ accountContext.coolingCount }} 冷却中</template>
              </span>
            </span>
            <span class="quota-pop__policy" :class="accountContext.autoSwitchEnabled ? 'is-on' : 'is-off'">
              {{ accountContext.autoSwitchEnabled ? '自动切换已开' : '自动切换已关' }}
            </span>
          </div>
          <div v-if="guardSummary" class="quota-pop__guard-line">{{ guardSummary }}</div>
          <div v-if="accountContext.conflict" class="quota-pop__alert is-danger" role="alert">
            凭据冲突，已暂停自动切换：{{ accountContext.conflict }}
          </div>
          <div v-else-if="accountContext.readError" class="quota-pop__alert is-warning" role="alert">
            {{ accountContext.readError }}
          </div>
          <div v-if="!hasMultiTiers && accountContext.activeAccount" class="quota-pop__active-row">
            <span class="quota-pop__active-dot" aria-hidden="true"></span>
            <span class="quota-pop__active-name" :title="accountContext.activeAccount.name">{{ accountContext.activeAccount.name }}</span>
            <span v-if="accountContext.activeAccount.secondary" class="quota-pop__active-sub">{{ accountContext.activeAccount.secondary }}</span>
          </div>
          <div v-if="accountContext.lastSwitch" class="quota-pop__last-switch">最近：{{ accountContext.lastSwitch.reasonLabel }}</div>

          <!-- 统一账号列表（多账号模式内嵌各自完整窗口进度条） -->
          <div v-if="accountEntries.length" class="quota-pop__acct-cards">
            <div
              v-for="acct in accountEntries"
              :key="acct.id"
              class="quota-pop__acct-card"
              :class="{ 'is-active': acct.active, 'is-compact': !hasMultiTiers }"
            >
              <div class="quota-pop__acct-card-head">
                <span class="quota-pop__acct-card-id">
                  <span v-if="acct.active && hasMultiTiers" class="quota-pop__active-dot" aria-hidden="true"></span>
                  <span class="quota-pop__acct-name" :title="acct.label">{{ acct.label }}</span>
                  <span v-if="acct.secondary && hasMultiTiers" class="quota-pop__acct-mask">{{ acct.secondary }}</span>
                </span>
                <span class="quota-pop__acct-actions">
                  <span v-if="acct.reauthRequired" class="quota-pop__tag is-danger">需重登</span>
                  <template v-else-if="acct.coolingDown">
                    <span class="quota-pop__tag is-warning">{{ acct.cooldownText }}</span>
                    <button type="button" class="quota-pop__mini-btn" :aria-label="`解除 ${acct.label} 的冷却`" :disabled="busy" @click="emitAction('clear-cooldown', { accountId: acct.id })">解除冷却</button>
                  </template>
                  <span v-else-if="acct.active" class="quota-pop__tag is-ok">当前生效</span>
                  <span v-else-if="acct.paused" class="quota-pop__tag">已暂停</span>
                  <button v-if="!acct.active && !acct.reauthRequired" type="button" class="quota-pop__mini-btn" :aria-label="`切换到 ${acct.label}`" :disabled="busy" @click="emitAction('switch-account', { accountId: acct.id })">切换</button>
                </span>
              </div>
              <template v-if="hasMultiTiers">
                <div v-if="acct.errorText" class="quota-pop__acct-err" role="alert">{{ acct.errorText }}</div>
                <div v-if="acct.tiers.length" class="quota-pop__acct-tiers">
                  <div v-for="tier in acct.tiers" :key="tier.name" class="quota-pop__tier">
                    <div class="quota-pop__tier-top">
                      <span class="quota-pop__tier-name">{{ tier.fullName }}</span>
                      <span v-if="tier.missing" class="quota-pop__muted" :title="tier.tip">暂无数据</span>
                      <span v-else-if="tier.unlimited" class="quota-pop__tier-val">无限额度</span>
                      <span v-else class="quota-pop__tier-val" :title="tier.tip">
                        剩余 {{ tier.percent }}% <span class="quota-pop__used">（已用 {{ tier.usedPercent }}%）</span>
                      </span>
                    </div>
                    <div v-if="!tier.missing && !tier.unlimited" class="quota-pop__bar-wrap">
                      <div class="quota-pop__bar">
                        <i class="quota-pop__bar-fill" :class="`level-${tier.level}`" :style="{ width: `${tier.percent}%` }"></i>
                      </div>
                      <span v-if="tier.guardRemainingThreshold !== null" class="quota-pop__guard-tick" :style="{ left: `${tier.guardRemainingThreshold}%` }" :title="`提前切换线：剩余 ${tier.guardRemainingThreshold}%`"></span>
                    </div>
                    <div v-if="tier.resetLabel && tier.resetLabel !== '-'" class="quota-pop__reset" :title="tier.countdownTitle">{{ tier.resetLabel }}</div>
                  </div>
                </div>
                <div v-else-if="!acct.errorText" class="quota-pop__muted quota-pop__acct-empty">暂无额度数据</div>
              </template>
            </div>
          </div>
        </section>

        <footer class="quota-pop__foot">
          <button
            v-if="accountContext"
            type="button"
            class="quota-pop__link"
            @click="emitAction('open-accounts')"
          >
            管理账号
            <ArrowRight class="quota-pop__link-arrow" :size="12" aria-hidden="true" />
          </button>
          <button
            type="button"
            class="quota-pop__link quota-pop__link--end"
            @click="emitAction('open-usage')"
          >
            套餐详情
            <ArrowRight class="quota-pop__link-arrow" :size="12" aria-hidden="true" />
          </button>
        </footer>
      </div>
      <div v-else class="quota-pop__empty">正在加载额度详情…</div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.quota-pop-shell {
  box-sizing: border-box;
  width: 100%;
  height: 100vh;
  overflow-y: auto;
  background: transparent;
  color: var(--text);
  border: none;
  font-size: var(--fs-4);
  line-height: 1.4;
  user-select: none;
}

.quota-pop-stage {
  box-sizing: border-box;
  min-width: 0;
  padding: 2px 8px 10px;
}

.quota-pop-frame {
  box-sizing: border-box;
  min-width: 0;
  padding: 5px;
  border-radius: 14px;
  background: color-mix(in srgb, var(--surface-raised) 56%, transparent);
  border: 1px solid color-mix(in srgb, var(--border) 78%, transparent);
  backdrop-filter: blur(10px) saturate(1.15);
  box-shadow:
    0 8px 20px -6px rgb(28 24 18 / 0.22),
    0 2px 6px rgb(28 24 18 / 0.10),
    inset 0 1px 0 rgb(255 255 255 / 0.65);
}

html.dark .quota-pop-frame {
  background: color-mix(in srgb, var(--surface-raised) 58%, transparent);
  border-color: color-mix(in srgb, var(--border) 82%, transparent);
  box-shadow:
    0 10px 24px -6px rgb(0 0 0 / 0.55),
    0 2px 8px rgb(0 0 0 / 0.35),
    inset 0 1px 0 rgb(255 255 255 / 0.10);
}

.quota-pop button:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
}

.quota-pop {
  box-sizing: border-box;
  min-width: 0;
  padding: 10px 12px;
  border-radius: var(--radius-card);
  border: 1px solid var(--border-soft);
  background: var(--surface-raised);
}

.quota-pop__inner {
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-width: 0;
  animation: quota-pop-content-in 0.14s cubic-bezier(0.22, 1, 0.36, 1);
}

.quota-pop__head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding-bottom: 6px;
  border-bottom: 1px solid var(--border-soft);
}

.quota-pop__brand {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}

.quota-pop__logo {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex: none;
  width: 20px;
  height: 20px;
  border-radius: 50%;
  background: var(--overlay-soft);
}

.quota-pop__mark {
  display: block;
  width: 14px;
  height: 14px;
}

html.dark .quota-pop__logo--openai_codex .quota-pop__mark {
  content: url("/openai-logo-dark.svg");
}

html.dark .quota-pop__logo--opencode_go .quota-pop__mark {
  content: url("/opencode-logo-dark.svg");
}

.quota-pop__title {
  font-size: var(--fs-5);
  font-weight: 600;
  white-space: nowrap;
}

.quota-pop__region {
  padding: 0 4px;
  border: 1px solid var(--border);
  border-radius: var(--radius-control);
  color: var(--text-muted);
  font-size: var(--fs-1);
  line-height: 1.3;
}

.quota-pop__head-right {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex: none;
}

.quota-pop__age {
  color: var(--text-muted);
  font-size: var(--fs-2);
  font-variant-numeric: tabular-nums;
}

.quota-pop__icon-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 22px;
  height: 22px;
  padding: 0;
  border: none;
  border-radius: var(--radius-control);
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
  transition: background-color 0.14s ease, color 0.14s ease, transform 0.12s ease;
}

.quota-pop__icon-btn:hover:not(:disabled) {
  background: var(--overlay-soft);
  color: var(--text);
}

.quota-pop__icon-btn:active:not(:disabled) {
  transform: scale(0.92);
}

.quota-pop__icon-btn:disabled {
  opacity: 0.55;
  cursor: default;
}

.quota-pop__section {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.quota-pop__acct-cards {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.quota-pop__acct-card {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 8px 9px;
  border-radius: var(--radius-control);
  border: 1px solid var(--border-soft);
  background: var(--overlay-faint);
  transition: background-color 0.16s ease, border-color 0.16s ease;
}

.quota-pop__acct-card.is-compact {
  padding: 4px 6px;
  border-color: transparent;
  gap: 0;
}

.quota-pop__acct-card.is-active {
  background: var(--accent-soft);
  border-color: var(--accent-line);
  box-shadow: inset 2px 0 0 var(--accent);
}

.quota-pop__acct-card-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  min-width: 0;
}

.quota-pop__acct-card-id {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
  font-size: var(--fs-3);
  font-weight: 600;
}

.quota-pop__acct-mask {
  color: var(--text-muted);
  font-family: var(--font-mono);
  font-size: var(--fs-1);
  font-weight: 400;
  white-space: nowrap;
}

.quota-pop__acct-tiers {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.quota-pop__acct-err {
  color: var(--warning);
  font-size: var(--fs-2);
  user-select: text;
  cursor: text;
}

.quota-pop__acct-empty {
  font-size: var(--fs-2);
}

.quota-pop__tier {
  display: flex;
  flex-direction: column;
  gap: 3px;
}

.quota-pop__tier-top {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 8px;
}

.quota-pop__tier-name {
  color: var(--text-secondary);
  font-size: var(--fs-3);
  font-weight: 500;
}

.quota-pop__tier-val {
  color: var(--text);
  font-size: var(--fs-3);
  font-weight: 600;
  font-variant-numeric: tabular-nums;
}

.quota-pop__used {
  color: var(--text-muted);
  font-weight: 400;
  font-size: var(--fs-2);
}

.quota-pop__bar-wrap {
  position: relative;
  height: 6px;
}

.quota-pop__bar {
  width: 100%;
  height: 6px;
  border-radius: 3px;
  background: var(--overlay-soft);
  overflow: hidden;
}

.quota-pop__bar-fill {
  display: block;
  height: 100%;
  border-radius: 3px;
  transition: width 0.34s cubic-bezier(0.22, 1, 0.36, 1), background-color 0.24s ease;
}

.quota-pop__bar-fill.level-ok {
  background: var(--success);
}

.quota-pop__bar-fill.level-warning {
  background: var(--warning);
}

.quota-pop__bar-fill.level-danger {
  background: var(--danger);
}

.quota-pop__guard-tick {
  position: absolute;
  top: -2px;
  bottom: -2px;
  width: 2px;
  margin-left: -1px;
  border-radius: 1px;
  background: var(--text-secondary);
  opacity: 0.75;
}

.quota-pop__reset {
  color: var(--text-muted);
  font-size: var(--fs-2);
  font-variant-numeric: tabular-nums;
}

.quota-pop__balance {
  display: flex;
  flex-direction: column;
  gap: 3px;
}

.quota-pop__balance-main {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 8px;
}

.quota-pop__balance-total {
  font-size: var(--fs-7);
  font-weight: 700;
  font-variant-numeric: tabular-nums;
}

.quota-pop__balance-detail {
  color: var(--text-secondary);
  font-size: var(--fs-2);
}

.quota-pop__alert {
  padding: 5px 8px;
  border-radius: var(--radius-control);
  border: 1px solid var(--border);
  font-size: var(--fs-2);
  overflow-wrap: anywhere;
  user-select: text;
  cursor: text;
}

.quota-pop__alert.is-warning {
  color: var(--warning);
  background: var(--warning-fill);
  border-color: var(--warning-line);
}

.quota-pop__alert.is-danger {
  color: var(--danger);
  background: var(--danger-fill);
  border-color: var(--danger-line);
}

.quota-pop__accounts {
  display: flex;
  flex-direction: column;
  gap: 5px;
  padding-top: 8px;
  border-top: 1px solid var(--border-soft);
}

.quota-pop__accounts.is-plain {
  padding-top: 0;
  border-top: none;
}

.quota-pop__accounts-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.quota-pop__accounts-title {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: var(--fs-3);
  font-weight: 600;
}

.quota-pop__policy {
  padding: 1px 6px;
  border-radius: var(--radius-control);
  font-size: var(--fs-1);
  font-weight: 500;
  border: 1px solid var(--border);
  color: var(--text-muted);
}

.quota-pop__policy.is-on {
  color: var(--success);
  background: var(--success-fill);
  border-color: transparent;
}

.quota-pop__guard-line {
  color: var(--text-muted);
  font-size: var(--fs-2);
}

.quota-pop__active-row {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  font-size: var(--fs-3);
}

.quota-pop__active-dot {
  flex: none;
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--success);
}

.quota-pop__active-name {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-weight: 500;
}

.quota-pop__active-sub {
  flex: none;
  margin-left: auto;
  color: var(--text-muted);
  font-size: var(--fs-2);
  font-variant-numeric: tabular-nums;
}

.quota-pop__last-switch {
  color: var(--text-muted);
  font-size: var(--fs-2);
}

.quota-pop__acct-name {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.quota-pop__acct-actions {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex: none;
}

.quota-pop__tag {
  padding: 0 5px;
  border-radius: var(--radius-control);
  font-size: var(--fs-1);
  color: var(--text-muted);
}

.quota-pop__tag.is-ok {
  color: var(--success);
}

.quota-pop__tag.is-warning {
  color: var(--warning);
}

.quota-pop__tag.is-danger {
  color: var(--danger);
}

.quota-pop__mini-btn {
  padding: 1px 6px;
  border: 1px solid var(--border);
  border-radius: var(--radius-control);
  background: transparent;
  color: var(--text-secondary);
  font-size: var(--fs-1);
  cursor: pointer;
  transition: background-color 0.14s ease, color 0.14s ease, transform 0.12s ease;
}

.quota-pop__mini-btn:hover:not(:disabled) {
  background: var(--overlay-soft);
  color: var(--text);
}

.quota-pop__mini-btn:active:not(:disabled) {
  transform: scale(0.95);
}

.quota-pop__mini-btn:disabled {
  opacity: 0.5;
  cursor: default;
}

.quota-pop__foot {
  display: flex;
  align-items: center;
  gap: 8px;
  padding-top: 6px;
  border-top: 1px solid var(--border-soft);
}

.quota-pop__link {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 2px 4px;
  border: none;
  border-radius: var(--radius-control);
  background: transparent;
  color: var(--accent);
  font-size: var(--fs-2);
  cursor: pointer;
  transition: background-color 0.14s ease;
}

.quota-pop__link:hover {
  background: var(--accent-soft);
}

.quota-pop__link-arrow {
  transition: transform 0.14s ease;
}

.quota-pop__link:hover .quota-pop__link-arrow {
  transform: translateX(2px);
}

.quota-pop__link--end {
  margin-left: auto;
}

.quota-pop__muted {
  color: var(--text-muted);
  font-weight: 400;
}

.quota-pop__empty {
  padding: 12px 4px;
  text-align: center;
  color: var(--text-muted);
  font-size: var(--fs-3);
}

.is-spin {
  animation: quota-pop-spin 0.8s linear infinite;
}

@keyframes quota-pop-content-in {
  from {
    opacity: 0.72;
    transform: translateY(2px);
  }
  to {
    opacity: 1;
    transform: translateY(0);
  }
}

@keyframes quota-pop-spin {
  from {
    transform: rotate(0deg);
  }
  to {
    transform: rotate(360deg);
  }
}

@media (prefers-reduced-motion: reduce) {
  .quota-pop__inner,
  .is-spin {
    animation: none;
  }
  .quota-pop__bar-fill,
  .quota-pop__acct-card,
  .quota-pop__icon-btn,
  .quota-pop__mini-btn,
  .quota-pop__link,
  .quota-pop__link-arrow {
    transition: none;
  }
}
</style>
