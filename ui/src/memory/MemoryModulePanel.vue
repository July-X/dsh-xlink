<script setup>
import { computed, onMounted, onUnmounted } from 'vue';
import { InfoFilled } from '@element-plus/icons-vue';
import { mcodeExperience } from '../kernel/experience.js';
import { globalBusy } from '../shell/loading.js';
import { memoryPool, poolTarget, refreshMemoryPool, resetMemoryPool, requestPoolTarget, confirmPoolTarget, cancelPoolTarget } from './pool.js';

const targets = computed(() => [
  { key: 'dsh', label: 'DeepSeek', brand: 'deepseek-wordmark' },
  ...(mcodeExperience.value ? [{ key: 'mcode', label: 'MiniMax', brand: 'minimax-wordmark' }] : []),
]);
const tip = '审核通过的记忆会被已开启的工作台自动引用（通用偏好跨项目，项目记忆仅限当前项目）。关闭开关不会删除已有记录，只停止后续对话使用；显示「沿用旧设置」时，关闭再开启即可切到新规则。';
function targetText(key) {
  if (memoryPool.error || poolTarget(key)?.warning) return '状态未知';
  if (!poolTarget(key)) return '读取中';
  if (key === 'mcode' && !memoryPool.status?.sources?.some(item => item.label === 'MiniMax')) return '未配置实例';
  if (key === 'dsh' && poolTarget(key).effective) {
    if (memoryPool.dshConnection === 'unknown') return '状态未知';
    if (memoryPool.dshConnection === 'missing') return '待连接插件';
    if (memoryPool.dshConnection === 'restart' || memoryPool.connectionNote) return '需重启生效';
  }
  if (poolTarget(key).pool_enabled) return '已启用';
  return poolTarget(key).effective ? '沿用旧设置' : '未启用';
}
function targetStateClass(key) {
  const t = targetText(key);
  if (t === '已启用') return 'is-on';
  if (t === '待连接插件' || t === '需重启生效' || t === '状态未知') return 'is-warn';
  return '';
}
function unavailable(key) {
  return globalBusy.value || memoryPool.busy || !!memoryPool.changing || !!memoryPool.error || !poolTarget(key)
    || (!memoryPool.status?.pair_key && !poolTarget(key)?.effective)
    || (key === 'mcode' && !memoryPool.status?.sources?.some(item => item.label === 'MiniMax'));
}
onMounted(refreshMemoryPool);
onUnmounted(resetMemoryPool);
</script>

<template>
  <div class="memory-module">
    <div class="memory-module__usage">
      <span class="memory-module__label">启用记忆</span>
      <span v-for="target in targets" :key="target.key" class="memory-target">
        <span :class="['memory-target__name', target.brand]">{{ target.label }}</span>
        <span class="memory-target__state" :class="targetStateClass(target.key)">{{ targetText(target.key) }}</span>
        <el-switch :model-value="!!poolTarget(target.key)?.effective" size="small"
          :loading="memoryPool.changing === target.key" :disabled="unavailable(target.key)"
          :aria-label="`为 ${target.label} 启用记忆`" @change="enabled => requestPoolTarget(target.key, enabled)" />

      </span>
      <el-tooltip placement="bottom-start" :show-after="80" :content="tip">
        <el-icon class="head-tip-icon" tabindex="0" :aria-label="tip"><InfoFilled /></el-icon>
      </el-tooltip>
      <el-button v-if="memoryPool.error || memoryPool.status?.warning" text :disabled="memoryPool.busy || !!memoryPool.changing" @click="refreshMemoryPool">刷新状态</el-button>
    </div>
    <p v-if="memoryPool.error || memoryPool.status?.warning" class="memory-note" role="status">{{ memoryPool.error || memoryPool.status.warning }}</p>
    <p v-if="memoryPool.connectionNote" class="memory-note" role="status">{{ memoryPool.connectionNote }}</p>
    <p v-for="target in memoryPool.targets.filter(item => item.warning)" :key="target.target" class="memory-note" role="status">{{ target.warning }}</p>
    <el-dialog :model-value="!!memoryPool.confirmation" :title="`为 ${memoryPool.confirmation?.target === 'mcode' ? 'MiniMax' : 'DeepSeek'} 开启记忆`" width="min(620px, 92vw)" append-to-body :close-on-click-modal="false" @update:model-value="open => !open && cancelPoolTarget()">
      <p>开启后，{{ memoryPool.confirmation?.target === 'mcode' ? 'MiniMax' : 'DeepSeek' }} 对话时会自动引用已审核的记忆（通用偏好跨项目，项目记忆仅限当前项目），引用内容会随对话发送给模型。</p>
      <p v-if="memoryPool.confirmation?.target !== 'mcode'">同时会开启对话自动提炼，提炼内容需经你审核后才生效。</p>
      <p>原有记录不会被移动或删除；首次开启后需重启工作台生效。</p>
      <template #footer>
        <el-button @click="cancelPoolTarget">取消</el-button>
        <el-button type="primary" :disabled="globalBusy || memoryPool.busy || !!memoryPool.changing" @click="confirmPoolTarget">确认并启用</el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.memory-module { flex: none; }
.memory-module__usage {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 10px 14px;
  padding: 9px 14px;
  border: 1px solid var(--border);
  border-radius: var(--radius-card);
  background: var(--surface);
  box-shadow: var(--shadow-card);
}
.memory-target {
  display: inline-flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  padding: 3px 10px;
  border: 1px solid var(--border-soft);
  border-radius: 999px;
  background: var(--surface-sunken);
}
.memory-module__label, .memory-target__state { color: var(--text-secondary); font-size: var(--fs-4); }
.memory-module__label { font-weight: 500; }
.memory-target__state.is-on { color: var(--success-strong); font-weight: 500; }
.memory-target__state.is-warn { color: var(--warning); }
.memory-target__name { font-size: var(--fs-5); font-weight: 500; }
</style>
