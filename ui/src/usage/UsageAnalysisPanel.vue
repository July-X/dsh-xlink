<script setup>
// 用量分析（2026-10-28 用户要求，2026-12-06 拆页签，2026-12-26 套餐与工作台再拆分）：侧栏「工作台」组的入口。
//
// 页面分四个**页面级**页签（不是卡片里的子页签）：
//   · 套餐额度：云端套餐额度卡；
//   · 工作台用量：本机工作台的模型用量；
//   · 三方工具：只有外部工具（ChatGPT / MiniMax / Orca 子页签、覆盖条与统计），
//     不含套餐卡，也不含工作台那一份账；
//   · AI 账号：多账号管理与切换。
// 工作台用量与三方工具各自保留时间范围选择器与刷新按钮（状态在两个 UsageWindow 实例里），
// 四个页签都用 `v-show` 保持挂载：来回切页签时已加载的数据、范围与外部来源选择都不重置。
// 两套账口径不变、互不相加；数据来源、归因与 Rust 命令一个都没动。
//
// 多内核（2026-11-07 用户要求）：这一页是**两个内核共用**的。套餐卡是壳自己的
// 云端额度（凭据由壳维护），模型用量读的是壳记的账，都与内核无关；外部工具按
// 启动入口归因，统计也在壳侧完成。内核维度已从页面级降到控件级，这一页不读
// 内核状态。
import PageHeadIcon from '../shell/PageHeadIcon.vue';
import { InfoFilled } from '@element-plus/icons-vue';
import { computed, onMounted, ref, watch } from 'vue';
import AccountsPanel from '../accounts/AccountsPanel.vue';
import { pendingUsageTab } from '../accounts/accounts.js';
import SubscriptionUsageCard from '../subscription/SubscriptionUsageCard.vue';
import ExternalCoverage from './ExternalCoverage.vue';
import UsageWindow from './UsageWindow.vue';
import { refreshUsage, tabKeyTarget, usage, usageCoverageItems } from './usage.js';

// 这一页的数据与内核无关，也不读内核选择。页头说明收进标题旁的 ⓘ（Kami §3.1）。
const PAGE_DESC =
  '查看云端套餐额度、工作台用量与三方工具（ChatGPT / MiniMax / Orca）用量。各来源独立统计，互不相加。';

// 顺序即页签顺序；默认第一个「套餐额度」。
const PAGE_TABS = [
  { id: 'subscription', label: '套餐额度' },
  { id: 'workbench', label: '工作台用量' },
  { id: 'external', label: '三方工具' },
  { id: 'accounts', label: 'AI 账号' },
];

const activeTab = ref(PAGE_TABS[0].id);
const tablist = ref(null);
// 来源覆盖挂在页面公共区（页头右侧），两个页签共享同一份本机覆盖摘要。
const coverageItems = computed(() => usageCoverageItems(usage.data));

function selectTab(id) {
  if (!PAGE_TABS.some((tab) => tab.id === id)) return;
  activeTab.value = id;
}

watch(
  pendingUsageTab,
  (target) => {
    if (!target) return;
    selectTab(target);
    pendingUsageTab.value = null;
  },
  { immediate: true }
);

// WAI-ARIA tabs 的 roving tabindex：左右循环，Home / End 到首尾。焦点先移过去，
// 再按自动激活语义切页签；与外部来源子页签共用 `usage.js` 的键位表。
function onTabKeydown(event, index) {
  const target = tabKeyTarget(event.key, index, PAGE_TABS.length);
  if (target === null) return;
  event.preventDefault();
  const buttons = tablist.value ? tablist.value.querySelectorAll('[role="tab"]') : [];
  buttons[target]?.focus();
  selectTab(PAGE_TABS[target].id);
}

// 两个页签同时挂载，重扫由页面发起一次（两个 UsageWindow 都传 autoRefresh=false），
// 不因页签数量把同一次扫描打两遍。刷新按钮仍留在各自页签里，各自 force 重扫。
onMounted(() => {
  refreshUsage();
});
</script>

<template>
  <section class="panel usage-analysis-panel">
    <div class="page-head">
      <div class="page-head__text"><PageHeadIcon :page="'usage'" />
        <h1 class="page-title">用量分析</h1>
        <el-tooltip placement="bottom-start" :show-after="80" :content="PAGE_DESC">
          <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="PAGE_DESC"><InfoFilled /></el-icon>
        </el-tooltip>
      </div>
      <ExternalCoverage v-if="coverageItems.length" :items="coverageItems" />
    </div>

    <!-- 页面级页签：两块正文各自是一个 tabpanel，`v-show` 保证两个实例始终挂载。 -->
    <div
      ref="tablist"
      class="page-tabs"
      role="tablist"
      aria-label="用量分析页签"
      aria-orientation="horizontal"
    >
      <button
        v-for="(tab, index) in PAGE_TABS"
        :id="`usage-page-tab-${tab.id}`"
        :key="tab.id"
        type="button"
        role="tab"
        class="plugin-tab"
        :class="{ 'is-active': activeTab === tab.id }"
        :aria-selected="activeTab === tab.id ? 'true' : 'false'"
        :aria-controls="`usage-page-panel-${tab.id}`"
        :tabindex="activeTab === tab.id ? 0 : -1"
        @click="selectTab(tab.id)"
        @keydown="onTabKeydown($event, index)"
      >
        {{ tab.label }}
      </button>
    </div>

    <!-- 套餐额度：云端套餐额度与余额卡片。 -->
    <div
      id="usage-page-panel-subscription"
      class="usage-page-panel"
      role="tabpanel"
      aria-labelledby="usage-page-tab-subscription"
      v-show="activeTab === 'subscription'"
    >
      <SubscriptionUsageCard />
    </div>

    <!-- 工作台用量：本机工作台的模型用量。 -->
    <div
      id="usage-page-panel-workbench"
      class="usage-page-panel"
      role="tabpanel"
      aria-labelledby="usage-page-tab-workbench"
      v-show="activeTab === 'workbench'"
    >
      <div class="card usage-model-card">
        <UsageWindow inline part="workbench" :auto-refresh="false" />
      </div>
    </div>

    <!-- 三方工具：只有外部工具那一块，没有套餐卡与工作台用量。 -->
    <div
      id="usage-page-panel-external"
      class="usage-page-panel"
      role="tabpanel"
      aria-labelledby="usage-page-tab-external"
      v-show="activeTab === 'external'"
    >
      <div class="card usage-model-card">
        <UsageWindow inline part="external" :auto-refresh="false" />
      </div>
    </div>

    <!-- AI 账号：多账号管理与切换。 -->
    <div
      id="usage-page-panel-accounts"
      class="usage-page-panel"
      role="tabpanel"
      aria-labelledby="usage-page-tab-accounts"
      v-show="activeTab === 'accounts'"
    >
      <AccountsPanel />
    </div>
  </section>
</template>

<style scoped>
/* 页签正文：两个页签各自排成纵向账页段，段间距与 `.panel` 的 16px 一致。 */
.usage-page-panel {
  display: flex;
  flex-direction: column;
  gap: 16px;
  min-width: 0;
}
/* 卡只负责表面与描边：内嵌内容自带 head 的内边距与分隔线，这里再给 16px
   会得到「卡里再套一层卡头」的双层内边距。`overflow: hidden` 让圆角裁切
   内嵌内容自己的头部底边。 */
.usage-model-card {
  padding: 0;
  gap: 0;
  overflow: hidden;
  min-width: 0;
}
</style>
