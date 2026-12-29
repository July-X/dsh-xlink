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
import { computed, onBeforeUnmount, onMounted, ref, watch, watchEffect } from 'vue';
import { Refresh, InfoFilled, Histogram } from '@element-plus/icons-vue';
import { ioActive, isLoading, withLoading } from '../shell/loading.js';
import { toastActionError } from '../shell/notify.js';
import UsageSourceStats from './UsageSourceStats.vue';
import ExternalCoverage from './ExternalCoverage.vue';
import {
  usage,
  refreshUsage,
  todayUsage,
  usageCoverageItems,
  formatExternalNote,
  formatUsageScannedAt,
  formatUsageUpdatedAt,
  EXTERNAL_SOURCE_TABS,
  externalSourceKeyTarget,
  installedExternalTabs,
  nextAutoReselectSource,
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
  // 页面级「工作台用量 / 三方工具」两个页签共用这份正文：`part` 只决定渲染
  // 哪一块（all 供独立窗口，workbench / external 供用量分析页），数据源与归因
  // 完全不变。两块始终由同一个组件渲染，不另抄一套模板。
  part: { type: String, default: 'all' },
  // 用量分析页由页面统一发起一次重扫（两页签同时挂载，各自 onMounted 会扫两遍）；
  // 独立窗口保持默认真：打开即全量重扫。
  autoRefresh: { type: Boolean, default: true },
});

const RETENTION_TIP =
  `按所选范围统计本机模型用量，最多保留最近 ${RETENTION_DAYS} 天。` +
  '本地仅保存每日各模型汇总数据，不存储对话内容。';

const WORKBENCH_TIP =
  `按所选范围统计工作台用量，最多保留最近 ${RETENTION_DAYS} 天。` +
  '本地仅保存每日各模型汇总数据，不存储对话内容。';

// 三方工具口径说明（挂在「三方工具」标题旁 ⓘ）。页签单选：只读当前来源；
// ChatGPT 与 Orca 共用 Codex 会话账，按 session_meta.originator 归因；只读不写凭据。
const EXTERNAL_TIP =
  '按启动入口统计，每条会话只计一次，各来源独立展示、互不相加。' +
  'ChatGPT 排除 Orca 启动的 Codex 会话；Orca 合并 OpenCode 与自启 Codex；' +
  'MiniMax 统计桌面端与命令行工具共用的本机运行时（含 Orca 启动的 MiniMax，不含本应用独立工作台）。' +
  `按所选范围统计，最多保留最近 ${RETENTION_DAYS} 天。`;

// 三个来源都没装时的整块空态。页签本身被整组隐藏，这里必须说清支持范围与
// 下一步（刷新会重新探测本机目录）。
const NO_EXTERNAL_SOURCES_TIP =
  'Dsh-Xlink 当前只支持 ChatGPT / MiniMax / Orca 三个工具；安装后点刷新即可。';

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
const headTip = computed(() => {
  if (props.part === 'workbench') return WORKBENCH_TIP;
  if (props.part === 'external') return EXTERNAL_TIP;
  return RETENTION_TIP;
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

// 页签只列本机探测到已安装的来源；加载中 / 扫描失败时 fail open 保留三个。
// 顺序仍由 EXTERNAL_SOURCE_TABS 决定（ChatGPT → MiniMax → Orca）。
const availableSourceTabs = computed(() => installedExternalTabs(data.value));

// 展示层的选中来源：后端保存的来源可能在本机未安装（页签已隐藏），此时回退到
// 第一个可用页签。它与 activeSource 的区别只在「等待落盘」的那一帧；页签、
// 面板、aria 全部读这一个值，避免出现「没有选中页签的面板」。
const effectiveSource = computed(() => {
  const tabs = availableSourceTabs.value;
  if (!tabs.length) return activeSource.value;
  return tabs.some((tab) => tab.source === activeSource.value) ? activeSource.value : tabs[0].source;
});

const activeTab = computed(
  () => EXTERNAL_SOURCE_TABS.find((tab) => tab.source === effectiveSource.value) || EXTERNAL_SOURCE_TABS[0]
);

// 本次扫到的外部来源。页签单选 ⇒ 正常情况下最多只有一项；只渲染当前页签，
// 其余来源即使出现在旧响应里也不叠加。
const externalList = computed(() => (usage.data && usage.data.external) || []);
const activeExternal = computed(
  () =>
    externalList.value.find((src) => src.source === effectiveSource.value) ||
    usage.externalCache[effectiveSource.value] ||
    null
);
// 独立窗口（!inline）下在页头刷新按钮旁展示同一份本机来源覆盖；
// 内嵌到「用量分析」页时改由页面公共页头统一承载，正文不再渲染覆盖块。
const coverageItems = computed(() => usageCoverageItems(data.value));
const externalNote = computed(() =>
  formatExternalNote(activeExternal.value && activeExternal.value.note)
);
const externalBusy = computed(() => isLoading('usageExternal') || usage.loading);
const externalChipTitle = computed(
  () => `仅统计本机 ${activeTab.value.label} 用量，不与工作台或其他来源相加。`
);

async function onTabSelect(source) {
  try {
    // 先落盘再刷新；命中后端缓存时秒切，未缓存/过期由后端自动扫描。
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
// 可见页签可能不足三个，键位映射按当前可见数量算。
function onTabKeydown(event, index) {
  const tabs = availableSourceTabs.value;
  const target = externalSourceKeyTarget(event.key, index, tabs.length);
  if (target === null) return;
  event.preventDefault();
  const buttons = tablist.value ? tablist.value.querySelectorAll('[role="tab"]') : [];
  buttons[target]?.focus();
  onTabSelect(tabs[target].source);
}

// 数据到达后如果后端保存的来源本机未安装（对应页签已隐藏），把选择落到第一个
// 可用来源并重扫，避免下次打开仍扫一个本机不存在的来源。只给有外部正文的实例
// 注册：用量分析页同时挂载 workbench / external 两个 UsageWindow（v-show），
// 工作台实例不该抢外部页签的自动校正。
//
// `autoReselectFor` 是一次性守卫：切换失败时 store 会把 activeSource 退回原来
// 不可用的来源，watch 会再次触发；没有它就会无限重试并连续弹 toast。loading
// 也进 watch 依赖：切换成功后 activeSource 先乐观改到可用页签，等 loading 结束
// 还要再看一次，才能把守卫复位。
let autoReselectFor = null;
let stopReselectWatch = null;

onMounted(() => {
  if (!showExternal.value) return;
  stopReselectWatch = watch(
    [availableSourceTabs, activeSource, () => isLoading('usageExternal')],
    ([tabs, selected, loading]) => {
      const next = nextAutoReselectSource({
        tabs,
        selected,
        loading,
        attempted: autoReselectFor,
      });
      autoReselectFor = next.attempted;
      if (next.action === 'reselect') onTabSelect(next.source);
    },
    // onMounted 只在客户端运行，SSR 不会触发；immediate 处理「数据已就绪后
    // 才挂载」的实例，否则首次没有依赖变化就不会校正。
    { immediate: true }
  );
});

// 用户主动刷新是一轮新的探测：清掉守卫，允许在新数据上再自动校正一次。
function onRefresh() {
  autoReselectFor = null;
  return withLoading('usageRefresh', () => refreshUsage(null, true));
}

onBeforeUnmount(() => {
  if (stopReselectWatch) stopReselectWatch();
});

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

// 页头紧凑更新时间：同一天只给「时:分 更新」，跨天补月日。原页脚整行删除后，
// 这条文本紧挨刷新按钮；完整时间与会话数放 tooltip。时间读后端每次扫描推进的
// `data.last_scanned_at_ms`，刷新完成后自动重算。
const updatedText = computed(() => {
  if (!data.value) return '扫描中…';
  return formatUsageUpdatedAt(data.value.last_scanned_at_ms);
});

// Tooltip 只描述当前页签真正展示的账。`data.tracked_files` 是**本地工作台**的
// 会话文件数，挂在「三方工具」页签下就是串数据；external 不显示，独立窗口（all）
// 与工作台页签（workbench）仍保留这句。
const updatedTitle = computed(() => {
  if (!data.value) return '正在扫描会话记录…';
  const ms = data.value.last_scanned_at_ms;
  const tracked = data.value.tracked_files || 0;
  const localSessions = props.part === 'external' ? '' : ` · 已统计 ${tracked} 个会话`;
  if (!ms) return `尚未更新${localSessions}`;
  return `上次更新：${formatUsageScannedAt(ms)}${localSessions}`;
});

// 两颗刷新按钮共用同一个 loading 真值：外层 refreshUsage 会置 usage.loading，
// 按钮自己的 withLoading 会置 usageRefresh。两者任一在途都该转圈，不能一个转
// 一个不转（2026-12-06 复审：external 下两个按钮的绑定不一致）。
const refreshBusy = computed(() => usage.loading || isLoading('usageRefresh'));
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
      <el-tooltip placement="bottom-start" :show-after="80" :content="headTip">
        <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="headTip"><InfoFilled /></el-icon>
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
      <ExternalCoverage v-if="!inline && coverageItems.length" :items="coverageItems" />
      <el-tooltip placement="bottom-start" :show-after="80" :content="updatedTitle">
        <span class="usage-updated" tabindex="0" :aria-label="updatedTitle">{{ updatedText }}</span>
      </el-tooltip>
      <el-button
        text
        :icon="Refresh"
        :loading="refreshBusy"
        title="重新扫描会话记录"
        @click="onRefresh"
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
          chip-title="仅统计工作台用量，不包含三方工具数据。"
          :today-tokens="kernelStats.todayTokens"
          :today-requests="kernelStats.todayRequests"
          :empty-description="`${rangeText}暂无工作台用量记录，可切换更长时间范围或在工作台发起对话后查看。`"
        />

        <!-- 三方工具：三页签单选。切换只换来源，不叠加；每个页签下沿用
             工作台那套指标卡、活跃热力图、按天用量趋势与模型用量。 -->
        <section v-if="showExternal" class="usage-external-section">
          <div v-if="part !== 'external'" class="usage-external-head">
            <!-- external 页签已有外层「三方工具」标题、口径 ⓘ 与刷新按钮；
                 独立窗口（all）仍保留子区标题、口径 ⓘ 与独立刷新。 -->
            <h3>三方工具</h3>
            <el-tooltip placement="bottom-start" :show-after="80" :content="EXTERNAL_TIP">
              <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="EXTERNAL_TIP"><InfoFilled /></el-icon>
            </el-tooltip>
            <el-button
              v-if="part !== 'external'"
              class="usage-external-refresh"
              text
              :icon="Refresh"
              :loading="refreshBusy"
              title="立即重新扫描当前三方工具的最新记录"
              @click="onRefresh"
            >
              刷新
            </el-button>
          </div>

          <template v-if="availableSourceTabs.length">
            <div
              ref="tablist"
              class="usage-source-tabs"
              role="tablist"
              aria-label="三方工具来源"
              aria-orientation="horizontal"
            >
              <button
                v-for="(tab, index) in availableSourceTabs"
                :id="`usage-external-tab-${tab.source}`"
                :key="tab.source"
                type="button"
                role="tab"
                class="usage-source-tab"
                :class="{
                  'source-brand-wordmark': true,
                  ['usage-source-tab--' + tab.source]: true,
                  active: effectiveSource === tab.source,
                }"
                :aria-selected="effectiveSource === tab.source ? 'true' : 'false'"
                aria-controls="usage-external-panel"
                :tabindex="effectiveSource === tab.source ? 0 : -1"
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
              :aria-labelledby="`usage-external-tab-${effectiveSource}`"
            >
              <p v-if="!activeExternal && externalBusy" class="muted" role="status">
                正在读取 {{ activeTab.label }} 用量…
              </p>
              <UsageSourceStats
                v-if="activeExternal"
                :key="activeExternal.source"
                :days="activeExternal.days"
                :range-days="rangeDays"
                :range-text="rangeText"
                :source-label="activeTab.label"
                :chip-title="externalChipTitle"
                :note="externalNote"
                :today-tokens="null"
                :today-requests="null"
                :empty-description="`${rangeText}暂无 ${activeTab.label} 用量记录。`"
              />
              <el-empty
                v-if="!activeExternal && !externalBusy"
                :description="`未读到 ${activeTab.label} 的本机用量记录。`"
              />
            </div>
          </template>

          <!-- 三个来源都没安装：整组页签与统计面板都不渲染，只说明支持范围。 -->
          <el-empty v-else :image-size="56" :description="NO_EXTERNAL_SOURCES_TIP">
            <el-button size="small" :icon="Refresh" :loading="refreshBusy" @click="onRefresh">重新检测</el-button>
          </el-empty>
        </section>
      </template>
    </main>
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
  padding: 7px 14px;
  border-bottom: 1px solid var(--border);
  flex: none;
}
.usagewin-title {
  font-weight: 700;
  font-size: var(--fs-subtitle);
}
.usagewin-spacer {
  flex: 1;
}
/* 页头紧凑更新时间：窄窗下优先让这行省略，刷新按钮和它同一行保持可见。 */
.usage-updated {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--text-secondary);
  font-size: var(--fs-4);
}
/* 时间范围切换：紧凑分段控件（header 空间有限，不用大按钮组）。 */
.usagewin-ranges {
  display: inline-flex;
  gap: 2px;
  margin-left: 6px;
  padding: 2px;
  background: var(--surface-subtle);
  border: 1px solid var(--border-soft);
  border-radius: var(--radius-card);
}
.usage-range-btn {
  border: none;
  background: transparent;
  color: var(--text-secondary);
  font-size: var(--fs-5);
  line-height: 1;
  padding: 5px 9px;
  border-radius: var(--radius-control);
  cursor: pointer;
  transition: background-color 150ms ease, color 150ms ease, box-shadow 150ms ease;
}
.usage-range-btn:hover {
  color: var(--text);
}
.usage-range-btn.active {
  background: var(--primary-bg);
  color: var(--primary-text);
  font-weight: 600;
  box-shadow: 0 1px 2px var(--overlay-soft);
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
.usage-external-section:first-child {
  margin-top: 0;
}
/* 外部工具标题栏由本组件渲染，所以布局 / 字号 / 提示色必须留在这里。
   UsageSourceStats 的 scoped 样式只作用于它自己的内部章节，不能借给这里。 */
.usage-external-head {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 10px;
  row-gap: 6px;
  margin-bottom: 10px;
}
.usage-external-head h3 {
  margin: 0;
  font-size: var(--fs-subtitle);
}
/* 外部来源标题行右侧的刷新：单独一枚，贴右缘。 */
.usage-external-refresh {
  margin-left: auto;
  align-self: center;
}
.usage-external-panel {
  min-width: 0;
}
/* 三个来源页签：分段控件，与时间范围切换同一套视觉；切换只换来源，不叠加。
   文字用与 MiniMax / DeepSeek / Gemini 品牌字标同一手写体，颜色按来源品牌。
   品牌色只挂在这三个页签上，页面级页签（.plugin-tab）不跟着换。 */
.usage-source-tabs {
  display: inline-flex;
  gap: 2px;
  margin-bottom: 10px;
  padding: 2px;
  background: var(--surface-subtle);
  border: 1px solid var(--border-soft);
  border-radius: var(--radius-card);
}
.usage-source-tab {
  /* 三个来源各自的品牌文字色；Orca 直接复用侧栏品牌字标红。 */
  --source-brand: var(--text-secondary);
  border: 1px solid transparent;
  background: transparent;
  color: var(--source-brand, var(--text-secondary));
  font-size: var(--fs-5);
  line-height: 1;
  padding: 5px 11px;
  border-radius: var(--radius-control);
  cursor: pointer;
  transition: background-color 150ms ease, color 150ms ease, border-color 150ms ease, box-shadow 150ms ease;
}
.usage-source-tab--codex {
  --source-brand: var(--brand-openai-text);
}
.usage-source-tab--minimax {
  --source-brand: var(--brand-minimax-text);
}
.usage-source-tab--orca {
  --source-brand: var(--brand-wordmark);
}
.usage-source-tab:hover {
  background: color-mix(in srgb, var(--source-brand, var(--text-secondary)) 7%, transparent);
  color: var(--source-brand, var(--text-secondary));
}
/* 选中态用品牌色淡底 + 品牌色描边：文字仍是品牌色，深色主色底会把它压没。
   底色混入 --surface 得到不透明淡底，文字对它的对比度在亮 / 暗两套主题都过 4.5:1。 */
.usage-source-tab.active {
  background: color-mix(in srgb, var(--source-brand, var(--text-secondary)) 12%, var(--surface));
  border-color: color-mix(in srgb, var(--source-brand, var(--text-secondary)) 55%, transparent);
  color: var(--source-brand, var(--text-secondary));
  font-weight: 600;
  box-shadow: 0 1px 2px var(--overlay-soft);
}
.usage-source-tab:disabled {
  cursor: default;
  opacity: 0.6;
}
.usage-source-tab:focus-visible {
  outline: 2px solid var(--focus-ring);
  outline-offset: 2px;
}
@media (prefers-reduced-motion: reduce) {
  .usage-range-btn,
  .usage-source-tab {
    transition: none;
  }
}
</style>
