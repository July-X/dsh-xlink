<script setup>
// 「回退到内置版本」动作。只在当前安装版本与内置快照 commit 不一致时出现；
// 点击先弹确认框（写明会替换当前更新版、保留当前启用状态、之后仍可更新），
// 确认后走统一 loading key 与进度提示，避免连点或与其它动作串行。
import { computed } from 'vue';
import { RefreshLeft } from '@element-plus/icons-vue';
import { canRollbackBuiltin, rollbackBuiltinSkill, rollbackConfirmText } from './builtinSnapshot.js';
import { confirmDialog } from '../shell/notify.js';
import { globalBusy, isLoading, withLoading } from '../shell/loading.js';

const props = defineProps({ row: { type: Object, required: true } });
const visible = computed(() => canRollbackBuiltin(props.row));
const loadingKey = computed(() => 'builtinRollback:' + props.row.id);

async function rollback() {
  const ok = await confirmDialog('回退到内置版本？', rollbackConfirmText(props.row), '回退');
  if (!ok) return;
  await withLoading(loadingKey.value, () => rollbackBuiltinSkill(props.row.id));
}
</script>

<template>
  <el-tooltip
    v-if="visible"
    placement="top"
    effect="dark"
    content="回退到应用内置的 pstack 快照（离线，保留当前启用状态）"
  >
    <el-button
      class="entity-action"
      size="small"
      circle
      :icon="RefreshLeft"
      :loading="isLoading(loadingKey)"
      :disabled="globalBusy"
      :aria-label="'回退 ' + row.name + ' 到内置版本'"
      :title="'回退 ' + row.name + ' 到内置版本'"
      @click="rollback"
    />
  </el-tooltip>
</template>
