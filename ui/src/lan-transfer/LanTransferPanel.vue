<script setup>
import { computed, onBeforeUnmount, onMounted, shallowRef } from 'vue';
import {
  Check, Copy, FolderOpen, FolderPlus, History, Link, Monitor, Network, Power, RotateCcw, X,
} from '@lucide/vue';
import { InfoFilled } from '@element-plus/icons-vue';
import PageHeadIcon from '../shell/PageHeadIcon.vue';
import { ipcCall } from '../shell/ipc-contract.js';
import { formatBytes } from '../shell/labels.js';
import { confirmDialog, formatActionError, toastActionError, toastSuccess } from '../shell/notify.js';
import LanPeers from './LanPeers.vue';
import LanTransferActivity from './LanTransferActivity.vue';
import LanTransferHistory from './LanTransferHistory.vue';

const messages = {
  select_interface: '绑定网卡', set_receive: '更改接收设置', pick_and_send: '发送文件', send_dropped: '发送文件',
  connect_direct: '直连设备',
  accept: '接受邀请', reject: '拒绝邀请', cancel: '取消传输', pick_folder: '选择接收目录',
  reset_folder: '恢复默认目录', open_folder: '打开所在文件夹', clear_history: '清除历史',
  restart_from_terminal: '在终端中重新启动',
};
const latest = shallowRef(null);
const dragSnapshot = shallowRef(null);
const snapshot = computed(() => dragSnapshot.value?.snapshot ?? latest.value);
const busy = shallowRef(false);
const loadError = shallowRef('');
const actionError = shallowRef('');
const activeDialog = shallowRef('');
const dialogTitles = { network: '本机与网络', direct: '局域网直连', folder: '默认保存位置', history: '本机传输历史' };
const PAGE_DESC = '附近开启接收的设备会自动出现。把文件拖到设备上，对方接受后开始传输。';
const peerAddress = shallowRef('');
const peerSearch = shallowRef('');
const terminalNotice = shallowRef('');
const visibleError = computed(() => dragSnapshot.value?.error ?? (actionError.value || loadError.value));

async function copyDirectAddress() {
  const addr = snapshot.value?.direct_address;
  if (!addr) return;
  try {
    await navigator.clipboard.writeText(addr);
    toastSuccess('已复制本机直连地址');
  } catch (err) {
    toastActionError('复制失败', err, '请手动选中地址复制');
  }
}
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
  terminalNotice.value = '';
  try {
    if (action === 'clear_history' && !await confirmDialog('清除传输历史', '仅清除本机记录，不删除保存过的文件。', '清除')) return false;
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

function openDirect() {
  peerAddress.value = '';
  actionError.value = '';
  activeDialog.value = 'direct';
}

async function connectDirect() {
  const address = peerAddress.value.trim();
  if (!address || !snapshot.value?.selected || snapshot.value.network_error) return;
  if (await act('connect_direct', { address })) {
    peerSearch.value = '';
    if (activeDialog.value === 'direct') activeDialog.value = '';
  }
}

function freezeCards(dragging) {
  dragSnapshot.value = dragging ? { snapshot: latest.value, error: visibleError.value } : null;
}

async function restartFromTerminal() {
  if (await act('restart_from_terminal')) {
    terminalNotice.value = '已尝试在终端中启动新实例；请在新窗口使用局域网传输，确认正常后再关闭当前窗口。';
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
  <section class="panel lan-transfer">
    <header class="page-head">
      <div class="page-head__text">
        <PageHeadIcon page="lanTransfer" aria-hidden="true" />
        <div class="page-title-row">
          <h1 class="page-title">局域网传输</h1>
          <el-tooltip placement="bottom-start" :show-after="80" :content="PAGE_DESC">
            <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="PAGE_DESC"><InfoFilled /></el-icon>
          </el-tooltip>
        </div>
      </div>
      <div v-if="snapshot?.supported" class="lan-toolbar">
        <el-button :icon="Link" aria-haspopup="dialog" @click="openDirect">直连设备</el-button>
        <el-button :icon="History" aria-haspopup="dialog" @click="activeDialog = 'history'">历史记录</el-button>
        <el-button :icon="FolderOpen" aria-haspopup="dialog" @click="activeDialog = 'folder'">保存位置</el-button>
        <el-tooltip
          placement="bottom-start"
          :show-after="80"
          :disabled="snapshot.receiving || (!!snapshot.selected && !snapshot.network_error)"
          content="请先在网络设置中选择可用的物理网卡"
        >
          <span :tabindex="!snapshot.receiving && (!snapshot.selected || !!snapshot.network_error) ? 0 : undefined">
            <el-button
              :type="snapshot.receiving ? 'default' : 'primary'" :icon="Power" :loading="busy"
              :disabled="busy || (!snapshot.receiving && (!snapshot.selected || !!snapshot.network_error))"
              @click="act('set_receive', { enabled: !snapshot.receiving })"
            >{{ snapshot.receiving ? '关闭接收' : '开启接收' }}</el-button>
          </span>
        </el-tooltip>
        <button
          class="lan-network" :class="{ connected: snapshot.receiving && snapshot.selected && !snapshot.network_error }" type="button"
          aria-haspopup="dialog" aria-description="打开本机网络设置" @click="activeDialog = 'network'"
        >
          <strong><Network :size="15" aria-hidden="true" />
            {{ snapshot.selected && !snapshot.network_error ? `局域网 IP ${snapshot.selected.address}` : '选择局域网网卡' }}
          </strong>
          <span><Monitor :size="14" aria-hidden="true" /> 本机 {{ snapshot.device }} · {{ snapshot.receiving ? '接收已开启' : '接收已关闭' }}</span>
        </button>
      </div>
    </header>

    <p v-if="visibleError && !activeDialog" class="lan-alert" role="alert">{{ visibleError }}</p>
    <p v-if="!snapshot && !loadError" role="status">正在读取本机传输状态…</p>
    <p v-else-if="snapshot && !snapshot.supported" role="status">此构建未启用局域网传输。当前仅支持 Windows 与 macOS。</p>
    <template v-else-if="snapshot">
      <div v-if="snapshot.network_error || snapshot.network_warning" class="lan-warning" role="status">
        <span>{{ snapshot.network_error ? `${snapshot.network_error} 请重新选择网卡。` : snapshot.network_warning }}</span>
        <el-button
          v-if="!snapshot.network_error && snapshot.local_network_blocked && snapshot.terminal_restart"
          link type="primary" :loading="busy" @click="restartFromTerminal"
        >在终端中重新启动</el-button>
      </div>
      <p v-if="terminalNotice" class="lan-hint" role="status">{{ terminalNotice }}</p>

      <div class="lan-layout">
        <LanPeers
          v-model:search="peerSearch"
          :peers="snapshot.peers" :busy="busy" :network-ready="!!snapshot.selected && !snapshot.network_error"
          :online-peers="onlinePeers" @drag="freezeCards" @network="activeDialog = 'network'"
          @pick="act('pick_and_send', { peer: $event })"
          @drop="(peer, paths) => act('send_dropped', { peer, paths })"
        />

        <aside v-if="snapshot.invitation || snapshot.transfers.length" class="lan-side" aria-label="文件接收和传输进度">
          <section v-if="snapshot.invitation" class="lan-invitation" aria-labelledby="lan-invitation-heading">
            <h2 id="lan-invitation-heading">{{ snapshot.invitation.device }} 发来文件</h2>
            <p>{{ snapshot.invitation.ip }} · {{ snapshot.invitation.device_id }}</p>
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
        :model-value="!!activeDialog" :title="dialogTitles[activeDialog]"
        :width="activeDialog === 'history' ? 'min(760px, 92vw)' : 'min(480px, 92vw)'"
        append-to-body align-center destroy-on-close @update:model-value="activeDialog = ''"
      >
        <div v-if="activeDialog === 'network'" class="lan-settings">
          <p>本机名称：<strong>{{ snapshot.device }}</strong></p>
          <p>本机设备编号：<strong>{{ snapshot.device_id }}</strong></p>
          <label for="lan-interface">物理网卡</label>
          <el-select
            id="lan-interface" class="lan-interface" popper-class="lan-interface-options" fit-input-width
            :model-value="snapshot.network_error ? '' : interfaceKey(snapshot.selected)"
            placeholder="请选择物理网卡" :disabled="busy || !snapshot.interfaces.length" @change="selectInterface"
          >
            <el-option
              v-for="binding in snapshot.interfaces" :key="interfaceKey(binding)"
              :label="`${binding.name} · ${binding.address}`" :value="interfaceKey(binding)"
            />
          </el-select>
          <p v-if="snapshot.network_error || snapshot.network_warning">{{ snapshot.network_error || snapshot.network_warning }}</p>
          <p v-else-if="snapshot.selected">当前绑定：{{ snapshot.selected.address }}（{{ snapshot.selected.cidr }}）</p>
          <p v-else>未找到可用的物理网卡。请检查网络连接；虚拟网卡不参与传输。</p>
        </div>

        <form v-else-if="activeDialog === 'direct'" class="lan-settings" @submit.prevent="connectDirect">
          <p>自动发现不到对方时，可以直连同一局域网的设备。接收文件仍需逐批确认。</p>
          <template v-if="snapshot.direct_address && !snapshot.network_error">
            <label for="lan-own-address">本机直连地址</label>
            <el-input id="lan-own-address" :model-value="snapshot.direct_address" readonly>
              <template #append>
                <el-button :icon="Copy" @click="copyDirectAddress">复制地址</el-button>
              </template>
            </el-input>
            <p class="lan-hint">通过可信渠道把这整行地址发给对方；地址包含用于校验本机身份的公钥指纹。</p>
          </template>
          <p v-else class="lan-hint">要分享本机地址，请先在上方开启接收。</p>
          <label for="lan-peer-address">对端直连地址</label>
          <el-input id="lan-peer-address" v-model="peerAddress" :maxlength="128" placeholder="粘贴对端提供的完整直连地址" />
          <p v-if="!snapshot.selected || snapshot.network_error" class="lan-hint">连接前需要一张可用的物理网卡。</p>
          <div class="lan-controls">
            <el-button
              type="primary" native-type="submit" :loading="busy"
              :disabled="busy || !peerAddress.trim() || !snapshot.selected || !!snapshot.network_error"
            >连接</el-button>
          </div>
        </form>

        <div v-else-if="activeDialog === 'folder'" class="lan-settings">
          <p>更改目录只影响之后接受的文件。已保存的文件不会移动。</p>
          <strong class="lan-path">{{ snapshot.folder || '未设置' }}</strong>
          <div class="lan-controls">
            <el-button :icon="RotateCcw" :disabled="busy" @click="act('reset_folder')">恢复默认目录</el-button>
            <el-button type="primary" :icon="FolderPlus" :disabled="busy" @click="act('pick_folder')">选择目录</el-button>
          </div>
        </div>
        <LanTransferHistory
          v-else-if="activeDialog === 'history'" :history="snapshot.history" :busy="busy"
          @open-folder="act('open_folder', { id: $event })" @clear="act('clear_history')"
        />
        <p v-if="visibleError" class="lan-alert" role="alert">{{ visibleError }}</p>
      </el-dialog>
    </template>
  </section>
</template>

<style scoped>
.lan-transfer { display: grid; gap: 16px; min-width: 0; overflow-wrap: anywhere; container-type: inline-size; }
.lan-warning, .lan-invitation p { margin: 0; color: var(--text-secondary); }
.lan-toolbar, .lan-controls { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; }
.lan-toolbar .el-button + .el-button, .lan-controls .el-button + .el-button { margin-inline-start: 0; }
.lan-network {
  display: grid; gap: 3px; text-align: start; padding: 6px 10px; max-width: 100%;
  border: 1px solid var(--control-border); border-radius: var(--radius-control); background: var(--surface);
  color: var(--text-secondary); font: inherit; font-size: var(--fs-3); cursor: pointer;
  transition: border-color 140ms ease, background-color 140ms ease, box-shadow 140ms ease;
}
.lan-network.connected { border-color: var(--success); background: var(--success-fill); }
.lan-network strong { color: var(--accent); }
.lan-network.connected strong { color: var(--success-strong); }
.lan-network :is(strong, span) { display: flex; align-items: center; gap: 5px; }
.lan-network svg { flex: none; }
.lan-network:hover, .lan-network:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
.lan-layout { display: grid; grid-template-columns: minmax(0, 1fr); gap: 14px; align-items: start; }
.lan-side { display: grid; gap: 12px; }
.lan-invitation { padding: 16px; display: grid; gap: 9px; border: 1px solid var(--accent-line); border-radius: var(--radius-card); background: var(--surface); }
.lan-invitation h2 { font-size: var(--fs-6); margin: 0; }
.lan-files { margin: 0; padding: 0; list-style: none; display: grid; gap: 4px; max-height: 11rem; overflow: auto; }
.lan-files li { display: flex; justify-content: space-between; gap: 8px; padding: 6px 8px; border-radius: var(--radius-control); background: var(--surface-sunken); }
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
.lan-path { width: 100%; background: var(--surface-sunken); padding: 10px 12px; border-radius: var(--radius-control); }
.lan-alert, .lan-warning { padding: 8px 12px; border-radius: var(--radius-control); }
.lan-hint { color: var(--text-muted); font-size: var(--fs-3); line-height: 1.5; }
.lan-transfer > .lan-alert { position: sticky; top: 0; z-index: 1; margin: 0; }
.lan-alert { color: var(--danger-strong); background: var(--surface-raised); border: 1px solid var(--danger-line); }
.lan-warning { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; color: var(--warning); background: var(--warning-fill); }
@container (min-width: 760px) {
  .lan-layout:has(.lan-side) { grid-template-columns: minmax(0, 1fr) minmax(240px, 300px); }
  .lan-side { margin-top: 44px; }
}
</style>
