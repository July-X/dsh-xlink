<script setup>
// Gemini · Antigravity 的状态卡：CLI 路径、CLI 版本、登录、DSH 内核兼容与
// 授权项目五项合成一张诊断。检查只读 acpStore.status；兼容版本列表复用
// list_instances 的实例名，动作复用既有 CLI / 内核切换入口，不另造一套。
import { computed, nextTick, onMounted, ref } from 'vue';
import { ArrowRight } from '@element-plus/icons-vue';
import {
  acpStore,
  check as checkAcp,
  chooseCliPath,
  forgetAllProjects,
  forgetProject,
  refreshAcpSettings,
} from './acp.js';
import {
  ACP_DIAGNOSTIC_STATUS_LABELS,
  approvedProjectName,
  useAcpDiagnostics,
} from './diagnostics.js';
import { confirmDialog } from '../shell/notify.js';
import { isExclusiveBusy, isLoading } from '../shell/loading.js';
import { instanceStore, loadInstances, pageFamilies, selectPageFamily } from '../kernel/instance.js';
import { activateVersion, openHarnessWindow, startWorkbench, store, workbenchActiveNow } from '../store.js';

const { open: diagnosticsOpen, model: diagnostics } = useAcpDiagnostics(
  () => acpStore.status,
  () => acpStore.statusError,
  () => instanceStore.list,
);
const kernelSwitching = ref('');
const kernelSwitchError = ref('');
const kernelSwitchBlocked = computed(
  () => workbenchActiveNow() || Boolean(kernelSwitching.value) || isExclusiveBusy(),
);
const kernelSwitchHint = computed(() => (workbenchActiveNow()
  ? '工作台正在运行：请先停止工作台再切换。停止会中止正在生成的回复，已保存的会话在重启后仍保留。'
  : '切换只改变下一次启动使用的内核，不影响已保存的会话；重新启动工作台后生效。'));

function kernelCandidateDisabled(version) {
  // 正在切换的这一枚保留 loading 视觉，不再叠 disabled；其它候选仍受忙碌态约束。
  return !isLoading('activate:' + version) && kernelSwitchBlocked.value;
}

onMounted(() => {
  // 诊断页只在不可兼容时展示实例名；先拿一份与 list_instances 相同的注册表视图。
  loadInstances().catch(() => {});
});
const approvedProjects = computed(() => (
  Array.isArray(acpStore.status?.approvedProjects) ? acpStore.status.approvedProjects : []
));
const approvedProjectCount = computed(() => approvedProjects.value.length);
const projectsOpen = ref(false);
const projectsSection = ref(null);
const removingProject = ref('');
const removingAll = ref(false);

const ACTION_LOADING_KEYS = {
  retry: 'acpStatus',
  check: 'acpCheck',
  chooseCli: 'acpChooseCli',
  login: 'openHarness',
};

function statusLabel(status) {
  return ACP_DIAGNOSTIC_STATUS_LABELS[status] || '未知';
}

function actionLoading(id) {
  const key = ACTION_LOADING_KEYS[id];
  return key ? isLoading(key) : false;
}

// 候选路径必须再确认一次来源，才运行它；已确认路径直接复验。
async function checkSettingsCli() {
  const path = acpStore.status?.candidatePath;
  if (path) {
    const confirmed = await confirmDialog(
      '确认 Antigravity CLI 路径',
      `请确认这是你从 Google 官方渠道安装的 CLI。\n${path}`,
      '确认并检测',
    );
    if (!confirmed) return;
  }
  // 手动重新检测也要走「显式确认」分支：没有候选路径时把已保存路径交给
  // 后端，才会同时刷新登录结论；自动复验（refreshAcpSettings）仍传 null。
  await checkAcp(path || acpStore.status?.cliPath);
}

async function goKernelVersions() {
  // Gemini 只接 DSH；版本页若还停在 MiniMax，先拨回 DSH 再跳转。
  if (pageFamilies.versions !== 'dsh') await selectPageFamily('versions', 'dsh');
  store.activePanel = 'versions';
}

// 兼容版本切换复用「内核版本」页同一条 activate_version 动作；成功后重新读
// 诊断与实例列表，失败保留当前卡片并给出可见错误，不假装已经切过。
async function switchKernelVersion(version) {
  if (kernelSwitching.value || kernelSwitchBlocked.value) return;
  kernelSwitchError.value = '';
  kernelSwitching.value = version;
  try {
    const switched = await activateVersion(version, {
      // 真实失败（跨壳占用、权限、内核树不完整）原样摘要到卡片里；
      // 不能把每一类错误都写成「请先停止工作台」。
      onError: (error) => {
        const detail = String(error?.message ?? error ?? '').trim();
        kernelSwitchError.value = detail
          ? `切换到 ${version} 失败：${detail}`
          : `切换到 ${version} 失败，请查看提示后重试。`;
      },
    });
    if (!switched) {
      if (!kernelSwitchError.value) {
        kernelSwitchError.value = `切换到 ${version} 未完成。请先停止工作台后再试。`;
      }
      return;
    }
    await refreshAcpSettings();
    await loadInstances().catch(() => {});
  } catch (error) {
    const detail = String(error?.message ?? error ?? '').trim();
    kernelSwitchError.value = detail
      ? `切换到 ${version} 失败：${detail}`
      : `切换到 ${version} 失败，请查看提示后重试。`;
  } finally {
    kernelSwitching.value = '';
  }
}

async function showProjects() {
  projectsOpen.value = true;
  await nextTick();
  const section = projectsSection.value;
  if (!section) return;
  section.scrollIntoView?.({ behavior: 'smooth', block: 'nearest' });
  section.focus?.({ preventScroll: true });
}

// 单项撤销先用一次轻提示确认；失败只报错并保留列表，不假装已经删掉。
async function removeProject(project) {
  if (removingProject.value || removingAll.value) return;
  const name = approvedProjectName(project);
  const confirmed = await confirmDialog(
    '移除项目授权',
    `「${name}」将不再记住授权。该工作区下次使用 Gemini 工具时会重新请求授权。`,
    '移除',
  );
  if (!confirmed) return;
  removingProject.value = project;
  try {
    await forgetProject(project);
  } finally {
    removingProject.value = '';
  }
}

async function clearProjects() {
  if (removingProject.value || removingAll.value) return;
  const confirmed = await confirmDialog(
    '清除全部项目授权',
    `将清除全部 ${approvedProjectCount.value} 个项目授权。这些工作区下次使用 Gemini 工具时会重新请求授权。`,
    '清除全部',
  );
  if (!confirmed) return;
  removingAll.value = true;
  try {
    await forgetAllProjects();
  } finally {
    removingAll.value = false;
  }
}

const ACTION_HANDLERS = {
  retry: () => refreshAcpSettings(),
  check: checkSettingsCli,
  chooseCli: () => chooseCliPath(),
  // 内核没启动时 open_harness 只会报错；复用概览页的启动编排。
  login: () => (store.view?.kernel?.running ? openHarnessWindow() : startWorkbench()),
  kernel: goKernelVersions,
  projects: showProjects,
};

function runAction(id) {
  return ACTION_HANDLERS[id]?.();
}
</script>

<template>
  <section
    class="gemini-diag"
    :class="{
      'is-ready': diagnostics.allReady,
      'has-issues': diagnostics.issueCount > 0,
      'is-open': diagnosticsOpen,
    }"
  >
    <button
      type="button"
      class="gemini-toggle gemini-diag__toggle"
      :aria-expanded="diagnosticsOpen"
      @click="diagnosticsOpen = !diagnosticsOpen"
    >
      <el-icon class="gemini-diag__caret" aria-hidden="true"><ArrowRight /></el-icon>
      <span class="gemini-toggle__title">诊断</span>
      <span class="gemini-toggle__meta gemini-diag__headline">{{ diagnostics.headline }}</span>
    </button>
    <div v-show="diagnosticsOpen" class="gemini-diag__body">
      <p
        v-if="diagnostics.lastFailure"
        class="gemini-diag__failure"
        :data-failure-kind="diagnostics.lastFailure.kind"
        role="status"
      >
        最近一次失败：{{ diagnostics.lastFailure.label }}
        <template v-if="diagnostics.lastFailure.timeText"> · {{ diagnostics.lastFailure.timeText }}</template>
      </p>
      <div class="gemini-diag__list" role="list">
        <div
          v-for="check in diagnostics.checks"
          :key="check.key"
          role="listitem"
          :class="[
            'gemini-diag__row',
            'is-' + check.status,
            { 'is-attention': check.key === diagnostics.firstIssueKey },
          ]"
          :data-check="check.key"
        >
          <span class="gemini-diag__status">{{ statusLabel(check.status) }}</span>
          <div>
            <div class="gemini-diag__line">
              <span class="gemini-diag__label">{{ check.label }}</span>
              <span class="gemini-diag__summary">{{ check.summary }}</span>
            </div>
            <p v-if="check.detail" class="gemini-diag__detail">{{ check.detail }}</p>
          </div>
          <div v-if="check.actions.length" class="gemini-diag__actions">
            <el-button
              v-for="item in check.actions"
              :key="item.id"
              text
              size="small"
              :loading="actionLoading(item.id)"
              @click="runAction(item.id)"
            >{{ item.label }}</el-button>
          </div>
          <div
            v-if="check.candidates && check.candidates.length"
            class="gemini-diag__candidates"
            role="group"
            aria-label="已安装的兼容内核版本"
          >
            <div
              v-for="candidate in check.candidates"
              :key="candidate.version"
              class="gemini-diag__candidate"
            >
              <span class="gemini-diag__candidate-version">{{ candidate.version }}</span>
              <span
                v-if="candidate.instances.length"
                class="gemini-diag__candidate-instance"
              >实例 {{ candidate.instances.join('、') }}</span>
              <el-button
                text
                size="small"
                :loading="isLoading('activate:' + candidate.version)"
                :disabled="kernelCandidateDisabled(candidate.version)"
                @click="switchKernelVersion(candidate.version)"
              >切换</el-button>
            </div>
            <p class="gemini-diag__candidate-hint">{{ kernelSwitchHint }}</p>
            <p v-if="kernelSwitchError" class="gemini-diag__candidate-error" role="alert">
              {{ kernelSwitchError }}
            </p>
          </div>
        </div>
      </div>
    </div>
  </section>

  <section
    ref="projectsSection"
    id="gemini-approved-projects"
    class="gemini-projects"
    tabindex="-1"
    aria-label="授权项目"
  >
    <button
      type="button"
      class="gemini-toggle gemini-projects__toggle"
      :aria-expanded="projectsOpen"
      @click="projectsOpen = !projectsOpen"
    >
      <span class="gemini-toggle__title">授权项目</span>
      <span class="gemini-toggle__meta">{{ approvedProjectCount }} 个</span>
      <span class="gemini-toggle__hint">{{ projectsOpen ? '收起' : '查看' }}</span>
    </button>
    <div v-show="projectsOpen" class="gemini-projects__body">
      <div v-if="approvedProjectCount" class="gemini-projects__head">
        <p class="gemini-projects__note">
          已记住 {{ approvedProjectCount }} 个项目的授权，工作台会直接复用。
        </p>
        <el-button
          text
          size="small"
          class="gemini-projects__remove"
          :loading="removingAll"
          :disabled="Boolean(removingProject)"
          @click="clearProjects"
        >清除全部</el-button>
      </div>
      <p v-else class="gemini-projects__note">还没有记住任何项目的授权</p>
      <ul v-if="approvedProjectCount" class="gemini-projects__list">
        <li v-for="project in approvedProjects" :key="project" class="gemini-projects__item">
          <span class="gemini-projects__name" :title="project">{{ approvedProjectName(project) }}</span>
          <el-button
            text
            size="small"
            class="gemini-projects__remove"
            :loading="removingProject === project"
            :disabled="removingAll || (Boolean(removingProject) && removingProject !== project)"
            @click="removeProject(project)"
          >移除</el-button>
        </li>
      </ul>
      <p v-if="approvedProjectCount" class="gemini-projects__hint">
        移除后，对应工作区下次使用 Gemini 工具时会重新请求授权。
      </p>
      <p v-if="acpStore.projectsError" class="gemini-projects__error" role="alert">
        {{ acpStore.projectsError }}
      </p>
    </div>
  </section>
</template>

<style scoped>
/* 状态卡：折叠行常驻，明细展开；三态色走 --tone / --tone-fill。 */
.gemini-diag {
  margin-top: 10px;
  border: 1px solid var(--border);
  border-radius: var(--radius-control);
}
.gemini-toggle {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  border: 0;
  background: transparent;
  color: var(--text);
  font: inherit;
  text-align: left;
  cursor: pointer;
}
.gemini-toggle:hover { background: var(--overlay-faint); }
.gemini-toggle:focus-visible {
  outline: 2px solid var(--focus-ring);
  outline-offset: 2px;
}
.gemini-toggle__title,
.gemini-diag__label {
  color: var(--text);
  font-size: var(--fs-5);
  font-weight: 600;
}
.gemini-toggle__meta,
.gemini-diag__summary,
.gemini-projects__note {
  color: var(--text-secondary);
  font-size: var(--fs-4);
}
.gemini-toggle__meta { margin-left: auto; }
.gemini-toggle__hint,
.gemini-diag__detail {
  color: var(--text-muted);
  font-size: var(--fs-4);
}
.gemini-diag__toggle { padding: 8px 10px; }
.gemini-projects__toggle { padding: 8px 0 0; }
.gemini-diag.is-open .gemini-diag__caret { transform: rotate(90deg); }
.gemini-diag.is-ready .gemini-diag__headline { color: var(--success); }
.gemini-diag.has-issues .gemini-diag__headline { color: var(--warning); }
.gemini-diag__body {
  padding: 0 10px 10px;
  border-top: 1px solid var(--border-soft);
}
.gemini-diag__row {
  --tone: var(--text-muted);
  --tone-fill: transparent;
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  gap: 4px 10px;
  align-items: start;
  padding: 8px 0;
}
.gemini-diag__row.is-pass { --tone: var(--success); --tone-fill: var(--success-fill); }
.gemini-diag__row.is-warning { --tone: var(--warning); --tone-fill: var(--warning-fill); }
.gemini-diag__row.is-fail { --tone: var(--danger); --tone-fill: var(--danger-fill); }
.gemini-diag__row + .gemini-diag__row { border-top: 1px solid var(--border-soft); }
.gemini-diag__row.is-attention {
  margin: 0 -6px;
  padding: 8px 6px;
  box-shadow: inset 2px 0 0 var(--tone, var(--warning));
  background: var(--tone-fill, transparent);
}
.gemini-diag__status {
  display: inline-flex;
  padding: 1px 6px;
  border: 1px solid var(--tone, var(--border));
  border-radius: 999px;
  color: var(--tone, var(--text-muted));
  font-size: var(--fs-3);
}
.gemini-diag__label { margin-right: 8px; }
.gemini-diag__failure {
  margin: 8px 0 0;
  color: var(--text-secondary);
  font-size: var(--fs-4);
  overflow-wrap: anywhere;
}
.gemini-diag__detail {
  margin: 2px 0 0;
  overflow-wrap: anywhere;
}
.gemini-diag__actions {
  grid-column: 2;
  display: flex;
  flex-wrap: wrap;
  justify-content: flex-end;
  gap: 4px;
}
/* 兼容版本列表：每行一个已安装版本，切换按钮与版本页同一条动作。 */
.gemini-diag__candidates {
  grid-column: 2;
  display: flex;
  flex-direction: column;
  gap: 4px;
  margin-top: 4px;
  padding: 6px 8px;
  border: 1px solid var(--border-soft);
  border-radius: var(--radius-control);
}
.gemini-diag__candidate {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.gemini-diag__candidate-version {
  color: var(--text);
  font-family: var(--font-mono);
  font-size: var(--fs-4);
}
.gemini-diag__candidate-instance {
  min-width: 0;
  overflow: hidden;
  color: var(--text-muted);
  font-size: var(--fs-4);
  text-overflow: ellipsis;
  white-space: nowrap;
}
.gemini-diag__candidate .el-button {
  flex: none;
  margin-left: auto;
}
.gemini-diag__candidate-hint {
  margin: 0;
  color: var(--text-muted);
  font-size: var(--fs-4);
  overflow-wrap: anywhere;
}
.gemini-diag__candidate-error {
  margin: 0;
  color: var(--danger);
  font-size: var(--fs-4);
  overflow-wrap: anywhere;
}
/* 授权区：逐项显示可读项目名，完整路径留在 title；移除动作走 danger tone。 */
.gemini-projects {
  margin-top: 10px;
  border-top: 1px solid var(--border-soft);
}
.gemini-projects__head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 8px;
}
.gemini-projects__note {
  margin: 4px 0 0;
}
.gemini-projects__list {
  display: flex;
  flex-direction: column;
  gap: 2px;
  margin: 6px 0 0;
  padding: 0;
  list-style: none;
}
.gemini-projects__item {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  padding-left: 8px;
  border-radius: var(--radius-control);
}
.gemini-projects__item:hover { background: var(--overlay-faint); }
.gemini-projects__name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--text);
  font-size: var(--fs-4);
}
.gemini-projects__remove.el-button {
  flex: none;
  color: var(--danger);
  font-size: var(--fs-4);
}
.gemini-projects__remove.el-button:not(:active):hover,
.gemini-projects__remove.el-button:not(:active):focus-visible {
  color: var(--danger-strong);
}
.gemini-projects__hint {
  margin: 6px 0 0;
  color: var(--text-muted);
  font-size: var(--fs-4);
}
.gemini-projects__error {
  margin: 4px 0 0;
  color: var(--danger);
  font-size: var(--fs-4);
  overflow-wrap: anywhere;
}
</style>
