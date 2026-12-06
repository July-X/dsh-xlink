<script setup>
// 独立模型用量窗口：概览卡「模型用量」按钮经 open_usage_window 弹出
// （URL ?usage=1 挂载本组件，capability `usage-viewer.json` 只授予
// `get_model_usage`）。内容分两块：本应用工作台的内核账，以及按页签单选
// 的外部工具账（ChatGPT / MiniMax / Orca）。两块共用 UsageSourceStats 的
// 指标卡、活跃热力图、按天趋势与模型用量，口径各自独立、绝不相加。
//
// 窗口打开即强制重扫（usage.js 的 refreshUsage）；ℹ️ tooltip 是 90 天保留
// 策略的告知位。
import ViewerShell from '../shell/ViewerShell.vue';
import { computed, onMounted, ref, watch, watchEffect } from 'vue';
import { Refresh, InfoFilled, Histogram } from '@element-plus/icons-vue';
import { ioActive, isLoading, withLoading } from '../shell/loading.js';
import { toastActionError } from '../shell/notify.js';
import UsageSourceStats from './UsageSourceStats.vue';
import ExternalCoverage from './ExternalCoverage.vue';
import {
  usage,
  refreshUsage,
  todayUsage,
  normalizeCoverage,
  EXTERNAL_SOURCE_TABS,
  externalSourceKeyTarget,
  useExternalSourceTabs,
  RANGE_OPTIONS,
  RETENTION_DAYS,
} from './usage.js';

// 2026-10-28：「用量分析」面板把这扇窗的内容内嵌进页面（概览页不再有入口）。
// 此时窗口 chrome 与「鲸眼脉冲」都归主壳，本组件只当内容容器用；独立窗口
// （`?usage=1`）的行为一个字节都不变。窗口组件与 Rust 命令/capability 都
// 保留——移除的是界面入口，不是能力。
const props = defineProps({
  inline: { type: Boolean, default: false },
  // 页面级「套餐与工作台 / 三方工具」两个页签共用这份正文：`part` 只决定渲染
  // 哪一块（all 供独立窗口，workbench / external 供用量分析页），数据源与归因
  // 完全不变。两块始终由同一个组件渲染，不另抄一套模板。
  part: { type: String, default: 'all' },
  // 用量分析页由页面统一发起一次重扫（两页签同时挂载，各自 onMounted 会扫两遍）；
  // 独立窗口保持默认真：打开即全量重扫。
  autoRefresh: { type: Boolean, default: true },
});

const RETENTION_TIP =
  `仅保留最近 ${RETENTION_DAYS} 天的用量记录，更早的数据会自动清理。` +
  `本地只保存每日各模型的汇总数据，不存储对话内容。`;

// 外部来源的说明（挂在「外部工具」标题旁）。页签是单选：选中的那个来源
// 才会被读取，其余来源的完整账不碰；ChatGPT 页签例外，只读 Orca Codex 账
// 的会话索引用于排除 Orca 启动的会话。壳**只读**它们，不写、不改、不刷新凭据。
const EXTERNAL_TIP =
  '按启动入口统计，每条会话只计一次。ChatGPT 读本机 Codex 会话，并排除 Orca 启动的会话；' +
  'Orca 读它自己的 OpenCode 账与 Orca 启动的 Codex 账；' +
  'MiniMax 读本机运行时库，含 Orca 启动的 mcode（桌面端与 mcode CLI 共用）。' +
  '各来源统计方式不同，单独展示，不与工作台或其他来源相加。' +
  '本壳单独启动的 MiniMax 工作台实例使用自己的数据目录，不在这份库里。';

// MiniMax 页签的产品口径：整张本机运行时库（含 Orca 启动的 mcode）。
// 唯一未覆盖的是本壳另外启动的 MiniMax 工作台实例，它使用独立数据目录。
const MINIMAX_SCOPE_NOTE =
  'MiniMax 页签统计桌面端与 mcode CLI 共用的本机运行时，含 Orca 启动的 mcode；本壳单独启动的 MiniMax 工作台实例使用自己的数据目录，不在这份库里。';

// 与管理壳一致：本窗口内 IO 进行中点亮标题栏鲸眼脉冲。内嵌在「用量分析」
// 面板里时脉冲由主壳的 App.vue 统一接线，这里不再重复 toggle body 类——
// 两个订阅方各自 toggle 同一个类，谁先卸载就会把对方的可见状态留成脏值。
if (!props.inline) {
  watchEffect(() => {
    document.body.classList.toggle('pulse-active', ioActive.value);
  });
}

onMounted(() => {
  if (props.autoRefresh) refreshUsage();
});

const data = computed(() => usage.data);

// 两块正文的显示闸门。页面级页签用 v-show 保持两个实例都挂载（切页签不重置
// 已加载的数据、时间范围与外部来源选择），这里只按 part 隐藏不属于本页签的块。
const showWorkbench = computed(() => props.part !== 'external');
const showExternal = computed(() => props.part !== 'workbench');
const headTitle = computed(() => {
  if (props.part === 'workbench') return '工作台用量';
  if (props.part === 'external') return '三方工具';
  return '模型用量';
});

// --- 外部工具页签（ChatGPT / MiniMax / Orca）--------------------------------
//
// 页签映射：ChatGPT→codex、MiniMax→minimax、Orca→orca。默认选第一个页签。
// 旧版三个复选框的设置由 helper 迁移成「第一个为 true 的来源」，全 false 也
// 回落到 ChatGPT；后端的 `saved_sources` 还会把迁移结果落盘，用户选择不丢。
const externalTabs = useExternalSourceTabs();
const { activeSource } = externalTabs;
const tablist = ref(null);

watch(
  () => usage.data && usage.data.external_sources,
  (saved) => {
    if (!saved) return;
    externalTabs.sync(saved);
  },
  { immediate: true, deep: true }
);

const activeTab = computed(
  () => EXTERNAL_SOURCE_TABS.find((tab) => tab.source === activeSource.value) || EXTERNAL_SOURCE_TABS[0]
);

// 本次扫到的外部来源。页签单选 ⇒ 正常情况下最多只有一项；只渲染当前页签，
// 其余来源即使出现在旧响应里也不叠加。
const externalList = computed(() => (usage.data && usage.data.external) || []);
const activeExternal = computed(
  () => externalList.value.find((src) => src.source === activeSource.value) || null
);
// 覆盖条挂在每个页签底部：同一份本机来源覆盖，当前页签只负责展示。
// 后端缺这个字段时归一化成空数组，不渲染假条目。
const coverageItems = computed(() =>
  normalizeCoverage(activeExternal.value && activeExternal.value.coverage)
);
const externalBusy = computed(() => isLoading('usageExternal') || usage.loading);
const externalChipTitle = computed(
  () => `仅统计本机 ${activeTab.value.label} 的本地记录，不与工作台或其他来源相加。`
);

async function onTabSelect(source) {
  try {
    // 先落盘再重扫；`externalForce = true` 保证刚选中的来源不吃旧缓存。
    await withLoading('usageExternal', () => externalTabs.selectSource(source));
  } catch (e) {
    toastActionError(
      '切换用量来源失败',
      e,
      '请重试；若持续失败，请到「查看日志」了解详情',
      6000
    );
  }
}

// WAI-ARIA tabs 的 roving tabindex：左右循环，Home / End 到首尾。焦点先移过去，
// 再按自动激活语义切换来源；切换失败时 store 会把 activeSource 退回原页签。
function onTabKeydown(event, index) {
  const target = externalSourceKeyTarget(event.key, index, EXTERNAL_SOURCE_TABS.length);
  if (target === null) return;
  event.preventDefault();
  const buttons = tablist.value ? tablist.value.querySelectorAll('[role="tab"]') : [];
  buttons[target]?.focus();
  onTabSelect(EXTERNAL_SOURCE_TABS[target].source);
}

// 时间范围：Rust 恒返回完整 90 天，这里只做展示层切片；默认落在 7 天。
const rangeDays = ref(7);
const rangeLabel = computed(
  () => (RANGE_OPTIONS.find((opt) => opt.days === rangeDays.value) || {}).label || '90 天'
);
const rangeText = computed(() => (rangeDays.value === 1 ? '今日' : `近 ${rangeLabel.value}`));

// 内核那份的「今日」必须与概览卡同一口径：取后端按本地日历日精确匹配的
// today_tokens / today_requests，不在前端按 days 找「最后一天」。
// （`check-invariants` 的 usage-today-agreement 钉住这个调用形状。）
const kernelStats = computed(() => {
  const today = todayUsage(data.value);
  return {
    days: (data.value && data.value.days) || [],
    todayTokens: today.tokens,
    todayRequests: today.requests,
  };
});

const scannedAt = computed(() => {
  const ms = data.value && data.value.last_scanned_at_ms;
  if (!ms) return '尚未扫描';
  return new Date(ms).toLocaleString();
});

// 两颗刷新按钮共用同一个 loading 真值：外层 refreshUsage 会置 usage.loading，
// 按钮自己的 withLoading 会置 usageRefresh。两者任一在途都该转圈，不能一个转
// 一个不转（2026-12-06 复审：external 下两个按钮的绑定不一致）。
const refreshBusy = computed(() => usage.loading || isLoading('usageRefresh'));

// 页脚只描述当前页签真正展示的账。`data.tracked_files` 是**本地工作台**的会话
// 文件数，挂在「三方工具」页签下就是串数据；外部来源自己的文件数由
// `UsageSourceStats` 的元信息行展示，不再从本地字段借一个数。独立窗口（all）
// 与工作台页签（workbench）仍保留这句。
const footerSummary = computed(() => {
  const tracked = (data.value && data.value.tracked_files) || 0;
  const localSessions = props.part === 'external' ? '' : ` · 已统计 ${tracked} 个会话`;
  return `统计范围：${rangeText.value} · 上次更新：${scannedAt.value}${localSessions} · 仅保留最近 ${RETENTION_DAYS} 天数据`;
});
</script>

<template>
  <ViewerShell shell-class="usagewin" :inline="inline">
    <header class="usagewin-head">
      <!-- 区块图标用语义图形（柱状图）而不是品牌鲸鱼：这一块讲的是「模型 token
           用量」，鲸鱼是应用自身的品牌标，放在这里既读不出含义、又和侧栏那个
           42px 品牌标重复；深色卡面上黑鲸还几乎看不见（2026-10-28 用户截图
           指认「不应该是小黑鱼」）。形状与上方「套餐用量」卡头对齐：accent
           方块 + 白色图标（`.card-title-icon`，全局原语）。图标挑 Histogram 是
           按 14px 实测选的：EP 的 TrendCharts / DataLine 缩到 14px 只剩一个带
           斜线的方框，读成「图片」；三根柱子在方块里轮廓仍然清楚。 -->
      <span class="card-title-icon" aria-hidden="true"><el-icon><Histogram /></el-icon></span>
      <span class="usagewin-title">{{ headTitle }}</span>
      <el-tooltip :content="RETENTION_TIP" placement="bottom-start">
        <el-icon class="usagewin-info"><InfoFilled /></el-icon>
      </el-tooltip>
      <!-- 时间范围切换：纯展示层切片（Rust 恒返回完整 90 天），不触发重扫 -->
      <div class="usagewin-ranges" role="group" aria-label="统计时间范围">
        <button
          v-for="opt in RANGE_OPTIONS"
          :key="opt.days"
          type="button"
          class="usage-range-btn"
          :class="{ active: rangeDays === opt.days }"
          :aria-pressed="rangeDays === opt.days ? 'true' : 'false'"
          @click="rangeDays = opt.days"
        >
          {{ opt.label }}
        </button>
      </div>
      <span class="usagewin-spacer"></span>
      <el-button
        text
        :icon="Refresh"
        :loading="refreshBusy"
        title="重新扫描会话记录"
        @click="withLoading('usageRefresh', () => refreshUsage(null, true))"
      >
        刷新
      </el-button>
    </header>

    <main v-loading="usage.loading && !data" class="usagewin-main">
      <template v-if="data">
        <!-- 本应用工作台的用量：与外部工具是两套账，不合并。 -->
        <UsageSourceStats
          v-if="showWorkbench"
          fill
          :days="kernelStats.days"
          :range-days="rangeDays"
          :range-text="rangeText"
          source-label="工作台"
          chip-title="仅统计本应用工作台的对话用量，不包含外部工具的数据。"
          :today-tokens="kernelStats.todayTokens"
          :today-requests="kernelStats.todayRequests"
          :empty-description="`${rangeText}暂无工作台用量记录，可切换更长的时间范围，或在工作台发起对话后再查看。`"
        />

        <!-- 外部工具：三页签单选。切换只换来源，不叠加；每个页签下沿用
             工作台那套指标卡、活跃热力图、按天趋势与模型用量。 -->
        <section v-if="showExternal" class="usage-external-section">
          <div class="usage-external-head">
            <!-- external 页签已经有外层「三方工具」标题与刷新按钮：这里只保留
                 口径提示与说明，避免双标题 / 双刷新。独立窗口（all）两个都留着。 -->
            <h3 v-if="part !== 'external'">外部工具</h3>
            <el-tooltip :content="EXTERNAL_TIP" placement="bottom-start">
              <el-icon class="usagewin-info"><InfoFilled /></el-icon>
            </el-tooltip>
            <span class="usage-section-hint">按启动入口统计，每条会话只计一次</span>
            <el-button
              v-if="part !== 'external'"
              class="usage-external-refresh"
              text
              :icon="Refresh"
              :loading="refreshBusy"
              title="立即重新扫描所选外部工具的最新记录"
              @click="withLoading('usageRefresh', () => refreshUsage(null, true))"
            >
              刷新
            </el-button>
          </div>

          <div
            ref="tablist"
            class="usage-source-tabs"
            role="tablist"
            aria-label="外部工具统计来源"
            aria-orientation="horizontal"
          >
            <button
              v-for="(tab, index) in EXTERNAL_SOURCE_TABS"
              :id="`usage-external-tab-${tab.source}`"
              :key="tab.source"
              type="button"
              role="tab"
              class="usage-source-tab"
              :class="{ active: activeSource === tab.source }"
              :aria-selected="activeSource === tab.source ? 'true' : 'false'"
              aria-controls="usage-external-panel"
              :tabindex="activeSource === tab.source ? 0 : -1"
              :disabled="isLoading('usageExternal')"
              @click="onTabSelect(tab.source)"
              @keydown="onTabKeydown($event, index)"
            >
              {{ tab.label }}
            </button>
          </div>

          <div
            id="usage-external-panel"
            class="usage-external-panel"
            role="tabpanel"
            :aria-labelledby="`usage-external-tab-${activeSource}`"
          >
            <p v-if="activeSource === 'minimax'" class="usage-minimax-scope">
              {{ MINIMAX_SCOPE_NOTE }}
            </p>

            <UsageSourceStats
              v-if="activeExternal"
              :key="activeExternal.source"
              :days="activeExternal.days"
              :range-days="rangeDays"
              :range-text="rangeText"
              :source-label="activeTab.label"
              :chip-title="externalChipTitle"
              :note="activeExternal.note || ''"
              :source-path="activeExternal.source_path || ''"
              :tracked-files="activeExternal.tracked_files || 0"
              :today-tokens="null"
              :today-requests="null"
              :empty-description="`${rangeText}暂无${activeTab.label}用量记录。`"
            />
            <!-- 每个外部页签底部都写出本机来源覆盖：精确 / 仅额度 / 无数据 /
                 未安装。缺什么必须显示出来，合计不能看起来像「全都统计了」。 -->
            <ExternalCoverage v-if="coverageItems.length" :items="coverageItems" />
            <el-empty
              v-if="!activeExternal && !externalBusy"
              :description="`没有读到 ${activeTab.label} 的本机用量记录。`"
            />
          </div>
        </section>
      </template>
    </main>

    <!-- 窗口状态条：永远吸附在最底部，不随内容区滚动。 -->
    <footer class="usage-footer">
      <template v-if="data">{{ footerSummary }}</template>
      <template v-else>正在扫描会话记录…</template>
    </footer>
  </ViewerShell>
</template>

<style scoped>
.usagewin {
  height: 100vh;
  display: flex;
  flex-direction: column;
  background: var(--window);
}
/* 内嵌模式（2026-10-28，「用量分析」面板）：不再是一扇定高窗口。高度随内容，
   纵向滚动交给主面板的 `main`（那里本来就有 `overflow-y: auto`），否则这屏会
   出现「页面一条 + 内容区一条」两条滚动条。窗口模式（默认）不受影响。 */
.usagewin.viewer-shell--inline {
  height: auto;
  background: transparent;
}
.usagewin.viewer-shell--inline .usagewin-main {
  flex: none;
  overflow: visible;
  scrollbar-gutter: auto;
}
.usagewin-head {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 10px 14px;
  border-bottom: 1px solid var(--border);
  flex: none;
}
.usagewin-title {
  font-weight: 700;
  font-size: var(--fs-subtitle);
}
.usagewin-info {
  color: var(--text-secondary);
  cursor: help;
}
.usagewin-spacer {
  flex: 1;
}
/* 时间范围切换：紧凑分段控件（header 空间有限，不用大按钮组）。 */
.usagewin-ranges {
  display: inline-flex;
  gap: 2px;
  margin-left: 6px;
  padding: 2px;
  background: var(--el-fill-color-light);
  border: 1px solid var(--el-border-color-extra-light);
  border-radius: 8px;
}
.usage-range-btn {
  border: none;
  background: transparent;
  color: var(--text-secondary);
  font-size: var(--fs-5);
  line-height: 1;
  padding: 5px 9px;
  border-radius: 6px;
  cursor: pointer;
}
.usage-range-btn:hover {
  color: var(--text);
}
.usage-range-btn.active {
  background: var(--primary-bg);
  color: var(--primary-text);
  font-weight: 600;
}
.usagewin-main {
  flex: 1;
  /* 纵向 flex：内容不足一屏时由模型明细段（flex: 1 1 0）吸收剩余
     空间，页脚贴底；超出时整体滚动。 */
  display: flex;
  flex-direction: column;
  /* 纵向**要能滚**：外部工具页签是 main 的最后一个子元素，90 天数据下
     「工作台 + 外部」两块装不下 760×800 的窗口——这里若是 hidden，超出的
     内容会被整段裁掉。内部各段仍是 flex 子项，超出部分统一由这里滚。 */
  overflow-y: auto;
  /* 横向一律不出滚动条：热力图自己带滚动容器；趋势图 hover 浮层的
     位置在脚本里钳制在绘图区内，这里是最后的安全网。 */
  overflow-x: hidden;
  /* 细滚动条 + 预留槽位：滚动条出现时内容宽度不变。 */
  scrollbar-gutter: stable;
  scrollbar-width: thin;
  scrollbar-color: var(--overlay-strong) transparent;
  padding: 8px 14px 8px;
}
/* 外部工具这段自己不是可压缩的 flex 段：内部热力图 / 趋势 / 模型列表都按
   内容高度排，整页由 main 统一滚。 */
.usage-external-section {
  margin-top: 12px;
  flex-shrink: 0;
}
/* 外部工具标题栏由本组件渲染，所以布局 / 字号 / 提示色必须留在这里。
   UsageSourceStats 的 scoped 样式只作用于它自己的内部章节，不能借给这里。 */
.usage-external-head {
  display: flex;
  align-items: baseline;
  flex-wrap: wrap;
  gap: 10px;
  row-gap: 6px;
  margin-bottom: 10px;
}
.usage-external-head h3 {
  margin: 0;
  font-size: var(--fs-subtitle);
}
.usage-external-head .usage-section-hint {
  color: var(--text-secondary);
  font-size: var(--fs-5);
}
/* 外部来源标题行右侧的刷新：单独一枚，贴右缘。 */
.usage-external-refresh {
  margin-left: auto;
  align-self: center;
}
.usage-external-panel {
  min-width: 0;
}
/* 三个来源页签：分段控件，与时间范围切换同一套视觉；切换只换来源，不叠加。 */
.usage-source-tabs {
  display: inline-flex;
  gap: 2px;
  margin-bottom: 10px;
  padding: 2px;
  background: var(--el-fill-color-light);
  border: 1px solid var(--el-border-color-extra-light);
  border-radius: 8px;
}
.usage-source-tab {
  border: none;
  background: transparent;
  color: var(--text-secondary);
  font-size: var(--fs-5);
  line-height: 1;
  padding: 6px 12px;
  border-radius: 6px;
  cursor: pointer;
}
.usage-source-tab:hover {
  color: var(--text);
}
.usage-source-tab.active {
  background: var(--primary-bg);
  color: var(--primary-text);
  font-weight: 600;
}
.usage-source-tab:disabled {
  cursor: default;
  opacity: 0.6;
}
.usage-source-tab:focus-visible {
  outline: 2px solid var(--focus-ring);
  outline-offset: 2px;
}
/* MiniMax 页签的唯一未覆盖项：本壳自己的 MiniMax 工作台实例另存数据目录。
   不是「没接入」的整块说明，只是一句口径边界。 */
.usage-minimax-scope {
  margin: 0 0 10px;
  color: var(--text-secondary);
  font-size: var(--fs-5);
  line-height: 1.6;
}
/* 窗口状态条：flex 布局的最后一个子项，永远吸附在窗口最底部；
   内容区滚动时它保持不动。 */
.usage-footer {
  flex: none;
  padding: 7px 14px;
  border-top: 1px solid var(--border);
  background: var(--overlay-faint);
  color: var(--text-secondary);
  font-size: var(--fs-5);
}
</style>
