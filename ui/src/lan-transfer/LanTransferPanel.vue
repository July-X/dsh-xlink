<script setup>
import { computed, onBeforeUnmount, onMounted, shallowRef } from 'vue';
import PageHeadIcon from '../shell/PageHeadIcon.vue';
import { ipcCall } from '../shell/ipc-contract.js';
import { formatBytes } from '../shell/labels.js';
import { confirmDialog, formatActionError } from '../shell/notify.js';
import LanPeers from './LanPeers.vue';
import LanTransferActivity from './LanTransferActivity.vue';

const messages = {
  select_interface: '绑定网卡', set_receive: '更改接收设置', create_code: '生成配对码',
  add_peer: '添加设备', remove_peer: '移除设备', pick_and_send: '发送文件', send_dropped: '发送文件',
  accept: '接受邀请', reject: '拒绝邀请', cancel: '取消传输', pick_folder: '选择接收目录',
  reset_folder: '恢复默认目录', open_folder: '打开所在文件夹', clear_history: '清除历史',
};
const latest = shallowRef(null);
const dragSnapshot = shallowRef(null);
const snapshot = computed(() => dragSnapshot.value?.snapshot ?? latest.value);
const busy = shallowRef(false);
const loadError = shallowRef('');
const actionError = shallowRef('');
const visibleError = computed(() => dragSnapshot.value?.error ?? (actionError.value || loadError.value));
const onlinePeers = computed(() => latest.value?.selected && !latest.value.network_error && !loadError.value ? latest.value.peers : []);
let active = false;
let refreshing = false;
let revision = 0;
let timer;

async function refresh() {
  if (!active || refreshing || busy.value || latest.value?.supported === false) return;
  refreshing = true;
  const started = revision;
  try {
    const next = await ipcCall('lan_transfer', { request: { action: 'snapshot' } });
    if (active && started === revision) {
      latest.value = next;
      loadError.value = '';
    }
  } catch (error) {
    if (active && started === revision) loadError.value = formatActionError('无法读取传输状态', error);
  } finally {
    refreshing = false;
  }
}

async function act(action, fields) {
  if (!active || busy.value) return false;
  busy.value = true;
  actionError.value = '';
  try {
    if (action === 'remove_peer' && !await confirmDialog('移除配对设备', '移除后需要重新配对，双方之间正在进行的传输也会停止。', '移除')) return false;
    if (action === 'clear_history' && !await confirmDialog('清除传输历史', '仅清除本机记录，不删除文件或配对。', '清除')) return false;
    if (!active) return false;
    revision += 1;
    const next = await ipcCall('lan_transfer', { request: { action, ...fields } });
    if (!active) return false;
    latest.value = next;
    loadError.value = '';
    return true;
  } catch (error) {
    if (active) actionError.value = formatActionError(`${messages[action]}失败`, error);
    return false;
  } finally {
    busy.value = false;
  }
}

function interfaceKey(binding) {
  return binding ? JSON.stringify([binding.name, binding.address, binding.netmask, binding.cidr]) : '';
}

function selectInterface(key) {
  const binding = snapshot.value.interfaces.find((item) => interfaceKey(item) === key);
  if (binding) return act('select_interface', { interface: binding });
}

function freezeCards(dragging) {
  dragSnapshot.value = dragging ? { snapshot: latest.value, error: visibleError.value } : null;
}

onMounted(() => {
  active = true;
  void refresh();
  timer = setInterval(refresh, 1000);
});
onBeforeUnmount(() => {
  active = false;
  clearInterval(timer);
});
</script>

<template>
  <div class="lan-transfer">
    <div class="page-head">
      <div class="page-head__text">
        <h1><PageHeadIcon page="lanTransfer" />局域网传输</h1>
        <p>与同一局域网内的已配对设备直传文件。每批文件都需要接收方确认。</p>
      </div>
    </div>

    <p v-if="visibleError" class="lan-alert" role="alert">{{ visibleError }}</p>
    <p v-if="!snapshot && !loadError" role="status">正在读取本机传输状态…</p>
    <p v-else-if="snapshot && !snapshot.supported" role="status">此构建未启用局域网传输。当前仅在 Windows 测试构建开放。</p>
    <template v-else-if="snapshot">
      <section v-if="snapshot.invitation" class="card lan-settings" aria-labelledby="lan-invitation-heading">
        <h2 id="lan-invitation-heading">设备 {{ snapshot.invitation.device }} 发来文件</h2>
        <ul>
          <li v-for="(file, index) in snapshot.invitation.files" :key="index">{{ file.name }} · {{ formatBytes(file.size) }}</li>
        </ul>
        <p>总大小：{{ formatBytes(snapshot.invitation.total) }}</p>
        <p>保存到：{{ snapshot.invitation.folder }}</p>
        <div class="lan-controls">
          <el-button type="primary" :disabled="busy" @click="act('accept', { id: snapshot.invitation.id })">接受</el-button>
          <el-button :disabled="busy" @click="act('reject', { id: snapshot.invitation.id })">拒绝</el-button>
        </div>
      </section>

      <section class="card lan-settings" aria-labelledby="lan-network-heading">
        <h2 id="lan-network-heading">本机与网络</h2>
        <p>本机设备编号：<strong>{{ snapshot.device }}</strong></p>
        <div class="lan-controls">
          <label for="lan-interface">绑定网卡</label>
          <el-select
            id="lan-interface"
            :model-value="snapshot.network_error ? '' : interfaceKey(snapshot.selected)"
            placeholder="请选择本地网卡"
            :disabled="busy || !snapshot.interfaces.length"
            @change="selectInterface"
          >
            <el-option
              v-for="binding in snapshot.interfaces" :key="interfaceKey(binding)"
              :label="`${binding.name} · ${binding.address}`" :value="interfaceKey(binding)"
            />
          </el-select>
          <el-switch
            :model-value="snapshot.receiving" active-text="允许接收" aria-label="允许接收"
            :disabled="busy || (!snapshot.receiving && (!snapshot.selected || !!snapshot.network_error))"
            @change="act('set_receive', { enabled: $event })"
          />
        </div>
        <p v-if="snapshot.network_error" role="status">{{ snapshot.network_error }} 请重新选择网卡。</p>
        <p v-if="snapshot.network_warning" role="status">{{ snapshot.network_warning }}</p>
        <p v-else-if="snapshot.selected">当前绑定：{{ snapshot.selected.address }}（{{ snapshot.selected.cidr }}）</p>
        <p v-else>请先确认一张可用的局域网网卡。仅打开此页面不会开启接收。</p>
        <div class="lan-controls">
          <el-button :disabled="busy || !snapshot.receiving || !!snapshot.network_error" @click="act('create_code')">
            配对新设备
          </el-button>
          <label v-if="snapshot.pairing_code" for="lan-pairing-code">一次性配对码</label>
          <el-input v-if="snapshot.pairing_code" id="lan-pairing-code" :model-value="snapshot.pairing_code" readonly />
        </div>
        <p v-if="snapshot.pairing_code">请通过可信渠道分享。配对码仅能使用一次，短时有效。</p>
      </section>

      <LanPeers
        :peers="snapshot.peers" :busy="busy" :network-ready="!!snapshot.selected && !snapshot.network_error"
        :online-peers="onlinePeers" @drag="freezeCards"
        :add-peer="(code) => act('add_peer', { code })"
        @remove="act('remove_peer', { peer: $event })"
        @pick="act('pick_and_send', { peer: $event })"
        @drop="(peer, paths) => act('send_dropped', { peer, paths })"
      />

      <LanTransferActivity
        :transfers="snapshot.transfers" :history="snapshot.history" :busy="busy"
        @cancel="act('cancel', { id: $event })" @open-folder="act('open_folder', { id: $event })"
        @clear-history="act('clear_history')"
      />

      <section class="card lan-settings" aria-labelledby="lan-folder-heading">
        <h2 id="lan-folder-heading">接收目录</h2>
        <p>{{ snapshot.folder || '未设置' }}</p>
        <p>更改目录只影响之后接受的文件。已保存的文件不会移动。</p>
        <div class="lan-controls">
          <el-button :disabled="busy" @click="act('pick_folder')">选择目录</el-button>
          <el-button :disabled="busy" @click="act('reset_folder')">恢复默认目录</el-button>
        </div>
      </section>
    </template>
  </div>
</template>

<style scoped>
.lan-transfer { display: grid; gap: 12px; overflow-wrap: anywhere; }
.lan-settings { display: grid; gap: 8px; }
.lan-settings :is(h2, p) { margin: 0; }
.lan-settings ul { margin: 0; padding-inline-start: 1.25rem; }
.lan-controls { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
.lan-controls :is(.el-select, .el-input) { width: min(100%, 22rem); }
.lan-controls .el-button + .el-button { margin-inline-start: 0; }
.lan-alert {
  position: sticky;
  top: 0;
  z-index: 1;
  margin: 0;
  padding: 8px 12px;
  color: var(--danger-strong);
  background: var(--surface-raised);
  border: 1px solid var(--danger-line);
}
</style>
