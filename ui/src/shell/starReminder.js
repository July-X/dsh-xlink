// 每日 Star 提醒：设置页的开关与“今天已提醒”都写在 localStorage。
// 每天只在主窗口可见时提醒一次；打开仓库或关闭卡片后当天不再出现。
import { ref } from 'vue';

export const STAR_REMINDER_URL = 'https://github.com/July-X/dsh-xlink';
export const STAR_REMINDER_ENABLED_KEY = 'dsh-xlink:star-reminder-enabled';
export const STAR_REMINDER_SHOWN_KEY = 'dsh-xlink:star-reminder-shown';

function defaultStorage() {
  try {
    return typeof window === 'undefined' ? null : window.localStorage;
  } catch {
    return null;
  }
}

function read(storage, key) {
  try {
    return storage ? storage.getItem(key) : null;
  } catch {
    return null;
  }
}

function write(storage, key, value) {
  try {
    storage?.setItem(key, value);
  } catch {
    // 存储不可用时只在本次会话生效。
  }
}

/** 本地日历日（用户看到的日期），用于“每天一次”的判据。 */
export function reminderDayKey(now = new Date()) {
  const pad = (value) => String(value).padStart(2, '0');
  return `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`;
}

// 未保存过时默认开启；只有用户显式关掉才落 '0'。
export const starReminderOn = ref(read(defaultStorage(), STAR_REMINDER_ENABLED_KEY) !== '0');
export const starReminderVisible = ref(false);

/**
 * 开关打开、窗口可见、且今天还没提醒过时展示一次。
 * 隐藏时直接返回且不写日期：等窗口真正露出时再提醒。
 * @param {{ storage?: Storage | null, now?: Date, hidden?: boolean }} options
 */
export function showStarReminderIfDue(options = {}) {
  const storage = options.storage === undefined ? defaultStorage() : options.storage;
  const now = options.now || new Date();
  const hidden =
    options.hidden === undefined ? typeof document !== 'undefined' && document.hidden : options.hidden;
  if (hidden || !starReminderOn.value) return false;
  const today = reminderDayKey(now);
  if (read(storage, STAR_REMINDER_SHOWN_KEY) === today) return false;
  write(storage, STAR_REMINDER_SHOWN_KEY, today);
  starReminderVisible.value = true;
  return true;
}

export function setStarReminderEnabled(enabled, storage = defaultStorage()) {
  starReminderOn.value = !!enabled;
  write(storage, STAR_REMINDER_ENABLED_KEY, enabled ? '1' : '0');
  if (enabled) showStarReminderIfDue({ storage });
  else starReminderVisible.value = false;
}

export function dismissStarReminder() {
  starReminderVisible.value = false;
}
