<script setup>
// Gemini · Antigravity 的状态卡：CLI 路径、CLI 版本、登录、DSH 内核兼容与
// 授权项目五项合成一张诊断。只读 acpStore.status 的现有字段；动作复用既有
// 命令与入口，不另造登录或内核切换流程。
import { computed, nextTick, ref } from 'vue';
import { ArrowRight } from '@element-plus/icons-vue';
import { acpStore, check as checkAcp, chooseCliPath, refreshAcpSettings } from './acp.js';
import { ACP_DIAGNOSTIC_STATUS_LABELS, useAcpDiagnostics } from './diagnostics.js';
import { confirmDialog } from '../shell/notify.js';
import { isLoading } from '../shell/loading.js';
import { pageFamilies, selectPageFamily } from '../kernel/instance.js';
import { openHarnessWindow, store } from '../store.js';

const { open: diagnosticsOpen, model: diagnostics } = useAcpDiagnostics(
  () => acpStore.status,
  () => acpStore.statusError,
);
const approvedProjectCount = computed(() => acpStore.status?.approvedProjects?.length ?? 0);
const projectsOpen = ref(false);
const projectsSection = ref(null);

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
  await checkAcp(path);
}

async function goKernelVersions() {
  // Gemini 只接 DSH；版本页若还停在 MiniMax，先拨回 DSH 再跳转。
  if (pageFamilies.versions !== 'dsh') await selectPageFamily('versions', 'dsh');
  store.activePanel = 'versions';
}

async function showProjects() {
  projectsOpen.value = true;
  await nextTick();
  const section = projectsSection.value;
  if (!section) return;
  section.scrollIntoView?.({ behavior: 'smooth', block: 'nearest' });
  section.focus?.({ preventScroll: true });
}

const ACTION_HANDLERS = {
  retry: () => refreshAcpSettings(),
  check: checkSettingsCli,
  chooseCli: () => chooseCliPath(),
  login: () => openHarnessWindow(),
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
      class="gemini-diag__toggle"
      :aria-expanded="diagnosticsOpen"
      @click="diagnosticsOpen = !diagnosticsOpen"
    >
      <el-icon class="gemini-diag__caret" aria-hidden="true"><ArrowRight /></el-icon>
      <span class="gemini-diag__title">诊断</span>
      <span class="gemini-diag__headline">{{ diagnostics.headline }}</span>
    </button>
    <div v-show="diagnosticsOpen" class="gemini-diag__body">
      <ul class="gemini-diag__list" role="list">
        <li
          v-for="check in diagnostics.checks"
          :key="check.key"
          :class="[
            'gemini-diag__row',
            'is-' + check.status,
            { 'is-attention': check.key === diagnostics.firstIssueKey },
          ]"
          :data-check="check.key"
        >
          <span class="gemini-diag__status">{{ statusLabel(check.status) }}</span>
          <div class="gemini-diag__content">
            <p class="gemini-diag__line">
              <span class="gemini-diag__label">{{ check.label }}</span>
              <span class="gemini-diag__summary">{{ check.summary }}</span>
            </p>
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
        </li>
      </ul>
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
      class="gemini-projects__toggle"
      :aria-expanded="projectsOpen"
      @click="projectsOpen = !projectsOpen"
    >
      <span class="gemini-projects__title">授权项目</span>
      <span class="gemini-projects__count">{{ approvedProjectCount }} 个</span>
      <span class="gemini-projects__open">{{ projectsOpen ? '收起' : '查看' }}</span>
    </button>
    <div v-show="projectsOpen" class="gemini-projects__body">
      <p v-if="approvedProjectCount" class="gemini-projects__note">
        已记住 {{ approvedProjectCount }} 个项目的授权，工作台会直接复用。
      </p>
      <p v-else class="gemini-projects__note">
        尚未记住授权项目。首次在工作台选择项目时，选择「允许并记住」后会显示在这里。
      </p>
    </div>
  </section>
</template>

<style scoped>
/* 状态卡与端口分组同款细边框；折叠行始终可见，明细只在展开时出现。
   第一项问题用左侧色条与浅色底标出，不改变其它行的可读性。 */
.gemini-diag {
  margin-top: 10px;
  border: 1px solid var(--border);
  border-radius: var(--radius-control);
}
.gemini-diag__toggle {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  padding: 8px 10px;
  border: 0;
  background: transparent;
  color: var(--text);
  font: inherit;
  text-align: left;
  cursor: pointer;
}
.gemini-diag__toggle:hover { background: var(--overlay-faint); }
.gemini-diag__toggle:focus-visible {
  outline: 2px solid var(--focus-ring);
  outline-offset: 2px;
}
.gemini-diag__caret {
  color: var(--text-muted);
  transition: transform 0.15s ease;
}
.gemini-diag.is-open .gemini-diag__caret { transform: rotate(90deg); }
.gemini-diag__title { font-size: var(--fs-5); font-weight: 600; }
.gemini-diag__headline {
  margin-left: auto;
  color: var(--text-secondary);
  font-size: var(--fs-4);
}
.gemini-diag.is-ready .gemini-diag__headline { color: var(--success); }
.gemini-diag.has-issues .gemini-diag__headline { color: var(--warning); }
.gemini-diag__body {
  padding: 0 10px 10px;
  border-top: 1px solid var(--border-soft);
}
.gemini-diag__list {
  margin: 0;
  padding: 0;
  list-style: none;
}
.gemini-diag__row {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  gap: 4px 10px;
  align-items: start;
  padding: 8px 0;
}
.gemini-diag__row + .gemini-diag__row { border-top: 1px solid var(--border-soft); }
.gemini-diag__row.is-attention {
  margin: 0 -6px;
  padding: 8px 6px;
  border-radius: var(--radius-control);
  box-shadow: inset 2px 0 0 var(--warning);
  background: var(--warning-fill);
}
.gemini-diag__row.is-attention.is-fail {
  box-shadow: inset 2px 0 0 var(--danger);
  background: var(--danger-fill);
}
.gemini-diag__status {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 40px;
  padding: 1px 6px;
  border: 1px solid var(--border);
  border-radius: 999px;
  color: var(--text-muted);
  font-size: var(--fs-3);
  line-height: 1.5;
}
.gemini-diag__row.is-pass .gemini-diag__status {
  color: var(--success);
  border-color: var(--success);
  background: var(--success-fill);
}
.gemini-diag__row.is-warning .gemini-diag__status {
  color: var(--warning);
  border-color: var(--warning);
  background: var(--warning-fill);
}
.gemini-diag__row.is-fail .gemini-diag__status {
  color: var(--danger);
  border-color: var(--danger);
  background: var(--danger-fill);
}
.gemini-diag__content { min-width: 0; }
.gemini-diag__line {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 2px 8px;
  margin: 0;
}
.gemini-diag__label {
  color: var(--text);
  font-size: var(--fs-5);
  font-weight: 600;
}
.gemini-diag__summary {
  color: var(--text-secondary);
  font-size: var(--fs-4);
}
.gemini-diag__detail {
  margin: 2px 0 0;
  color: var(--text-muted);
  font-size: var(--fs-4);
  line-height: 1.5;
  overflow-wrap: anywhere;
}
.gemini-diag__actions {
  grid-column: 2;
  display: flex;
  flex-wrap: wrap;
  justify-content: flex-end;
  gap: 4px;
}
/* 授权区：先只显示数量与说明，管理列表随后续改动补在这里。 */
.gemini-projects {
  margin-top: 10px;
  border-top: 1px solid var(--border-soft);
}
.gemini-projects__toggle {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  padding: 8px 0 0;
  border: 0;
  background: transparent;
  color: var(--text);
  font: inherit;
  text-align: left;
  cursor: pointer;
}
.gemini-projects__toggle:focus-visible {
  outline: 2px solid var(--focus-ring);
  outline-offset: 2px;
}
.gemini-projects__title { font-size: var(--fs-5); font-weight: 600; }
.gemini-projects__count {
  margin-left: auto;
  color: var(--text-secondary);
  font-size: var(--fs-4);
}
.gemini-projects__open { color: var(--text-muted); font-size: var(--fs-4); }
.gemini-projects__body { padding: 4px 0 0; }
.gemini-projects__note {
  margin: 0;
  color: var(--text-secondary);
  font-size: var(--fs-4);
  line-height: 1.5;
}
</style>
