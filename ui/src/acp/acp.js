// Gemini · Antigravity ACP：设置页的 CLI 状态与授权项目管理。
// 独立的「会话」面板已按用户要求移除；Gemini 只在 DSH 工作台里通过原生模型菜单使用。
// 真相全在 Rust 侧（CLI 校验、探测、已记住的项目），这里只镜像视图。
import { reactive } from 'vue';
import { invoke } from '../shell/bridge.js';
import { singleFlight } from '../shell/async.js';
import { withLoading } from '../shell/loading.js';
import { formatActionError, toastActionError, toastSuccess } from '../shell/notify.js';

export const acpStore = reactive({
  status: null,
  statusError: '',
  projectsError: '',
  preset: null,
  presetError: '',
});

function describe(prefix, error, nextStep) {
  return formatActionError(prefix, error, nextStep);
}

function applyStatus(raw) {
  if (!raw || typeof raw !== 'object') return null;
  acpStore.status = raw;
  return raw;
}

export const loadAcpStatus = singleFlight(() => {
  return withLoading('acpStatus', async () => {
    try {
      const status = await invoke('acp_status');
      acpStore.statusError = '';
      return applyStatus(status);
    } catch (error) {
      acpStore.statusError = describe('读取 Gemini 状态失败', error);
      return null;
    }
  });
});

// 只对用户确认过的 CLI 自动复验（重启后探测结果不在内存里）；
// 没确认过就替用户运行 agy 属于越权，交给「重新检测」按钮。
export async function refreshAcpSettings() {
  const status = await loadAcpStatus();
  if (status?.cliPath && status.state === 'unchecked') await check();
}

// 授权项目撤销：后端返回移除后的完整状态，列表与数量都按它回填，不做乐观删除。
function updateApprovedProjects(key, errorPrefix, command, args) {
  return withLoading(key, async () => {
    try {
      applyStatus(await invoke(command, args));
      acpStore.statusError = '';
      acpStore.projectsError = '';
      return true;
    } catch (error) {
      acpStore.projectsError = describe(errorPrefix, error, '请检查配置目录权限后重试');
      toastActionError(errorPrefix, error, '请检查配置目录权限后重试');
      return false;
    }
  });
}

export function forgetProject(project) {
  return updateApprovedProjects(
    'acpForgetProject',
    '移除项目授权失败',
    'acp_forget_project',
    { project },
  );
}

export function forgetAllProjects() {
  return updateApprovedProjects(
    'acpForgetProjects',
    '清除项目授权失败',
    'acp_forget_projects',
  );
}

export function loadPreset() {
  return withLoading('geminiPreset', async () => {
    try {
      acpStore.preset = await invoke('acp_get_preset');
      acpStore.presetError = '';
    } catch (error) {
      acpStore.preset = null;
      acpStore.presetError = describe('读取 Gemini 预设失败', error);
    }
  });
}

// 损坏的偏好文件不能走普通保存（load 会失败，也没有旧接线可编辑）。这条动作
// 用工作台卡片同一份 recover 语义：先把原始字节备份到同目录，再写入表单值。
// 壳设置只在禁用态或卡片不可用时需要它，所以不保留通用 savePreset。
export function recoverPreset() {
  const preset = acpStore.preset;
  if (!preset) return Promise.resolve(false);
  const preferences = {
    recallMemory: preset.recallMemory === true,
    goalTool: preset.goalTool === true,
    workspaceRead: preset.workspaceRead === true,
    workspaceSearch: preset.workspaceSearch === true,
  };
  return withLoading('geminiPreset', async () => {
    try {
      acpStore.preset = await invoke('acp_save_preset', { preferences, recover: true });
      acpStore.presetError = '';
      toastSuccess('Gemini 预设已恢复并保存');
      return true;
    } catch (error) {
      toastActionError('恢复 Gemini 预设失败', error, '请检查配置目录后重试');
      return false;
    }
  });
}

// 启用开关是独立写动作：值只来自用户拨动，不携带面板里未保存的草稿。
export function setPresetEnabled(enabled) {
  return withLoading('geminiPreset', async () => {
    try {
      acpStore.preset = await invoke('acp_set_preset_enabled', { enabled });
      acpStore.presetError = '';
      toastSuccess(enabled ? 'Gemini 已启用' : 'Gemini 已关闭');
      return true;
    } catch (error) {
      toastActionError(
        enabled ? '启用 Gemini 失败' : '关闭 Gemini 失败',
        error,
        '请检查配置目录权限后重试',
      );
      return false;
    }
  });
}

// 自定义安装位置的手动出处：工作台的首次确认只扫描官方默认目录。
export function chooseCliPath() {
  return withLoading('acpChooseCli', async () => {
    try {
      const path = await invoke('acp_pick_cli');
      if (!path) return false;
      applyStatus(await invoke('acp_set_cli_path', { path }));
      acpStore.statusError = '';
      return true;
    } catch (error) {
      toastActionError('选择 CLI 失败', error, '请选择从 Google 官方渠道安装的 agy 可执行文件');
      return false;
    }
  });
}

export function check(confirmedPath = null) {
  return withLoading('acpCheck', async () => {
    try {
      applyStatus(await invoke('acp_check', { confirmedPath }));
      acpStore.statusError = '';
      return true;
    } catch (error) {
      toastActionError('检测 Antigravity CLI 失败', error, '请确认 CLI 路径有效后重试');
      return false;
    }
  });
}
