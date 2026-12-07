// 启动 slogan 的落位状态：启动遮罩放行时，slogan 从画面中心偏下飞到概览页底部，
// 之后常驻。状态放在模块单例里，因为放行在 StartupSplash、落位在概览页的
// tagline 组件，跨组件但每次 App 启动只发生一次。
//
// sessionStorage 是「每次 App 启动一次」的边界：窗口收起 / 恢复、路由切换、
// 面板整页 reload 都不产生新的页面会话。启动遮罩和 slogan 各记一枚标记——
// 遮罩已播过、slogan 还没落位，说明页面在飞入前被刷新，直接静态落位，不补播。
import { reactive } from 'vue';

export const STARTUP_SLOGAN_STORAGE_KEY = 'dsh-xlink:startup-slogan';

export const STARTUP_SLOGAN_TIMING = Object.freeze({
  /** 从启动画面 slogan 的位置飞到概览页底部；ease-out，落位后不再播。 */
  flyMs: 600,
  /** 飞入动画结束态的透明度：常驻 tagline 不抢正文。 */
  opacity: 0.75,
});

/** 启动画面里 slogan 的几何：取自 2x poster 的实测包围盒（3200×2000）。 */
export const STARTUP_SLOGAN_START_GEOMETRY = Object.freeze({
  videoAspect: 16 / 10,
  centerYRatio: 1128 / 2000,
  heightRatio: 148 / 2000,
});

export const STARTUP_SLOGAN_PHASES = Object.freeze({
  idle: 'idle',
  flying: 'flying',
  landed: 'landed',
});

/**
 * Vue scoped CSS 会给 `@keyframes` 名追加 `-<hash>`，`animationend` 拿到的是
 * 带后缀的名字；按前缀认，别拿裸名比较。
 * @param {string} name 事件的 animationName
 */
export function isStartupSloganFlyEnd(name) {
  return typeof name === 'string' && name.startsWith('overview-tagline-fly');
}

function defaultSessionStorage() {
  try {
    return typeof window === 'undefined' ? null : window.sessionStorage;
  } catch {
    return null;
  }
}

/** 本次页面会话里 slogan 是否已经领取过落位。 */
export function startupSloganSeen(storage) {
  try {
    return !!storage && storage.getItem(STARTUP_SLOGAN_STORAGE_KEY) !== null;
  } catch {
    return false;
  }
}

/** 领取后立即落标记：即使飞入中途刷新，也不会重播。 */
export function markStartupSloganSeen(storage) {
  try {
    if (storage) storage.setItem(STARTUP_SLOGAN_STORAGE_KEY, '1');
  } catch {
    // 存储不可用时仍按模块单例只落位一次。
  }
}

// 页面 reload 时 storage 里已有标记 → 直接停在底部；不能从画面中心再飞一次。
export const startupSloganState = reactive({
  phase: startupSloganSeen(defaultSessionStorage())
    ? STARTUP_SLOGAN_PHASES.landed
    : STARTUP_SLOGAN_PHASES.idle,
  startedAt: 0,
});

/**
 * 启动遮罩开始淡出 / 被跳过时调用。
 * @param {'fly' | 'static'} mode 飞入或直接静态落位（reduced-motion / 跳过）
 */
export function beginStartupSlogan(mode = 'fly', storage = defaultSessionStorage()) {
  if (startupSloganState.phase !== STARTUP_SLOGAN_PHASES.idle) return startupSloganState.phase;
  markStartupSloganSeen(storage);
  if (mode === 'fly') {
    startupSloganState.phase = STARTUP_SLOGAN_PHASES.flying;
    startupSloganState.startedAt = Date.now();
  } else {
    startupSloganState.phase = STARTUP_SLOGAN_PHASES.landed;
  }
  return startupSloganState.phase;
}

/** 动画结束（或组件卸载 / 超时兜底）：停在底部，不再播。 */
export function landStartupSlogan() {
  if (startupSloganState.phase === STARTUP_SLOGAN_PHASES.flying) {
    startupSloganState.phase = STARTUP_SLOGAN_PHASES.landed;
  }
}

/**
 * 启动画面 slogan 在视口里的中心与高度。视频是 object-fit: cover，先按
 * 视口比例还原实际铺满后的画面高度，再取 slogan 在画面里的相对位置。
 * @param {number} viewportWidth
 * @param {number} viewportHeight
 */
export function startupSloganStartBox(viewportWidth, viewportHeight) {
  const { videoAspect, centerYRatio, heightRatio } = STARTUP_SLOGAN_START_GEOMETRY;
  const coverHeight = Math.max(viewportHeight, viewportWidth / videoAspect);
  const cropTop = (coverHeight - viewportHeight) / 2;
  return {
    x: viewportWidth / 2,
    y: coverHeight * centerYRatio - cropTop,
    height: coverHeight * heightRatio,
  };
}
