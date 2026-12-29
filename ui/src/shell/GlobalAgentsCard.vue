<script setup>
import { computed, ref, watch } from 'vue';
import { Document, InfoFilled } from '@element-plus/icons-vue';
import { store } from '../store.js';
import { invoke } from './bridge.js';
import { confirmDialog, toastError, toastSuccess } from './notify.js';

const view = ref(null);
const draft = ref('');
const error = ref('');
const busy = ref(false);
const detail = ref(null);
const dirty = computed(() => !!view.value && draft.value !== view.value.text);
const bytes = computed(() => new TextEncoder().encode(draft.value).length);
const limit = computed(() => view.value?.max_bytes ?? 16384);
const labels = { dsh: 'DeepSeek', mcode: 'MiniMax Code' };
const status = { unconfigured: '未启用', pending: '待应用', applied: '已同步文件', conflict: '需处理' };
const actions = { keep_local: '保留本地规则并重新接入', replace_block: '恢复全局区块', promote_identical: '合并完全相同的规则' };
const tip = '仅编辑一份通用规则。已停止的内核下次启动时应用；已运行的工作台和会话不会被强制重启。项目及实例局部规则保留。';
function adopt(value) { view.value = value; draft.value = value.text; }
async function run(action) {
  if (busy.value) return;
  busy.value = true; error.value = '';
  try { await action(); } catch (e) { error.value = String(e); toastError(error.value); }
  finally { busy.value = false; }
}
async function load(force = false) {
  if (!force && dirty.value) return;
  if (force && dirty.value && !await confirmDialog('重新读取规则', '当前草稿还未保存。重新读取将丢弃当前草稿。', '重新读取')) return;
  await run(async () => adopt(await invoke('get_global_agents')));
}
watch(() => store.activePanel, (panel) => { if (panel === 'settings') load(); }, { immediate: true });
async function save() {
  if (!view.value || bytes.value > limit.value) return;
  if (view.value.exists && view.value.text.trim() && !draft.value.trim() && !await confirmDialog('清空全局规则', '下次启动时仅移除已管理的共同规则，保留实例原有规则。', '清空并保存')) return;
  await run(async () => { adopt(await invoke('save_global_agents', { text: draft.value, expectedRevision: view.value.revision })); toastSuccess('全局规则已保存；下次安全启动应用'); });
}
async function openDir() { await run(() => invoke('open_global_agents_dir')); }
async function preview(row) {
  await run(async () => { detail.value = { row, data: await invoke('preview_global_agents', { family: row.family, id: row.id }) }; });
}
async function resolve(mode) {
  const selected = detail.value;
  if (!selected || !selected.data.revision) return;
  if (!await confirmDialog(actions[mode], '保留原文件备份；此次仅记录处理决定。目标实例下次安全启动时再次核对内容并应用。', '确认')) return;
  await run(async () => {
    const result = await invoke('resolve_global_agents_conflict', {
      family: selected.row.family, id: selected.row.id, mode,
      expectedRevision: selected.data.revision, expectedFileDigest: selected.data.file_digest,
    });
    if (dirty.value) view.value = { ...view.value, instances: result.instances };
    else adopt(result);
    detail.value = null; toastSuccess('已记录处理决定，下次启动时应用');
  });
}
async function copyToDraft() {
  if (!detail.value) return;
  if (dirty.value && !await confirmDialog('载入本地规则', '替换尚未保存的编辑草稿？原生规则文件不会改变。', '载入草稿')) return;
  draft.value = detail.value.data.text.replace(/^\uFEFF/, '');
  detail.value = null;
}
</script>

<template>
  <div class="card global-agents-card">
    <div class="card-head">
      <h2 class="card-title-with-tip">
        <span class="card-title-icon" aria-hidden="true"><el-icon><Document /></el-icon></span>
        全局规则
        <el-tooltip :content="tip" placement="bottom-start" :show-after="80">
          <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="tip"><InfoFilled /></el-icon>
        </el-tooltip>
      </h2>
      <span class="muted global-agents-count" :class="{ 'global-agents-over': bytes > limit }">{{ bytes.toLocaleString() }} / {{ limit.toLocaleString() }} B</span>
    </div>
    <p v-if="view" class="muted global-agents-path">{{ view.path }}</p>
    <p v-if="view?.problem" class="global-agents-over" role="alert">中央文件有问题：{{ view.problem }}。在下方修改后保存即可修复。</p>
    <el-input v-model="draft" type="textarea" :rows="6" :disabled="busy || !view" resize="vertical" aria-label="全局 AGENTS.md" placeholder="# 所有支持内核共用的开发规则" />
    <p v-if="bytes > limit" class="global-agents-over" role="status">已超出 {{ limit.toLocaleString() }} 字节上限，保存前请精简</p>
    <div class="global-agents-actions">
      <el-button plain :disabled="busy" @click="openDir">打开文件夹</el-button>
      <el-button plain :disabled="busy" @click="load(true)">重新读取</el-button>
      <el-button type="primary" :loading="busy" :disabled="busy || !view || bytes > limit || (view.exists && !dirty)" @click="save">保存</el-button>
    </div>
    <p v-if="error" class="global-agents-over" role="alert">{{ error }}</p>
    <p v-if="view?.instances_error" class="global-agents-over" role="alert">实例状态读取失败：{{ view.instances_error }}</p>
    <div v-if="view" class="page-list">
      <div v-for="row in view.instances" :key="`${row.family}/${row.id}`" class="page-list-row">
        <div class="page-list-main">
          <h3 class="page-list-title">{{ labels[row.family] || row.family }} · {{ row.id }}</h3>
          <p class="page-list-meta">{{ status[row.status] || row.status }} · {{ row.message }}</p>
        </div>
        <el-button plain :disabled="busy" @click="preview(row)">查看</el-button>
      </div>
      <div class="page-list-row"><div class="page-list-main"><h3 class="page-list-title">Antigravity</h3><p class="page-list-meta">仅在 ACP 握手明确支持时追加；旧会话可能仍使用旧规则</p></div></div>
    </div>
    <el-dialog :model-value="!!detail" title="实例规则" width="min(640px, 92vw)" append-to-body :close-on-click-modal="false" @update:model-value="(open) => !open && (detail = null)">
      <template v-if="detail">
        <p class="muted global-agents-path">{{ detail.data.path }}</p>
        <el-input :model-value="detail.data.text" type="textarea" :rows="9" readonly aria-label="实例当前 AGENTS.md" />
        <p class="muted">可将未管理的实例规则载入全局编辑草稿，保存后再选择合并完全相同的本地规则。无法自动处理的损坏标记需手动修复。</p>
        <div class="global-agents-actions">
          <el-button v-if="!detail.data.text.includes('<!-- dsh-xlink:global-agents:')" plain :disabled="busy" @click="copyToDraft">载入全局草稿</el-button>
          <el-button v-for="mode in detail.data.choices" :key="mode" type="primary" plain :disabled="busy" @click="resolve(mode)">{{ actions[mode] }}</el-button>
        </div>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.global-agents-count { font-variant-numeric: tabular-nums; white-space: nowrap; }
.global-agents-path { overflow-wrap: anywhere; font-size: var(--fs-2); margin: 0 0 8px; }
.global-agents-actions { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: 6px; margin: 8px 0; }
.global-agents-actions :deep(.el-button + .el-button) { margin-left: 0; }
.global-agents-over { color: var(--danger); }
.global-agents-card :deep(.el-textarea__inner) { font-family: var(--font-mono, monospace); }
</style>
