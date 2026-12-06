<script setup>
// 外部页签底部的「来源覆盖」条：本机到底读得到哪些来源、各是什么精度。
//
// 这不是装饰：Gemini 只有额度、Copilot 没有本机数据、Claude 未安装（或已装但
// 未接入）都必须写出来，合计才不会看起来像「所有工具都统计到了」。状态码由
// Rust 给，中文映射与展示留在这里。
import { computed } from 'vue';
import { InfoFilled } from '@element-plus/icons-vue';
import { normalizeCoverage } from './usage.js';

const COVERAGE_TIP =
  '按启动入口统计，每条会话只计一次。仅标为「精确」的来源计入统计，其余或未列出的来源未计入。';

const props = defineProps({
  items: { type: Array, default: () => [] },
});

const rows = computed(() => normalizeCoverage(props.items));
const missing = computed(() => rows.value.filter((row) => row.status !== 'exact'));
</script>

<template>
  <section v-if="rows.length" class="usage-coverage" aria-label="来源覆盖">
    <div class="usage-coverage-head">
      <span class="usage-coverage-title">来源覆盖</span>
      <el-tooltip placement="bottom-start" :show-after="80" :content="COVERAGE_TIP">
        <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="COVERAGE_TIP"><InfoFilled /></el-icon>
      </el-tooltip>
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
        <span v-if="row.detail" class="usage-coverage-detail">{{ row.detail }}</span>
      </li>
    </ul>
    <p v-if="missing.length" class="usage-coverage-missing">
      缺口：{{ missing.map((row) => `${row.label} ${row.statusLabel}`).join('、') }}
    </p>
  </section>
</template>

<style scoped>
.usage-coverage {
  margin-top: 12px;
  padding-top: 8px;
  border-top: 1px solid var(--el-border-color-extra-light);
}
.usage-coverage-head {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  margin-bottom: 6px;
}
.usage-coverage-title {
  font-size: var(--fs-5);
  font-weight: 600;
}
.usage-coverage-list {
  display: flex;
  flex-wrap: wrap;
  gap: 4px 14px;
  margin: 0;
  padding: 0;
  list-style: none;
}
.usage-coverage-item {
  display: inline-flex;
  align-items: baseline;
  flex-wrap: wrap;
  gap: 2px 6px;
  min-width: 0;
  font-size: var(--fs-5);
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
  margin: 6px 0 0;
  color: var(--text-secondary);
  font-size: var(--fs-5);
  line-height: 1.6;
}
</style>
