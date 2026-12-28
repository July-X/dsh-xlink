<script setup>
import { computed, onBeforeUnmount, onMounted, shallowRef } from 'vue';
import { Monitor, Search, Upload } from '@lucide/vue';
import { listenFileDrop } from '../shell/bridge.js';
import { formatActionError } from '../shell/notify.js';

const props = defineProps({
  peers: { type: Array, required: true },
  onlinePeers: { type: Array, required: true },
  networkReady: Boolean,
  busy: Boolean,
});
const emit = defineEmits(['network', 'pick', 'drop', 'drag']);
const cards = shallowRef(null);
const search = defineModel('search', { type: String, required: true });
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
  <section class="lan-peers" aria-label="附近设备">
    <div class="lan-peer-toolbar">
      <el-input
        id="lan-peer-search" v-model="search" :prefix-icon="Search" placeholder="按设备名称或 IP 筛选"
        aria-label="按设备名称或 IP 筛选" aria-controls="lan-peer-list" :disabled="dragging" clearable
      />
    </div>
    <div class="lan-board">
      <div v-if="!matchingPeers.length" class="lan-empty" role="status">
        <Monitor :size="28" aria-hidden="true" />
        <strong>{{ peers.length ? '没有符合筛选条件的设备' : networkReady ? '正在查找附近设备' : '未连接到用于传输的网卡' }}</strong>
        <span v-if="peers.length">试试其他设备名称或 IP。</span>
        <span v-else-if="networkReady">让对方在 Dsh-Xlink 点「开启接收」。两台设备须在同一局域网。</span>
        <el-button v-else link type="primary" @click="emit('network')">选择局域网网卡</el-button>
      </div>
      <ul id="lan-peer-list" ref="cards" v-show="matchingPeers.length" class="lan-peer-grid">
        <li v-for="peer in matchingPeers" :key="peer.id" class="lan-peer">
          <button
            type="button" class="lan-device" :data-lan-peer="peer.id"
            :class="{ target: hover === peer.id, offline: !networkReady || !peer.ip }"
            :disabled="busy || !networkReady || !peer.ip" :aria-label="`向设备 ${peer.device} 选文件发送`"
            @click="emit('pick', peer.id)"
          >
            <Monitor :size="27" aria-hidden="true" />
            <strong>{{ peer.device }}</strong>
            <span>{{ networkReady && peer.ip ? peer.ip : '暂不可接收' }}</span>
            <span v-if="peer.device_id && peer.device_id !== peer.device">{{ peer.device_id }}</span>
            <span class="lan-send"><Upload v-if="hover === peer.id" :size="12" aria-hidden="true" />{{ hover === peer.id ? '松手发邀请' : '选文件发送' }}</span>
          </button>
        </li>
      </ul>
    </div>
    <p v-if="dropError" class="lan-drop-error" role="alert">{{ dropError }}</p>
  </section>
</template>

<style scoped>
.lan-peers { display: grid; gap: 12px; min-width: 0; container-type: inline-size; }
.lan-peer-toolbar { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
.lan-peer-toolbar .el-input { width: min(100%, 290px); }
.lan-board {
  display: grid; align-items: center; min-width: 0; min-height: 360px;
  border: 1px solid var(--border); border-radius: var(--radius-card);
  background: radial-gradient(circle, color-mix(in srgb, var(--accent) 30%, var(--surface)) 1px, transparent 1px) 0 0 / 24px 24px, var(--surface);
}
.lan-empty { display: grid; justify-items: center; gap: 8px; padding: 20px; text-align: center; color: var(--text-secondary); }
.lan-empty svg { color: var(--accent); }
.lan-empty strong { color: var(--text); font-size: var(--fs-6); }
.lan-peer-grid {
  list-style: none; margin: 0; padding: 26px 12px;
  display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 140px), 1fr));
  align-items: start; gap: 16px 6px;
}
.lan-peer {
  display: grid; justify-items: center; gap: 4px; min-width: 0;
  --device-ink: var(--accent-strong); --device-tint: var(--accent-fill);
}
.lan-peer:nth-child(4n + 2) { --device-ink: var(--success-strong); --device-tint: var(--success-fill); }
.lan-peer:nth-child(4n + 3) { --device-ink: var(--warning); --device-tint: var(--warning-fill); }
.lan-peer:nth-child(4n + 4) { --device-ink: var(--builtin); --device-tint: var(--builtin-fill); }
.lan-device {
  display: grid; place-content: center; justify-items: center; gap: 3px;
  width: min(100%, 136px); aspect-ratio: 1; padding: 6px; border: 0;
  border-radius: 50%; clip-path: circle(50%); background: linear-gradient(var(--device-tint, var(--accent-fill)), var(--device-tint, var(--accent-fill))), var(--surface);
  color: var(--device-ink, var(--accent-strong));
  font: inherit; line-height: 1.2; cursor: pointer;
  transition: transform 180ms cubic-bezier(.2, .8, .2, 1), box-shadow 180ms ease;
}
.lan-device > * { max-width: 100%; }
.lan-device strong, .lan-device span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.lan-device strong { font-size: var(--fs-3); }
.lan-device span { font-size: var(--fs-2); }
.lan-send { display: flex; align-items: center; gap: 3px; min-height: 14px; }
.lan-device:is(:hover:not(:disabled), :focus-visible, .target) { outline: none; box-shadow: inset 0 0 0 3px var(--accent); }
.lan-device:is(:hover:not(:disabled), .target) { transform: translateY(-2px) scale(1.03); }
.lan-device:active:not(:disabled) { transform: scale(0.98); }
.lan-device:disabled { cursor: default; }
.lan-device.offline { --device-tint: var(--overlay-soft); color: var(--text-muted); }
.lan-device.offline .lan-send { visibility: hidden; }
@media (prefers-reduced-motion: reduce) {
  .lan-device { transition: none; }
  .lan-device:is(:hover:not(:disabled), .target, :active:not(:disabled)) { transform: none; }
}
.lan-drop-error { margin: 0; color: var(--danger-strong); }
@container (min-width: 480px) {
  .lan-board { min-height: 440px; }
  .lan-peer-grid { grid-template-columns: repeat(3, minmax(0, 1fr)); }
  .lan-peer:nth-child(3n + 1) { margin-top: 22px; }
  .lan-peer:nth-child(3n + 3) { margin-top: 34px; }
}
</style>
