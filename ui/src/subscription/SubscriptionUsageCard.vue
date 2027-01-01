<script setup>
// 「套餐用量」卡（2026-10-28 从概览页整体迁到「用量分析」面板上方）。
//
// 卡片内容直接展示（无折叠）。套餐类画窗口进度（MiniMax / 智谱 / OpenAI /
// opencode），余额类画金额行（DeepSeek / 2api.store）；完整可操作错误文案只在
// 顶部横幅出现，provider 分区仅用短状态词标注。凭据复用工作台模型设置，这张
// 卡不带任何写操作。
//
// **「查看详情」入口已移除**：用户要求把弹窗里的详细页并进「用量分析」页，独立
// 「套餐用量」窗口的组件、Rust 命令与 capability 仍保留（入口隐藏 ≠ 能力删除）。
import CodexUsageConsent from './CodexUsageConsent.vue';
import PartitionErrorTip from './PartitionErrorTip.vue';
import { computed, onBeforeUnmount, onMounted, watch } from 'vue';
import { Coin, InfoFilled, Refresh, Setting, Timer } from '@element-plus/icons-vue';
import { openHarnessWindow } from '../store.js';
import { listen } from '../shell/bridge.js';
import {
  subscription,
  loadSubscriptionSummary,
  refreshSubscription,
  refreshSubscriptionProvider,
  syncSubscriptionAfterAccountChange,
  isProviderRefreshing,
  isProviderHidden,
  hideProvider,
  unhideAllProviders,
  providerShortState,
  failurePromptPending,
  markFailurePrompted,
  planTierRows,
  balanceRow,
  unavailableText,
  queriedAtLabel,
  queriedAgeCompact,
  CODEX_USAGE_CONSENT_TIP,
  providerLogo,
} from './subscription.js';
import { openaiBuiltin, loadBuiltinStatus } from '../plugins/builtin.js';
import { confirmDialog } from '../shell/notify.js';

// 凭据未配置时只给「前往模型设置」入口。
const anyKeyConfigured = computed(() =>
  ((subscription.data && subscription.data.providers) || []).some((provider) => provider.configured)
);
// 云端余额属于哪个内核实例 / profile：同一台机器可能有多份时，不写清就会把
// 「另一个实例的余额」当成当前账号的读数（2026-10-28 自独立窗口并入本卡）。
const instanceLabel = computed(() => {
  const info = subscription.data && subscription.data.instance;
  return info ? `${info.family}/${info.id} · profile ${info.profile}` : '';
});
const cardInfoTip = computed(() => {
  const base =
    '展示已配置服务商的套餐额度与账户余额，复用工作台模型密钥并缓存 5 分钟。' +
    'OpenAI / Codex 额度需先启用 OpenAI 登录插件（内置）。';
  return instanceLabel.value ? `${base}当前查询环境：${instanceLabel.value}。` : base;
});
// Codex 额度入口（开关 + 它的整宽说明句）是 OpenAI 插件的功能面，与 Rust 侧
// 分区门禁同源：插件停用时一并收起（2026-10-10）。开关组件自己按
// openaiBuiltin 收起，这里的说明句在卡头下面另起一行，得跟着同一个判据。
const codexConsentVisible = computed(() => openaiBuiltin?.requestedEnabled === true);
let cardDisposed = false;
const switchUnlisteners = [];

function registerSwitchListener(event, handler) {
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
      if (cardDisposed) off();
      else switchUnlisteners.push(off);
    })
    .catch(() => {});
}

onMounted(() => {
  // 未配置时不发请求：Rust 侧对未配置 provider 也只做凭据解析，不产生网络调用，
  // 但首次进入总得拉一次才知道配置状态——由 loadSubscriptionSummary 自行决定。
  loadSubscriptionSummary();
  loadBuiltinStatus();
  registerSwitchListener('account-switch-changed', () => {
    syncSubscriptionAfterAccountChange();
  });
  registerSwitchListener('openai-account-changed', () => {
    syncSubscriptionAfterAccountChange();
  });
});

onBeforeUnmount(() => {
  cardDisposed = true;
  for (const off of switchUnlisteners.splice(0)) {
    try {
      Promise.resolve(off()).catch(() => {});
    } catch {
      // 监听器可能已被 WebView 提前拆掉。
    }
  }
});
// 工作台里改完凭据回到本页：数据拉取动作自带 TTL，这里不额外触发。
// planRows 额外滤掉「用户选择隐藏」的分区（key 配了但一直查不到数据）。
// 余额分区在本卡的形状：设计稿 `.usage-balance-row`（「余额」标签 + 右侧
// 14px 粗体总额）与 `.usage-balance-detail`（赠金 / 充值两枚并排小字）分两行，
// 总额是这一格的主读数。`balanceRow` 返回的是给独立窗口用的单行文本
// （`余额：¥16.62` / `赠金 ¥8.00 · 充值 ¥8.62`），这里按它自己定下的分隔符
// 拆回结构化字段——分隔符与拆分同在 subscription.js，改那边要一起改这里。
function balanceCardRow(balance) {
  const row = balanceRow(balance);
  if (!row) return null;
  const [label, ...rest] = row.main.split('：');
  return {
    tip: row.tip,
    label,
    total: rest.join('：'),
    parts: row.detail ? row.detail.split(' · ') : [],
  };
}
function mapAccountQuotaRows(provider) {
  const list = Array.isArray(provider.accounts) ? provider.accounts : [];
  if (list.length < 2) return [];
  return list.map((acct) => {
    const tiers = planTierRows({ id: provider.id, tiers: acct.tiers || [] });
    const errorText = acct.fetch_error || acct.error || null;
    const shortState = acct.fetch_error
      ? '查询失败'
      : acct.error
        ? '查询异常'
        : tiers.length === 0
          ? '暂无额度数据'
          : null;
    return {
      id: acct.id,
      label: acct.label,
      active: Boolean(acct.active),
      tiers,
      shortState,
      errorText,
    };
  });
}

const planRows = computed(() =>
  ((subscription.data && subscription.data.providers) || [])
    .filter((provider) => provider.configured && !isProviderHidden(provider.id))
    .map((provider) => ({
      provider,
      tiers: provider.kind === 'plan' ? planTierRows(provider) : [],
      accounts: provider.kind === 'plan' ? mapAccountQuotaRows(provider) : [],
      balances: (provider.balances || []).map((balance) => balanceCardRow(balance)).filter(Boolean),
      shortState: providerShortState(provider),
      queried: queriedAtLabel(provider),
      queriedCompact: queriedAgeCompact(provider),
    }))
);
const balanceRows = computed(() => planRows.value.filter((row) => row.provider.kind === 'balance'));
const quotaRows = computed(() => planRows.value.filter((row) => row.provider.kind !== 'balance'));
// 2026-10-07：原先按 kind 拆成 balanceRows（竖列）与 planBlockRows（栅格）
// 两个 computed，模板里两个循环各写一遍 provider 头。设计稿的用法是「一格一家」，
// 两个循环合成 planRows 一个即可，balanceRows / planBlockRows 随之删除。
// 所有 configured 分区都被隐藏时给出一句说明，而不是误导性的「尚未查询」。
const allHidden = computed(
  () =>
    ((subscription.data && subscription.data.providers) || []).some((p) => p.configured) &&
    planRows.value.length === 0 &&
    ((subscription.data && subscription.data.providers) || []).some((p) => isProviderHidden(p.id))
);
function onRefreshPlan() {
  refreshSubscription();
}
function onUnhideAll() {
  unhideAllProviders();
  loadSubscriptionSummary();
}
// 分区标题旁的刷新 icon：只重新查询这一个 provider（在途去重 + 旋转加载态）。
function onRefreshProvider(id) {
  refreshSubscriptionProvider(id);
}
// 年龄胶囊的悬停说明：从未查成功过时不能写「查询于 null」，那会读成一条坏数据
// （独立窗口里本来就有一句「尚未查询成功」，并卡时漏掉了）。
function agePillTitle(row) {
  if (isProviderRefreshing(row.provider.id)) return '正在查询…';
  return row.queriedCompact
    ? `上次更新：${row.queried}，点击刷新 ${row.provider.label}`
    : `尚未获取到数据，点击重试`;
}

// 右侧重置列：缺席窗口、无限额度、没有倒计时都显示「-」。
function resetText(tier) {
  if (!tier.countdown) return '-';
  if (tier.countdown === '已重置') return '即将重置';
  return `${tier.countdown} 后重置`;
}

// 「查不到数据 → 是否隐藏」提示：configured 但处于失败态的分区，本会话内
// 只问一次；确认后隐藏（localStorage 记住，查询成功自动恢复），取消则不再问。
watch(
  () => subscription.data,
  async (view) => {
    for (const provider of (view && view.providers) || []) {
      if (!failurePromptPending(provider)) continue;
      markFailurePrompted(provider.id);
      const reason = providerShortState(provider) || '查询失败';
      const hide = await confirmDialog(
        '套餐额度',
        `${provider.label} 暂无法获取套餐额度（${reason}）。是否暂时隐藏？恢复正常后会自动重新显示。`,
        '隐藏',
        '保留'
      );
      if (hide) hideProvider(provider.id);
    }
  }
);
</script>

<template>
  <div class="card usage-card">
    <div class="card-head">
      <h2>
        <span class="card-title-icon" aria-hidden="true"><el-icon><Coin /></el-icon></span>
        套餐额度
        <el-tooltip placement="bottom-start" :show-after="80" :content="cardInfoTip">
          <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="cardInfoTip"><InfoFilled /></el-icon>
        </el-tooltip>
      </h2>
      <!-- Codex 额度开关进卡头：说明收进开关旁的 ⓘ tooltip，开关本体与许可文案共享同一常量。 -->
      <span v-if="codexConsentVisible" class="plan-consent">
        <CodexUsageConsent inline />
        <el-tooltip placement="bottom-start" :show-after="80" :content="CODEX_USAGE_CONSENT_TIP">
          <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="CODEX_USAGE_CONSENT_TIP"><InfoFilled /></el-icon>
        </el-tooltip>
      </span>
      <span v-if="anyKeyConfigured || subscription.initialLoading || subscription.errors.length" class="plan-head-actions">
        <el-button
          class="btn-action"
          round
          size="small"
          :icon="Refresh"
          :loading="subscription.loading || subscription.initialLoading"
          title="立即重新查询最新套餐额度"
          @click="onRefreshPlan"
        >
          刷新
        </el-button>
      </span>
      <el-button
        v-else
        text
        size="small"
        type="primary"
        :icon="Setting"
        title="前往工作台「模型设置」配置 API Key"
        @click="openHarnessWindow"
      >
        前往模型设置
      </el-button>
    </div>
    <el-alert
      v-for="(error, index) in subscription.errors"
      :key="index"
      :title="error"
      type="warning"
      :closable="false"
      show-icon
      class="plan-error"
    />
    <!-- 首次加载可能连着打几个云端接口：先摆骨架，等数据回来再淡入内容。
         没有这条时卡片会把「还没回答」画成「未配置凭据」，看起来像卡住了。 -->
    <Transition name="plan-swap" mode="out-in">
      <div
        v-if="subscription.initialLoading && !subscription.data"
        key="skeleton"
        class="plan-table plan-skeleton"
        aria-busy="true"
        aria-label="正在加载套餐额度"
      >
        <div v-for="i in 4" :key="i" class="plan-provider plan-skeleton-cell">
          <span class="plan-skel-line plan-skel-title"></span>
          <span class="plan-skel-line"></span>
          <span class="plan-skel-line plan-skel-short"></span>
        </div>
      </div>
      <div v-else-if="!anyKeyConfigured" key="empty" class="plan-empty">
        <p v-if="!subscription.errors.length" class="muted" style="margin: 0">
          尚未配置模型 API Key，请前往工作台「模型设置」添加后查看套餐额度与余额。
        </p>
        <el-button
          v-if="!subscription.errors.length"
          size="small"
          type="primary"
          @click="openHarnessWindow"
        >
          前往模型设置
        </el-button>
      </div>
      <div v-else key="body" class="plan-body">
      <div class="plan-table">
        <div v-if="balanceRows.length" class="plan-balance-grid">
          <div v-for="row in balanceRows" :key="row.provider.id" class="plan-provider plan-provider--balance">
            <div class="plan-provider-head">
              <!-- 厂商标志是纯装饰，标题本身已经写明是谁，所以 alt 给空。 -->
              <span class="plan-provider-id">
                <span
                  v-if="providerLogo(row.provider.id)"
                  class="plan-provider-logo"
                  :class="'plan-provider-logo--' + row.provider.id"
                  aria-hidden="true"
                >
                  <img class="plan-provider-mark" :src="providerLogo(row.provider.id)" alt="" />
                </span>
                <span class="plan-provider-name">{{ row.provider.label }}</span>
              </span>
              <button
                type="button"
                class="age-pill age-pill-btn plan-provider-refresh"
                :title="agePillTitle(row)"
                :disabled="isProviderRefreshing(row.provider.id)"
                @click="onRefreshProvider(row.provider.id)"
              >
                <el-icon :class="{ 'is-loading': isProviderRefreshing(row.provider.id) }"><Refresh /></el-icon>{{ row.queriedCompact || '尚未查询' }}
              </button>
            </div>
            <div class="plan-provider-content">
              <div v-for="(item, index) in row.balances" :key="index" :title="item.tip" class="plan-balance-block">
                <div class="plan-balance">
                  <div class="plan-balance-left">
                    <span class="plan-balance-label">{{ item.label }}</span>
                    <span v-if="item.parts.length" class="plan-balance-detail">
                      <span v-for="part in item.parts" :key="part">{{ part }}</span>
                    </span>
                  </div>
                  <span v-if="row.provider.is_available === false" class="plan-balance-unavailable">
                    {{ unavailableText(row.provider) }}
                  </span>
                  <strong class="plan-balance-total">{{ item.total }}</strong>
                </div>
              </div>
              <PartitionErrorTip :provider="row.provider" />
            </div>
          </div>
        </div>
        <div v-if="quotaRows.length" class="plan-quota-grid">
          <div v-for="row in quotaRows" :key="row.provider.id" class="plan-provider plan-provider--plan">
            <div class="plan-provider-head plan-provider-head--divided">
              <!-- 厂商标志是纯装饰，标题本身已经写明是谁，所以 alt 给空。 -->
              <span class="plan-provider-id">
                <span
                  v-if="providerLogo(row.provider.id)"
                  class="plan-provider-logo"
                  :class="'plan-provider-logo--' + row.provider.id"
                  aria-hidden="true"
                >
                  <img class="plan-provider-mark" :src="providerLogo(row.provider.id)" alt="" />
                </span>
                <span class="plan-provider-name">{{ row.provider.label }}</span>
                <span v-if="row.provider.plan_name" class="plan-provider-sub">{{ row.provider.plan_name }}</span>
                <span v-if="row.accounts.length >= 2" class="plan-provider-sub">{{ row.accounts.length }} 个账号</span>
              </span>
              <button
                type="button"
                class="age-pill age-pill-btn plan-provider-refresh"
                :title="agePillTitle(row)"
                :disabled="isProviderRefreshing(row.provider.id)"
                @click="onRefreshProvider(row.provider.id)"
              >
                <el-icon :class="{ 'is-loading': isProviderRefreshing(row.provider.id) }"><Refresh /></el-icon>{{ row.queriedCompact || '尚未查询' }}
              </button>
            </div>
            <div v-if="row.accounts.length >= 2" class="plan-accounts-list">
              <div
                v-for="(acct, acctIndex) in row.accounts"
                :key="acct.id"
                class="plan-account-group"
                :class="{ 'is-active': acct.active }"
              >
                <div class="plan-account-meta">
                  <div class="plan-account-head">
                    <span class="plan-account-index">#{{ acctIndex + 1 }}</span>
                    <span class="plan-account-label" :title="acct.label">{{ acct.label }}</span>
                  </div>
                  <div class="plan-account-badges">
                    <span v-if="acct.active" class="plan-account-active"><span class="plan-account-dot" aria-hidden="true"></span>当前生效</span>
                    <span v-else class="plan-account-standby">备用</span>
                    <span v-if="acct.shortState" class="plan-account-state" :title="acct.errorText || ''">{{ acct.shortState }}</span>
                  </div>
                </div>
                <div class="plan-account-tiers">
                  <div v-for="tier in acct.tiers" :key="tier.name" class="plan-account-tier-line">
                    <div class="plan-tier-row">
                      <span class="plan-tier-name">{{ tier.name }}</span>
                      <div v-if="!tier.unlimited && !tier.missing" class="plan-bar" role="img" :aria-label="tier.tip" :title="tier.tip">
                        <i :class="'plan-bar-fill level-' + tier.level" :style="{ width: tier.percent + '%' }"></i>
                      </div>
                      <span v-else-if="tier.unlimited" class="plan-tier-unlimited">无限周额度</span>
                      <span v-else class="plan-tier-gap" aria-hidden="true"></span>
                      <span v-if="tier.missing" class="muted plan-tier-value" :title="tier.tip">-</span>
                      <span v-else-if="!tier.unlimited" class="plan-tier-value" :title="tier.tip">剩余 {{ tier.percent }}%</span>
                    </div>
                    <span class="plan-provider-time plan-provider-reset" :title="tier.countdownTitle">{{ resetText(tier) }}</span>
                  </div>
                </div>
              </div>
            </div>
            <div v-else class="plan-provider-content">
              <div v-if="row.tiers.length" class="plan-tiers-body">
                <div class="plan-tiers-bars">
                  <!-- 每个时间窗口独立一行：名称 / 进度条 / 剩余百分比。条高 6px，
                       百分比在条外；「已用」收进 title / aria-label，不再占第二行。 -->
                  <div v-for="tier in row.tiers" :key="tier.name" class="plan-tier-col">
                    <div
                      class="plan-tier-row"
                      :class="{ 'plan-tier-row--grouped': row.provider.id === 'antigravity' }"
                    >
                      <span class="plan-tier-name">{{ tier.name }}</span>
                      <div
                        v-if="!tier.unlimited && !tier.missing"
                        class="plan-bar"
                        role="img"
                        :aria-label="tier.tip"
                        :title="tier.tip"
                      >
                        <i :class="'plan-bar-fill level-' + tier.level" :style="{ width: tier.percent + '%' }"></i>
                      </div>
                      <span v-else-if="tier.unlimited" class="plan-tier-unlimited">无限周额度</span>
                      <span v-else class="plan-tier-gap" aria-hidden="true"></span>
                      <span v-if="tier.missing" class="muted plan-tier-value" :title="tier.tip">-</span>
                      <span v-else-if="!tier.unlimited" class="plan-tier-value" :title="tier.tip">剩余 {{ tier.percent }}%</span>
                    </div>
                  </div>
                </div>
                <div class="plan-provider-time">
                  <span
                    v-for="tier in row.tiers"
                    :key="'reset-' + tier.name"
                    class="plan-provider-reset"
                    :title="tier.countdownTitle"
                  >
                    {{ resetText(tier) }}
                  </span>
                </div>
              </div>
            </div>
            <div class="plan-provider-content">
              <div v-if="row.balances.length" class="plan-balance-block">
                <div
                  v-for="(item, index) in row.balances"
                  :key="'plan-balance-' + index"
                  :title="item.tip"
                  class="plan-balance"
                >
                  <div class="plan-balance-left">
                    <span class="plan-balance-label">{{ item.label }}</span>
                    <span v-if="item.parts.length" class="plan-balance-detail">
                      <span v-for="part in item.parts" :key="part">{{ part }}</span>
                    </span>
                  </div>
                  <strong class="plan-balance-total">{{ item.total }}</strong>
                </div>
              </div>
              <!-- 错误归属分区的 provider（OpenAI）的短状态 + ⓘ 点击 tooltip；
                   其余 provider 的完整文案仍走顶部横幅。 -->
              <PartitionErrorTip :provider="row.provider" />
            </div>
          </div>
        </div>
      </div>
      <p v-if="allHidden" class="muted" style="margin: 0">
        异常项已隐藏；密钥恢复有效并重新查询后会自动显示。
        <el-button text size="small" type="primary" @click="onUnhideAll">恢复显示全部</el-button>
      </p>
      <p v-else-if="!planRows.length" class="muted" style="margin: 0">尚未查询，点击「刷新」获取。</p>
    </div>
    </Transition>
  </div>
</template>

<style scoped>
/* 本卡沿用概览页的紧凑内边距：整页只有这一张卡，默认 16px 会把它撑得比
   原概览里松一档，读数与进度条的密度会变。 */
.card {
  padding: 2px 0;
  gap: 4px;
}
/* 分区刷新按钮：复用年龄胶囊外观，但可点击；禁用（查询中）降透明度。 */
.age-pill-btn {
  border: none;
  background: none;
  padding: 0;
  font: inherit;
  color: inherit;
  cursor: pointer;
}
.age-pill-btn:disabled {
  cursor: default;
  opacity: 0.6;
}
/* 套餐用量卡头右侧的按钮组（只剩刷新；「查看详情」已随入口移除删除）。 */
.plan-head-actions {
  margin-left: auto;
  display: inline-flex;
  align-items: center;
  gap: 4px;
}
.plan-consent {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}
/* 套餐用量卡内容：横幅 + provider 分区的纵向间距。8 → 6（2026-10-10 收间距）。 */
.plan-body {
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.plan-error {
  --el-alert-padding: 6px 10px;
}
/* 套餐额度：Kami 纸墨 Bento 卡片布局。 */
.plan-table {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding-top: 4px;
}
.plan-skeleton {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px;
}
.plan-balance-grid,
.plan-quota-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px;
  align-items: stretch;
}
.plan-provider {
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-width: 0;
  padding: 11px 14px;
  border: 1px solid var(--border-soft);
  border-radius: var(--radius-card);
  background: var(--surface-raised);
  transition: border-color 0.16s ease, box-shadow 0.16s ease;
}
.plan-provider:hover {
  border-color: var(--border);
  box-shadow: 0 2px 8px var(--overlay-faint);
}
.plan-provider--balance {
  gap: 6px;
  padding: 10px 14px;
}
.plan-provider-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  min-width: 0;
}
.plan-provider-head--divided {
  padding-bottom: 7px;
  border-bottom: 1px solid var(--border-soft);
}
.plan-provider-sub {
  display: inline-flex;
  align-items: center;
  flex: none;
  padding: 1px 7px;
  border-radius: 999px;
  background: var(--overlay-faint);
  border: 1px solid var(--border-soft);
  color: var(--text-secondary);
  font-size: var(--fs-2);
  font-weight: 400;
  white-space: nowrap;
}
.plan-accounts-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
  min-width: 0;
}
.plan-account-group {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
  padding: 7px 10px;
  border: 1px solid var(--border-soft);
  border-radius: var(--radius-control);
  background: var(--surface);
  transition: background-color 0.14s ease, border-color 0.14s ease;
}
.plan-account-group.is-active {
  background: var(--accent-soft);
  border-color: var(--accent-line);
  box-shadow: inset 3px 0 0 var(--accent);
}
.plan-account-meta {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  min-width: 0;
}
.plan-account-head {
  display: flex;
  align-items: baseline;
  gap: 5px;
  min-width: 0;
}
.plan-account-index {
  flex: none;
  font-family: var(--font-mono);
  font-size: var(--fs-2);
  color: var(--text-muted);
  font-variant-numeric: tabular-nums;
}
.plan-account-label {
  font-size: var(--fs-4);
  font-weight: 600;
  color: var(--text);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.plan-account-badges {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 4px;
  min-width: 0;
}
.plan-account-active {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex: none;
  padding: 1px 6px;
  border-radius: 999px;
  background: var(--success-fill);
  color: var(--success);
  font-size: var(--fs-1);
  font-weight: 500;
}
.plan-account-dot {
  width: 5px;
  height: 5px;
  border-radius: 50%;
  background: var(--success);
  flex: none;
}
.plan-account-standby {
  display: inline-flex;
  align-items: center;
  flex: none;
  padding: 1px 6px;
  border-radius: 999px;
  background: var(--overlay-soft);
  color: var(--text-muted);
  font-size: var(--fs-1);
}
.plan-account-state {
  flex: none;
  color: var(--warning);
  font-size: var(--fs-2);
}
.plan-account-tiers {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}
.plan-account-tier-line {
  display: grid;
  grid-template-columns: minmax(0, 1fr) 78px;
  align-items: center;
  gap: 10px;
  min-width: 0;
}
/* 刷新按钮轻量化贴卡头右侧；名称与按钮均不换行。 */
.plan-provider-refresh { flex: none; white-space: nowrap; }
.plan-provider-name { white-space: nowrap; }
.plan-provider-content { display: flex; flex-direction: column; gap: 6px; min-width: 0; }
.plan-tiers-body {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: start;
  gap: 12px;
  min-width: 0;
}
.plan-tiers-bars {
  display: flex;
  flex-direction: column;
  gap: 6px;
  min-width: 0;
}
.plan-provider-time {
  display: flex;
  flex-direction: column;
  align-items: flex-end;
  gap: 6px;
  min-width: 78px;
  color: var(--text-muted);
  font-size: var(--fs-2);
  font-variant-numeric: tabular-nums;
  text-align: right;
}
.plan-provider-reset {
  min-height: 18px;
  display: inline-flex;
  align-items: center;
  white-space: nowrap;
}

@container (max-width: 799px) {
  .plan-quota-grid,
  .plan-skeleton {
    grid-template-columns: minmax(0, 1fr);
  }
}
@container (max-width: 639px) {
  .plan-balance-grid {
    grid-template-columns: minmax(0, 1fr);
  }
  .plan-tiers-body,
  .plan-account-tier-line {
    grid-template-columns: minmax(0, 1fr);
    gap: 4px;
  }
  .plan-provider-time {
    align-items: flex-start;
    text-align: left;
    min-width: 0;
  }
}
.usage-card { container-type: inline-size; }
/* 首次加载骨架：与三列 plan-grid 同构，数据回来时整块淡出、内容淡入。 */
.plan-skeleton-cell {
  gap: 8px;
}
.plan-skel-line {
  display: block;
  height: 10px;
  border-radius: 4px;
  background: var(--border-soft);
  animation: plan-skel-pulse 1.1s ease-in-out infinite;
}
.plan-skel-title {
  width: 46%;
  height: 12px;
}
.plan-skel-short {
  width: 64%;
}
.plan-swap-enter-active,
.plan-swap-leave-active {
  transition: opacity 0.18s ease, transform 0.18s ease;
}
.plan-swap-enter-from,
.plan-swap-leave-to {
  opacity: 0;
  transform: translateY(2px);
}
@keyframes plan-skel-pulse {
  0%,
  100% {
    opacity: 0.45;
  }
  50% {
    opacity: 0.9;
  }
}
@media (prefers-reduced-motion: reduce) {
  .plan-skel-line {
    animation: none;
    opacity: 0.7;
  }
  .plan-swap-enter-active,
  .plan-swap-leave-active,
  .plan-bar-fill,
  .plan-account-group,
  .plan-provider,
  .age-pill {
    transition: none;
  }
}
/* 卡片内的 tier 行栅格：窗口名 / 进度条 / 剩余百分比。 */
.plan-tier-col {
  display: flex;
  flex-direction: column;
  gap: 1px;
}
.plan-tier-row {
  display: grid;
  grid-template-columns: 32px minmax(0, 1fr) 64px;
  align-items: center;
  gap: 10px;
  min-height: 18px;
}
.plan-tier-row .plan-bar {
  margin-top: 0;
}
.plan-tier-name {
  color: var(--text-secondary);
  font-size: var(--fs-3);
  font-weight: 600;
  white-space: nowrap;
}
/* Antigravity 一张卡里有两组额度（Gemini / Claude/GPT），行名带分组前缀；
   四行共用固定宽度，进度条起点仍对齐。 */
.plan-tier-row--grouped {
  grid-template-columns: 92px minmax(0, 1fr) 64px;
}
.plan-tier-unlimited {
  grid-column: 2 / -1;
  font-size: var(--fs-5);
  font-weight: 600;
}
.plan-tier-gap {
  min-height: 1px;
}
.plan-tier-value {
  min-width: 34px;
  color: var(--text);
  font-size: var(--fs-3);
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  text-align: right;
  white-space: nowrap;
}
/* 标题与 logo 要占住卡头的左半格，所以外面套一层：没有 logo 的 provider（新增的
   厂商还没登记标志）也得让刷新药丸继续贴右边缘。 */
.plan-provider-id {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
/* 设计稿每格标题前是一个品牌色圆形底：底色取各厂商自己的品牌色相，浅色下压到
   12% 混进卡片底、暗色下提到 22% 混进深色卡片底（暗色主题要更实一点才看得出
   「有一块底」）。色值以 `R, G, B` 三元组写在各家的修饰类里，是为了让同一套
   alpha 能被明暗两条规则共用——直接写 rgba 就得整份复制一遍。 */
.plan-provider-logo {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex: none;
  width: 24px;
  height: 24px;
  border-radius: 50%;
  background: rgba(var(--logo-rgb, 46, 118, 246), 0.12);
}
html.dark .plan-provider-logo {
  background: rgba(var(--logo-rgb, 74, 145, 255), 0.22);
}
/* 图形自己带类名、不写成 `.plan-provider-logo img`：主语只有 `img` 的规则会被
   「主体 token 全在元素身上就算命中」那条判据算到任何一个 <img> 头上，2026-10-10
   就因此把侧栏鲸鱼的 `.brand img { width: 42px }` 顶成了 16px。 */
.plan-provider-mark {
  display: block;
  width: 16px;
  height: 16px;
}
/* OpenAI 的原文件是 currentColor，经 <img> 引用时解析成黑色，暗色主题的深色
   chip 底上直接看不见；换成同路径的纯白版本。换图放在这里而不是模板的
   `:src` 上，是因为 src 换图要让整棵组件树跟着主题重渲染，而 content 只是
   改一条 CSS 声明——侧栏鲸鱼标（theme.css 的 .brand img）也是这么做的。 */
html.dark .plan-provider-logo--openai_codex .plan-provider-mark {
  content: url("/openai-logo-dark.svg");
}
/* opencode 的原文件同样是 currentColor（品牌本身也是黑白），暗色下换纯白那份。 */
html.dark .plan-provider-logo--opencode_go .plan-provider-mark {
  content: url("/opencode-logo-dark.svg");
}
/* 2api.store（TokenShop）的标志自带青色渐变方底（官网原图即完整 app 图标），
   圆底取同一档品牌青让它与图形边缘接得上；图形本体在明暗两套主题下都清晰。 */
.plan-provider-logo--api2store {
  --logo-rgb: 6, 182, 212;
}
/* Antigravity 的标志是多色渐变，圆底取标志主蓝 #3186FF；图形在明暗两套
   主题下都清晰，不另做暗色变体。 */
.plan-provider-logo--antigravity {
  --logo-rgb: 49, 134, 255;
}
.plan-provider-logo--deepseek {
  --logo-rgb: 77, 107, 254;
}
.plan-provider-logo--minimax_cn,
.plan-provider-logo--minimax_en {
  --logo-rgb: 226, 22, 126;
}
.plan-provider-logo--openai_codex {
  --logo-rgb: 109, 92, 255;
}
/* opencode 没有第二套品牌色（标志本身是黑白），圆底取中性石板灰：明暗两套
   都是「一层看不出色相的底」，让白色 / 近黑的图形自己立住。 */
.plan-provider-logo--opencode_go {
  --logo-rgb: 94, 100, 118;
}
.plan-provider-logo--opendesign {
  --logo-rgb: 79, 125, 255;
}
.plan-provider-logo--zai_coding_cn {
  --logo-rgb: 56, 89, 255;
}
.plan-provider-name {
  font-weight: 600;
  font-size: var(--fs-5);
}
.age-pill {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 2px 7px;
  border: 1px solid transparent;
  border-radius: 999px;
  font-size: var(--fs-2);
  color: var(--text-muted);
  font-variant-numeric: tabular-nums;
  transition: background-color 0.14s ease, color 0.14s ease, border-color 0.14s ease;
}
.age-pill-btn:hover:not(:disabled) {
  background: var(--overlay-faint);
  border-color: var(--border-soft);
  color: var(--text);
}
.age-pill .el-icon {
  font-size: var(--fs-3);
}
.plan-tier-unlimited {
  font-weight: 600;
}
.plan-bar {
  position: relative;
  width: 100%;
  height: 6px;
  border-radius: 999px;
  background: var(--overlay-soft);
  overflow: hidden;
}
.plan-bar-fill {
  display: block;
  height: 100%;
  border-radius: 4px;
  transition: width 0.34s cubic-bezier(0.22, 1, 0.36, 1), background-color 0.24s ease;
}
/* 进度条三档配色（剩余口径）：≥70 绿 / 40–69.99 橙 / <39.99 红。
   三档同一来源：写死的 #15803d 只在浅色下对，暗色主题下换成
   `--el-color-success`（与另两档的 --el-color-* 同一模式）。 */
.plan-bar-fill.level-ok {
  background: var(--el-color-success);
}
.plan-bar-fill.level-warning {
  background: var(--el-color-warning);
}
.plan-bar-fill.level-danger {
  background: var(--el-color-danger);
}
.plan-balance {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 10px;
  margin-top: 0;
}
.plan-balance-left {
  display: flex;
  align-items: baseline;
  flex-wrap: wrap;
  gap: 2px 10px;
  min-width: 0;
}
.plan-balance-label {
  color: var(--text-muted);
  font-size: var(--fs-4);
}
.plan-balance-total {
  color: var(--text);
  font-size: var(--fs-9);
  font-weight: 700;
  font-variant-numeric: tabular-nums;
  letter-spacing: -0.01em;
}
.plan-balance-unavailable {
  margin-left: auto;
  color: var(--el-color-danger);
  font-weight: 600;
  font-size: var(--fs-4);
}
.plan-balance-detail {
  display: inline-flex;
  align-items: baseline;
  flex-wrap: wrap;
  gap: 2px 10px;
  margin-top: 0;
  padding-top: 0;
  border-top: none;
  color: var(--text-secondary);
  font-size: var(--fs-4);
  font-variant-numeric: tabular-nums;
}
/* 分区短状态样式随「查询异常 ⓘ」收进 PartitionErrorTip.vue（2026-10-10），
   这里不再保留 .plan-state 一族，避免两份漂移。 */
</style>
