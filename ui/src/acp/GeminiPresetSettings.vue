<script setup>
import { computed, onMounted, shallowRef, watch } from 'vue';
import { QuestionFilled } from '@element-plus/icons-vue';
import { acpStore, loadPreset, savePreset } from './acp.js';
import { isLoading } from '../shell/loading.js';

const role = shallowRef('');
const recallMemory = shallowRef(false);
const goalTool = shallowRef(false);
const workspaceRead = shallowRef(false);
const workspaceSearch = shallowRef(false);
const busy = computed(() => isLoading('geminiPreset'));
const dirty = computed(() => role.value !== acpStore.preset?.role
  || recallMemory.value !== acpStore.preset?.recallMemory
  || goalTool.value !== (acpStore.preset?.goalTool === true)
  || workspaceRead.value !== (acpStore.preset?.workspaceRead === true)
  || workspaceSearch.value !== (acpStore.preset?.workspaceSearch === true));
const application = computed(() => ({
  applied: '当前工作台已应用保存的预设',
  pendingRestart: '已保存，重启工作台后生效',
  awaitingWorkbench: '等待兼容的工作台应用',
})[acpStore.preset?.applyState]);
const note = '仅作用于 Gemini · Antigravity Agent 预设。角色留空使用默认行为。召回仅转发工作台已为本轮召回的记忆。文件工具仅支持 Windows 本地 NTFS 工作区，搜索限定在 Git 工作区的单个目录。读取和搜索须逐次批准，完全访问模式下隐藏这两项工具。保存后下次启动兼容的 DSH 工作台时生效。';

function save(recover = false) {
  return savePreset({
    role: role.value,
    recallMemory: recallMemory.value,
    goalTool: goalTool.value,
    workspaceRead: workspaceRead.value,
    workspaceSearch: workspaceSearch.value,
  }, recover);
}

watch(() => acpStore.preset, (preset) => {
  role.value = preset?.role ?? '';
  recallMemory.value = preset?.recallMemory ?? false;
  goalTool.value = preset?.goalTool === true;
  workspaceRead.value = preset?.workspaceRead === true;
  workspaceSearch.value = preset?.workspaceSearch === true;
}, { immediate: true });
onMounted(loadPreset);
</script>

<template>
  <div class="gemini-preset">
    <template v-if="acpStore.preset">
      <label for="gemini-preset-role">Gemini 预设角色</label>
      <el-tooltip placement="bottom-start" :show-after="80">
        <template #content><div class="card-info-tooltip">{{ note }}</div></template>
        <el-icon class="card-info-icon" tabindex="0" :aria-label="note"><QuestionFilled /></el-icon>
      </el-tooltip>
      <el-input id="gemini-preset-role" v-model="role" type="textarea" :rows="2" :disabled="busy" />
      <div class="gemini-preset__actions">
        <el-switch v-model="recallMemory" :disabled="busy" aria-label="Gemini 预设召回工作台记忆" active-text="召回工作台记忆" />
        <el-switch v-model="goalTool" :disabled="busy" aria-label="Gemini 预设读取会话目标" active-text="允许读取会话目标" />
        <el-switch v-model="workspaceRead" :disabled="busy" aria-label="Gemini 预设读取工作区文件" active-text="允许读取工作区文件" />
        <el-switch v-model="workspaceSearch" :disabled="busy" aria-label="Gemini 预设搜索工作区文本" active-text="允许搜索工作区文本" />
        <el-button v-if="acpStore.preset.recoverable" size="small" :loading="busy" @click="save(true)">保留损坏原件并保存</el-button>
        <el-button v-else size="small" :disabled="!dirty" :loading="busy" @click="save()">保存预设</el-button>
      </div>
      <p v-if="application" class="gemini-preset__status" role="status">{{ application }}</p>
      <p v-if="acpStore.preset.warning" class="gemini-preset__status" role="status">{{ acpStore.preset.warning }}</p>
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
.gemini-preset__status { margin: 6px 0 0; white-space: pre-line; overflow-wrap: anywhere; }
.gemini-preset__actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  margin-top: 6px;
}
</style>
