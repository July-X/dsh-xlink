<script setup>
// Gemini · Antigravity 的壳侧入口：只保留启用开关与环境摘要。
// 角色跟随 DSH 当前预设；记忆与工具属于工作台插件自带的设置卡
// （「设置 → 模型」页尾），壳设置不再维护第二份表单与保存按钮。
import { computed, onMounted } from 'vue';
import { acpStore, acpStateLabel, check as checkAcp, chooseCliPath, loadPreset, recoverPreset, refreshAcpSettings, setPresetEnabled } from './acp.js';
import { confirmDialog } from '../shell/notify.js';
import { isLoading } from '../shell/loading.js';

const DISABLED_NOTE = '开启后，Gemini 才会出现在工作台模型菜单。';
const ENABLED_NOTE = 'Gemini 已启用；保存的配置会在兼容的工作台启动时应用。';
const WORKBENCH_HINT = '角色跟随 DSH 当前预设；跟随状态与工具在工作台「设置 → 模型」里查看。';
const DISABLE_TITLE = '关闭 Gemini · Antigravity？';
const DISABLE_DETAIL = [
  '模型菜单里的 Gemini 项会消失。',
  '正在使用 Gemini 的工作台窗口需要重启工作台后才回到默认模型。',
  '已保存的工具配置会保留，重新开启即恢复；角色继续跟随 DSH 当前预设。',
  '未保存的改动会丢弃。',
].join('\n');

const busy = computed(() => isLoading('geminiPreset'));
const enabled = computed(() => acpStore.preset?.enabled === true);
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
// 设计稿 §10：设置页要显示内核能力缺失的具体原因，不能只剩「未就绪」。
const kernelCompatibilityReason = computed(() => (acpStore.status?.kernelCompatibilityReason ?? '').trim());
const approvedProjectCount = computed(() => acpStore.status?.approvedProjects?.length ?? 0);
// 环境未就绪不阻止开关；这里只给一行原因，让用户知道为什么开启后还不能用。
const environmentReason = computed(() => {
  if (acpStore.statusError) return acpStore.statusError;
  if (!acpStore.status) return '正在读取 Antigravity 环境状态…';
  if (isLoading('acpCheck')) return '正在检测 Antigravity CLI…';
  const status = acpStore.status;
  if (!status.kernelCompatible) return acpKernelLabel.value;
  if (status.state === 'missing') return '未检测到 Antigravity CLI；安装后重新检测即可。';
  if (status.state === 'detected' || status.state === 'unchecked' || !status.cliPath) {
    return 'Antigravity CLI 尚未确认；确认路径后生效。';
  }
  if (status.state === 'needs_login' || status.loginState === 'needs_login') {
    return 'Antigravity 账号尚未登录；登录后重新检测。';
  }
  if (status.state === 'incompatible') return acpKernelLabel.value;
  return '';
});

async function onToggleEnabled(next) {
  if (!next) {
    const confirmed = await confirmDialog(DISABLE_TITLE, DISABLE_DETAIL, '关闭 Gemini');
    if (!confirmed) return;
  }
  // 损坏的预设不能直接 load() 写启用位；先保留原件恢复成可读 JSON，再拨开关。
  // 这样禁用态没有工作台卡片时，用户仍能靠壳设置自己解开死锁。
  if (acpStore.preset?.recoverable) {
    const recovered = await recoverPreset();
    if (!recovered) return;
  }
  const changed = await setPresetEnabled(next);
  if (!changed) return;
  if (next) await refreshAcpSettings();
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
      <p v-if="acpStore.preset.warning" class="gemini-preset__status" role="status">{{ acpStore.preset.warning }}</p>
      <div v-if="acpStore.preset.recoverable" class="gemini-preset__actions">
        <el-button size="small" :loading="busy" @click="recoverPreset">保留损坏原件并保存</el-button>
      </div>
      <template v-if="enabled">
        <div class="gemini-preset__summary" role="status">
          <span>CLI <strong>{{ acpStateWord }}</strong></span>
          <span>内核 <strong>{{ acpStore.status?.kernelCompatible ? '兼容' : '未就绪' }}</strong></span>
          <span>登录 <strong>{{ acpLoginLabel }}</strong></span>
          <span>授权项目 <strong>{{ approvedProjectCount ? `${approvedProjectCount} 个` : '无' }}</strong></span>
        </div>
        <p v-if="kernelCompatibilityReason" class="gemini-preset__status gemini-preset__kernel-reason" role="status">
          内核不兼容原因：{{ kernelCompatibilityReason }}
        </p>
        <p v-if="environmentReason" class="gemini-preset__status" role="status">{{ environmentReason }}</p>
      </template>
      <p class="gemini-preset__hint">{{ WORKBENCH_HINT }}</p>
      <div v-if="enabled && (acpStore.statusError || acpStore.status)" class="gemini-preset__actions">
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
    </template>
    <div v-else-if="acpStore.presetError" class="gemini-preset__actions" role="status">
      <span>{{ acpStore.presetError }}</span>
      <el-button text size="small" :loading="busy" @click="loadPreset">重试读取预设</el-button>
    </div>
  </div>
</template>

<style scoped>
.gemini-preset { margin-top: 12px; }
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
.gemini-preset__hint {
  margin: 8px 0 0;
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
</style>
