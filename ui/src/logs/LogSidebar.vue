<script setup>
// 日志文件分类侧栏：LogModal 与 LogViewerWindow 共用；只渲染与转发点击，
// 切签逻辑留给父组件。宽度由父组件通过 CSS 变量 `--sidebar-width` 注入，
// 既支持固定值（如主面板 168px），也支持可拖拽分隔条动态调整
// （如独立窗口）。`.collapsed` 走 34px 细轨，覆盖变量。
//
// 分组标题可点（2026-10-14）：收起 / 展开这一组。折叠状态与持久化在 logs.js
// （两个宿主共用一份，键也共用），本组件只负责渲染与调动作。
import { computed, watch } from 'vue';
import { ArrowDown, Expand, Fold } from '@element-plus/icons-vue';
import {
  collapsedLogGroups,
  expandLogGroup,
  filterLogFiles,
  formatLogEntry,
  formatLogSize,
  toggleLogGroup,
} from './logs.js';

const SOURCE_OPTIONS = [
  { value: 'all', label: '全部', title: '显示全部日志' },
  { value: 'dsh', label: '工作台', title: '工作台 + 公共日志' },
  { value: 'mcode', label: 'MiniMax', title: 'MiniMax + 公共日志' },
  { value: 'shared', label: '公共', title: '仅公共日志' },
];

const props = defineProps({
  groups: { type: Array, required: true },
  activeName: { type: String, default: null },
  railCollapsed: { type: Boolean, required: true },
  source: { type: String, default: 'all' },
  pinnedName: { type: String, default: '' },
  // 来源筛选跟「体验 MiniMax」开关走。两个宿主各取各的偏好：主壳读 store，
  // 独立窗口没有 get_status 的 ACL，用只读命令取——所以这里只收结果，不自己判。
  sourceFilterEnabled: { type: Boolean, default: false },
});

const emit = defineEmits(['select', 'toggle-rail', 'source-change']);

// 收起态算在分组对象上，而不是在模板里散三处 `isCollapsed(group.id)`（标题的
// aria-expanded、计数是否显示、文件列是否显示）：判断只写一遍，日后改判据不
// 会漏掉其中一处。依赖 reactive Set 的 `.has()`，折叠 / 展开会自动重算。
const rows = computed(() =>
  props.groups.map((group) => ({
    ...group,
    files: filterLogFiles(group.files, props.source, props.pinnedName).map((file) => ({
      ...file,
      entry: formatLogEntry(file.name),
    })),
    collapsed: collapsedLogGroups.has(group.id),
  })).filter(group => group.files.length)
);
const totalFiles = computed(() => rows.value.reduce((sum, g) => sum + g.files.length, 0));
const pinnedOutsideSource = computed(() => !!props.pinnedName && !filterLogFiles([{ name: props.pinnedName }], props.source).length);

/** 被收起的文件列 id：标题用 `aria-controls` 指过去。 */
function panelId(id) {
  return `log-group-panel-${id}`;
}

/**
 * 激活的文件换了、而它落在收起的那一组里时，把那一组展开。
 *
 * **只在「换文件」这一刻纠正，不在每次渲染时纠正**：用户自己把某一组收起是
 * 明确的意图，列表重读（`groups` 是一个新数组）不该把它顶回去——那会变成
 * 「点了收起，一刷新又冒出来」。反过来完全不管也不行：带着某一份证据打开
 * 日志时，它所在的那一组可能正收着，用户看不到当前显示的是哪一份。
 */
let expandedFor = null;
watch(
  () => [props.activeName, props.groups],
  () => {
    const name = props.activeName;
    // 文件被清空（弹层关闭、证据已被轮转清理）就把记下的名字忘掉：否则「关掉
    // 弹层 → 再从诊断入口打开同一份证据」时那一组不会再展开，因为名字没变。
    if (!name) {
      expandedFor = null;
      return;
    }
    if (name === expandedFor) return;
    const owner = props.groups.find((group) => group.files.some((f) => f.name === name));
    // 列表是异步到的：还没分好组时先不记，等 groups 更新后再判一次。
    if (!owner) return;
    expandedFor = name;
    expandLogGroup(owner.id);
  },
  { immediate: true }
);
</script>

<template>
  <aside
    class="log-tabs"
    :class="{ collapsed: railCollapsed }"
    role="tablist"
    aria-orientation="vertical"
  >
    <div class="log-sidebar-head">
      <span v-if="!railCollapsed" class="log-sidebar-title">日志文件</span>
      <span v-if="!railCollapsed && totalFiles" class="log-sidebar-count">{{ totalFiles }}</span>
      <button
        type="button"
        class="rail-toggle"
        :title="railCollapsed ? '展开日志列表' : '收起日志列表'"
        :aria-label="railCollapsed ? '展开日志列表' : '收起日志列表'"
        @click="emit('toggle-rail')"
      >
        <el-icon><Expand v-if="railCollapsed" /><Fold v-else /></el-icon>
      </button>
    </div>
    <template v-if="!railCollapsed">
      <div v-if="sourceFilterEnabled" class="log-source-filter" role="group" aria-label="日志来源筛选">
        <button
          v-for="opt in SOURCE_OPTIONS"
          :key="opt.value"
          type="button"
          class="log-source-btn"
          :class="{ 'is-active': source === opt.value }"
          :aria-pressed="source === opt.value ? 'true' : 'false'"
          :title="opt.title"
          @click="emit('source-change', opt.value)"
        >
          {{ opt.label }}
        </button>
      </div>
      <span v-if="pinnedOutsideSource" class="log-tab-note">当前查看的诊断日志会固定显示</span>
      <span v-if="!rows.length" class="log-tab-note">{{ source === 'all' ? '（暂无日志文件）' : '（当前范围没有日志）' }}</span>
      <div
        v-for="group in rows"
        :key="group.id"
        class="log-group"
        :class="{ 'is-collapsed': group.collapsed }"
      >
        <!-- 标题是按钮：点一下收起 / 展开这一组。收起的是**文件列**，标题本身
             留着并显示份数——否则收起来之后连「这里还压着一类日志」都看不见。 -->
        <button
          type="button"
          class="log-group-title"
          :aria-expanded="!group.collapsed"
          :aria-controls="panelId(group.id)"
          :title="group.collapsed ? `展开「${group.label}」` : `收起「${group.label}」`"
          @click="toggleLogGroup(group.id)"
        >
          <span class="log-group-label">{{ group.label }}</span>
          <span v-if="group.collapsed" class="log-group-count">{{ group.files.length }}</span>
          <el-icon class="log-group-caret"><ArrowDown /></el-icon>
        </button>
        <div v-show="!group.collapsed" :id="panelId(group.id)" class="log-group-files">
          <button
            v-for="f in group.files"
            :key="f.name"
            type="button"
            class="log-tab"
            role="tab"
            :aria-selected="f.name === activeName ? 'true' : 'false'"
            :title="f.name"
            @click="emit('select', f.name)"
          >
            <span class="log-tab-top">
              <span class="log-tab-name">{{ f.entry.title }}</span>
              <span
                v-if="f.entry.badge"
                class="log-tab-badge"
                :class="'log-tab-badge--' + f.entry.source"
              >{{ f.entry.badge }}</span>
            </span>
            <span class="log-tab-meta">
              <span v-if="f.entry.meta" class="log-tab-date">{{ f.entry.meta }}</span>
              <span v-if="typeof f.size === 'number'" class="log-tab-size">{{ formatLogSize(f.size) }}</span>
            </span>
          </button>
        </div>
      </div>
    </template>
  </aside>
</template>

<style scoped>
.log-sidebar-head {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 2px 4px 4px;
  min-width: 0;
}
.log-tabs.collapsed .log-sidebar-head {
  justify-content: center;
  padding: 2px 0;
}
.log-sidebar-title {
  font-size: var(--fs-3);
  font-weight: 600;
  color: var(--text-secondary);
  white-space: nowrap;
}
.log-sidebar-count {
  padding: 0 6px;
  border-radius: 999px;
  background: var(--overlay-soft);
  color: var(--text-muted);
  font-size: var(--fs-1);
  font-variant-numeric: tabular-nums;
}
.log-sidebar-head .rail-toggle {
  margin-left: auto;
}
.log-tabs.collapsed .log-sidebar-head .rail-toggle {
  margin-left: 0;
}
.log-source-filter {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 2px;
  padding: 2px;
  margin: 0 0 2px;
  border-radius: var(--radius-control);
  background: var(--surface-subtle);
  border: 1px solid var(--border-soft);
}
.log-source-btn {
  border: 1px solid transparent;
  background: transparent;
  color: var(--text-muted);
  font-family: inherit;
  font-size: var(--fs-2);
  font-weight: 500;
  line-height: 1.4;
  padding: 3px 2px;
  border-radius: var(--radius-control);
  cursor: pointer;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  transition: background-color 0.14s ease, color 0.14s ease, border-color 0.14s ease;
}
.log-source-btn:hover {
  color: var(--text);
}
.log-source-btn.is-active {
  background: var(--surface-raised);
  border-color: var(--border-soft);
  color: var(--text);
  font-weight: 600;
  box-shadow: 0 1px 2px var(--overlay-faint);
}
.log-source-btn:focus-visible {
  outline: 2px solid var(--focus-ring);
  outline-offset: 1px;
}
.log-tab-note {
  padding: 4px 6px;
  font-size: var(--fs-2);
  color: var(--text-muted);
}
.log-tab-top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  width: 100%;
  min-width: 0;
}
.log-tab-badge {
  flex: none;
  padding: 0 5px;
  border-radius: 999px;
  font-size: var(--fs-1);
  font-weight: 500;
  line-height: 1.45;
  background: var(--overlay-soft);
  color: var(--text-secondary);
}
.log-tab-badge--dsh {
  background: var(--accent-soft);
  color: var(--accent);
}
.log-tab-badge--mcode {
  background: var(--warning-fill);
  color: var(--warning);
}
.log-tab-meta {
  display: flex;
  align-items: center;
  gap: 6px;
  width: 100%;
  min-width: 0;
}
.log-tab-date {
  font-size: var(--fs-2);
  color: var(--text-muted);
  font-variant-numeric: tabular-nums;
}
@media (prefers-reduced-motion: reduce) {
  .log-source-btn {
    transition: none;
  }
}
</style>
