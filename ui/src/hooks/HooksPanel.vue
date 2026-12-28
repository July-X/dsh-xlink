<script setup>
// Hook 页：收件箱 / 接入点 / 设置。接入点的令牌只在创建与轮换时显示一次；
// 发送方地址不含令牌；接收服务只绑定用户确认的可信网卡。
import { computed, onMounted, onUnmounted, ref, watch } from 'vue';
import PageHeadIcon from '../shell/PageHeadIcon.vue';
import { InfoFilled, Plus, Refresh } from '@element-plus/icons-vue';
import { HardDrive, Inbox as InboxIcon, Plug as PlugIcon, Settings as SettingsIcon } from '@lucide/vue';
import { isLoading } from '../shell/loading.js';
import { confirmDialog, toast } from '../shell/notify.js';
import { formatBytes } from '../shell/labels.js';
import {
  hookStore,
  refreshHooksStatus,
  loadEndpoints,
  loadInbox,
  pollHookNotifications,
  cancelHookNotifications,
  createEndpoint,
  deleteEndpoint,
  setEndpointEnabled,
  setEndpointMcpEnabled,
  mcpAddress,
  rotateEndpointToken,
  rotateNotificationToken,
  clearCreatedEndpoint,
  clearNotificationCredential,
  notificationUrl,
  saveHooksConfig,
  copyText,
  endpointAddress,
  hookTime,
  kindLabel,
  testCommand,
} from './hooks.js';
import HookInbox from './HookInbox.vue';
import JenkinsHookGuide from './JenkinsHookGuide.vue';

const TAB_ORDER = ['inbox', 'endpoints', 'settings'];
const activeTab = ref('inbox');
// 确认框可能比页面活得久；离页后不再发起新的破坏性操作。
let active = true;

const status = computed(() => hookStore.status);
const endpoints = computed(() => hookStore.endpoints);
const created = computed(() => hookStore.created);
const createdAddress = computed(() => (created.value ? endpointAddress(created.value.endpoint) : ''));
const notification = computed(() => hookStore.notification);
const notificationAddress = computed(() =>
  notification.value ? notificationUrl(notification.value.endpoint) : ''
);
const remaining = computed(() => {
  const view = status.value;
  if (!view) return 0;
  return Math.max(0, (view.storage_budget_bytes || 0) - (view.storage_bytes || 0));
});
const storagePercent = computed(() => {
  const view = status.value;
  const budget = view?.storage_budget_bytes || 0;
  if (budget <= 0) return 0;
  return Math.min(100, Math.round(((view.storage_bytes || 0) / budget) * 100));
});
const endpointCount = computed(() => status.value?.endpoint_count ?? endpoints.value.length);

// 页头说明收进 ⓘ（Kami §3.1）：已入箱只表示内容完整入库，不代表已审核或安全。
const PAGE_DESC = '接收局域网内工具推送的事件与附件。「已接收」仅表示保存完整，不代表内容已审核或安全，应用不会自动执行内容。正文与附件共用 5 GiB（最多 10,000 条），超限时自动清理最早记录。';

function selectTab(tab) {
  if (!TAB_ORDER.includes(tab)) return;
  activeTab.value = tab;
  if (tab === 'inbox') loadInbox();
  else if (tab === 'endpoints') loadEndpoints();
  else refreshHooksStatus();
}

function onTabKeydown(event) {
  const step = event.key === 'ArrowRight' ? 1 : event.key === 'ArrowLeft' ? -1 : 0;
  if (!step) return;
  const buttons = Array.from(event.currentTarget.querySelectorAll('[role="tab"]'));
  const index = buttons.indexOf(event.target);
  if (index < 0) return;
  event.preventDefault();
  const next = (index + step + buttons.length) % buttons.length;
  selectTab(TAB_ORDER[next]);
  buttons[next].focus();
}

// --- 新建接入点 ---------------------------------------------------------
const createVisible = ref(false);
const draftName = ref('');
const sourceType = ref('generic');
const createdForJenkins = ref(false);
const guideEndpoint = ref(null);
const guideAddress = computed(() => guideEndpoint.value ? endpointAddress(guideEndpoint.value) : '');
function openJenkinsGuide(row) { guideEndpoint.value = { id: row.id, name: row.name }; }
function closeJenkinsGuide() { guideEndpoint.value = null; }

function openCreate() {
  draftName.value = '';
  sourceType.value = 'generic';
  createVisible.value = true;
}

async function submitCreate() {
  const name = draftName.value.trim();
  const template = sourceType.value;
  const kinds = ['text', 'parameters'];
  if (!name) {
    toast('请先填写接入点名称', 4000, 'warning');
    return;
  }
  try {
    createdForJenkins.value = template === 'jenkins';
    await createEndpoint(name, kinds);
    if (!active) return;
    createVisible.value = false;
  } catch {
    // store 已 toast；对话框保留以便修正。
  }
}

function closeCreated() {
  clearCreatedEndpoint();
  createdForJenkins.value = false;
}

// --- 接入点动作 ---------------------------------------------------------
async function toggleEndpoint(row, enabled, update = setEndpointEnabled) {
  try {
    await update(row.id, enabled);
  } catch {
    // store 已 toast，列表保持原状态。
  }
}

async function rotateToken(row) {
  const ok = await confirmDialog(
    '更换接入点密钥？',
    '接入点「' + row.name + '」的旧密钥会立即失效，正在发送的请求会失败；已收到的事件不受影响。' +
      '新密钥仅显示一次。',
    '更换密钥'
  );
  if (!ok || !active) return;
  try {
    createdForJenkins.value = false;
    await rotateEndpointToken(row.id);
  } catch {
    // store 已 toast。
  }
}

async function removeEndpoint(row) {
  const ok = await confirmDialog(
    '删除接入点？',
    '删除「' + row.name + '」后旧密钥立即失效，发送方将无法继续推送；已收到的事件仍保留在收件箱中。此操作无法恢复。',
    '删除接入点'
  );
  if (!ok || !active) return;
  try {
    await deleteEndpoint(row.id);
  } catch {
    // store 已 toast。
  }
}

function copyAddress(row) {
  const address = endpointAddress(row);
  if (address) copyText(address, '发送地址');
}

function copyMcpConfig(row) {
  const url = mcpAddress(row);
  if (url) copyText('[mcp_servers.xlink_hooks]\nurl = "' + url + '"\nbearer_token_env_var = "DSH_HOOK_TOKEN"', 'Codex MCP 配置');
}

function copyToken() {
  if (created.value) copyText(created.value.token, '令牌');
}

function closeNotification() {
  clearNotificationCredential();
}

async function rotateNotification(row) {
  if (row.notification_enabled) {
    const ok = await confirmDialog(
      '更换 Jenkins 通知密码？',
      '旧密码会立即失效，Jenkins 中保存的 Secret text 凭据需要同步更新；已收到的事件不受影响。' +
        '新密码仅显示一次。',
      '更换密码'
    );
    if (!ok || !active) return;
  }
  try {
    await rotateNotificationToken(row.id);
  } catch {
    // store 已 toast。
  }
}

function copyNotificationPassword() {
  if (notification.value) copyText(notification.value.token, 'Basic 密码');
}

// --- 设置 ---------------------------------------------------------------
const portDraft = ref(null);
const networkDraft = ref('');
const subnetsDraft = ref('');
const settingsDirty = ref(false);
const interfaces = computed(() => status.value?.interfaces || []);
const networkKey = (item) => JSON.stringify([item.name, item.address, item.netmask]);
const selectedNetwork = computed(() => interfaces.value.find(item => networkKey(item) === networkDraft.value));
const serviceLabel = computed(() => status.value?.running ? '接收中' : status.value?.config?.enabled ? '已暂停' : '已停止');

// 接入流程的三步进度全部由现有状态推导，不新增可失真的「已完成」标记：
// 服务在接收 → 第一步完成；已有接入点 → 第二步完成；任一接入点收到过事件 → 第三步完成。
const flowSteps = computed(() => {
  const steps = [
    { key: 'network', label: '选择网络并启用', done: !!status.value?.running, action: () => selectTab('settings') },
    { key: 'source', label: '新建接入点', done: endpoints.value.length > 0, action: openCreate },
    { key: 'test', label: '在发送端运行测试', done: endpoints.value.some(row => row.last_event_at > 0), action: null },
  ];
  const current = steps.findIndex(step => !step.done);
  return steps.map((step, index) => ({
    ...step,
    index: index + 1,
    state: step.done ? 'done' : index === current ? 'current' : 'pending',
  }));
});

function restoreSavedSettings(config = status.value?.config) {
  if (!config) return;
  portDraft.value = config.port;
  const first = interfaces.value[0];
  networkDraft.value = config.bind_ip
    ? JSON.stringify([config.interface_name, config.bind_ip, config.netmask])
    : (first ? networkKey(first) : '');
  subnetsDraft.value = (config.allowed_subnets || []).join('\n');
  settingsDirty.value = false;
}

watch(() => status.value?.config, (config) => {
  if (!settingsDirty.value) restoreSavedSettings(config);
}, { immediate: true });

async function saveNetwork(enabled = !!status.value?.config?.enabled) {
  const port = Number(portDraft.value);
  const network = selectedNetwork.value;
  if (!Number.isInteger(port) || port < 1024 || port > 65535) {
    toast('端口需在 1024–65535 之间', 4000, 'warning');
    return;
  }
  if (enabled && !network) {
    toast('请先选择当前在线的可信局域网', 4000, 'warning');
    return;
  }
  const config = status.value?.config || {};
  const ok = await saveHooksConfig(enabled, port, {
    interfaceName: network?.name || config.interface_name || '',
    bindIp: network?.address || config.bind_ip || '',
    netmask: network?.netmask || config.netmask || '',
    allowedSubnets: subnetsDraft.value.split(/[\n,]+/).map(value => value.trim()).filter(Boolean),
  });
  if (ok) settingsDirty.value = false;
}

function toggleService(enabled) {
  if (enabled) return saveNetwork(true);
  // 停止只改已保存的 enabled。无效端口 / 网段 / 离线网卡草稿不能阻止停服，
  // 也不能趁停服写入配置；dirty 草稿保留，用户可显式恢复已保存内容。
  return saveHooksConfig(false, status.value?.config?.port, { disableOnly: true });
}
function copyTest(row, shell) {
  const command = testCommand(row, shell);
  if (command) copyText(command, '测试命令');
}
function copyJenkinsSecret() {
  if (!notification.value || !notificationAddress.value) return;
  const url = new URL(notificationAddress.value);
  url.username = 'jenkins';
  url.password = notification.value.token;
  copyText(url.href, 'Jenkins Secret text');
}

let refreshTimer;
let checkingNotifications = false;
onMounted(() => {
  refreshTimer = setInterval(async () => {
    if (!active || document.hidden || checkingNotifications) return;
    checkingNotifications = true;
    try { await pollHookNotifications(); } finally { checkingNotifications = false; }
    if (!active) return;
    refreshHooksStatus();
    if (activeTab.value === 'endpoints') loadEndpoints();
  }, 5000);
});

onMounted(() => {
  pollHookNotifications();
  refreshHooksStatus();
  loadEndpoints();
  loadInbox();
});

// 离开页面即丢掉还在内存里的一次性令牌：它们只该在那一个对话框里存在。
onUnmounted(() => {
  active = false;
  clearInterval(refreshTimer);
  cancelHookNotifications();
  clearCreatedEndpoint();
  clearNotificationCredential();
});
</script>

<template>
  <section class="panel">
    <div class="page-head">
      <div class="page-head__text">
        <PageHeadIcon :page="'hooks'" />
        <h1 class="page-title">Hook</h1>
        <el-tooltip placement="bottom-start" :show-after="80" :content="PAGE_DESC">
          <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="PAGE_DESC"><InfoFilled /></el-icon>
        </el-tooltip>
      </div>
    </div>

    <div class="page-tabs" role="tablist" aria-label="Hook 页签" @keydown="onTabKeydown($event)">
      <button
        type="button"
        class="plugin-tab"
        role="tab"
        :class="{ 'is-active': activeTab === 'inbox' }"
        :aria-selected="activeTab === 'inbox'"
        @click="selectTab('inbox')"
      ><InboxIcon :size="16" aria-hidden="true" />收件箱<span v-if="hookStore.hasNewMessages" class="hook-new-message" role="status">新消息</span></button>
      <button
        type="button"
        class="plugin-tab"
        role="tab"
        :class="{ 'is-active': activeTab === 'endpoints' }"
        :aria-selected="activeTab === 'endpoints'"
        @click="selectTab('endpoints')"
      ><PlugIcon :size="16" aria-hidden="true" />接入点（{{ endpointCount }}）</button>
      <button
        type="button"
        class="plugin-tab"
        role="tab"
        :class="{ 'is-active': activeTab === 'settings' }"
        :aria-selected="activeTab === 'settings'"
        @click="selectTab('settings')"
      ><SettingsIcon :size="16" aria-hidden="true" />设置</button>
    </div>

    <!-- 接入流程用面包屑顺序表达工作步骤：已完成 / 当前 / 未开始，点击可跳到对应操作。 -->
    <nav class="hook-flow" aria-label="接入流程">
      <ol class="hook-flow__steps">
        <li
          v-for="step in flowSteps"
          :key="step.key"
          class="hook-flow__step"
          :class="'is-' + step.state"
          :aria-current="step.state === 'current' ? 'step' : null"
        >
          <button v-if="step.action" type="button" class="hook-flow__action" @click="step.action()">
            <span class="hook-flow__marker" aria-hidden="true">{{ step.state === 'done' ? '✓' : step.index }}</span>
            <span>{{ step.label }}</span>
          </button>
          <span v-else class="hook-flow__action">
            <span class="hook-flow__marker" aria-hidden="true">{{ step.state === 'done' ? '✓' : step.index }}</span>
            <span>{{ step.label }}</span>
          </span>
        </li>
      </ol>
      <span class="hook-flow__service" :class="{ 'is-running': !!status?.running }">{{ serviceLabel }}{{ status?.lan_ip ? ' · ' + status.lan_ip : '' }}</span>
    </nav>

    <HookInbox v-if="activeTab === 'inbox'" @open-settings="selectTab('settings')" />

    <div v-else-if="activeTab === 'endpoints'" class="hook-pane">
      <div class="card">
        <div class="card-head">
          <h2>
            <span class="card-title-icon" aria-hidden="true"><el-icon><PlugIcon :size="14" /></el-icon></span>
            接入点
          </h2>
          <span class="head-meta">
            <el-button text :icon="Refresh" :loading="isLoading('hooksEndpointsRefresh')" @click="loadEndpoints">刷新</el-button>
            <el-button type="primary" :icon="Plus" @click="openCreate">新建接入点</el-button>
          </span>
        </div>
        <el-alert v-if="hookStore.endpointsError" type="error" :closable="false" :title="hookStore.endpointsError" />
        <el-alert v-if="status?.last_error" type="warning" :closable="false" :title="status.last_error" />
        <el-empty v-if="!endpoints.length" :image-size="56" description="暂无接入点。新建一个并将密钥配置给发送方，即可开始接收事件。" />
        <div v-else class="page-list">
          <div v-for="row in endpoints" :key="row.id" class="page-row hook-endpoint">
            <div class="page-row__main">
              <div class="hook-endpoint__title">
                <span>{{ row.name }}</span>
                <el-tag v-if="!row.enabled" size="small" type="info">已暂停</el-tag>
                <el-tag v-else size="small" :type="status?.running ? 'success' : 'warning'">{{ status?.running ? '可接收' : '服务未运行' }}</el-tag>
              </div>
              <div class="page-row__meta">
                允许：{{ row.allowed_kinds.map(kindLabel).join(' / ') }} ·
                最近接收：{{ row.last_event_at ? hookTime(row.last_event_at) : '暂无' }} ·
                占用：{{ formatBytes(row.bytes) }} · 错误 {{ row.error_count }} 次 ·
                {{ row.notification_enabled ? '已启用旧版 Notification 兼容' : '密钥验证' }}
              </div>
              <div class="hook-endpoint__address">
                <span class="hook-mono" :title="endpointAddress(row)">{{ endpointAddress(row) || '请先启用接收服务' }}</span>
                <el-button text :disabled="!endpointAddress(row)" @click="copyAddress(row)">复制地址</el-button>
                <el-button v-if="!row.notification_enabled" text :disabled="!endpointAddress(row)" @click="copyTest(row, 'powershell')">PowerShell 测试</el-button>
                <el-button v-if="!row.notification_enabled" text :disabled="!endpointAddress(row)" @click="copyTest(row, 'bash')">Bash 测试</el-button>
              </div>
              <div class="hook-endpoint__address">
                <el-switch
                  size="small" active-text="允许 MCP 调用"
                  :aria-label="'允许 MCP 调用 ' + row.name"
                  :model-value="row.mcp_enabled" :loading="isLoading('hooksEndpoint:' + row.id)"
                  @change="toggleEndpoint(row, $event, setEndpointMcpEnabled)"
                />
              </div>
              <div v-if="row.mcp_enabled" class="hook-endpoint__address">
                <code class="hook-mono">{{ mcpAddress(row) || '开启接入点和接收服务后可复制地址' }}</code>
                <el-button text :disabled="!mcpAddress(row)" @click="copyText(mcpAddress(row), 'MCP 地址')">复制 MCP 地址</el-button>
                <el-button text :disabled="!mcpAddress(row)" @click="copyMcpConfig(row)">复制 Codex 配置</el-button>
              </div>
              <p v-if="row.mcp_enabled" class="hook-note">客户端请使用 Streamable HTTP 模式并填入当前接入点密钥（同 v1 投递密钥）。局域网内为 HTTP 明文传输。</p>
            </div>
            <div class="hook-endpoint__actions">
              <el-switch
                size="small"
                :model-value="row.enabled"
                :loading="isLoading('hooksEndpoint:' + row.id)"
                :aria-label="'启用接入点 ' + row.name"
                @change="toggleEndpoint(row, $event)"
              />
              <el-button text :loading="isLoading('hooksRotate:' + row.id)" @click="rotateToken(row)">更换密钥</el-button>
              <el-button
                v-if="row.notification_enabled"
                text
                :loading="isLoading('hooksNotification:' + row.id)"
                @click="rotateNotification(row)"
              >更换旧版密码</el-button>
              <el-button text @click="openJenkinsGuide(row)">Jenkins 接入指南</el-button>
              <el-button text type="danger" :loading="isLoading('hooksDeleteEndpoint:' + row.id)" @click="removeEndpoint(row)">删除</el-button>
            </div>
          </div>
        </div>
      </div>
    </div>

    <div v-else class="hook-pane">
      <div class="card">
        <div class="card-head">
          <h2>
            <span class="card-title-icon" aria-hidden="true"><el-icon><SettingsIcon :size="14" /></el-icon></span>
            接收服务
          </h2>
          <el-tag size="small" :type="status?.running ? 'success' : 'info'">{{ serviceLabel }}</el-tag>
        </div>
        <div class="hook-setting-row">
          <span>启用接收服务</span>
          <el-switch
            :model-value="!!status?.config?.enabled"
            :disabled="!status"
            :loading="isLoading('hooksSaveConfig')"
            aria-label="启用 Hook 接收服务"
            @change="toggleService"
          />
        </div>
        <div class="hook-setting-row">
          <span>可信局域网</span>
          <el-select v-model="networkDraft" placeholder="选择网卡与地址" aria-label="可信局域网网卡" popper-class="hook-network-options" :disabled="isLoading('hooksSaveConfig')" @change="settingsDirty = true">
            <el-option v-for="item in interfaces" :key="networkKey(item)" :value="networkKey(item)" :label="item.name + ' · ' + item.address + ' (' + item.cidr + ')'">
              <span class="hook-network-name">{{ item.name }}</span>
              <span class="hook-network-address">{{ item.address }} · {{ item.cidr }}</span>
            </el-option>
          </el-select>
          <el-button :loading="isLoading('hooksSaveConfig')" @click="saveNetwork()">保存</el-button>
        </div>
        <div v-if="settingsDirty" class="hook-setting-draft">
          <span>配置尚未保存；停用服务不会应用本次修改。</span>
          <el-button text :disabled="isLoading('hooksSaveConfig')" @click="restoreSavedSettings()">恢复已保存设置</el-button>
        </div>
        <el-alert v-if="!interfaces.length" type="warning" :closable="false" title="未检测到可用的内网网卡，请连接局域网后刷新。" />
        <details class="hook-advanced">
          <summary>高级网络设置</summary>
          <div class="hook-setting-row">
            <span>监听端口</span>
            <el-input-number v-model="portDraft" :min="1024" :max="65535" :disabled="isLoading('hooksSaveConfig')" controls-position="right" @update:model-value="settingsDirty = true" />
          </div>
          <div class="hook-setting-row">
            <span>额外可信网段</span>
            <el-input v-model="subnetsDraft" :disabled="isLoading('hooksSaveConfig')" type="textarea" :rows="2" placeholder="跨网段访问时填写，例如 10.20.0.0/16；每行一个" @input="settingsDirty = true" />
          </div>
          <p class="hook-note">默认允许所选网卡对应的局域网段访问。更换网络或网卡后需重新选择并启用，不会自动监听所有网卡。服务为 HTTP 明文传输，仅限可信内网使用；应用不会修改系统防火墙设置。</p>
        </details>
        <el-alert v-if="status?.last_error" type="error" :closable="false" :title="status.last_error" />
      </div>

      <div class="card">
        <div class="card-head">
          <h2>
            <span class="card-title-icon" aria-hidden="true"><el-icon><HardDrive :size="14" /></el-icon></span>
            容量与清理
          </h2>
        </div>
        <div class="hook-storage-bar" role="progressbar" :aria-valuenow="storagePercent" aria-valuemin="0" aria-valuemax="100" aria-label="存储容量占用比例">
          <span
            class="hook-storage-bar__fill"
            :class="{ 'is-warn': storagePercent >= 80 && storagePercent < 95, 'is-danger': storagePercent >= 95 }"
            :style="{ width: `${storagePercent}%` }"
          />
        </div>
        <dl class="hook-stats">
          <div><dt>已用</dt><dd>{{ formatBytes(status?.storage_bytes) }}</dd></div>
          <div><dt>预算</dt><dd>{{ formatBytes(status?.storage_budget_bytes) }}</dd></div>
          <div><dt>可用</dt><dd>{{ formatBytes(remaining) }}</dd></div>
          <div><dt>事件</dt><dd>{{ status?.event_count || 0 }}</dd></div>
          <div><dt>接入点</dt><dd>{{ endpointCount }}</dd></div>
        </dl>
        <p class="hook-note">
          正文、参数与附件共用 5 GiB 空间，最多保留 10,000 条记录；达到上限时将先回收空状态记录，再清理最早的事件。
          过期状态记录最多保留 30 天，容量紧张时可能提前清理。接收中的事件超过 24 小时未完成即自动过期，系统每 10 分钟清理一次；无可用空间时将拒绝接收新事件。你也可以在事件详情中手动永久删除。
        </p>
      </div>
    </div>

    <!-- 新建接入点：不展示地址与令牌，创建成功后再一次性显示。 -->
    <el-dialog v-model="createVisible" title="新建接入点" width="min(440px, 92vw)" append-to-body>
      <el-form label-width="84px" @submit.prevent="submitCreate">
        <el-form-item label="名称">
          <el-input v-model="draftName" maxlength="64" placeholder="例如：Jenkins 构建" @keyup.enter="submitCreate" />
        </el-form-item>
        <el-form-item label="来源类型">
          <el-radio-group v-model="sourceType">
            <el-radio value="generic">通用脚本</el-radio>
            <el-radio value="jenkins">Jenkins</el-radio>
          </el-radio-group>
        </el-form-item>
      </el-form>

      <template #footer>
        <div class="dialog-actions">
          <el-button @click="createVisible = false">取消</el-button>
          <el-button type="primary" :loading="isLoading('hooksCreateEndpoint')" @click="submitCreate">创建</el-button>
        </div>
      </template>
    </el-dialog>

    <!-- 令牌只显示一次；关闭对话框即从内存清掉，列表与日志永不显示。 -->
    <el-dialog
      :model-value="!!created"
      :title="createdForJenkins ? 'Jenkins 接入与凭据' : '接入点凭据'"
      :width="createdForJenkins ? 'min(680px, 92vw)' : 'min(520px, 92vw)'"
      top="6vh"
      append-to-body
      class="hook-credentials-dialog"
      :close-on-click-modal="false"
      :close-on-press-escape="false"
      @update:model-value="(value) => { if (!value) closeCreated(); }"
    >
      <div v-if="created" class="hook-guide-scroll">
        <el-alert
          type="warning"
          :closable="false"
          title="密钥只显示这一次。关闭后无法再次查看，只能重新生成；请勿将其写入日志、截图或代码仓库。"
        />
        <div class="hook-token">
          <code>{{ created.token }}</code>
          <el-button text @click="copyToken">复制密钥</el-button>
        </div>
        <p class="hook-note">
          接入点：{{ created.endpoint.name }}；发送地址：
          <span class="hook-mono">{{ createdAddress || '接收服务未运行' }}</span>
          <el-button text :disabled="!createdAddress" @click="copyText(createdAddress, '发送地址')">复制地址</el-button>
        </p>
        <JenkinsHookGuide v-if="createdForJenkins" :address="createdAddress" />
        <div v-else class="dialog-actions">
          <el-button :disabled="!createdAddress" @click="copyTest(created.endpoint, 'powershell')">复制 PowerShell 测试命令</el-button>
          <el-button :disabled="!createdAddress" @click="copyTest(created.endpoint, 'bash')">复制 Bash 测试命令</el-button>
        </div>
        <p v-if="!createdForJenkins" class="hook-note">在另一台发送端运行以下命令，按提示输入密钥；收件箱出现 LAN test 记录即表示局域网连通成功。仅在本机测试无法验证局域网连通性。</p>
        <p v-if="!status?.running" class="hook-note">接收服务当前未运行：在「设置」中开启后发送方才能连接。</p>
      </div>
      <template #footer>
        <div class="dialog-actions">
          <el-button type="primary" @click="closeCreated">我已保存</el-button>
        </div>
      </template>
    </el-dialog>

    <el-dialog :model-value="!!guideEndpoint" title="Jenkins Groovy 接入指南" width="min(680px, 92vw)" top="6vh" append-to-body class="hook-jenkins-dialog" @update:model-value="value => { if (!value) closeJenkinsGuide(); }">
      <div v-if="guideEndpoint" class="hook-guide-scroll"><JenkinsHookGuide :key="guideEndpoint.id" :address="guideAddress" /></div>
      <template #footer><el-button @click="closeJenkinsGuide">关闭</el-button></template>
    </el-dialog>

    <!-- Jenkins Notification 的独立 Basic 密码；同样只显示一次。 -->
    <el-dialog
      :model-value="!!notification"
      title="旧版 Notification 兼容凭据"
      width="min(560px, 92vw)"
      append-to-body
      class="hook-notification-dialog"
      :close-on-click-modal="false"
      :close-on-press-escape="false"
      @update:model-value="(value) => { if (!value) closeNotification(); }"
    >
      <template v-if="notification">
        <el-alert
          type="warning"
          :closable="false"
          title="Basic 密码只显示这一次。关闭后只能重新生成；重新生成会使旧密码立即失效。"
        />
        <div class="hook-token">
          <code>{{ notification.token }}</code>
          <el-button text @click="copyNotificationPassword">复制密码</el-button>
        </div>
        <p class="hook-note">
          用户名固定为 jenkins，密码即上方显示的值。通知入口：
          <span class="hook-mono">{{ notificationAddress || '接收服务未运行' }}</span>
          <el-button text :disabled="!notificationAddress" @click="copyText(notificationAddress, '通知入口地址')">复制地址</el-button>
        </p>
        <p class="hook-note">
          仅供维护已有的旧版 Notification 插件部署，不建议新接入使用。旧插件配置：Protocol HTTP、Format JSON、Event FINALIZED、Log lines 0；
          请将下方复制的完整地址存为 Jenkins Secret text 凭据。
          不要把包含密码的地址填入 Public URL。
        </p>
        <el-button :disabled="!notificationAddress" @click="copyJenkinsSecret">复制 Jenkins Secret text</el-button>
        <p class="hook-note">HTTP 仅限可信局域网使用；发送一次构建通知后请在收件箱确认。</p>
        <p class="hook-note">
          只读取构建完成（FINALIZED）的元数据；不会自动下载构建日志或产物，也不会抓取负载中的 URL。
          reported_result 仅代表 Jenkins 上报的状态，不代表本机验证结论。
        </p>
      </template>
      <template #footer>
        <div class="dialog-actions">
          <el-button type="primary" @click="closeNotification">我已保存</el-button>
        </div>
      </template>
    </el-dialog>
  </section>
</template>

<style scoped>
.hook-guide-scroll { max-height: 64vh; overflow-y: auto; }
.hook-flow {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px 16px;
  padding: 9px 14px;
  border: 1px solid var(--border);
  border-radius: var(--radius-card);
  background: var(--surface);
  box-shadow: var(--shadow-card);
  font-size: var(--fs-3);
}
.hook-flow__steps {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  margin: 0;
  padding: 0;
  list-style: none;
}
.hook-flow__step {
  display: flex;
  align-items: center;
  color: var(--text-muted);
}
.hook-flow__step + .hook-flow__step::before {
  content: '›';
  margin: 0 10px;
  color: var(--text-muted);
}
.hook-flow__action {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}
button.hook-flow__action {
  padding: 0;
  border: 0;
  background: none;
  color: inherit;
  font: inherit;
  cursor: pointer;
}
button.hook-flow__action:hover {
  color: var(--accent);
}
.hook-flow__marker {
  display: inline-grid;
  place-items: center;
  width: 18px;
  height: 18px;
  border: 1px solid var(--border);
  border-radius: 50%;
  color: var(--text-muted);
  font-size: var(--fs-1);
  line-height: 1;
}
.hook-flow__step.is-done .hook-flow__action { color: var(--text-secondary); }
.hook-flow__step.is-done .hook-flow__marker {
  border-color: var(--success);
  background: var(--success-fill);
  color: var(--success);
}
.hook-flow__step.is-current .hook-flow__action { color: var(--text); font-weight: 600; }
.hook-flow__step.is-current .hook-flow__marker {
  border-color: var(--accent);
  background: var(--accent-soft);
  color: var(--accent);
}
.hook-flow__service {
  margin-left: auto;
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 2px 9px;
  border-radius: 999px;
  background: var(--surface-sunken);
  color: var(--text-secondary);
  font-size: var(--fs-2);
}
.hook-flow__service::before {
  content: '';
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--text-muted);
}
.hook-flow__service.is-running {
  background: var(--success-fill);
  color: var(--success-strong);
  font-weight: 500;
}
.hook-flow__service.is-running::before {
  background: var(--success);
}
.hook-advanced {
  margin-top: 12px;
  padding: 8px 12px;
  border: 1px solid var(--border-soft);
  border-radius: var(--radius-control);
  background: var(--surface-sunken);
}
.hook-setting-draft { display: flex; align-items: center; gap: 8px; color: var(--text-muted); font-size: var(--fs-3); }
.hook-advanced summary, .hook-more summary { cursor: pointer; color: var(--text-secondary); font-size: var(--fs-3); }
.hook-setting-row .el-select { flex: 1; min-width: 0; }

.hook-new-message {
  padding: 1px 6px;
  border-radius: var(--radius-control);
  background: var(--accent-fill);
  color: var(--accent-strong);
  font-size: var(--fs-2);
  font-weight: 500;
}
/* 下拉浮层 teleport 到 body，不能使用 scoped 后代选择器。 */
:global(.hook-network-options) { max-width: calc(100vw - 32px); }
:global(.hook-network-options .el-select-dropdown__item) {
  height: auto;
  padding: 8px 12px;
  line-height: 1.5;
  white-space: normal;
  overflow-wrap: anywhere;
}
:global(.hook-network-options .el-select-dropdown__item.is-hovering) { background: var(--surface-subtle); }
:global(.hook-network-options .el-select-dropdown__item.is-selected) { background: var(--accent-soft); }
:global(.hook-network-options .hook-network-name) { display: block; color: var(--text); }
:global(.hook-network-options .hook-network-address) {
  display: block;
  color: var(--text-secondary);
  font-size: var(--fs-3);
  font-weight: 400;
}
.hook-pane {
  display: flex;
  flex-direction: column;
  gap: 16px;
  min-height: 0;
}
.hook-endpoint__title {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: var(--fs-4);
}
.hook-endpoint__address {
  display: flex;
  align-items: center;
  gap: 4px;
  min-width: 0;
  margin-top: 2px;
}
.hook-endpoint__address .hook-mono {
  padding: 2px 8px;
  border-radius: var(--radius-control);
  border: 1px solid var(--border-soft);
  background: var(--surface-sunken);
  color: var(--text-secondary);
  font-size: var(--fs-2);
  overflow-wrap: anywhere;
}
.hook-endpoint__actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: flex-end;
  gap: 4px 8px;
  flex: none;
}
.hook-setting-row {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 8px 0;
  border-bottom: 1px solid var(--border-soft);
}
.hook-setting-row > span:first-child {
  min-width: 96px;
  color: var(--text-secondary);
  font-size: var(--fs-4);
}
.hook-storage-bar {
  height: 6px;
  border-radius: 999px;
  background: var(--surface-sunken);
  overflow: hidden;
  margin-bottom: 10px;
}
.hook-storage-bar__fill {
  display: block;
  height: 100%;
  border-radius: 999px;
  background: var(--accent);
  transition: width 260ms cubic-bezier(.2, .8, .2, 1), background-color 200ms ease;
}
.hook-storage-bar__fill.is-warn { background: var(--warning); }
.hook-storage-bar__fill.is-danger { background: var(--danger); }
.hook-stats {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(110px, 1fr));
  gap: 8px;
  margin: 0;
}
.hook-stats > div {
  padding: 10px 12px;
  border-radius: var(--radius-control);
  border: 1px solid var(--border-soft);
  background: var(--surface-sunken);
}
.hook-stats dt {
  color: var(--text-muted);
  font-size: var(--fs-2);
}
.hook-stats dd {
  margin: 2px 0 0;
  font-size: var(--fs-5);
  font-weight: 600;
  font-variant-numeric: tabular-nums;
}
@media (prefers-reduced-motion: reduce) {
  .hook-storage-bar__fill { transition: none; }
}
.hook-note {
  margin: 8px 0 0;
  color: var(--text-muted);
  font-size: var(--fs-3);
  line-height: 1.5;
}
.hook-token {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  margin: 10px 0 4px;
  padding: 8px 10px;
  border: 1px solid var(--border);
  border-radius: var(--radius-control);
  background: var(--surface-sunken);
}
.hook-token code {
  font-family: var(--font-mono);
  font-size: var(--fs-3);
  overflow-wrap: anywhere;
}
.hook-mono {
  font-family: var(--font-mono);
}
</style>
