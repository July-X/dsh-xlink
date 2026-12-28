<script setup>
import { ArrowDownLeft, ArrowUpRight, Download, FolderOpen, X } from '@lucide/vue';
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
const running = (t) => t.state === 'waiting' || t.state === 'running';
const percent = (t) => (t.total > 0 ? Math.min(100, Math.floor((100 * t.bytes) / t.total)) : 0);
const tone = (state) => ({
  running: 'is-active', waiting: 'is-warn', delivered: 'is-ok', saved: 'is-ok',
  partial: 'is-warn', unconfirmed: 'is-warn', failed: 'is-err',
})[state] ?? '';
</script>

<template>
  <details class="lan-activity" open>
    <summary>
      <span class="lan-act-title"><Download :size="15" aria-hidden="true" /> 传输进度</span>
      <span class="lan-act-count">{{ transfers.length }}</span>
    </summary>
    <ul class="lan-activity-list">
      <li v-for="transfer in transfers" :key="transfer.id" class="lan-tx" :class="tone(transfer.state)">
        <div class="lan-tx-head">
          <span class="lan-tx-dir">
            <ArrowUpRight v-if="transfer.direction === 'sent'" :size="13" aria-hidden="true" />
            <ArrowDownLeft v-else :size="13" aria-hidden="true" />
          </span>
          <h3>{{ directions[transfer.direction] }}设备 {{ transfer.device }}</h3>
          <span class="lan-tx-state" role="status">
            {{ stateLabels[transfer.state] ?? transfer.state }}
            <strong v-if="transfer.state === 'running' && transfer.total > 0">{{ percent(transfer) }}%</strong>
          </span>
        </div>
        <div
          v-if="transfer.state === 'running'" class="lan-bar" role="progressbar"
          :aria-valuenow="transfer.total > 0 ? percent(transfer) : undefined" aria-valuemin="0" aria-valuemax="100"
          :aria-label="`设备 ${transfer.device} 的传输进度`"
        >
          <span class="lan-bar__fill" :class="{ 'is-indet': !(transfer.total > 0) }" :style="transfer.total > 0 ? { width: `${percent(transfer)}%` } : undefined" />
        </div>
        <div class="lan-tx-foot">
          <span class="lan-tx-bytes">{{ formatBytes(transfer.bytes) }} / {{ formatBytes(transfer.total) }}</span>
          <el-button
            v-if="running(transfer)" size="small" text :icon="X" :disabled="busy"
            :aria-label="`取消与设备 ${transfer.device} 的传输`" @click="emit('cancel', transfer.id)"
          >取消传输</el-button>
          <el-button
            v-if="transfer.folder" size="small" link type="primary" :icon="FolderOpen" :disabled="busy"
            :aria-label="`打开设备 ${transfer.device} 发来的文件所在目录`"
            @click="emit('open-folder', transfer.id)"
          >打开所在目录</el-button>
        </div>
        <p v-if="transfer.message" class="lan-tx-msg">{{ transfer.message }}</p>
        <p v-if="transfer.state === 'unconfirmed'" class="lan-tx-msg is-warn">请先在接收端核实，不要直接重发。</p>
      </li>
    </ul>
  </details>
</template>

<style scoped>
.lan-activity { padding: 12px; border: 1px solid var(--border); border-radius: var(--radius-card); background: var(--surface); box-shadow: var(--shadow-card); }
.lan-activity summary { display: flex; align-items: center; justify-content: space-between; cursor: pointer; list-style: none; font-size: var(--fs-4); font-weight: 600; }
.lan-activity summary::-webkit-details-marker { display: none; }
.lan-act-title { display: inline-flex; align-items: center; gap: 6px; }
.lan-act-count { padding: 1px 7px; border-radius: 999px; background: var(--accent-fill); color: var(--accent-strong); font-size: var(--fs-2); font-variant-numeric: tabular-nums; }
.lan-activity-list { margin: 10px 0 0; padding: 0; list-style: none; display: grid; gap: 8px; }
.lan-tx { display: grid; gap: 6px; padding: 10px; border: 1px solid var(--border-soft); border-radius: var(--radius-control); background: var(--surface-sunken); }
.lan-tx-head, .lan-tx-foot { display: flex; align-items: center; gap: 8px; }
.lan-tx-dir { display: grid; place-items: center; width: 22px; height: 22px; border-radius: 50%; background: var(--accent-fill); color: var(--accent-strong); flex: none; }
.lan-tx h3 { margin: 0; flex: 1; min-width: 0; font-size: var(--fs-3); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.lan-tx-state { flex: none; display: inline-flex; align-items: center; gap: 5px; padding: 1px 7px; border-radius: 999px; background: var(--surface); color: var(--text-secondary); font-size: var(--fs-1); }
.lan-tx-state strong { color: var(--accent); font-variant-numeric: tabular-nums; }
.lan-tx.is-ok .lan-tx-state { background: var(--success-fill); color: var(--success-strong); }
.lan-tx.is-warn .lan-tx-state { background: var(--warning-fill); color: var(--warning); }
.lan-tx.is-err .lan-tx-state { background: var(--danger-fill); color: var(--danger-strong); }
.lan-bar { height: 6px; border-radius: 999px; background: var(--surface); overflow: hidden; }
.lan-bar__fill { display: block; height: 100%; border-radius: 999px; background: var(--accent); transition: width 220ms cubic-bezier(.2, .8, .2, 1); }
.lan-bar__fill.is-indet { width: 40%; animation: lan-indet 1.2s ease-in-out infinite; }
@keyframes lan-indet {
  from { transform: translateX(-100%); }
  to { transform: translateX(250%); }
}
.lan-tx-bytes { flex: 1; font-family: var(--font-mono); font-size: var(--fs-2); color: var(--text-muted); font-variant-numeric: tabular-nums; }
.lan-tx-msg { margin: 0; font-size: var(--fs-2); color: var(--text-secondary); line-height: 1.45; }
.lan-tx-msg.is-warn { color: var(--warning); }
@media (prefers-reduced-motion: reduce) {
  .lan-bar__fill { transition: none; animation: none; }
}
</style>
