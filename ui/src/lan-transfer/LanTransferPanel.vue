<script setup>
import { computed, onBeforeUnmount, onMounted, shallowRef } from 'vue';
import {
  Check, Copy, FolderOpen, FolderPlus, History, KeyRound, Monitor, Network, RotateCcw, UserPlus, X,
} from '@lucide/vue';
import PageHeadIcon from '../shell/PageHeadIcon.vue';
import { ipcCall } from '../shell/ipc-contract.js';
import { formatBytes } from '../shell/labels.js';
import { confirmDialog, formatActionError, toastActionError, toastSuccess } from '../shell/notify.js';
import LanPeers from './LanPeers.vue';
import LanTransferActivity from './LanTransferActivity.vue';
import LanTransferHistory from './LanTransferHistory.vue';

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
const isMacOS = /Macintosh/.test(navigator.userAgent);
const loadError = shallowRef('');
const actionError = shallowRef('');
const settings = shallowRef('');
const peerCode = shallowRef('');
const canPair = computed(() => !busy.value && snapshot.value?.selected && !snapshot.value.network_error &&
  /^(?:[0-9]{6}|XL1-[A-Za-z0-9_-]+)$/.test(peerCode.value.trim()));
const settingsTitles = { network: '本机与网络', pairing: '配对设备', folder: '默认保存位置', history: '本机传输历史' };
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

async function addPeer() {
  const entered = peerCode.value;
  if (canPair.value &&
    await act('add_peer', { code: entered.trim() }) && peerCode.value === entered) peerCode.value = '';
}

async function copyPairingCode() {
  try {
    await navigator.clipboard.writeText(snapshot.value.pairing_code);
    toastSuccess('配对码已复制');
  } catch (error) {
    toastActionError('复制配对码失败', error, '可在对端手动输入六位数字');
  }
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
    <header class="page-head lan-header">
      <h1 class="page-head__text lan-intro">
        <PageHeadIcon page="lanTransfer" aria-hidden="true" />
        <span>把文件拖到目标设备上，发起局域网传输。每批文件都需要接收方确认。</span>
      </h1>
      <div v-if="snapshot?.supported" class="lan-toolbar">
        <el-button :icon="History" aria-haspopup="dialog" @click="settings = 'history'">历史记录</el-button>
        <el-button :icon="FolderOpen" aria-haspopup="dialog" @click="settings = 'folder'">保存位置</el-button>
        <button
          class="lan-network" :class="{ connected: snapshot.selected && !snapshot.network_error }" type="button"
          aria-haspopup="dialog" aria-description="打开本机网络设置" @click="settings = 'network'"
        >
          <strong><Network :size="15" aria-hidden="true" />
            {{ snapshot.selected && !snapshot.network_error ? `局域网 IP ${snapshot.selected.address}` : '选择局域网网卡' }}
          </strong>
          <span><Monitor :size="14" aria-hidden="true" /> 本机 {{ snapshot.device }} · {{ snapshot.receiving ? '接收已开启' : '接收已关闭' }}</span>
        </button>
      </div>
    </header>

    <p v-if="visibleError && !settings" class="lan-alert" role="alert">{{ visibleError }}</p>
    <p v-if="!snapshot && !loadError" role="status">正在读取本机传输状态…</p>
    <p v-else-if="snapshot && !snapshot.supported" role="status">此构建未启用局域网传输。当前仅支持 Windows 与 macOS。</p>
    <template v-else-if="snapshot">
      <p v-if="snapshot.network_error || snapshot.network_warning" class="lan-warning" role="status">
        {{ snapshot.network_error ? `${snapshot.network_error} 请重新选择网卡。` : snapshot.network_warning }}
      </p>

      <div class="lan-layout">
        <LanPeers
          :peers="snapshot.peers" :busy="busy" :network-ready="!!snapshot.selected && !snapshot.network_error"
          :online-peers="onlinePeers" @drag="freezeCards" @pair="settings = 'pairing'"
          @remove="act('remove_peer', { peer: $event })"
          @pick="act('pick_and_send', { peer: $event })"
          @drop="(peer, paths) => act('send_dropped', { peer, paths })"
        />

        <aside v-if="snapshot.invitation || snapshot.transfers.length" class="lan-side" aria-label="文件接收和传输进度">
          <section v-if="snapshot.invitation" class="lan-invitation" aria-labelledby="lan-invitation-heading">
            <h2 id="lan-invitation-heading">设备 {{ snapshot.invitation.device }} 发来文件</h2>
            <ul class="lan-files">
              <li v-for="(file, index) in snapshot.invitation.files" :key="index">
                <span>{{ file.name }}</span><small>{{ formatBytes(file.size) }}</small>
              </li>
            </ul>
            <p>总大小：{{ formatBytes(snapshot.invitation.total) }}</p>
            <p>保存到：{{ snapshot.invitation.folder }}</p>
            <div class="lan-controls">
              <el-button
                type="primary" :icon="Check" :disabled="busy"
                @click="act('accept', { id: snapshot.invitation.id })"
              >接受</el-button>
              <el-button :icon="X" :disabled="busy" @click="act('reject', { id: snapshot.invitation.id })">拒绝</el-button>
            </div>
          </section>
          <LanTransferActivity
            v-if="snapshot.transfers.length" :transfers="snapshot.transfers" :busy="busy"
            @cancel="act('cancel', { id: $event })"
            @open-folder="act('open_folder', { id: $event })"
          />
        </aside>
      </div>

      <el-dialog
        :model-value="!!settings" :title="settingsTitles[settings]"
        :width="settings === 'history' ? 'min(760px, 92vw)' : 'min(480px, 92vw)'"
        append-to-body align-center destroy-on-close @update:model-value="settings = ''"
      >
        <div v-if="settings === 'network'" class="lan-settings">
          <p>本机名称：<strong>{{ snapshot.device }}</strong></p>
          <p>本机设备编号：<strong>{{ snapshot.device_id }}</strong></p>
          <label for="lan-interface">绑定网卡</label>
          <el-select
            id="lan-interface" class="lan-interface" popper-class="lan-interface-options" fit-input-width
            :model-value="snapshot.network_error ? '' : interfaceKey(snapshot.selected)"
            placeholder="请选择本地网卡" :disabled="busy || !snapshot.interfaces.length" @change="selectInterface"
          >
            <el-option
              v-for="binding in snapshot.interfaces" :key="interfaceKey(binding)"
              :label="`${binding.name} · ${binding.address}`" :value="interfaceKey(binding)"
            />
          </el-select>
          <p v-if="snapshot.network_error || snapshot.network_warning">{{ snapshot.network_error || snapshot.network_warning }}</p>
          <p v-else-if="snapshot.selected">当前绑定：{{ snapshot.selected.address }}（{{ snapshot.selected.cidr }}）</p>
          <p v-else>请先确认一张可用的局域网网卡。仅打开此页面不会开启接收。</p>
          <p v-if="isMacOS && snapshot.receiving" class="lan-hint">
            macOS 15+ 若系统询问过「本地网络」并被拒绝，需到「系统设置 → 隐私与安全性 → 本地网络」手动打开，系统不会再次询问。
          </p>
          <el-switch
            :model-value="snapshot.receiving" active-text="允许接收" aria-label="允许接收"
            :disabled="busy || (!snapshot.receiving && (!snapshot.selected || !!snapshot.network_error))"
            @change="act('set_receive', { enabled: $event })"
          />
        </div>

        <div v-else-if="settings === 'pairing'" class="lan-settings">
          <p v-if="!snapshot.selected || snapshot.network_error">
            配对前请先<el-button link type="primary" @click="settings = 'network'">选择局域网网卡</el-button>。
          </p>
          <p v-else-if="!snapshot.receiving">
            如需让对方添加本机，请先在<el-button link type="primary" @click="settings = 'network'">网络设置</el-button>中开启接收。
          </p>
          <form class="lan-settings" @submit.prevent="addPeer">
            <label for="lan-peer-code">对端配对码</label>
            <el-input id="lan-peer-code" v-model="peerCode" inputmode="numeric" autocomplete="off" :maxlength="1024" placeholder="输入六位配对码，或粘贴长配对码" />
            <el-button type="primary" native-type="submit" :icon="UserPlus" :disabled="!canPair">添加设备</el-button>
          </form>
          <div class="lan-settings lan-share">
            <div class="lan-controls">
              <el-button
                :icon="KeyRound" :disabled="busy || !snapshot.receiving || !!snapshot.network_error"
                @click="act('create_code')"
              >生成六位配对码</el-button>
              <el-button link :disabled="busy || !snapshot.receiving || !!snapshot.network_error" @click="act('create_code', { direct: true })">使用长码直连</el-button>
            </div>
            <template v-if="snapshot.pairing_code">
              <template v-if="snapshot.pairing_code.startsWith('XL1-')">
                <label for="lan-pairing-code">长配对码</label>
                <el-input id="lan-pairing-code" :model-value="snapshot.pairing_code" readonly />
              </template>
              <template v-else>
                <span id="lan-pin-label">六位配对码</span>
                <div class="lan-pin-row">
                  <code class="lan-pin" aria-describedby="lan-pin-label">
                    <span v-for="(digit, index) in snapshot.pairing_code" :key="index">{{ digit }}</span>
                  </code>
                  <el-button link type="primary" :icon="Copy" @click="copyPairingCode">复制配对码</el-button>
                </div>
              </template>
              <p>仅通过可信渠道分享，2 分钟内有效，成功后立即失效。</p>
            </template>
          </div>
        </div>

        <div v-else-if="settings === 'folder'" class="lan-settings">
          <p>更改目录只影响之后接受的文件。已保存的文件不会移动。</p>
          <strong class="lan-path">{{ snapshot.folder || '未设置' }}</strong>
          <div class="lan-controls">
            <el-button :icon="RotateCcw" :disabled="busy" @click="act('reset_folder')">恢复默认目录</el-button>
            <el-button type="primary" :icon="FolderPlus" :disabled="busy" @click="act('pick_folder')">选择目录</el-button>
          </div>
        </div>
        <LanTransferHistory
          v-else-if="settings === 'history'" :history="snapshot.history" :busy="busy"
          @open-folder="act('open_folder', { id: $event })" @clear="act('clear_history')"
        />
        <p v-if="visibleError" class="lan-alert" role="alert">{{ visibleError }}</p>
      </el-dialog>
    </template>
  </div>
</template>

<style scoped>
.lan-transfer { display: grid; gap: 16px; min-width: 0; overflow-wrap: anywhere; container-type: inline-size; }
.lan-header { align-items: center; border-bottom: 0; padding-bottom: 0; }
.lan-intro { font: inherit; }
.lan-intro, .lan-warning, .lan-invitation p { margin: 0; color: var(--text-secondary); }
.lan-toolbar, .lan-controls { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; }
.lan-toolbar .el-button + .el-button, .lan-controls .el-button + .el-button { margin-inline-start: 0; }
.lan-network {
  display: grid; gap: 3px; text-align: start; padding: 6px 10px; max-width: 100%;
  border: 1px solid var(--control-border); border-radius: 10px; background: var(--surface);
  color: var(--text-secondary); font: inherit; font-size: 12px; cursor: pointer;
}
.lan-network.connected { border-color: var(--success); background: var(--success-fill); }
.lan-network strong { color: var(--accent); }
.lan-network.connected strong { color: var(--success-strong); }
.lan-network :is(strong, span) { display: flex; align-items: center; gap: 5px; }
.lan-network svg { flex: none; }
.lan-network:hover, .lan-network:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
.lan-layout { display: grid; grid-template-columns: minmax(0, 1fr); gap: 14px; align-items: start; }
.lan-side { display: grid; gap: 12px; }
.lan-invitation { padding: 16px; display: grid; gap: 9px; border: 1px solid var(--accent-line); border-radius: 13px; background: var(--surface); }
.lan-invitation h2 { font-size: 16px; margin: 0; }
.lan-files { margin: 0; padding: 0; list-style: none; display: grid; gap: 4px; max-height: 11rem; overflow: auto; }
.lan-files li { display: flex; justify-content: space-between; gap: 8px; padding: 6px 8px; border-radius: 6px; background: var(--surface-sunken); }
.lan-files small { flex: none; color: var(--text-secondary); }
.lan-settings { display: grid; justify-items: start; gap: 10px; overflow-wrap: anywhere; }
.lan-settings p { margin: 0; }
.lan-settings :is(form, .el-input) { width: 100%; }
.lan-interface { width: 100%; min-width: 0; }
.lan-interface :deep(.el-select__placeholder) { position: static; transform: none; }
.lan-interface :deep(.el-select__placeholder),
:global(.lan-interface-options .el-select-dropdown__item) {
  white-space: normal; overflow-wrap: anywhere;
}
:global(.lan-interface-options .el-select-dropdown__item) { height: auto; padding-block: 8px; line-height: 1.5; }
.lan-share { border-top: 1px solid var(--border); padding-top: 12px; width: 100%; }
.lan-pin-row { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 12px; width: 100%; min-width: 0; }
.lan-pin {
  display: grid; grid-template-columns: repeat(6, minmax(0, 1fr)); gap: 8px; width: min(100%, 18rem);
  color: var(--text); font: 600 24px/1 var(--font-mono);
}
.lan-pin span {
  display: grid; place-items: center; height: 48px;
  border: 1px solid var(--control-border); border-radius: 8px; background: var(--surface-sunken);
}
.lan-path { width: 100%; background: var(--surface-sunken); padding: 10px 12px; border-radius: 8px; }
.lan-alert, .lan-warning { padding: 8px 12px; border-radius: 8px; }
.lan-hint { color: var(--text-muted); font-size: 12px; line-height: 1.5; }
.lan-transfer > .lan-alert { position: sticky; top: 0; z-index: 1; margin: 0; }
.lan-alert { color: var(--danger-strong); background: var(--surface-raised); border: 1px solid var(--danger-line); }
.lan-warning { color: var(--warning); background: var(--warning-fill); }
@container (min-width: 760px) {
  .lan-layout:has(.lan-side) { grid-template-columns: minmax(0, 1fr) minmax(240px, 300px); }
  .lan-side { margin-top: 44px; }
}
</style>
