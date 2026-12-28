<script setup>
import { FolderOpen, History, Trash2 } from '@lucide/vue';

defineProps({
  history: { type: Array, required: true },
  busy: Boolean,
});
const emit = defineEmits(['open-folder', 'clear']);
const dateTime = new Intl.DateTimeFormat('zh-CN', { dateStyle: 'medium', timeStyle: 'short' });
</script>

<template>
  <div v-if="!history.length" class="lan-history-empty">
    <History :size="24" aria-hidden="true" />
    <span>暂时没有传输记录。</span>
  </div>
  <template v-else>
    <div class="lan-history-scroll">
      <table class="lan-history" aria-label="本机传输历史">
        <thead><tr><th scope="col">方向</th><th scope="col">设备</th><th scope="col">文件名</th><th scope="col">完成时间</th></tr></thead>
        <tbody>
          <tr v-for="entry in history" :key="entry.id">
            <td><span class="lan-direction" :class="entry.direction">{{ entry.direction === 'received' ? '我收到' : '我发出' }}</span></td>
            <td class="lan-device-cell">{{ entry.device }}</td>
            <td>
              <ul><li v-for="(file, index) in entry.files" :key="index">{{ file }}</li></ul>
              <el-button
                v-if="entry.direction === 'received'" link type="primary" size="small" :icon="FolderOpen"
                :disabled="busy" @click="emit('open-folder', entry.id)"
              >打开所在文件夹</el-button>
            </td>
            <td class="lan-time-cell">
              <span>{{ dateTime.format(entry.finished_at) }}</span>
              <span class="lan-h-state" :class="{ 'is-warn': entry.partial }">{{ entry.partial ? '部分完成' : entry.direction === 'received' ? '已保存' : '已送达' }}</span>
            </td>
          </tr>
        </tbody>
      </table>
    </div>
    <div class="lan-history-actions">
      <el-button size="small" :icon="Trash2" :disabled="busy" @click="emit('clear')">清除历史</el-button>
    </div>
  </template>
</template>

<style scoped>
.lan-history-empty { display: grid; place-items: center; gap: 6px; padding: 28px 16px; color: var(--text-muted); font-size: var(--fs-3); }
.lan-history-scroll { max-height: 55vh; overflow: auto; border: 1px solid var(--border); border-radius: var(--radius-card); }
.lan-history { width: 100%; border-collapse: collapse; font-size: var(--fs-3); overflow-wrap: anywhere; }
.lan-history th { position: sticky; top: 0; background: var(--surface-sunken); color: var(--text-secondary); font-weight: 600; font-size: var(--fs-2); }
.lan-history :is(th, td) { padding: 9px 10px; text-align: start; vertical-align: top; }
.lan-history td { border-top: 1px solid var(--border-soft); }
.lan-history tbody tr:hover { background: var(--overlay-faint); }
.lan-history ul { margin: 0; padding: 0; list-style: none; }
.lan-history td .el-button { white-space: normal; height: auto; text-align: start; margin-top: 3px; }
.lan-device-cell { font-weight: 500; }
.lan-time-cell { display: grid; gap: 3px; font-variant-numeric: tabular-nums; font-size: var(--fs-2); color: var(--text-secondary); white-space: nowrap; }
.lan-direction, .lan-h-state { display: inline-block; justify-self: start; white-space: nowrap; padding: 1px 7px; border-radius: 999px; font-size: var(--fs-1); }
.lan-direction { color: var(--accent-strong); background: var(--accent-fill); }
.lan-direction.received { color: var(--success-strong); background: var(--success-fill); }
.lan-h-state { color: var(--success-strong); background: var(--success-fill); }
.lan-h-state.is-warn { color: var(--warning); background: var(--warning-fill); }
.lan-history-actions { display: flex; justify-content: end; margin-top: 12px; }
</style>
