<script setup>
// 一个来源的用量正文：指标卡、活跃热力图、按天趋势与模型用量。
//
// 工作台与「外部工具」三个页签（ChatGPT / MiniMax / Orca）共用这一份，
// 避免两套模板各写一遍后口径慢慢分叉。数据只走 props，来源切换由父组件
// 负责；这里不读 store，也不触发扫描。
import { computed, onUnmounted, ref, watch } from 'vue';
import { InfoFilled, Trophy } from '@element-plus/icons-vue';
import { bindScrollAutoHide } from '../logs/logs.js';
import {
  donutSlices,
  formatPercent,
  formatTokens,
  heatLevels,
  heatmapColumns,
  modelColor,
  modelName,
  TOP_RANKS,
  sliceDays,
  stackTrend,
  summarizeDays,
  weekdayLabel,
} from './usage.js';

const props = defineProps({
  // 后端返回的完整 90 天日序列；这里按 rangeDays 做展示层切片。
  days: { type: Array, default: () => [] },
  rangeDays: { type: Number, required: true },
  rangeText: { type: String, required: true },
  // 来源名：工作台 / ChatGPT / MiniMax / Orca。
  sourceLabel: { type: String, required: true },
  // 来源牌悬停说明：讲清这一块统计谁、不与谁相加。
  chipTitle: { type: String, default: '' },
  // 外部来源的提示（没装 / 读失败 / 数据可能不是最新）。
  note: { type: String, default: '' },
  // 今日用量：内核那份取后端同一次日期命中的值；外部来源传 null，
  // 由这里的最后一天（Rust 恒把窗口补到今天）取。
  todayTokens: { type: Number, default: null },
  todayRequests: { type: Number, default: null },
  emptyDescription: { type: String, default: '' },
  // 内核那份在窗口模式里吃满剩余高度（圆环垂直居中）；外部页签按内容排。
  fill: { type: Boolean, default: false },
});

const rangeDaysView = computed(() => sliceDays(props.days, props.rangeDays));
const rangeSummary = computed(() => summarizeDays(rangeDaysView.value));
const rangeModels = computed(() => rangeSummary.value.models);
const empty = computed(() => rangeSummary.value.tokens === 0);

const today = computed(() => {
  if (props.todayTokens !== null && props.todayTokens !== undefined) {
    return { tokens: props.todayTokens, requests: props.todayRequests || 0 };
  }
  const list = props.days || [];
  const last = list[list.length - 1];
  return { tokens: last ? last.tokens : 0, requests: last ? last.requests : 0 };
});

const TREND_TIP = '柱体按模型堆叠展示每日 tokens 用量，悬停柱体可查看当日各模型明细。';

const summaries = computed(() => {
  const s = rangeSummary.value;
  const top = s.models[0];
  return [
    {
      label: '今日用量',
      value: formatTokens(today.value.tokens),
      title: `今日 ${today.value.tokens} tokens · ${today.value.requests} 次请求`,
    },
    {
      label: '日均用量',
      value: formatTokens(s.tokens / Math.max(1, props.rangeDays)),
      title: `${props.rangeText}共 ${s.tokens} tokens`,
    },
    {
      label: '请求次数',
      value: String(s.requests),
      title: `${props.rangeText}共 ${s.requests} 次请求`,
    },
    {
      label: '活跃天数',
      value: String(s.activeDays),
      title: `当前范围共 ${props.rangeDays} 天`,
    },
    {
      label: '最常用模型',
      // 只显示模型名，provider 前缀（zai-coding-cn 这类）挪进 tooltip；
      // 完整键仍在 title 里可查。
      value: top ? top.model || top.key : '—',
      title: top ? `${top.key} · ${formatTokens(top.tokens)} tokens` : '',
      // 跨两列：与「活跃天数」同排凑满两行，不再单独占一行。
      wide: true,
    },
  ];
});

// 热力图：格子带分级与悬浮说明。
const heatmap = computed(() => {
  const days = rangeDaysView.value;
  const levels = heatLevels(days);
  return heatmapColumns(days).map((column) =>
    column.map((cell) => {
      if (!cell) return null;
      const index = days.indexOf(cell);
      return { ...cell, level: levels[index] };
    })
  );
});

// 趋势图：堆叠段 + 坐标轴刻度。
const trend = computed(() => stackTrend(rangeDaysView.value, rangeModels.value));
const trendRows = computed(() => trend.value.rows);
const trendMax = computed(() => trend.value.max);
const yTicks = computed(() => [0.25, 0.5, 0.75, 1].map((p) => ({ p, label: formatTokens(trendMax.value * p) })));
// 纵轴按最长刻度留宽，避免大数字（或跨 K/M/B 边界）越过轴线贴到卡片边框。
const yAxisSizer = computed(() =>
  yTicks.value.reduce((longest, tick) => (tick.label.length > longest.length ? tick.label : longest), '')
);
// 刻度日期：从柱槽中心取最多 6 个，M/D 短格式。
const xTicks = computed(() => {
  const rows = trendRows.value;
  if (!rows.length) return [];
  const count = Math.min(6, rows.length);
  const picked = new Set();
  for (let i = 0; i < count; i += 1) {
    picked.add(Math.round((i * (rows.length - 1)) / (count - 1 || 1)));
  }
  return [...picked].map((index) => {
    const parts = rows[index].date.split('-');
    // 柱体使用等宽槽位，刻度应落在槽位中心；单日数据自然位于 50%。
    const position = ((index + 0.5) / rows.length) * 100;
    return {
      index,
      label: `${Number(parts[1])}/${Number(parts[2])}`,
      position,
    };
  });
});

function partColor(key) {
  if (key === '其他') return 'var(--chart-8)';
  const index = rangeModels.value.findIndex((m) => m.key === key);
  return modelColor(index);
}

// --- 趋势柱状图 hover 明细浮层 ---------------------------------------------
// 一个共享浮层跟随光标（90 根柱子各挂一个 popper 太重），内容是当天的
// 按模型明细（模型名 / 用量 / 占比），靠边自动翻转到另一侧。

const trendPlot = ref(null);
const tipEl = ref(null);

// 模型明细的滚动条只在滚动期间显形（与日志正文同一套 is-scrolling 交互，
// 共享 logs.js::bindScrollAutoHide）；列表在 data 到达后才挂载，watch 引用。
const listEl = ref(null);
let unbindListScroll = null;
watch(listEl, (el) => {
  unbindListScroll?.();
  unbindListScroll = bindScrollAutoHide(el);
});
onUnmounted(() => unbindListScroll?.());
const hover = ref(null); // { row, x, y }，x/y 为光标在 plot 内的坐标

function showHover(row, event) {
  const plot = trendPlot.value;
  if (!plot) return;
  const rect = plot.getBoundingClientRect();
  hover.value = { row, x: event.clientX - rect.left, y: event.clientY - rect.top };
}

const onBarEnter = (row, event) => showHover(row, event);
const onBarMove = (row, event) => showHover(row, event);
const onBarLeave = () => {
  hover.value = null;
};

const hoverRow = computed(() => hover.value && hover.value.row);

// 浮层水平位置按**实测宽度**钳制在绘图区内（贴光标右侧，放不下就整体
// 左移）——绝对不能越出 plot，否则会把主容器撑出横向滚动条。transform
// 只做垂直居中，不参与翻转；垂直中心夹在 72–78px，138px 高的浮层不会
// 越出 150px 高的绘图区。
const tipStyle = computed(() => {
  const state = hover.value;
  if (!state) return {};
  const plot = trendPlot.value;
  const width = plot ? plot.clientWidth : 0;
  const tipWidth = tipEl.value ? tipEl.value.offsetWidth : 240;
  const maxLeft = Math.max(8, width - tipWidth - 8);
  const left = Math.min(Math.max(state.x + 14, 8), maxLeft);
  return { left: left + 'px', top: Math.min(Math.max(state.y, 72), 78) + 'px' };
});

// 环形图：r=48，周长 2πr；stroke-dashoffset 负偏移把每段推到起点。
const CIRCUMFERENCE = 2 * Math.PI * 48;
const slices = computed(() => donutSlices(rangeModels.value));

function sliceStyle(slice) {
  const seg = Math.max(0.8, slice.ratio * CIRCUMFERENCE - 1.5);
  return {
    stroke: slice.key === '其他' ? 'var(--chart-8)' : modelColor(slices.value.indexOf(slice)),
    'stroke-dasharray': `${seg} ${CIRCUMFERENCE - seg}`,
    'stroke-dashoffset': -(slice.start * CIRCUMFERENCE),
  };
}

const listRows = computed(() => rangeModels.value);

// --- 热力图 hover 明细浮层 ---------------------------------------------------
// 与趋势图同一思路：一个共享浮层贴着格子下方（日期 + 星期 + 总用量 +
// 请求次数）。挂在 overview-heat 容器上（它不是滚动容器，不会被裁剪），
// 水平按容器宽度钳制，绝不越出窗口造成横向滚动。

const heatBox = ref(null);
const heatHover = ref(null); // { cell, x, y }，x/y 为光标在容器内的坐标

const onHeatEnter = (cell, event) => showHeatHover(cell, event);
const onHeatMove = (cell, event) => showHeatHover(cell, event);
const onHeatLeave = () => {
  heatHover.value = null;
};

function showHeatHover(cell, event) {
  const box = heatBox.value;
  if (!box) return;
  const rect = box.getBoundingClientRect();
  heatHover.value = { cell, x: event.clientX - rect.left, y: event.clientY - rect.top };
}

const heatTipStyle = computed(() => {
  const state = heatHover.value;
  if (!state) return {};
  const box = heatBox.value;
  const width = box ? box.clientWidth : 200;
  // 浮层宽约 180，中心钳在容器内（min-width 0 的容器最窄也有 ~200）。
  const left = Math.min(Math.max(state.x, 95), Math.max(95, width - 95));
  return { left: left + 'px', top: state.y + 16 + 'px' };
});

const heatTipCell = computed(() => heatHover.value && heatHover.value.cell);
</script>

<template>
  <div class="usage-source-stats" :class="{ 'usage-source-stats--fill': fill }">
    <div class="usage-overview">
      <div class="usage-overview-stats">
        <div
          v-for="s in summaries"
          :key="s.label"
          class="usage-summary-card"
          :class="{ wide: s.wide }"
          :title="s.title || s.value"
        >
          <div class="usage-summary-label">{{ s.label }}</div>
          <div class="usage-summary-value">{{ s.value }}</div>
        </div>
      </div>
      <div ref="heatBox" class="usage-overview-heat">
        <div class="usage-section-head">
          <h3>活跃热力图</h3>
          <span class="usage-source-chip" :title="chipTitle">
            {{ sourceLabel }}
          </span>
          <span class="usage-legend">
            较少
            <i v-for="level in 5" :key="level" class="usage-heat-cell" :class="'heat-' + (level - 1)"></i>
            较多
          </span>
        </div>
        <div class="usage-heatmap" role="img" :aria-label="`${sourceLabel}活跃热力图`">
          <div v-for="(column, ci) in heatmap" :key="ci" class="usage-heat-column">
            <template v-for="(cell, ri) in column" :key="ri">
              <i
                v-if="cell"
                class="usage-heat-cell"
                :class="'heat-' + cell.level"
                @mouseenter="onHeatEnter(cell, $event)"
                @mousemove="onHeatMove(cell, $event)"
                @mouseleave="onHeatLeave"
              ></i>
              <i v-else class="usage-heat-cell usage-heat-blank"></i>
            </template>
          </div>
        </div>
        <!-- hover 明细：当天日期 / 星期 / 总用量 / 请求次数 -->
        <div v-if="heatTipCell" class="usage-heat-tip" :style="heatTipStyle">
          <div class="usage-heat-tip-date">{{ heatTipCell.date }} · {{ weekdayLabel(heatTipCell.date) }}</div>
          <div class="usage-heat-tip-row">
            <span class="usage-heat-tip-label">总用量</span>
            <span class="usage-heat-tip-value">{{ formatTokens(heatTipCell.tokens) }} tokens</span>
          </div>
          <div class="usage-heat-tip-row">
            <span class="usage-heat-tip-label">请求次数</span>
            <span class="usage-heat-tip-value">{{ heatTipCell.requests }} 次</span>
          </div>
        </div>
      </div>
    </div>

    <p v-if="note" class="usage-source-note">{{ note }}</p>

    <el-empty v-if="empty && !note" :description="emptyDescription" />

    <template v-if="!empty">
      <div class="usage-charts-grid">
        <!-- 按天用量趋势 -->
        <section class="usage-section usage-trend-section">
        <div class="usage-section-head">
          <h3>按天用量趋势</h3>
          <span class="usage-source-chip" :title="chipTitle">
            {{ sourceLabel }}
          </span>
          <el-tooltip placement="bottom-start" :show-after="80" :content="TREND_TIP">
            <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="TREND_TIP"><InfoFilled /></el-icon>
          </el-tooltip>
        </div>
        <div class="usage-trend">
          <div class="usage-trend-y">
            <span class="usage-trend-y-sizer" aria-hidden="true">{{ yAxisSizer }}</span>
            <span v-for="t in yTicks" :key="t.p" class="usage-trend-y-label" :style="{ bottom: t.p * 100 + '%' }">
              {{ t.label }}
            </span>
          </div>
          <div ref="trendPlot" class="usage-trend-plot">
            <div class="usage-trend-grids" aria-hidden="true">
              <i v-for="t in yTicks" :key="t.p" class="usage-trend-grid" :style="{ bottom: t.p * 100 + '%' }"></i>
            </div>
            <div class="usage-trend-bars">
              <div
                v-for="row in trendRows"
                :key="row.date"
                class="usage-trend-bar"
                @mouseenter="onBarEnter(row, $event)"
                @mousemove="onBarMove(row, $event)"
                @mouseleave="onBarLeave"
              >
                <template v-if="row.tokens > 0">
                  <i
                    v-for="(part, pi) in row.parts"
                    :key="part.key"
                    class="usage-trend-seg"
                    :style="{
                      height: (part.tokens / trendMax) * 100 + '%',
                      background: partColor(part.key),
                    }"
                  ></i>
                </template>
              </div>
            </div>
            <!-- hover 明细浮层：跟随光标、位置钳制在绘图区内，列出当天各模型用量 -->
            <div v-if="hoverRow" ref="tipEl" class="usage-tip" :style="tipStyle">
              <div class="usage-tip-head">
                <span>{{ hoverRow.date }}</span>
                <span class="usage-tip-total">{{ formatTokens(hoverRow.tokens) }} tokens · {{ hoverRow.requests }} 次</span>
              </div>
              <template v-if="hoverRow.parts.length">
                <div v-for="part in hoverRow.parts" :key="part.key" class="usage-tip-row">
                  <i class="usage-tip-chip" :style="{ background: partColor(part.key) }"></i>
                  <span class="usage-tip-model" :title="part.key">{{ modelName(part.key) }}</span>
                  <span class="usage-tip-tokens">{{ formatTokens(part.tokens) }}</span>
                  <span class="usage-tip-pct">{{ formatPercent(part.tokens / (hoverRow.tokens || 1)) }}</span>
                </div>
              </template>
              <div v-else class="usage-tip-row">
                <span class="usage-tip-model">当日无用量记录</span>
              </div>
            </div>
            <div class="usage-trend-x">
              <span
                v-for="t in xTicks"
                :key="t.index"
                class="usage-trend-x-label"
                :style="{ left: `clamp(24px, ${t.position}%, calc(100% - 24px))` }"
              >
                {{ t.label }}
              </span>
            </div>
          </div>
        </div>
      </section>

      <!-- 模型用量 -->
      <section class="usage-section usage-model-section">
        <div class="usage-section-head">
          <h3>模型用量</h3>
          <span class="usage-source-chip" :title="chipTitle">
            {{ sourceLabel }}
          </span>
          <span class="usage-section-hint">{{ rangeText }}合计 {{ formatTokens(rangeSummary.tokens) }} tokens</span>
        </div>
        <div class="usage-models">
          <div class="usage-donut-wrap">
            <svg class="usage-donut" viewBox="0 0 120 120" role="img" :aria-label="`${sourceLabel}模型用量占比`">
              <g transform="rotate(-90 60 60)">
                <circle cx="60" cy="60" r="48" fill="none" stroke="var(--overlay-soft)" stroke-width="14" />
                <circle
                  v-for="slice in slices"
                  :key="slice.key"
                  cx="60"
                  cy="60"
                  r="48"
                  fill="none"
                  stroke-width="14"
                  :style="sliceStyle(slice)"
                />
              </g>
              <text x="60" y="57" class="usage-donut-total">{{ formatTokens(rangeSummary.tokens) }}</text>
              <text x="60" y="72" class="usage-donut-label">tokens</text>
            </svg>
          </div>
          <div ref="listEl" class="usage-model-list">
            <div v-for="(m, index) in listRows" :key="m.key" class="usage-model-row">
              <span
                v-if="index < 3"
                class="usage-rank"
                role="img"
                :aria-label="TOP_RANKS[index].label"
                :style="{ color: TOP_RANKS[index].color }"
              >
                <el-icon :size="22" aria-hidden="true"><Trophy /></el-icon>
                <span class="usage-rank__num" aria-hidden="true">{{ index + 1 }}</span>
              </span>
              <span v-else class="usage-model-rank" aria-hidden="true">{{ index + 1 }}</span>
              <span class="usage-model-name" :title="`${sourceLabel} · ${m.key}`">{{ m.model || m.key }}</span>
              <span class="usage-model-provider" :title="`服务商：${m.provider}`">
                {{ m.provider }}
              </span>
              <span class="usage-model-tokens" :title="m.tokens + ' tokens'">{{ formatTokens(m.tokens) }}</span>
              <span class="usage-model-percent">{{ formatPercent(m.tokens / (rangeSummary.tokens || 1)) }}</span>
            </div>
          </div>
        </div>
      </section>
      </div>
    </template>
  </div>
</template>

<style scoped>
/* 一个来源一段：工作台与外部页签共用。内核那份在窗口模式里吃满剩余高度，
   外部页签按内容排，避免两段争抢同一份 flex 余量。 */
.usage-source-stats {
  display: flex;
  flex-direction: column;
  min-width: 0;
  flex-shrink: 0;
  container-type: inline-size;
}
.usage-source-stats--fill {
  flex: 1 0 auto;
}
/* 概览两栏：左栏整体信息（数字瓦片），右栏活跃热力图卡片。 */
.usage-overview {
  display: grid;
  grid-template-columns: minmax(0, 1.35fr) minmax(0, 1fr);
  gap: 10px;
  align-items: stretch;
}
.usage-overview-stats {
  flex: 1;
  min-width: 0;
  display: grid;
  /* 3 列第一行（数字瓦片）+ 1 列第二行（最常用模型，跨 2 列）。 */
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 5px;
  align-content: stretch;
}
/* 右栏活跃热力图独立成一张 Kami 纸墨卡片。 */
.usage-overview-heat {
  min-width: 0;
  position: relative;
  display: flex;
  flex-direction: column;
  justify-content: space-between;
  padding: 7px 10px;
  border: 1px solid var(--border-soft);
  border-radius: var(--radius-card);
  background: var(--surface-raised);
  transition: border-color 0.16s ease;
}
.usage-overview-heat:hover {
  border-color: var(--border);
}
.usage-summary-card.wide {
  grid-column: span 2;
}
.usage-summary-card {
  display: flex;
  flex-direction: column;
  justify-content: center;
  background: var(--surface-raised);
  border: 1px solid var(--border-soft);
  border-radius: var(--radius-card);
  padding: 4px 9px;
  min-width: 0;
  transition: border-color 0.16s ease, box-shadow 0.16s ease;
}
.usage-summary-card:hover {
  border-color: var(--border);
  box-shadow: 0 2px 6px var(--overlay-faint);
}
.usage-summary-label {
  color: var(--text-muted);
  font-size: var(--fs-3);
  line-height: 1.35;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.usage-summary-value {
  font-size: var(--fs-8);
  font-weight: 700;
  line-height: 1.3;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
/* 有话要说（没装 / 读失败 / 数据可能不是最新的）：说清楚，别让 0 读成
   「用得少」。 */
.usage-source-note {
  margin-top: 8px;
  color: var(--text-secondary);
  font-size: var(--fs-5);
  line-height: 1.6;
}
.usage-charts-grid {
  display: grid;
  grid-template-columns: minmax(0, 1.15fr) minmax(0, 1fr);
  gap: 10px;
  align-items: stretch;
  margin-top: 10px;
  min-width: 0;
  flex: 1 0 auto;
}
.usage-section {
  margin-top: 0;
  padding: 11px 14px;
  border: 1px solid var(--border-soft);
  border-radius: var(--radius-card);
  background: var(--surface-raised);
  min-width: 0;
  /* main 里的各段**都不许被压扁**（`flex-shrink: 0`）。 */
  flex-shrink: 0;
  transition: border-color 0.16s ease;
}
.usage-section:hover {
  border-color: var(--border);
}
.usage-trend-section {
  display: flex;
  flex-direction: column;
}
.usage-model-section {
  display: flex;
  flex-direction: column;
  flex: 1 0 auto;
}
.usage-model-section .usage-section-head {
  flex: none;
}
.usage-section-head {
  display: flex;
  align-items: center;
  gap: 10px;
  margin-bottom: 10px;
}
.usage-charts-grid .usage-section-head {
  padding-bottom: 7px;
  border-bottom: 1px solid var(--border-soft);
}
.usage-section-head h3 {
  margin: 0;
  font-size: var(--fs-subtitle);
}
.usage-section-hint {
  margin-left: auto;
  color: var(--text-muted);
  font-size: var(--fs-3);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
/* 数据来源标记：工作台与外部页签各有自己的账，不能混。 */
.usage-source-chip {
  display: inline-flex;
  align-items: center;
  padding: 0 7px;
  border: 1px solid var(--border-soft);
  border-radius: 999px;
  background: var(--surface-subtle);
  color: var(--text-secondary);
  font-size: var(--fs-5);
  line-height: 16px;
  white-space: nowrap;
}
.usage-legend {
  margin-left: auto;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  color: var(--text-secondary);
  font-size: var(--fs-5);
}
/* 热力图那一栏的标题行：**只压这一栏**——`.usage-section-head` 是「按天
   趋势」「模型用量」两段共用的，压全局会把那两段的标题也变小。 */
.usage-overview-heat .usage-section-head {
  margin-bottom: 5px;
  align-items: center;
}
.usage-overview-heat .usage-section-head h3 {
  /* **字号不许动**：全仓块标题（h2/h3）的下限是 15px
     （designAlignment.test.js「全仓没有低于 15px 的块标题」），那一条守的是
     屏幕的层级，不是这里这一行的高度——所以只压行高：15px × 1.5 的行盒让标题
     行占 22.5px，压到 1.2 是 18px。 */
  line-height: 1.2;
}
.usage-overview-heat .usage-source-chip {
  font-size: var(--fs-4);
  line-height: 14px;
  padding: 0 6px;
}
.usage-overview-heat .usage-legend {
  font-size: var(--fs-5);
}
.usage-heat-cell {
  /* 9px（之前 12px）：热力图是 7 行 × 13 列，格子每边少 3px 就省下
     21px 的整块高度（实测格子块 100px → 79px）。图例里那几枚也用同一条
     规则，跟着一起变小。 */
  width: 9px;
  height: 9px;
  border-radius: 2px;
  display: inline-block;
}
.usage-heat-blank {
  background: transparent;
}
.heat-0 {
  background: var(--overlay-faint);
}
.heat-1 {
  background: var(--heat-1);
}
.heat-2 {
  background: var(--heat-2);
}
.heat-3 {
  background: var(--heat-3);
}
.heat-4 {
  background: var(--accent);
}
.usage-heatmap {
  display: flex;
  gap: 2px;
  overflow-x: auto;
  padding-bottom: 4px;
}
.usage-heat-column {
  display: flex;
  flex-direction: column;
  gap: 2px;
}
/* 热力图 hover 明细：贴格子下方，水平中心钳在容器内（见 heatTipStyle），
   pointer-events 不挡格子。 */
.usage-heat-tip {
  position: absolute;
  z-index: 20;
  min-width: 172px;
  background: var(--surface-raised);
  border: 1px solid var(--border);
  border-radius: var(--radius-card);
  box-shadow: var(--el-box-shadow-light);
  padding: 8px 10px;
  pointer-events: none;
  font-size: var(--fs-5);
  transform: translate(-50%, 0);
  white-space: nowrap;
}
.usage-heat-tip-date {
  color: var(--text);
  font-weight: 600;
  margin-bottom: 5px;
}
.usage-heat-tip-row {
  display: flex;
  justify-content: space-between;
  gap: 12px;
  padding: 1px 0;
  color: var(--text-secondary);
}
.usage-heat-tip-value {
  color: var(--text);
  font-weight: 600;
}
.usage-trend {
  display: grid;
  grid-template-columns: max-content minmax(0, 1fr);
  column-gap: 10px;
  align-items: start;
  /* 顶部给最高刻度、右侧给旋转日期留白；底部由横轴带与卡片内边距兜住。 */
  padding: 6px 6px 0 2px;
}
.usage-trend-y {
  position: relative;
  min-width: 34px;
  height: 124px;
}
.usage-trend-y-sizer {
  display: block;
  height: 0;
  overflow: hidden;
  visibility: hidden;
  font-size: var(--fs-5);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
.usage-trend-y-label {
  position: absolute;
  right: 0;
  transform: translateY(50%);
  color: var(--text-secondary);
  font-size: var(--fs-5);
  line-height: 1;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
.usage-trend-plot {
  position: relative;
  min-width: 0;
  height: 164px;
}
.usage-trend-grids {
  position: absolute;
  inset: 0 0 40px 0;
  pointer-events: none;
}
.usage-trend-grid {
  position: absolute;
  left: 0;
  right: 0;
  border-top: 1px dashed var(--el-border-color-extra-light);
}
.usage-trend-bars {
  position: absolute;
  inset: 0 0 40px 0;
  display: flex;
  align-items: flex-end;
  gap: 2px;
}
.usage-trend-bar {
  flex: 1;
  height: 100%;
  min-width: 2px;
  display: flex;
  flex-direction: column;
  justify-content: flex-end;
  border-radius: 2px 2px 0 0;
  overflow: hidden;
}
.usage-trend-bar:hover {
  outline: 1px solid var(--border);
}
.usage-trend-seg {
  /* 外层 bar 保留完整点位槽位，实际堆叠柱体限制宽度并保持居中，
     这样少量日期不会把柱形无限横向拉宽。 */
  width: 100%;
  max-width: 14px;
  margin-inline: auto;
  display: block;
}
.usage-trend-x {
  position: absolute;
  left: 0;
  right: 0;
  bottom: 0;
  height: 40px;
}
.usage-trend-x-label {
  position: absolute;
  bottom: 14px;
  transform: translateX(-50%) rotate(-45deg);
  transform-origin: 50% 100%;
  color: var(--text-secondary);
  font-size: var(--fs-5);
  line-height: 1.2;
  white-space: nowrap;
}
/* 趋势图 hover 明细浮层：跟随光标，pointer-events 不挡柱子；
   transform 只做垂直居中（水平位置由脚本钳制，见 tipStyle）。 */
.usage-tip {
  position: absolute;
  z-index: 20;
  min-width: 200px;
  max-width: 280px;
  max-height: 138px;
  overflow-y: auto;
  background: var(--surface-raised);
  border: 1px solid var(--border);
  border-radius: var(--radius-card);
  box-shadow: var(--el-box-shadow-light);
  padding: 8px 10px;
  pointer-events: none;
  font-size: var(--fs-5);
  transform: translate(0, -50%);
}
.usage-tip-head {
  display: flex;
  justify-content: space-between;
  gap: 10px;
  color: var(--text-secondary);
  margin-bottom: 6px;
}
.usage-tip-total {
  color: var(--text);
  font-weight: 600;
  white-space: nowrap;
}
.usage-tip-row {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 2px 0;
  min-width: 0;
}
.usage-tip-chip {
  width: 8px;
  height: 8px;
  border-radius: 2px;
  flex: none;
}
.usage-tip-model {
  flex: 1;
  min-width: 0;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.usage-tip-tokens {
  font-weight: 600;
  margin-left: 8px;
}
.usage-tip-pct {
  color: var(--text-secondary);
  min-width: 44px;
  text-align: right;
}
.usage-models {
  display: flex;
  gap: 14px;
  align-items: center;
  /* 模型区按内容高度排：内部不再自带滚动，超出部分由 `.usagewin-main` 统一滚。 */
  flex: 1 1 auto;
  overflow: visible;
}
.usage-donut-wrap {
  flex: 0 0 128px;
  display: flex;
  justify-content: center;
  align-items: center;
}
.usage-donut {
  width: 128px;
  height: 128px;
}
.usage-donut circle {
  fill: none;
}
.usage-donut-total {
  fill: var(--text);
  font-size: var(--fs-10);
  font-weight: 700;
  text-anchor: middle;
}
.usage-donut-label {
  fill: var(--text-secondary);
  font-size: var(--fs-4);
  text-anchor: middle;
}
.usage-model-list {
  flex: 1;
  min-width: 0;
  /* 列表**全部展示**，不出内部纵向滚动条（2026-10-25 用户要求）。 */
  margin-bottom: 0;
}
.usage-model-row {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 4px 2px;
  border-bottom: 1px solid var(--border-soft);
  font-size: var(--fs-4);
  font-variant-numeric: tabular-nums;
}
.usage-model-row:last-child {
  border-bottom: none;
}
.usage-model-rank {
  flex: 0 0 24px;
  color: var(--text-muted);
  font-size: var(--fs-3);
  font-weight: 500;
  font-variant-numeric: tabular-nums;
  text-align: center;
}
.usage-model-name {
  flex: 1;
  min-width: 0;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.usage-model-provider {
  color: var(--text-muted);
  font-size: var(--fs-3);
  max-width: 28%;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.usage-model-tokens {
  font-weight: 600;
  min-width: 52px;
  text-align: right;
}
.usage-model-percent {
  color: var(--text-secondary);
  min-width: 52px;
  text-align: right;
}
@container (max-width: 799px) {
  .usage-charts-grid {
    grid-template-columns: minmax(0, 1fr);
  }
}
@container (max-width: 639px) {
  .usage-overview {
    grid-template-columns: minmax(0, 1fr);
  }
  .usage-models {
    flex-direction: column;
    align-items: stretch;
  }
}
@media (prefers-reduced-motion: reduce) {
  .usage-summary-card,
  .usage-overview-heat,
  .usage-section {
    transition: none;
  }
}
</style>
