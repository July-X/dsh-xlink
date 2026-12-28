<script setup>
import { computed, onBeforeUnmount, onMounted, shallowRef } from 'vue';
import { Monitor, Radio, Search, Upload, WifiOff } from '@lucide/vue';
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

const statusText = computed(() => {
  if (!props.networkReady) return '等待连接局域网网卡';
  if (dragging.value) return '松手放到设备卡片即可发送';
  return matchingPeers.value.length ? `已发现 ${matchingPeers.value.length} 台附近设备` : '正在雷达发现附近设备';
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
    <div class="lan-board" :class="{ 'is-dragging': dragging }">
      <div class="lan-stage-head">
        <div class="lan-stage-title">
          <span class="lan-stage-dot" :class="{ 'is-ready': networkReady, 'is-drag': dragging }" aria-hidden="true" />
          <span>{{ statusText }}</span>
        </div>
        <el-input
          id="lan-peer-search" v-model="search" size="small" :prefix-icon="Search" placeholder="按设备名称或 IP 筛选"
          aria-label="按设备名称或 IP 筛选" aria-controls="lan-peer-list" :disabled="dragging" clearable
        />
      </div>

      <div v-if="!matchingPeers.length" class="lan-empty" role="status">
        <div class="lan-sonar" :class="{ 'is-scanning': networkReady && !peers.length }">
          <WifiOff v-if="!networkReady" :size="24" aria-hidden="true" />
          <Radio v-else :size="24" aria-hidden="true" />
        </div>
        <strong>{{ peers.length ? '没有符合筛选条件的设备' : networkReady ? '正在查找附近设备' : '未连接到用于传输的网卡' }}</strong>
        <span v-if="peers.length">试试其他设备名称或 IP。</span>
        <span v-else-if="networkReady">让对方在 Dsh-Xlink 点「开启接收」。两台设备须在同一局域网。</span>
        <el-button v-else size="small" type="primary" @click="emit('network')">选择局域网网卡</el-button>
      </div>

      <ul id="lan-peer-list" ref="cards" v-show="matchingPeers.length" class="lan-peer-grid">
        <li v-for="peer in matchingPeers" :key="peer.id" class="lan-peer">
          <button
            type="button" class="lan-device" :data-lan-peer="peer.id"
            :class="{ target: hover === peer.id, offline: !networkReady || !peer.ip }"
            :disabled="busy || !networkReady || !peer.ip" :aria-label="`向设备 ${peer.device} 选文件发送`"
            @click="emit('pick', peer.id)"
          >
            <span class="lan-avatar" aria-hidden="true">
              <Monitor :size="22" />
              <i class="lan-avatar__dot" />
            </span>
            <strong :title="peer.device">{{ peer.device }}</strong>
            <span class="lan-ip">{{ networkReady && peer.ip ? peer.ip : '暂不可接收' }}</span>
            <span v-if="peer.device_id && peer.device_id !== peer.device" class="lan-id">{{ peer.device_id }}</span>
            <span class="lan-send"><Upload v-if="hover === peer.id" :size="12" aria-hidden="true" />{{ hover === peer.id ? '松手发邀请' : '选文件发送' }}</span>
          </button>
        </li>
      </ul>
    </div>
    <p v-if="dropError" class="lan-drop-error" role="alert">{{ dropError }}</p>
  </section>
</template>

<style scoped>
.lan-peers { display: grid; gap: 10px; min-width: 0; container-type: inline-size; }
.lan-board {
  display: grid; grid-template-rows: auto 1fr; min-width: 0; min-height: 390px; overflow: hidden;
  border: 1px solid var(--border); border-radius: var(--radius-card); box-shadow: var(--shadow-card);
  background:
    radial-gradient(circle, color-mix(in srgb, var(--accent) 22%, transparent) 1px, transparent 1px) 0 0 / 24px 24px,
    var(--surface);
  transition: border-color 160ms ease, background-color 160ms ease;
}
.lan-board.is-dragging { border-style: dashed; border-color: var(--accent); background-color: var(--accent-soft); }
.lan-stage-head {
  display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 8px 12px;
  padding: 10px 14px; border-bottom: 1px solid var(--border-soft); background: var(--surface);
}
.lan-stage-title { display: inline-flex; align-items: center; gap: 7px; font-size: var(--fs-3); font-weight: 600; color: var(--text-secondary); }
.lan-stage-dot { width: 7px; height: 7px; border-radius: 50%; background: var(--text-muted); }
.lan-stage-dot.is-ready { background: var(--success); }
.lan-stage-dot.is-drag { background: var(--accent); }
.lan-stage-head .el-input { width: min(100%, 240px); }
.lan-empty {
  position: relative; overflow: hidden;
  display: grid; place-content: center; justify-items: center; gap: 8px; padding: 32px 20px; text-align: center; color: var(--text-secondary); font-size: var(--fs-3);
}
.lan-empty > strong, .lan-empty > span, .lan-empty > .el-button { position: relative; z-index: 1; }
.lan-empty strong { color: var(--text); font-size: var(--fs-6); }
.lan-sonar {
  position: relative; z-index: 0; display: grid; place-items: center; width: 64px; height: 64px; border-radius: 50%;
  background: var(--accent-fill); border: 1px solid color-mix(in srgb, var(--accent) 22%, transparent);
  color: var(--accent); margin-bottom: 8px;
}
.lan-sonar::before {
  content: ''; position: absolute; inset: -180px; pointer-events: none; z-index: -1;
  background: radial-gradient(circle at 50% 50%,
    transparent 61px, color-mix(in srgb, var(--accent) 13%, transparent) 62px, transparent 63px,
    transparent 117px, color-mix(in srgb, var(--accent) 8.5%, transparent) 118px, transparent 119px,
    transparent 173px, color-mix(in srgb, var(--accent) 4.5%, transparent) 174px, transparent 175px);
}
.lan-sonar.is-scanning::after {
  content: ''; position: absolute; inset: -16px; border-radius: 50%; pointer-events: none; z-index: -1;
  border: 1px solid var(--accent);
  background: radial-gradient(circle, transparent 62%, color-mix(in srgb, var(--accent) 12%, transparent) 100%);
  animation: lan-sonar 2.4s ease-out infinite;
}
@keyframes lan-sonar {
  from { transform: scale(0.67); opacity: 0.6; }
  to { transform: scale(2.46); opacity: 0; }
}
.lan-peer-grid {
  list-style: none; margin: 0; padding: 18px;
  display: grid; grid-template-columns: repeat(auto-fill, minmax(min(100%, 172px), 1fr));
  align-content: start; gap: 12px;
}
.lan-peer { --d-ink: var(--accent-strong); --d-tint: var(--accent-fill); min-width: 0; }
.lan-peer:nth-child(4n + 2) { --d-ink: var(--success-strong); --d-tint: var(--success-fill); }
.lan-peer:nth-child(4n + 3) { --d-ink: var(--warning); --d-tint: var(--warning-fill); }
.lan-peer:nth-child(4n + 4) { --d-ink: var(--builtin); --d-tint: var(--builtin-fill); }
.lan-device {
  display: grid; justify-items: center; gap: 4px; width: 100%; padding: 16px 12px 12px;
  border: 1px solid var(--border); border-radius: var(--radius-card); background: var(--surface);
  color: var(--text); font: inherit; cursor: pointer;
  transition: transform 160ms cubic-bezier(.2, .8, .2, 1), border-color 160ms ease, box-shadow 160ms ease;
}
.lan-avatar {
  position: relative; display: grid; place-items: center; width: 46px; height: 46px;
  border-radius: 50%; background: var(--d-tint, var(--accent-fill)); color: var(--d-ink, var(--accent-strong)); margin-bottom: 4px;
}
.lan-avatar__dot {
  position: absolute; right: 1px; bottom: 1px; width: 10px; height: 10px;
  border-radius: 50%; background: var(--success); border: 2px solid var(--surface);
}
.lan-device > strong, .lan-device > span { max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.lan-device strong { font-size: var(--fs-4); font-weight: 600; }
.lan-ip, .lan-id { font-family: var(--font-mono); font-size: var(--fs-2); color: var(--text-muted); }
.lan-id { padding: 0 6px; border-radius: 999px; background: var(--surface-sunken); }
.lan-send {
  display: inline-flex; align-items: center; gap: 4px; margin-top: 6px; padding: 3px 10px;
  border-radius: 999px; background: var(--d-tint, var(--accent-fill)); color: var(--d-ink, var(--accent-strong)); font-size: var(--fs-2); font-weight: 500;
}
.lan-device:is(:hover:not(:disabled), :focus-visible, .target) {
  outline: none; border-color: var(--accent); box-shadow: var(--shadow-card); transform: translateY(-2px);
}
.lan-device.target { box-shadow: 0 0 0 3px var(--accent-fill), var(--shadow-card); }
.lan-device.target .lan-send { background: var(--accent); color: var(--on-accent); }
.lan-device:active:not(:disabled) { transform: scale(0.98); }
.lan-device:disabled { cursor: default; opacity: 0.72; }
.lan-device.offline .lan-avatar { background: var(--surface-sunken); color: var(--text-muted); }
.lan-device.offline .lan-avatar__dot { background: var(--text-muted); }
.lan-device.offline .lan-send { visibility: hidden; }
.lan-drop-error { margin: 0; color: var(--danger-strong); font-size: var(--fs-3); }
@media (prefers-reduced-motion: reduce) {
  .lan-board, .lan-device { transition: none; }
  .lan-sonar.is-scanning::after { animation: none; opacity: 0; }
  .lan-device:is(:hover:not(:disabled), :focus-visible, .target, :active:not(:disabled)) { transform: none; }
}
</style>
