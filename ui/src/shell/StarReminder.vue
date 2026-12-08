<script setup>
// 右下角的每日 Star 邀请。展示时机与“每天一次”在 starReminder.js；
// 这里只负责画卡片、打开仓库和关闭。
import { Star as StarIcon, X as CloseIcon } from '@lucide/vue';
import { openExternalLink } from './notify.js';
import {
  dismissStarReminder,
  setStarReminderEnabled,
  starReminderVisible,
  STAR_REMINDER_URL,
} from './starReminder.js';

function goStar() {
  openExternalLink(STAR_REMINDER_URL, 'GitHub 仓库');
  dismissStarReminder();
}

function turnOffReminder() {
  setStarReminderEnabled(false);
}
</script>

<template>
  <aside v-if="starReminderVisible" class="star-reminder" role="note" aria-label="Star 提醒">
    <el-button
      class="icon-btn star-reminder__close"
      :icon="CloseIcon"
      text
      title="关闭"
      aria-label="关闭 Star 提醒"
      @click="dismissStarReminder"
    />
    <div class="star-reminder__head">
      <StarIcon :size="18" aria-hidden="true" />
      <span>喜欢 dsh-xlink？</span>
    </div>
    <p>在 GitHub 点亮 Star，让更多需要它的人看到这个项目。</p>
    <div class="star-reminder__actions">
      <el-button text size="small" @click="turnOffReminder">不再提醒</el-button>
      <el-button type="primary" size="small" @click="goStar">去点亮 Star</el-button>
    </div>
  </aside>
</template>

<style scoped>
.star-reminder {
  position: fixed;
  right: 20px;
  bottom: 20px;
  /* 高于内容与海报，低于对话框和进度浮层：它不拦截任何需要用户先处理的事。 */
  z-index: var(--z-titlebar-pulse);
  display: grid;
  gap: 8px;
  width: min(300px, calc(100vw - 40px));
  padding: 14px 16px 16px;
  background: var(--surface-raised);
  border: 1px solid var(--border);
  border-radius: var(--radius-card);
  box-shadow: var(--shadow);
}
.star-reminder__head {
  display: flex;
  align-items: center;
  gap: 8px;
  color: var(--accent);
  font-size: var(--fs-5);
  font-weight: 600;
}
.star-reminder p {
  margin: 0;
  color: var(--text-secondary);
  font-size: var(--fs-4);
  line-height: 1.5;
}
.star-reminder__actions { display: flex; justify-content: flex-end; }
.star-reminder__close {
  position: absolute;
  top: 8px;
  right: 8px;
  color: var(--text-muted);
}
.star-reminder__close:hover,
.star-reminder__close:focus-visible { color: var(--text); background: var(--overlay-faint); }
</style>
