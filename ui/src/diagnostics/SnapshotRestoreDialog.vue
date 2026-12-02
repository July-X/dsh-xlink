<script setup>
// 恢复预览弹窗：把「将要失去什么」先摆出来，用户确认后才动手。
//
// 两条命令刻意分开（snapshot_preview_restore / snapshot_restore）：合一
// 意味着要点一次「恢复」才知道后果，而那时已经点了。这正是安全网最容易
// 被用户绕过的地方——他怕的不是恢复失败，是恢复完才发现丢错了东西。
//
// 动不了的条目必须在**确认之前**就标出来。中央库已经删掉的插件、未装回
// 的内核版本、补丁方向都不是这里能自动做的，事后才说等于让用户在不知情
// 的情况下拿到一次不完整的还原。
import { computed } from 'vue';
import { WarningFilled } from '@element-plus/icons-vue';
import {
  snapshotStore,
  closeRestorePreview,
  runRestore,
  diffKindLabel,
  diffHeadline,
  diffBlockedNote,
  outcomeHeadline,
  verificationView,
} from './snapshots.js';
import { globalBusy, isLoading, withLoading } from '../shell/loading.js';
import { store } from '../store.js';
import { openOperationDiagnosis } from './diagnostics.js';

const diff = computed(() => snapshotStore.pendingDiff);
const changes = computed(() => (diff.value && diff.value.changes) || []);
const restorable = computed(() => changes.value.filter((item) => item.restorable));
const blocked = computed(() => changes.value.filter((item) => !item.restorable));
const nothingToDo = computed(() => changes.value.length === 0);

// 三态实测结论。有条目没能完成时即便实测通过也要降级成 warning——
// 绿色横幅配"另有 N 处没能完成"是自相矛盾的。
const alert = computed(() => {
  const view = verificationView(snapshotStore.lastOutcome);
  const unfinished = ((snapshotStore.lastOutcome || {}).skipped || []).length;
  if (unfinished && view.type === 'success') {
    return { type: 'warning', label: `${view.label}（但仍有条目没能完成，见下方）` };
  }
  return view;
});

function confirm() {
  const id = diff.value && diff.value.snapshotId;
  if (!id) return;
  closeRestorePreview();
  return runRestore(id);
}

// 「仅恢复能恢复的部分」在有动不了的条目时才出现：全都能恢复时，多一个
// 按钮只是让人犹豫。
const canPartial = computed(() => blocked.value.length > 0 && restorable.value.length > 0);

const partial = async () => {
  const id = diff.value && diff.value.snapshotId;
  if (!id) return;
  await withLoading('snapshotPartialRestore', () => runRestore(id));
};

// 结果页才给入口。恢复的运行记录是从「实际动了哪些 + 自检是什么结论」这两
// 件事推出来的，恢复还在跑的时候那些都还不存在——点开只会看到空时间线。
function openRun() {
  return openOperationDiagnosis('restore', store.activePanel);
}
</script>

<template>
  <el-dialog
    v-model="snapshotStore.restoreVisible"
    title="恢复到选中的备份"
    width="min(700px, 92vw)"
    append-to-body
    @close="closeRestorePreview"
  >
    <div v-if="diff || snapshotStore.lastOutcome" class="restore">
      <template v-if="diff">
        <p class="restore-headline">{{ diffHeadline(diff) }}</p>

        <el-alert
          v-if="diff.currentDrifted"
          title="当前环境与已保存的备份均不一致（可能手动修改过插件目录）。以下差异将在确认后重新计算。"
          type="info"
          :closable="false"
          show-icon
          class="restore-alert"
        />
        <p v-if="diffBlockedNote(diff)" class="restore-blocked-note">
          {{ diffBlockedNote(diff) }}
        </p>

        <template v-if="!nothingToDo">
          <p v-if="restorable.length" class="restore-section-title">
            将自动恢复以下内容（{{ restorable.length }}）
          </p>
          <ul v-if="restorable.length" class="restore-list">
            <li v-for="(item, index) in restorable" :key="'r' + index" class="restore-item">
              <el-tag size="small" type="success" effect="plain">
                {{ diffKindLabel(item.kind) }}
              </el-tag>
              <span class="restore-item-detail">{{ item.detail }}</span>
            </li>
          </ul>

          <p v-if="blocked.length" class="restore-section-title">
            以下内容需手动处理（{{ blocked.length }}）
          </p>
          <ul v-if="blocked.length" class="restore-list">
            <li v-for="(item, index) in blocked" :key="'b' + index" class="restore-item">
              <el-tag size="small" type="warning" effect="plain">
                <el-icon><WarningFilled /></el-icon>
                {{ diffKindLabel(item.kind) }}
              </el-tag>
              <span class="restore-item-detail">{{ item.detail }}</span>
            </li>
          </ul>

          <p class="restore-note">
            恢复前会自动把当前环境另存为一份新备份；插件与技能只会被
            <b>停用</b>，不会卸载或删除，随时可以重新启用。修改完成后会自动在隔离环境中试启动一次以确认可用。
          </p>
        </template>
      </template>

      <!-- 恢复结果：改了哪些、实测是什么结论、没能完成的是什么。三个都要
           说，"没测"绝不能画成"测过没问题"，"没改东西所以没测"也不能借用
           "实测通过"那一句。 -->
      <template v-else-if="snapshotStore.lastOutcome">
        <p class="restore-headline">{{ outcomeHeadline(snapshotStore.lastOutcome) }}</p>
        <el-alert
          :type="alert.type"
          :closable="false"
          show-icon
          class="restore-alert"
        >
          <template #title>{{ alert.label }}</template>
          <template v-if="snapshotStore.lastOutcome.verificationDetail" #default>
            <span class="restore-alert-detail">{{
              snapshotStore.lastOutcome.verificationDetail
            }}</span>
          </template>
        </el-alert>
        <template v-if="(snapshotStore.lastOutcome.skipped || []).length">
          <p class="restore-section-title">以下内容未能自动恢复</p>
          <ul class="restore-list">
            <li
              v-for="(item, index) in snapshotStore.lastOutcome.skipped"
              :key="'s' + index"
              class="restore-item"
            >
              <span class="restore-item-detail">{{ item }}</span>
            </li>
          </ul>
        </template>
        <p v-if="snapshotStore.lastOutcome.backupSnapshotId" class="restore-note">
          恢复前的环境已自动备份（编号
          <code>{{ snapshotStore.lastOutcome.backupSnapshotId }}</code>
          ），如果结果不符合预期，可以随时恢复到它。
        </p>
      </template>
    </div>

    <template #footer>
      <el-button v-if="!diff" type="primary" @click="closeRestorePreview">知道了</el-button>
      <el-button v-else-if="snapshotStore.lastOutcome" @click="openRun">查看恢复详情</el-button>
      <template v-else>
        <el-button @click="closeRestorePreview" :disabled="globalBusy">取消</el-button>
        <el-button
          v-if="canPartial"
          type="primary"
          :loading="isLoading('snapshotPartialRestore')"
          @click="partial"
        >
          只恢复可恢复的 {{ restorable.length }} 项
        </el-button>
        <el-button
          v-else
          type="primary"
          :disabled="nothingToDo || globalBusy"
          @click="confirm"
        >
          确认恢复
        </el-button>
      </template>
    </template>
  </el-dialog>
</template>

<style scoped>
.restore-headline {
  margin: 0 0 12px;
  line-height: 1.7;
  color: var(--text);
}

.restore-alert {
  margin-bottom: 10px;
}

.restore-blocked-note {
  margin: 0 0 12px;
  font-size: var(--fs-5);
  color: var(--text-muted);
}

.restore-section-title {
  margin: 14px 0 7px;
  font-size: var(--fs-subtitle);
  color: var(--text-muted);
}

.restore-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.restore-item {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding: 7px 10px;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--surface-subtle);
}

.restore-item-detail {
  font-size: var(--fs-5);
  line-height: 1.6;
  color: var(--text);
}

.restore-note {
  margin: 16px 0 0;
  font-size: var(--fs-5);
  line-height: 1.7;
  color: var(--text-muted);
}
</style>
