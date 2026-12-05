<script setup>
// Gemini · Antigravity 预设：关闭时卡片只保留一行说明与开关；开启后才加载
// 角色、记忆与只读工具。启用位由独立命令保存，确认框说清关闭的四个后果。
import { computed, onMounted, ref, watch } from 'vue';
import { acpStore, acpStateLabel, check as checkAcp, chooseCliPath, forgetProjects, loadPreset, refreshAcpSettings, savePreset, setPresetEnabled } from './acp.js';
import { confirmDialog } from '../shell/notify.js';
import { isLoading } from '../shell/loading.js';

const DISABLED_NOTE = '开启后，Gemini 才会出现在工作台模型菜单，并应用下面的角色、记忆与工具设置。';
const ENABLED_NOTE = 'Gemini 已启用；保存的配置会在兼容的工作台启动时应用。';
const DISABLE_TITLE = '关闭 Gemini · Antigravity？';
const DISABLE_DETAIL = [
  '模型菜单里的 Gemini 项会消失。',
  '正在使用 Gemini 的工作台窗口需要重启工作台后才回到默认模型。',
  '已保存的角色与工具配置会保留，重新开启即恢复。',
  '未保存的改动会丢弃。',
].join('\n');

const role = ref('');
const recallMemory = ref(false);
const goalTool = ref(false);
const workspaceRead = ref(false);
const workspaceSearch = ref(false);
const openGroups = ref([]);
const busy = computed(() => isLoading('geminiPreset'));
const enabled = computed(() => acpStore.preset?.enabled === true);
const dirty = computed(() => role.value !== acpStore.preset?.role
  || recallMemory.value !== (acpStore.preset?.recallMemory === true)
  || goalTool.value !== (acpStore.preset?.goalTool === true)
  || workspaceRead.value !== (acpStore.preset?.workspaceRead === true)
  || workspaceSearch.value !== (acpStore.preset?.workspaceSearch === true));
const application = computed(() => (enabled.value
  ? ({
    applied: '当前工作台已应用保存的预设',
    pendingRestart: '已保存，重启工作台后生效',
    awaitingWorkbench: '等待兼容的工作台应用',
  })[acpStore.preset?.applyState]
  : ''));
const acpStateWord = computed(() => {
  if (acpStore.statusError) return '状态未知';
  if (!acpStore.status) return '读取中…';
  if (isLoading('acpCheck')) return '检测中…';
  return acpStateLabel(acpStore.status.state);
});
const acpLoginLabel = computed(() => {
  const state = acpStore.status?.loginState;
  return state === 'signed_in' ? '已登录' : state === 'needs_login' ? '需登录' : '待验证';
});
const acpKernelLabel = computed(() => {
  const { kernelVersion, kernelCompatible, kernelCompatibilityCode } = acpStore.status ?? {};
  if (kernelCompatible) return `内核 ${kernelVersion} 支持 Gemini`;
  if (kernelCompatibilityCode === 'version_too_old') return 'DSH 内核版本过旧，升级后可使用 Gemini';
  if (kernelCompatibilityCode === 'capability_missing') return '内核改动过大，Gemini 功能暂不可用，等待开发者适配';
  return '暂无法确认 DSH 内核支持 Gemini';
});
const approvedProjectCount = computed(() => acpStore.status?.approvedProjects?.length ?? 0);
// 环境未就绪不阻止编辑；这里只给一行原因，让用户知道为什么保存后还没法用。
const environmentReason = computed(() => {
  if (acpStore.statusError) return acpStore.statusError;
  if (!acpStore.status) return '正在读取 Antigravity 环境状态…';
  if (isLoading('acpCheck')) return '正在检测 Antigravity CLI…';
  const status = acpStore.status;
  if (!status.kernelCompatible) return acpKernelLabel.value;
  if (status.state === 'missing') return '未检测到 Antigravity CLI；可先编辑并保存预设，安装后重新检测。';
  if (status.state === 'detected' || status.state === 'unchecked' || !status.cliPath) {
    return 'Antigravity CLI 尚未确认；可先编辑并保存预设，确认路径后生效。';
  }
  if (status.state === 'needs_login' || status.loginState === 'needs_login') {
    return 'Antigravity 账号尚未登录；可先编辑并保存预设，登录后重新检测。';
  }
  if (status.state === 'incompatible') return acpKernelLabel.value;
  return '';
});
const roleSummary = computed(() => {
  const length = role.value.trim().length;
  return `${length ? `角色 ${length} 字` : '角色未填写'} · 记忆召回${recallMemory.value ? '开' : '关'}`;
});
const toolsSummary = computed(() => {
  const count = [goalTool.value, workspaceRead.value, workspaceSearch.value].filter(Boolean).length;
  return `${count} / 3 已开启`;
});
const environmentSummary = computed(() => `${acpStateWord.value} · ${acpLoginLabel.value} · ${
  approvedProjectCount.value ? `${approvedProjectCount.value} 个项目已授权` : '无已授权项目'
}`);

function applyTools(preset) {
  goalTool.value = preset === 'all';
  workspaceRead.value = preset !== 'off';
  workspaceSearch.value = preset !== 'off';
}

function save(recover = false) {
  return savePreset({
    role: role.value,
    recallMemory: recallMemory.value,
    goalTool: goalTool.value,
    workspaceRead: workspaceRead.value,
    workspaceSearch: workspaceSearch.value,
  }, recover);
}

async function onToggleEnabled(next) {
  if (!next) {
    const confirmed = await confirmDialog(DISABLE_TITLE, DISABLE_DETAIL, '关闭 Gemini');
    if (!confirmed) return;
  }
  const changed = await setPresetEnabled(next);
  if (!changed) return;
  if (next) await refreshAcpSettings();
}

async function forgetApprovedProjects() {
  const confirmed = await confirmDialog(
    '清除已记住的项目授权？',
    '清除后，下次打开各项目时需要重新确认授权。',
    '清除',
  );
  if (!confirmed) return;
  await forgetProjects();
}

async function checkSettingsCli() {
  const path = acpStore.status?.candidatePath;
  if (path) {
    const confirmed = await confirmDialog(
      '确认 Antigravity CLI 路径',
      `请确认这是你从 Google 官方渠道安装的 CLI。\n${path}`,
      '确认并检测',
    );
    if (!confirmed) return;
  }
  await checkAcp(path);
}

watch(() => acpStore.preset, (preset) => {
  role.value = preset?.role ?? '';
  recallMemory.value = preset?.recallMemory === true;
  goalTool.value = preset?.goalTool === true;
  workspaceRead.value = preset?.workspaceRead === true;
  workspaceSearch.value = preset?.workspaceSearch === true;
  if (!preset?.enabled) openGroups.value = [];
}, { immediate: true });
watch(enabled, (value) => { if (value) openGroups.value = []; });
onMounted(loadPreset);
</script>

<template>
  <div class="gemini-preset">
    <template v-if="acpStore.preset">
      <div class="gemini-preset__head">
        <p class="gemini-preset__lead">{{ enabled ? ENABLED_NOTE : DISABLED_NOTE }}</p>
        <el-switch
          :model-value="enabled"
          :loading="busy"
          :disabled="busy"
          aria-label="启用 Gemini · Antigravity 预设"
          @change="onToggleEnabled"
        />
      </div>
      <div v-if="!enabled && acpStore.preset.recoverable" class="gemini-preset__status" role="status">
        <span>{{ acpStore.preset.warning }}</span>
        <el-button size="small" :loading="busy" @click="save(true)">保留损坏原件并保存</el-button>
      </div>
      <template v-if="enabled">
        <div class="gemini-preset__summary" role="status">
          <span>CLI <strong>{{ acpStateWord }}</strong></span>
          <span>内核 <strong>{{ acpStore.status?.kernelCompatible ? '兼容' : '未就绪' }}</strong></span>
          <span>登录 <strong>{{ acpLoginLabel }}</strong></span>
          <span>授权项目 <strong>{{ approvedProjectCount ? `${approvedProjectCount} 个` : '无' }}</strong></span>
        </div>
        <p v-if="environmentReason" class="gemini-preset__status" role="status">{{ environmentReason }}</p>
        <el-collapse v-model="openGroups" class="gemini-preset__groups">
          <el-collapse-item name="role">
            <template #title>
              <span class="gemini-preset__group-title">
                <span class="gemini-preset__group-name">角色与记忆</span>
                <span class="gemini-preset__group-note">{{ roleSummary }}</span>
              </span>
            </template>
            <div class="gemini-preset__body">
              <label for="gemini-preset-role">预设角色</label>
              <el-input id="gemini-preset-role" v-model="role" type="textarea" :rows="3" :disabled="busy" />
              <el-switch
                v-model="recallMemory"
                :disabled="busy"
                aria-label="Gemini 预设召回工作台记忆"
                active-text="召回工作台记忆"
              />
            </div>
          </el-collapse-item>
          <el-collapse-item name="tools">
            <template #title>
              <span class="gemini-preset__group-title">
                <span class="gemini-preset__group-name">工具权限</span>
                <span class="gemini-preset__group-note">{{ toolsSummary }}</span>
              </span>
            </template>
            <div class="gemini-preset__body">
              <el-switch
                v-model="goalTool"
                :disabled="busy"
                aria-label="Gemini 预设读取会话目标"
                active-text="读取会话目标"
              />
              <el-switch
                v-model="workspaceRead"
                :disabled="busy"
                aria-label="Gemini 预设读取工作区文件"
                active-text="读取工作区文件"
              />
              <el-switch
                v-model="workspaceSearch"
                :disabled="busy"
                aria-label="Gemini 预设搜索工作区文本"
                active-text="搜索工作区文本"
              />
              <div class="gemini-preset__actions">
                <el-button size="small" :disabled="busy" title="关闭全部三个只读工具" @click="applyTools('off')">全部关闭</el-button>
                <el-button size="small" :disabled="busy" title="只开启工作区读取与搜索，不读取会话目标" @click="applyTools('readonly')">只读</el-button>
                <el-button size="small" :disabled="busy" title="开启全部三个只读工具" @click="applyTools('all')">全部开启</el-button>
              </div>
            </div>
          </el-collapse-item>
          <el-collapse-item name="environment">
            <template #title>
              <span class="gemini-preset__group-title">
                <span class="gemini-preset__group-name">环境详情</span>
                <span class="gemini-preset__group-note">{{ environmentSummary }}</span>
              </span>
            </template>
            <div class="gemini-preset__body">
              <div class="gemini-preset__detail">
                <div class="gemini-preset__detail-row">
                  <span>内核</span>
                  <span>{{ acpKernelLabel }}</span>
                </div>
                <div class="gemini-preset__detail-row">
                  <span>账号</span>
                  <span>{{ acpLoginLabel }}</span>
                </div>
                <div class="gemini-preset__detail-row">
                  <span>已授权项目</span>
                  <span>
                    {{ approvedProjectCount ? `已记住 ${approvedProjectCount} 个项目的 Antigravity 授权` : '无' }}
                    <el-button
                      v-if="approvedProjectCount"
                      text
                      size="small"
                      :loading="isLoading('acpForget')"
                      @click="forgetApprovedProjects"
                    >清除授权</el-button>
                  </span>
                </div>
                <div v-if="acpStore.status?.kernelCompatibilityReason" class="gemini-preset__detail-row">
                  <span>不兼容原因</span>
                  <span>{{ acpStore.status.kernelCompatibilityReason }}</span>
                </div>
              </div>
              <div class="gemini-preset__actions">
                <el-button
                  v-if="acpStore.statusError"
                  text
                  size="small"
                  :loading="isLoading('acpStatus')"
                  @click="refreshAcpSettings"
                >重试</el-button>
                <el-button
                  v-else-if="acpStore.status?.candidatePath"
                  text
                  size="small"
                  :loading="isLoading('acpCheck')"
                  @click="checkSettingsCli"
                >确认路径</el-button>
                <el-button
                  v-else-if="acpStore.status"
                  text
                  size="small"
                  :loading="isLoading('acpCheck')"
                  @click="checkSettingsCli"
                >重新检测</el-button>
                <el-button
                  v-if="acpStore.status"
                  text
                  size="small"
                  :loading="isLoading('acpChooseCli')"
                  @click="chooseCliPath"
                >选择 CLI</el-button>
              </div>
            </div>
          </el-collapse-item>
        </el-collapse>
        <div v-if="dirty && !acpStore.preset.recoverable" class="gemini-preset__actions">
          <el-button size="small" :loading="busy" @click="save()">保存预设</el-button>
        </div>
        <div v-if="acpStore.preset.recoverable" class="gemini-preset__actions">
          <el-button size="small" :loading="busy" @click="save(true)">保留损坏原件并保存</el-button>
        </div>
        <p v-if="application" class="gemini-preset__status" role="status">{{ application }}</p>
        <p v-if="acpStore.preset.warning" class="gemini-preset__status" role="status">{{ acpStore.preset.warning }}</p>
      </template>
    </template>
    <div v-else-if="acpStore.presetError" class="gemini-preset__actions" role="status">
      <span>{{ acpStore.presetError }}</span>
      <el-button text size="small" :loading="busy" @click="loadPreset">重试读取预设</el-button>
    </div>
  </div>
</template>

<style scoped>
.gemini-preset { margin-top: 12px; }
.gemini-preset :deep(.el-textarea) { display: block; margin-top: 4px; }
.gemini-preset__head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
}
.gemini-preset__lead {
  margin: 0;
  color: var(--text-secondary);
  font-size: var(--fs-5);
  line-height: 1.5;
}
.gemini-preset__summary {
  display: flex;
  flex-wrap: wrap;
  gap: 6px 16px;
  margin-top: 10px;
  color: var(--text-secondary);
  font-size: var(--fs-4);
}
.gemini-preset__summary strong { color: var(--text); font-weight: 600; }
.gemini-preset__status {
  margin: 6px 0 0;
  white-space: pre-line;
  overflow-wrap: anywhere;
  color: var(--text-secondary);
  font-size: var(--fs-4);
}
.gemini-preset__groups { margin-top: 10px; }
.gemini-preset__group-title {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 12px;
  width: 100%;
}
.gemini-preset__group-name { color: var(--text); font-size: var(--fs-5); }
.gemini-preset__group-note {
  color: var(--text-muted);
  font-size: var(--fs-3);
  font-weight: 400;
  text-align: right;
}
.gemini-preset__body {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.gemini-preset__body > label {
  color: var(--text-secondary);
  font-size: var(--fs-4);
}
.gemini-preset__actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
  margin-top: 8px;
}
.gemini-preset__detail {
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.gemini-preset__detail-row {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 12px;
  color: var(--text-secondary);
  font-size: var(--fs-4);
}
.gemini-preset__detail-row > span:last-child {
  color: var(--text);
  overflow-wrap: anywhere;
  text-align: right;
}
</style>
