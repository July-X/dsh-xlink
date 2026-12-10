<script setup>
import { formatBytes } from '../shell/labels.js';

defineProps({
  transfers: { type: Array, required: true },
  history: { type: Array, required: true },
  busy: Boolean,
});
const emit = defineEmits(['cancel', 'open-folder', 'clear-history']);
const stateLabels = {
  waiting: '等待确认', running: '传输中', delivered: '已送达', saved: '已保存', partial: '部分完成',
  unconfirmed: '未确认送达', failed: '传输失败', canceled: '已取消',
};
const directions = { sent: '发送给', received: '接收自' };
const dateTime = new Intl.DateTimeFormat('zh-CN', { dateStyle: 'medium', timeStyle: 'short' });
function running(transfer) {
  return transfer.state === 'waiting' || transfer.state === 'running';
}
</script>

<template>
  <details class="card lan-activity" open>
    <summary>传输进度（{{ transfers.length }}）</summary>
    <p v-if="!transfers.length">暂时没有传输任务。</p>
    <ul v-else class="lan-activity-list">
      <li v-for="transfer in transfers" :key="transfer.id">
        <h3>{{ directions[transfer.direction] }}设备 {{ transfer.device }}</h3>
        <p role="status">{{ stateLabels[transfer.state] ?? transfer.state }}</p>
        <progress
          v-if="transfer.state === 'running'" :value="transfer.total > 0 ? transfer.bytes : undefined"
          :max="transfer.total || 1" :aria-label="`设备 ${transfer.device} 的传输进度`"
        />
        <p>{{ formatBytes(transfer.bytes) }} / {{ formatBytes(transfer.total) }}</p>
        <p v-if="transfer.message">{{ transfer.message }}</p>
        <p v-if="transfer.state === 'unconfirmed'">请先在接收端核实，不要直接重发。</p>
        <el-button
          v-if="running(transfer)" :disabled="busy" :aria-label="`取消与设备 ${transfer.device} 的传输`"
          @click="emit('cancel', transfer.id)"
        >取消传输</el-button>
      </li>
    </ul>
  </details>

  <section class="card lan-activity" aria-labelledby="lan-history-heading">
    <h2 id="lan-history-heading">本机传输历史</h2>
    <p v-if="!history.length">暂时没有传输记录。</p>
    <template v-else>
      <el-button :disabled="busy" @click="emit('clear-history')">清除历史</el-button>
      <ul class="lan-activity-list">
        <li v-for="entry in history" :key="entry.id">
          <h3>{{ directions[entry.direction] }}设备 {{ entry.device }}</h3>
          <p>{{ dateTime.format(entry.finished_at) }} · {{ entry.partial ? '部分完成' : entry.direction === 'received' ? '已保存' : '已送达' }}</p>
          <ul><li v-for="(file, index) in entry.files" :key="index">{{ file }}</li></ul>
          <el-button
            v-if="entry.direction === 'received'" :disabled="busy" @click="emit('open-folder', entry.id)"
          >打开所在文件夹</el-button>
        </li>
      </ul>
    </template>
  </section>
</template>

<style scoped>
.lan-activity :is(h2, h3) { margin: 0 0 8px; }
.lan-activity p { margin: 4px 0 8px; }
.lan-activity ul { margin: 4px 0 8px; padding-inline-start: 1.25rem; }
.lan-activity summary { cursor: pointer; font-weight: 600; }
.lan-activity .lan-activity-list { padding-inline-start: 0; list-style: none; }
.lan-activity-list > li { margin-top: 8px; padding-top: 8px; border-top: 1px solid var(--el-border-color); }
.lan-activity progress { width: min(100%, 22rem); accent-color: var(--el-color-primary); }
</style>
