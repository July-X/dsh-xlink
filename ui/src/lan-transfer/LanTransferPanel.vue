<script setup>
import { computed, onBeforeUnmount, onMounted, shallowRef, watch } from 'vue';
import {
  AlertCircle, AlertTriangle, Check, ChevronRight, Copy, FileText, FolderOpen, FolderPlus,
  History, Info, Link, Monitor, Network, Power, RotateCcw, X,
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
const networkReady = computed(() => Boolean(snapshot.value?.selected && !snapshot.value.network_error));
const isLive = computed(() => Boolean(snapshot.value?.receiving && networkReady.value));
const isAutoSwitchNotice = computed(() => Boolean(
  snapshot.value
  && !snapshot.value.network_error
  && !snapshot.value.local_network_blocked
  && !snapshot.value.receiving
  && snapshot.value.network_warning?.includes('自动切换')
));
const dismissedWarning = shallowRef('');
watch(() => snapshot.value?.network_warning, (next) => {
  if (!next || next !== dismissedWarning.value) dismissedWarning.value = '';
});
const showMainWarning = computed(() => Boolean(
  snapshot.value?.network_error
  || (snapshot.value?.network_warning && (!isAutoSwitchNotice.value || dismissedWarning.value !== snapshot.value.network_warning))
));
const onlinePeers = computed(() => latest.value?.selected && !latest.value.network_error && !loadError.value ? latest.value.peers : []);
let active = false;
let refreshing = false;
let revision = 0;
let timer;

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
        <el-button size="small" :icon="Link" aria-haspopup="dialog" @click="openDirect">直连设备</el-button>
        <el-button size="small" :icon="History" aria-haspopup="dialog" @click="activeDialog = 'history'">历史记录</el-button>
        <el-button size="small" :icon="FolderOpen" aria-haspopup="dialog" @click="activeDialog = 'folder'">保存位置</el-button>
        <span class="lan-sep" aria-hidden="true" />
        <el-tooltip
          placement="bottom-start"
          :show-after="80"
          :disabled="snapshot.receiving || networkReady"
          content="请先在网络设置中选择可用的物理网卡"
        >
          <span :tabindex="!snapshot.receiving && !networkReady ? 0 : undefined">
            <el-button
              size="small" :type="snapshot.receiving ? 'default' : 'primary'" :icon="Power" :loading="busy"
              :disabled="busy || (!snapshot.receiving && !networkReady)"
              @click="act('set_receive', { enabled: !snapshot.receiving })"
            >{{ snapshot.receiving ? '关闭接收' : '开启接收' }}</el-button>
          </span>
        </el-tooltip>
      </div>
    </header>

    <div v-if="snapshot?.supported" class="lan-ribbon">
      <button
        class="lan-network" :class="{ connected: isLive, 'is-error': !!snapshot.network_error }" type="button"
        aria-haspopup="dialog" aria-description="打开本机网络设置" @click="activeDialog = 'network'"
      >
        <span class="lan-dot" aria-hidden="true" />
        <Network :size="14" aria-hidden="true" />
        <strong>{{ networkReady ? `局域网 IP ${snapshot.selected.address}` : '选择局域网网卡' }}</strong>
        <span class="lan-chip"><Monitor :size="12" aria-hidden="true" /> 本机 {{ snapshot.device }}</span>
        <span class="lan-state">{{ snapshot.receiving ? '接收已开启' : '接收已关闭' }}</span>
        <ChevronRight :size="14" class="lan-chev" aria-hidden="true" />
      </button>
      <div class="lan-quick">
        <el-button
          v-if="snapshot.direct_address && !snapshot.network_error"
          text size="small" :icon="Copy" @click="copyDirectAddress"
        >复制直连地址</el-button>
        <button
          v-if="snapshot.folder" type="button" class="lan-folder-chip"
          :title="`保存位置：${snapshot.folder}`" @click="activeDialog = 'folder'"
        >
          <FolderOpen :size="12" aria-hidden="true" />
          <span>{{ snapshot.folder }}</span>
        </button>
      </div>
    </div>

    <p v-if="visibleError && !activeDialog" class="lan-banner is-error" role="alert">
      <AlertCircle :size="15" aria-hidden="true" /><span>{{ visibleError }}</span>
    </p>
    <p v-if="!snapshot && !loadError" class="lan-banner" role="status">
      <Info :size="15" aria-hidden="true" /><span>正在读取本机传输状态…</span>
    </p>
    <p v-else-if="snapshot && !snapshot.supported" class="lan-banner" role="status">
      <Info :size="15" aria-hidden="true" /><span>此构建未启用局域网传输。当前仅支持 Windows 与 macOS。</span>
    </p>
    <template v-else-if="snapshot">
      <div v-if="showMainWarning" class="lan-banner" :class="{ 'is-warn': !isAutoSwitchNotice }" role="status">
        <Info v-if="isAutoSwitchNotice" :size="15" aria-hidden="true" />
        <AlertTriangle v-else :size="15" aria-hidden="true" />
        <span>{{ snapshot.network_error ? `${snapshot.network_error} 请重新选择网卡。` : snapshot.network_warning }}</span>
        <template v-if="isAutoSwitchNotice">
          <el-button
            size="small" link type="primary" :loading="busy"
            @click="act('set_receive', { enabled: true })"
          >重新开启接收</el-button>
          <button
            type="button" class="lan-banner__close" title="关闭提示" aria-label="关闭提示"
            @click="dismissedWarning = snapshot.network_warning"
          ><X :size="14" aria-hidden="true" /></button>
        </template>
        <el-button
          v-else-if="!snapshot.network_error && snapshot.local_network_blocked && snapshot.terminal_restart"
          link type="primary" :loading="busy" @click="restartFromTerminal"
        >在终端中重新启动</el-button>
      </div>
      <p v-if="terminalNotice" class="lan-banner" role="status">
        <Info :size="15" aria-hidden="true" /><span>{{ terminalNotice }}</span>
      </p>

      <div class="lan-layout">
        <LanPeers
          v-model:search="peerSearch"
          :peers="snapshot.peers" :busy="busy" :network-ready="networkReady" :receiving="snapshot.receiving"
          :online-peers="onlinePeers" @drag="freezeCards" @network="activeDialog = 'network'"
          @pick="act('pick_and_send', { peer: $event })"
          @drop="(peer, paths) => act('send_dropped', { peer, paths })"
        />

        <aside v-if="snapshot.invitation || snapshot.transfers.length" class="lan-side" aria-label="文件接收和传输进度">
          <section v-if="snapshot.invitation" class="lan-invitation" aria-labelledby="lan-invitation-heading">
            <div class="lan-inv-head">
              <span class="lan-inv-badge">收到文件邀请</span>
              <h2 id="lan-invitation-heading">{{ snapshot.invitation.device }} 发来文件</h2>
              <p class="lan-mono">{{ snapshot.invitation.ip }} · {{ snapshot.invitation.device_id }}</p>
            </div>
            <ul class="lan-files">
              <li v-for="(file, index) in snapshot.invitation.files" :key="index">
                <FileText :size="13" aria-hidden="true" />
                <span :title="file.name">{{ file.name }}</span>
                <small>{{ formatBytes(file.size) }}</small>
              </li>
            </ul>
            <div class="lan-inv-meta">
              <span>总大小 <strong>{{ formatBytes(snapshot.invitation.total) }}</strong></span>
              <span :title="snapshot.invitation.folder">保存到 {{ snapshot.invitation.folder }}</span>
            </div>
            <div class="lan-controls is-split">
              <el-button :icon="X" :disabled="busy" @click="act('reject', { id: snapshot.invitation.id })">拒绝</el-button>
              <el-button
                type="primary" :icon="Check" :disabled="busy"
                @click="act('accept', { id: snapshot.invitation.id })"
              >接受</el-button>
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
          <div class="lan-kv">
            <div><small>本机名称</small><strong>{{ snapshot.device }}</strong></div>
            <div><small>本机设备编号</small><strong class="lan-mono">{{ snapshot.device_id }}</strong></div>
          </div>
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
          <p v-if="snapshot.network_error || (snapshot.network_warning && !isAutoSwitchNotice)" class="lan-banner is-warn">{{ snapshot.network_error || snapshot.network_warning }}</p>
          <p v-else-if="snapshot.selected" class="lan-hint">当前绑定：{{ snapshot.selected.address }}（{{ snapshot.selected.cidr }}）</p>
          <p v-else class="lan-hint">未找到可用的物理网卡。请检查网络连接；虚拟网卡不参与传输。</p>
        </div>

        <form v-else-if="activeDialog === 'direct'" class="lan-settings" @submit.prevent="connectDirect">
          <p class="lan-hint">自动发现不到对方时，可以直连同一局域网的设备。接收文件仍需逐批确认。</p>
          <template v-if="snapshot.direct_address && !snapshot.network_error">
            <label for="lan-own-address">本机直连地址</label>
            <el-input id="lan-own-address" :model-value="snapshot.direct_address" readonly>
              <template #append>
                <el-button :icon="Copy" @click="copyDirectAddress">复制地址</el-button>
              </template>
            </el-input>
            <p class="lan-hint">通过可信渠道把这整行地址发给对方；地址包含用于校验本机身份的校验码。</p>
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
          <p class="lan-hint">更改目录只影响之后接受的文件。已保存的文件不会移动。</p>
          <div class="lan-path"><FolderOpen :size="15" aria-hidden="true" /><strong class="lan-mono">{{ snapshot.folder || '未设置' }}</strong></div>
          <div class="lan-controls">
            <el-button :icon="RotateCcw" :disabled="busy" @click="act('reset_folder')">恢复默认目录</el-button>
            <el-button type="primary" :icon="FolderPlus" :disabled="busy" @click="act('pick_folder')">选择目录</el-button>
          </div>
        </div>
        <LanTransferHistory
          v-else-if="activeDialog === 'history'" :history="snapshot.history" :busy="busy"
          @open-folder="act('open_folder', { id: $event })" @clear="act('clear_history')"
        />
        <p v-if="visibleError" class="lan-banner is-error" role="alert"><AlertCircle :size="15" aria-hidden="true" /><span>{{ visibleError }}</span></p>
      </el-dialog>
    </template>
  </section>
</template>

<style scoped>
.lan-transfer { display: grid; gap: 14px; min-width: 0; overflow-wrap: anywhere; container-type: inline-size; }
.lan-toolbar, .lan-controls, .lan-ribbon, .lan-quick { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; }
.lan-toolbar .el-button + .el-button, .lan-controls .el-button + .el-button { margin-inline-start: 0; }
.lan-sep { width: 1px; height: 18px; background: var(--border); margin-inline: 2px; }
.lan-ribbon { justify-content: space-between; padding: 8px 12px; border: 1px solid var(--border); border-radius: var(--radius-card); background: var(--surface); box-shadow: var(--shadow-card); }
.lan-network {
  display: inline-flex; align-items: center; flex-wrap: wrap; gap: 8px; max-width: 100%; padding: 4px 6px;
  border: 0; border-radius: var(--radius-control); background: transparent; color: var(--text-secondary);
  font: inherit; font-size: var(--fs-3); cursor: pointer; transition: background-color 140ms ease;
}
.lan-network:hover, .lan-network:focus-visible { background: var(--surface-subtle); outline: none; }
.lan-network:focus-visible { box-shadow: 0 0 0 2px var(--accent); }
.lan-network strong { color: var(--text); font-weight: 600; font-variant-numeric: tabular-nums; }
.lan-dot { width: 8px; height: 8px; border-radius: 50%; background: var(--text-muted); flex: none; }
.lan-network.connected .lan-dot { background: var(--success); box-shadow: 0 0 0 3px var(--success-fill); }
.lan-network.is-error .lan-dot { background: var(--danger); box-shadow: 0 0 0 3px var(--danger-fill); }
.lan-chip, .lan-state, .lan-folder-chip {
  display: inline-flex; align-items: center; gap: 4px; padding: 2px 8px; border-radius: 999px;
  background: var(--surface-sunken); color: var(--text-secondary); font-size: var(--fs-2);
}
.lan-network.connected .lan-state { background: var(--success-fill); color: var(--success-strong); font-weight: 600; }
.lan-chev { color: var(--text-muted); }
.lan-folder-chip { max-width: 240px; border: 1px solid var(--border-soft); cursor: pointer; font-family: var(--font-mono); }
.lan-folder-chip span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.lan-folder-chip:hover { border-color: var(--accent-line); color: var(--text); }
.lan-banner {
  display: flex; align-items: center; flex-wrap: wrap; gap: 8px; margin: 0; padding: 8px 12px;
  border-radius: var(--radius-control); border: 1px solid var(--border); border-left: 3px solid var(--accent);
  background: var(--surface); color: var(--text-secondary); font-size: var(--fs-3);
}
.lan-banner.is-error { border-left-color: var(--danger); background: var(--danger-fill); color: var(--danger-strong); }
.lan-banner.is-warn { border-left-color: var(--warning); background: var(--warning-fill); color: var(--warning); }
.lan-banner > span:nth-child(2) { flex: 1; min-width: 0; }
.lan-banner__close {
  display: inline-grid; place-items: center; width: 22px; height: 22px; padding: 0;
  border: 0; border-radius: var(--radius-control); background: transparent;
  color: var(--text-muted); cursor: pointer;
}
.lan-banner__close:hover { background: var(--overlay-soft); color: var(--text); }
.lan-layout { display: grid; grid-template-columns: minmax(0, 1fr); gap: 14px; align-items: start; }
.lan-side { display: grid; gap: 12px; min-width: 0; }
.lan-invitation { padding: 14px; display: grid; gap: 10px; border: 1px solid var(--accent-line); border-radius: var(--radius-card); background: var(--surface); box-shadow: var(--shadow-card); }
.lan-inv-head { display: grid; gap: 3px; }
.lan-inv-head h2 { margin: 0; font-size: var(--fs-6); }
.lan-inv-head p, .lan-hint { margin: 0; color: var(--text-muted); font-size: var(--fs-2); line-height: 1.5; }
.lan-inv-badge { justify-self: start; padding: 1px 8px; border-radius: 999px; background: var(--accent-fill); color: var(--accent-strong); font-size: var(--fs-1); font-weight: 600; }
.lan-files { margin: 0; padding: 0; list-style: none; display: grid; gap: 4px; max-height: 11rem; overflow: auto; }
.lan-files li { display: flex; align-items: center; gap: 6px; padding: 6px 8px; border-radius: var(--radius-control); background: var(--surface-sunken); font-size: var(--fs-3); }
.lan-files li span { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.lan-files small { flex: none; color: var(--text-muted); font-variant-numeric: tabular-nums; }
.lan-inv-meta { display: grid; gap: 2px; font-size: var(--fs-2); color: var(--text-secondary); overflow-wrap: anywhere; }
.lan-controls.is-split { display: grid; grid-template-columns: 1fr 1fr; }
.lan-settings { display: grid; justify-items: start; gap: 10px; overflow-wrap: anywhere; }
.lan-settings label { font-size: var(--fs-3); font-weight: 600; color: var(--text-secondary); }
.lan-settings :is(form, .el-input, .lan-interface, .lan-banner) { width: 100%; min-width: 0; }
.lan-kv { display: grid; grid-template-columns: 1fr 1fr; gap: 8px; width: 100%; }
.lan-kv > div { display: grid; gap: 2px; padding: 8px 10px; border-radius: var(--radius-control); background: var(--surface-sunken); }
.lan-kv small { color: var(--text-muted); font-size: var(--fs-2); }
.lan-path { display: flex; align-items: center; gap: 8px; width: 100%; padding: 10px 12px; border-radius: var(--radius-control); background: var(--surface-sunken); color: var(--text); }
.lan-mono { font-family: var(--font-mono); }
.lan-interface :deep(.el-select__placeholder) { position: static; transform: none; }
.lan-interface :deep(.el-select__placeholder),
:global(.lan-interface-options .el-select-dropdown__item) { white-space: normal; overflow-wrap: anywhere; }
:global(.lan-interface-options .el-select-dropdown__item) { height: auto; padding-block: 8px; line-height: 1.5; }
@container (min-width: 760px) {
  .lan-layout:has(.lan-side) { grid-template-columns: minmax(0, 1fr) minmax(272px, 320px); }
}
</style>
