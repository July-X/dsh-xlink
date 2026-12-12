<script setup>
import { Download, FolderOpen, X } from '@lucide/vue';
import { formatBytes } from '../shell/labels.js';

defineProps({
  transfers: { type: Array, required: true },
  busy: Boolean,
});
const emit = defineEmits(['cancel', 'open-folder']);
const stateLabels = {
  waiting: '等待确认', running: '传输中', delivered: '已送达', saved: '已保存', partial: '部分完成',
  unconfirmed: '未确认送达', failed: '传输失败', canceled: '已取消',
};
const directions = { sent: '发送给', received: '接收自' };
function running(transfer) {
  return transfer.state === 'waiting' || transfer.state === 'running';
}
</script>

<template>
  <details class="lan-activity" open>
    <summary><Download :size="16" aria-hidden="true" /> 传输进度（{{ transfers.length }}）</summary>
    <ul class="lan-activity-list">
      <li v-for="transfer in transfers" :key="transfer.id">
        <h3>{{ directions[transfer.direction] }}设备 {{ transfer.device }}</h3>
        <p class="lan-transfer-state" role="status">
          {{ stateLabels[transfer.state] ?? transfer.state }}
          <strong v-if="transfer.state === 'running' && transfer.total > 0">{{ Math.floor(100 * transfer.bytes / transfer.total) }}%</strong>
        </p>
        <progress
          v-if="transfer.state === 'running'" :value="transfer.total > 0 ? transfer.bytes : undefined"
          :max="transfer.total || 1" :aria-label="`设备 ${transfer.device} 的传输进度`"
        />
        <p>{{ formatBytes(transfer.bytes) }} / {{ formatBytes(transfer.total) }}</p>
        <p v-if="transfer.message">{{ transfer.message }}</p>
        <p v-if="transfer.state === 'unconfirmed'">请先在接收端核实，不要直接重发。</p>
        <el-button
          v-if="running(transfer)" :icon="X" :disabled="busy"
          :aria-label="`取消与设备 ${transfer.device} 的传输`" @click="emit('cancel', transfer.id)"
        >取消传输</el-button>
        <el-button
          v-if="transfer.folder" link type="primary" :icon="FolderOpen" :disabled="busy"
          :aria-label="`打开设备 ${transfer.device} 发来的文件所在目录`"
          @click="emit('open-folder', transfer.id)"
        >打开所在目录</el-button>
      </li>
    </ul>
  </details>
</template>

<style scoped>
.lan-activity { padding: 16px; border: 1px solid var(--border); border-radius: 13px; background: var(--surface); }
.lan-activity summary { cursor: pointer; font-size: 15px; font-weight: 600; }
.lan-activity summary svg { vertical-align: -3px; }
.lan-activity-list { margin: 0; padding: 0; list-style: none; }
.lan-activity-list > li { display: grid; justify-items: start; gap: 6px; margin-top: 12px; padding-top: 10px; border-top: 1px solid var(--border); }
.lan-activity-list :is(h3, p) { margin: 0; font-size: 13px; }
.lan-activity-list p { color: var(--text-secondary); }
.lan-transfer-state { display: flex; align-items: center; justify-content: space-between; gap: 8px; width: 100%; }
.lan-transfer-state strong { color: var(--accent); font-size: 22px; font-variant-numeric: tabular-nums; }
.lan-activity progress { width: 100%; height: 8px; accent-color: var(--accent); }
</style>
