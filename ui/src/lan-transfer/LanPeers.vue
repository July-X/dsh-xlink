<script setup>
import { computed, onBeforeUnmount, onMounted, shallowRef } from 'vue';
import { listenFileDrop } from '../shell/bridge.js';
import { formatActionError } from '../shell/notify.js';

const props = defineProps({
  peers: { type: Array, required: true },
  onlinePeers: { type: Array, required: true },
  networkReady: Boolean,
  busy: Boolean,
  addPeer: { type: Function, required: true },
});
const emit = defineEmits(['remove', 'pick', 'drop', 'drag']);
const cards = shallowRef(null);
const code = shallowRef('');
const search = shallowRef('');
const hover = shallowRef('');
const dropError = shallowRef('');
const dragging = shallowRef(false);
let targets = [];
let unlisten;
let active = false;

const matchingPeers = computed(() => {
  const query = search.value.trim().toLowerCase();
  return props.peers.filter(({ device, ip }) => device.toLowerCase().includes(query) || ip?.includes(query));
});

async function add() {
  const entered = code.value;
  if (!props.busy && props.networkReady && entered.trim() && await props.addPeer(entered.trim()) && code.value === entered) {
    code.value = '';
  }
}

function hit(position) {
  if (!position) return;
  const x = position.x / window.devicePixelRatio;
  const y = position.y / window.devicePixelRatio;
  const surface = document.elementFromPoint(x, y)?.closest('[data-lan-peer]');
  return targets.find(({ card, bounds }) => card === surface &&
    x >= bounds.left && x < bounds.right && y >= bounds.top && y < bounds.bottom)?.peer;
}

function endDrag() {
  dragging.value = false;
  emit('drag', false);
  targets = [];
  hover.value = '';
}

function onFileDrop({ type, position, paths }) {
  if (!active) return;
  if (type === 'enter') {
    dragging.value = true;
    emit('drag', true);
    // 同一卡片必须同时命中拖入时的位置和放下时的 DOM，滚动或重排不能把文件转给邻卡。
    targets = Array.from(cards.value?.querySelectorAll('[data-lan-peer]') ?? [], (card) => ({
      card, bounds: card.getBoundingClientRect(), peer: card.dataset.lanPeer,
    }));
  }
  if (type === 'leave') {
    endDrag();
    return;
  }
  const peer = hit(position);
  const online = props.networkReady && props.peers.some(({ id, ip }) => id === peer && ip) &&
    props.onlinePeers.some(({ id, ip }) => id === peer && ip);
  if (type === 'drop') {
    endDrag();
    dropError.value = '';
    if (!paths?.length) return;
    if (!peer) dropError.value = '未发送：请将文件直接放到目标设备卡片上。';
    else if (!online) dropError.value = '未发送：目标设备已离线或网络不可用。';
    else if (props.busy) dropError.value = '未发送：请等待当前操作完成后再拖放。';
    else emit('drop', peer, paths);
  } else {
    hover.value = online && !props.busy ? peer : '';
  }
}

onMounted(async () => {
  active = true;
  try {
    unlisten = await listenFileDrop(onFileDrop);
    if (!active) unlisten();
  } catch (error) {
    if (active) dropError.value = formatActionError('无法启用原生文件拖放', error, '可继续使用「选文件发送」');
  }
});
onBeforeUnmount(() => {
  active = false;
  unlisten?.();
});
</script>

<template>
  <section class="card lan-peers" aria-labelledby="lan-peers-heading">
    <h2 id="lan-peers-heading">已配对设备</h2>
    <form class="lan-controls" @submit.prevent="add">
      <label for="lan-peer-code">配对码</label>
      <el-input id="lan-peer-code" v-model="code" autocomplete="off" placeholder="粘贴对端的配对码" />
      <el-button native-type="submit" :disabled="busy || !networkReady || !code.trim()">添加设备</el-button>
    </form>
    <div class="lan-controls">
      <label for="lan-peer-search">筛选设备</label>
      <el-input
        id="lan-peer-search" v-model="search" placeholder="输入设备编号或 IP 片段"
        :disabled="dragging" clearable
      />
    </div>
    <p>将普通文件拖到在线设备卡片上，或使用「选文件发送」。</p>
    <p v-if="dropError" class="lan-drop-error" role="alert">{{ dropError }}</p>
    <p v-if="!matchingPeers.length">{{ peers.length ? '没有符合筛选条件的设备' : '还没有配对设备' }}</p>
    <ul ref="cards" class="lan-peer-grid">
      <li v-for="peer in matchingPeers" :key="peer.id" :data-lan-peer="peer.id" :class="{ target: hover === peer.id }">
        <h3>设备 {{ peer.device }}</h3>
        <p>{{ peer.ip ? `在线 · ${peer.ip}` : '离线或未开启接收' }}</p>
        <div class="lan-controls">
          <el-button
            :disabled="busy || !networkReady || !peer.ip" :aria-label="`向设备 ${peer.device} 选文件发送`"
            @click="emit('pick', peer.id)"
          >选文件发送</el-button>
          <el-button link :disabled="busy" :aria-label="`移除设备 ${peer.device}`" @click="emit('remove', peer.id)">移除</el-button>
        </div>
      </li>
    </ul>
  </section>
</template>

<style scoped>
.lan-peers { display: grid; gap: 8px; }
.lan-peers :is(h2, h3, p) { margin: 0; }
.lan-controls { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
.lan-controls .el-input { width: min(100%, 22rem); }
.lan-controls .el-button + .el-button { margin-inline-start: 0; }
.lan-peer-grid {
  list-style: none;
  margin: 0;
  padding: 0;
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 15rem), 1fr));
  gap: 8px;
}
.lan-peer-grid li {
  padding: 12px;
  display: grid;
  gap: 8px;
  border: 1px solid var(--el-border-color);
  border-radius: var(--el-border-radius-base);
}
.lan-peer-grid li.target {
  outline: 2px solid var(--el-color-primary);
  outline-offset: -2px;
  background: var(--el-color-primary-light-9);
}
.lan-drop-error { color: var(--danger-strong); }
</style>
