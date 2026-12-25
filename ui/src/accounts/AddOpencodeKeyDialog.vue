<script setup>
import { ref, watch } from 'vue';

const props = defineProps({
  modelValue: { type: Boolean, default: false },
  busy: { type: Boolean, default: false },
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
    title="添加 OpenCode API Key"
    width="420px"
    :close-on-click-modal="false"
    @close="onClose"
  >
    <div class="oc-dialog-body">
      <label class="oc-field">
        <span>备注名称（可选）</span>
        <el-input v-model="label" placeholder="例如：主工作区 / 备用号" maxlength="40" />
      </label>
      <label class="oc-field">
        <span>API Key</span>
        <el-input
          v-model="apiKey"
          type="password"
          show-password
          placeholder="输入后加密保存，不会回显明文"
          autocomplete="off"
          @keydown.enter.prevent="onSubmit"
        />
      </label>
    </div>
    <template #footer>
      <el-button @click="onClose">取消</el-button>
      <el-button type="primary" :loading="busy" :disabled="busy || !apiKey.trim()" @click="onSubmit">
        保存
      </el-button>
    </template>
  </el-dialog>
</template>

<style scoped>
.oc-dialog-body {
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.oc-field {
  display: flex;
  flex-direction: column;
  gap: 6px;
  font-size: var(--fs-4);
  color: var(--text-secondary);
}
</style>
