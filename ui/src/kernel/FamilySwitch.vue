<script setup>
import { computed, ref, watch } from 'vue';
import { globalBusy, isLoading } from '../shell/loading.js';
import { vSlideSelection } from '../shell/slideSelection.js';
import { memoryStore } from '../memory/memory.js';
import { instanceStore, loadKernelFamily } from './instance.js';
import { mcodeExperience } from './experience.js';

// 内核族切换器（受控组件）。
//
// **它不再是页面级页签**：内核维度是那几个与内核指向性绑定的控件的属性，不是
// 整页的属性。用量分析、插件、技能、设置这些页的数据与内核无关——让整页跟着
// 内核翻，等于把「公共数据」画成「另一个内核的数据」。
//
// 选中值由页面持有：三个绑定页各有一份（`instance.js` 的 pageFamilies），在概览
// 切内核不会动记忆页和内核版本页。落盘、并发与错误状态仍走 instanceStore。
//
// 形状是分段控件而不是页签条：页签条读起来是「下面这一页换内容」，这里是
// 「这一页里这几张卡换数据源」。
const props = defineProps({
  // 本页当前选中的内核族。
  modelValue: { type: String, required: true },
  // 两套工作台状态（键 dsh / mcode）。只有概览页传：那里切换器同时汇报两个
  // 内核跑没跑；内核版本页与记忆页只拿它选数据源，不传即不渲染。
  statuses: { type: Object, default: null },
  // 每个内核对应的行内操作（如概览页的启停按钮，键 dsh / mcode）。
  // 只有概览页传；内核版本页不传即不渲染。
  actions: { type: Object, default: null },
});
const emit = defineEmits(['update:modelValue']);

// 体验入口关掉时 options 为空，模板的 v-if 让整枚控件不渲染。
const options = computed(() =>
  mcodeExperience.value
    ? [
        { id: 'dsh', label: 'DeepSeek' },
        { id: 'mcode', label: 'MiniMax', experimental: true },
      ]
    : []
);

const disabled = computed(
  () =>
    globalBusy.value ||
    memoryStore.editorVisible ||
    isLoading('memorySave') ||
    !instanceStore.familyLoaded ||
    isLoading('loadKernelFamily') ||
    instanceStore.familySwitching ||
    !!instanceStore.familyError,
);

const tabsEl = ref(null);
let restoreFocus = false;

// 方向键在两个内核之间移动（分段控件的键盘形态：左右键换选中项，焦点跟着走）。
function move(event) {
  if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
  event.preventDefault();
  if (disabled.value) return;
  const index = options.value.findIndex((item) => item.id === props.modelValue);
  const step = event.key === 'ArrowRight' ? 1 : -1;
  const targetIndex = event.key === 'Home' ? 0
    : event.key === 'End' ? options.value.length - 1
      : (index + step + options.value.length) % options.value.length;
  const target = options.value[targetIndex];
  if (target) pick(target.id);
}

function pick(id) {
  if (disabled.value || id === props.modelValue) return;
  restoreFocus = !!tabsEl.value?.contains(document.activeElement);
  emit('update:modelValue', id);
}

// 选中值先回填，互斥任务稍后才解除禁用；在这之前 focus() 不生效。
watch(
  [() => props.modelValue, disabled],
  () => {
    if (!restoreFocus || disabled.value) return;
    restoreFocus = false;
    if (document.activeElement && document.activeElement !== document.body && !tabsEl.value?.contains(document.activeElement)) return;
    tabsEl.value?.querySelector('[aria-selected="true"]')?.focus();
  },
  { flush: 'post' },
);
</script>

<template>
  <div v-if="options.length > 1" class="family-switch">
    <div ref="tabsEl" v-slide-selection="modelValue" role="tablist" aria-label="选择内核" class="family-switch__options">
      <div
        v-for="item in options"
        :key="item.id"
        class="family-switch__item"
        :class="{
          'is-selected': modelValue === item.id,
          'has-action': Boolean(actions && actions[item.id]),
        }"
      >
        <span v-if="modelValue === item.id" class="selection-ink" aria-hidden="true"></span>
        <button
          type="button"
          role="tab"
          class="family-switch__option"
          :aria-selected="modelValue === item.id"
          :tabindex="modelValue === item.id ? 0 : -1"
          :disabled="disabled"
          @click="pick(item.id)"
          @keydown="move($event)"
        >
          <span :class="item.experimental ? 'minimax-wordmark' : 'deepseek-wordmark'">{{ item.label }}</span><span
          v-if="statuses && statuses[item.id]"
          class="family-switch__status"
          :class="statuses[item.id].cls"
        ><span class="dot"></span>{{ statuses[item.id].text }}</span><span v-if="item.experimental" class="family-switch__badge">Beta</span></button>
        <button
          v-if="actions && actions[item.id]"
          type="button"
          class="family-switch__action"
          :class="{
            'is-danger': actions[item.id].danger,
            'is-primary': actions[item.id].primary,
          }"
          :disabled="actions[item.id].disabled || actions[item.id].loading"
          :aria-label="actions[item.id].title"
          :title="actions[item.id].title"
          @click.stop="actions[item.id].onClick"
        >
          <el-icon class="family-switch__action-icon" :class="{ 'is-loading': actions[item.id].loading }">
            <component :is="actions[item.id].icon" />
          </el-icon>
          <span>{{ actions[item.id].text }}</span>
        </button>
      </div>
    </div>
    <span v-if="instanceStore.familyError" role="alert" class="family-switch__error">
      {{ instanceStore.familyError }}
      <button type="button" class="family-switch__retry" :disabled="globalBusy || isLoading('loadKernelFamily')" @click="loadKernelFamily">{{ isLoading('loadKernelFamily') ? '重试中…' : '重试' }}</button>
    </span>
  </div>
</template>

<style scoped>
/* 分段控件：圆角药丸，不画页签条那种下划线——下划线会让人读成
   「下面这一页换内容」。 */
.family-switch { display: inline-flex; align-items: center; gap: 8px; }
.family-switch__options { isolation: isolate; display: inline-flex; gap: 2px; padding: 2px; border: 1px solid var(--border); border-radius: var(--radius-card); background: var(--surface-sunken); }
.family-switch__item {
  position: relative;
  display: inline-flex;
  align-items: center;
  border-radius: var(--radius-control);
}
.family-switch__option {
  position: relative;
  border: 0; border-radius: var(--radius-control); padding: 3px 10px;
  background: transparent; color: var(--text-secondary);
  font-size: var(--fs-5); line-height: 1.5; cursor: pointer;
}
.family-switch__item.has-action .family-switch__option { padding: 3px 6px 3px 10px; }
.family-switch__option[aria-selected="true"] { color: var(--accent-strong); font-weight: 600; }
.family-switch__option[aria-selected="false"]:enabled:hover { background: var(--overlay-faint); color: var(--text); }
.family-switch__option:focus-visible { outline: 2px solid var(--accent); outline-offset: 1px; }
.family-switch__option:disabled { opacity: .55; cursor: not-allowed; }
.family-switch__action {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  height: 22px;
  padding: 0 8px;
  margin-right: 3px;
  border: 1px solid var(--border);
  border-radius: calc(var(--radius-control) - 1px);
  background: var(--surface-raised);
  color: var(--text-secondary);
  font-size: var(--fs-3);
  font-weight: 600;
  line-height: 1;
  white-space: nowrap;
  cursor: pointer;
  transition: background-color 140ms ease, border-color 140ms ease, color 140ms ease;
}
.family-switch__action.is-primary {
  border-color: var(--accent-line);
  color: var(--accent-strong);
}
.family-switch__action.is-primary:enabled:hover {
  border-color: var(--primary-bg);
  background: var(--primary-bg);
  color: var(--primary-text);
}
.family-switch__action.is-primary:enabled:active {
  border-color: var(--primary-bg-active);
  background: var(--primary-bg-active);
  color: var(--primary-text);
}
.family-switch__action.is-danger {
  border-color: var(--danger-line);
  color: var(--danger);
}
.family-switch__action.is-danger:enabled:hover {
  border-color: var(--danger);
  background: var(--danger-fill);
  color: var(--danger-strong);
}
.family-switch__action:focus-visible {
  outline: 2px solid var(--focus-ring);
  outline-offset: 1px;
}
.family-switch__action:disabled {
  opacity: 0.48;
  cursor: not-allowed;
}
.family-switch__action-icon { font-size: var(--fs-4); }
@media (prefers-reduced-motion: reduce) {
  .family-switch__action { transition: none; }
}
/* 概览页在按钮里同时显示两套工作台状态：未选中的一侧也要看得见运行 / 停止，
   所以状态词跟标签同排、压到最小一档。 */
.family-switch__status {
  display: inline-flex; align-items: center; gap: 4px;
  margin-left: 6px; color: var(--text-muted);
  font-size: var(--fs-3); vertical-align: middle;
}
.family-switch__status .dot {
  position: relative;
  width: 6px; height: 6px; border-radius: 50%;
  background: var(--text-muted);
}
.family-switch__status.ok .dot { background: var(--success); }
.family-switch__status.bad .dot { background: var(--danger); }
/* MiniMax 那一路还没验收完（见接入计划的验收表），挂一枚徽记，
   别让人把它当成已交付的内核。颜色走 warning 语义档。 */
.family-switch__badge {
  margin-left: 6px; padding: 1px 6px;
  border: 1px solid var(--warning-line); border-radius: 4px;
  background: var(--warning-fill); color: var(--warning);
  font-size: var(--fs-3); line-height: 1.5; vertical-align: middle;
  text-transform: none;
}
.family-switch__error { color: var(--danger); font-size: var(--fs-4); }
.family-switch__retry {
  border: 0; padding: 0 4px; margin-left: 4px;
  background: transparent; color: inherit;
  font-size: inherit; text-decoration: underline; cursor: pointer;
}
</style>
