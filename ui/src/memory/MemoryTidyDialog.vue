<script setup>
// 离线整理弹窗：把「疑似同一条的不同说法」分组摆出来，每组选一条保留，其余停用。
//
// ## 三条纪律
//
// 1. **只停用、不删除、不自动合并正文**：停用可随时恢复；合并正文是编辑动作，
//    不能让一个启发式替用户写。
// 2. **建议不是裁决**：默认保留项按固定/已验证/使用次数排序，但用户可以在每组里改。
// 3. **只处理用户看得见的那份清单**：`groups` 由面板从当前筛选后的列表算出来，
//    弹窗不自己去读库，也不扩大范围。
import { computed, ref, watch } from 'vue';

import { shortTime, scopeText, verificationText } from './memory.js';
import { tidyApplyPlan } from './similar.js';

const props = defineProps({
  modelValue: { type: Boolean, default: false },
  /// `similar.js::tidyClusters` 的产物：`{ suggestedId, members }[]`。
  groups: { type: Array, default: () => [] },
  busy: { type: Boolean, default: false },
  /// 一次整理的上限（后端 `memory_status` 给的真值，前端不抄）。
  maxGroups: { type: Number, default: 0 },
  maxDuplicates: { type: Number, default: 0 },
});

const emit = defineEmits(['update:modelValue', 'apply']);

/// 与 `groups` 一一对应的选择：`{ enabled, keepId }`。打开时重置为「全选 + 建议保留」。
const choices = ref([]);
watch(
  () => [props.modelValue, props.groups],
  () => {
    if (!props.modelValue) return;
    choices.value = props.groups.map((group) => ({ enabled: true, keepId: group.suggestedId }));
  },
  { immediate: true },
);

/// 一次整理有上限（后端给的真值）。超出的组**本轮不处理**，标出来，
/// 而不是发过去让后端整批拒收——用户看到的是「哪几组这轮没动」。
const limits = computed(() => ({
  groups: props.maxGroups > 0 ? props.maxGroups : 0,
  duplicates: props.maxDuplicates > 0 ? props.maxDuplicates : 0,
}));
const plan = computed(() => tidyApplyPlan(props.groups, choices.value, limits.value));
const enabledGroups = computed(() => plan.value.groups.length);
/// 超出上限、本轮不处理的组（按组序号）。
const deferred = computed(() => new Set(plan.value.deferred));
function isDeferred(index) {
  return deferred.value.has(index);
}

function setEnabled(index, enabled) {
  choices.value[index] = { ...(choices.value[index] || {}), enabled };
}

function setKeep(index, keepId) {
  choices.value[index] = { ...(choices.value[index] || {}), keepId };
}

function close() {
  if (!props.busy) emit('update:modelValue', false);
}

function apply() {
  if (!plan.value.disabled || props.busy) return;
  emit('apply', plan.value.groups);
}

function choiceOf(index) {
  return choices.value[index] || { enabled: true, keepId: props.groups[index]?.suggestedId };
}
</script>

<template>
  <el-dialog
    :model-value="modelValue"
    title="整理疑似重复"
    width="760px"
    class="memory-tidy-dialog"
    :close-on-click-modal="!busy"
    :close-on-press-escape="!busy"
    :show-close="!busy"
    @update:model-value="(value) => !busy && emit('update:modelValue', value)"
  >
    <p class="memory-tidy__lead">
      只停用、不删除；停用后可在列表里点开该条，用「启用」恢复。系统不会自动合并正文——
      需要合并时，先编辑要保留的那条，再回来整理。
    </p>
    <p v-if="limits.groups || limits.duplicates" class="memory-hint">
      一次最多整理 {{ limits.groups }} 组、停用 {{ limits.duplicates }} 条；超出的组本轮不处理，
      处理完这一轮再开一次即可。
    </p>

    <p v-if="!groups.length" class="memory-hint">没有发现内容高度相似的记忆。</p>

    <div v-for="(group, index) in groups" :key="group.suggestedId" class="memory-tidy__group">
      <div class="memory-tidy__head">
        <el-checkbox
          :model-value="choiceOf(index).enabled && !isDeferred(index)"
          :disabled="busy || isDeferred(index)"
          @update:model-value="(value) => setEnabled(index, value)"
        >
          处理这组（{{ group.members.length }} 条）
        </el-checkbox>
        <span v-if="isDeferred(index)" class="memory-badge">本轮不处理（超出一次上限）</span>
        <span class="memory-tidy__hint">选一条保留，其余停用</span>
      </div>

      <el-radio-group
        class="memory-tidy__choices"
        :model-value="choiceOf(index).keepId"
        :disabled="busy || !choiceOf(index).enabled"
        @update:model-value="(value) => setKeep(index, value)"
      >
        <el-radio
          v-for="member in group.members"
          :key="member.id"
          :value="member.id"
          class="memory-tidy__item"
        >
          <span class="memory-tidy__title">{{ member.title || '（无标题）' }}</span>
          <span class="memory-tidy__badges">
            <span v-if="member.id === group.suggestedId" class="memory-badge">建议保留</span>
            <span v-if="member.pinned" class="memory-badge">固定</span>
            <span class="memory-tidy__meta">
              {{ scopeText(member) }} · {{ verificationText(member.verification) }}
              <template v-if="member.use_count"> · 读过 {{ member.use_count }} 次</template>
              · 更新于 {{ shortTime(member.updated_at) }}
            </span>
          </span>
          <span class="memory-tidy__body">{{ member.body || '（无正文）' }}</span>
        </el-radio>
      </el-radio-group>
    </div>

    <template #footer>
      <span class="memory-tidy__summary">
        已选 {{ enabledGroups }} 组，将停用 {{ plan.disabled }} 条
      </span>
      <el-button :disabled="busy" @click="close">取消</el-button>
      <el-button
        type="primary"
        :loading="busy"
        :disabled="busy || !plan.disabled"
        @click="apply"
      >
        停用这些重复项
      </el-button>
    </template>
  </el-dialog>
</template>