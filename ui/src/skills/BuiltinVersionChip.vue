<script setup>
// 包行版本格里的「内置 <版本>」chip。只有后端给了内置快照元数据、且包 id
// 与内置包一致时才渲染——判据与文案都来自壳，模板不做字符串解析。
import { computed } from 'vue';
import { builtinChipLabel } from './builtinSnapshot.js';

const props = defineProps({ row: { type: Object, required: true } });
const label = computed(() => builtinChipLabel(props.row));
</script>

<template>
  <el-tooltip
    v-if="label"
    placement="top"
    effect="dark"
    :content="'应用内置快照 ' + row.builtin_version + '；当前安装版本不同时可在操作区回退'"
  >
    <span class="builtin-chip">{{ label }}</span>
  </el-tooltip>
</template>
