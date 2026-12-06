<script setup>
// Gemini · Antigravity 的壳侧入口：只保留启用开关与环境诊断。
// 角色跟随 DSH 当前预设；记忆与工具属于工作台插件自带的设置卡
// （「设置 → 模型」页尾），壳设置不再维护第二份表单与保存按钮。
import { computed, onMounted } from 'vue';
import { acpStore, loadPreset, recoverPreset, refreshAcpSettings, setPresetEnabled } from './acp.js';
import GeminiDiagnostics from './GeminiDiagnostics.vue';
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
        <GeminiDiagnostics />
        <p class="gemini-preset__hint">{{ WORKBENCH_HINT }}</p>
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
