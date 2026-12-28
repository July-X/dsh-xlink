<script setup>
import { ref, watch } from 'vue';

const props = defineProps({
  modelValue: { type: Boolean, default: false },
  busy: { type: Boolean, default: false },
  title: { type: String, default: '添加 OpenCode API Key' },
  description: { type: String, default: '' },
  labelPlaceholder: { type: String, default: '例如：主工作区 / 备用号' },
  keyPlaceholder: { type: String, default: '输入后加密保存，不会回显明文' },
  nameFieldLabel: { type: String, default: '备注名称（可选）' },
  keyFieldLabel: { type: String, default: 'API Key' },
});
const emit = defineEmits(['update:modelValue', 'submit']);

const label = ref('');
const apiKey = ref('');

function reset() {
  label.value = '';
  apiKey.value = '';
}

watch(
  () => props.modelValue,
  (open) => {
    if (!open) reset();
  }
);

function onClose() {
  if (props.busy) return;
  reset();
  emit('update:modelValue', false);
}

function onSubmit() {
  if (props.busy) return;
  const key = apiKey.value.trim();
  if (!key) return;
  const name = label.value.trim();
  emit('submit', { label: name, apiKey: key });
}
</script>

<template>
  <el-dialog
    :model-value="modelValue"
    :title="title"
    width="420px"
    :close-on-click-modal="false"
    :close-on-press-escape="!busy"
    :show-close="!busy"
    @close="onClose"
  >
    <div class="accounts-dialog-body">
      <p
        v-if="description"
        style="margin: 0; color: var(--text-secondary); font-size: var(--fs-4); line-height: 1.5"
      >
        {{ description }}
      </p>
      <label class="accounts-field">
        <span>{{ nameFieldLabel }}</span>
        <el-input v-model="label" :placeholder="labelPlaceholder" maxlength="40" />
      </label>
      <label class="accounts-field">
        <span>{{ keyFieldLabel }}</span>
        <el-input
          v-model="apiKey"
          type="password"
          show-password
          :placeholder="keyPlaceholder"
          autocomplete="off"
          @keydown.enter.prevent="onSubmit"
        />
      </label>
    </div>
    <template #footer>
      <el-button :disabled="busy" @click="onClose">取消</el-button>
      <el-button type="primary" :loading="busy" :disabled="busy || !apiKey.trim()" @click="onSubmit">
        保存
      </el-button>
    </template>
  </el-dialog>
</template>
