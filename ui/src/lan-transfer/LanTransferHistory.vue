<script setup>
import { FolderOpen, Trash2 } from '@lucide/vue';

defineProps({
  history: { type: Array, required: true },
  busy: Boolean,
});
const emit = defineEmits(['open-folder', 'clear']);
const dateTime = new Intl.DateTimeFormat('zh-CN', { dateStyle: 'medium', timeStyle: 'short' });
</script>

<template>
  <p v-if="!history.length">暂时没有传输记录。</p>
  <template v-else>
    <div class="lan-history-scroll">
      <table class="lan-history" aria-label="本机传输历史">
        <thead><tr><th scope="col">方向</th><th scope="col">设备</th><th scope="col">文件名</th><th scope="col">完成时间</th></tr></thead>
        <tbody>
          <tr v-for="entry in history" :key="entry.id">
            <td><span class="lan-direction" :class="entry.direction">{{ entry.direction === 'received' ? '我收到' : '我发出' }}</span></td>
            <td>{{ entry.device }}</td>
            <td>
              <ul><li v-for="(file, index) in entry.files" :key="index">{{ file }}</li></ul>
              <el-button
                v-if="entry.direction === 'received'" link type="primary" :icon="FolderOpen"
                :disabled="busy" @click="emit('open-folder', entry.id)"
              >打开所在文件夹</el-button>
            </td>
            <td>{{ dateTime.format(entry.finished_at) }}<br>{{ entry.partial ? '部分完成' : entry.direction === 'received' ? '已保存' : '已送达' }}</td>
          </tr>
        </tbody>
      </table>
    </div>
    <div class="lan-history-actions">
      <el-button :icon="Trash2" :disabled="busy" @click="emit('clear')">清除历史</el-button>
    </div>
  </template>
</template>

<style scoped>
.lan-history-scroll { max-height: 55vh; overflow: auto; border: 1px solid var(--border); border-radius: 9px; }
.lan-history { width: 100%; border-collapse: collapse; font-size: 13px; overflow-wrap: anywhere; }
.lan-history th { background: var(--surface-sunken); color: var(--text-secondary); font-weight: 600; }
.lan-history :is(th, td) { padding: 8px; text-align: start; vertical-align: top; }
.lan-history td { border-top: 1px solid var(--border); }
.lan-history ul { margin: 0; padding: 0; list-style: none; }
.lan-history td .el-button { white-space: normal; height: auto; text-align: start; margin-top: 4px; }
.lan-direction { display: inline-block; white-space: nowrap; padding: 2px 5px; border-radius: 5px; color: var(--accent-strong); background: var(--accent-fill); }
.lan-direction.received { color: var(--success-strong); background: var(--success-fill); }
.lan-history-actions { display: flex; justify-content: end; margin-top: 12px; }
</style>
