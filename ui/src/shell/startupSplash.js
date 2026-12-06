// 启动动画的一次性状态与时间线。
//
// 只负责「这次页面会话要不要播」与各阶段毫秒数，组件只管渲染和计时：
// 播放权必须在挂载前领取，否则首帧会先画一帧面板再盖上遮罩；时间线放在这里
// 也让单测能直接钉住 2.2s 总长与 reduced-motion 的 800ms + 200ms，不必起浏览器。

export const STARTUP_SPLASH_STORAGE_KEY = 'dsh-xlink:startup-splash';

export const STARTUP_SPLASH_SLOGAN = Object.freeze([
  'The cockpit for your',
  'local agent workbench.',
]);

export const STARTUP_SPLASH_TIMING = Object.freeze({
  /** 正常动效：这一拍开始整体淡出。 */
  fadeOutAt: 1900,
  /** 正常动效：这一拍移除遮罩，总时长不得超过 2.2s。 */
  removeAt: 2200,
  /** 点击 / 按键跳过时的淡出时长。 */
  skipFadeMs: 200,
  /** reduced-motion：静态画面停留时长。 */
  reducedHoldMs: 800,
  /** reduced-motion：静态画面淡出时长。 */
  reducedFadeMs: 200,
});

/**
 * 领取本次页面会话的播放权。
 *
 * sessionStorage 是「每次 App 启动一次」的边界：窗口收起 / 恢复、路由切换、
 * 面板刷新都不产生新的页面会话；真正重启应用时 webview 重建，存储自然清空。
 * 面板兜底里的整页 reload 也会保留标记，因此不会在刷新时重播。
 *
 * @param {Storage | null | undefined} storage 通常是 window.sessionStorage
 * @returns {boolean} 本次是否应该播放
 */
export function claimStartupSplash(storage) {
  try {
    if (!storage) return true;
    if (storage.getItem(STARTUP_SPLASH_STORAGE_KEY) !== null) return false;
    storage.setItem(STARTUP_SPLASH_STORAGE_KEY, '1');
    return true;
  } catch {
    // 隐私模式 / 禁用存储：存储不可用时每扇 webview 只挂载一次，仍然只播一次。
    return true;
  }
}

/**
 * 启动遮罩的素材层级：
 * - `animated`：正常动效，当前主题的动画 WebP；
 * - `poster`：减少动效或动画图加载失败时的静态帧；
 * - `css`：WebP / poster 都不可用时的 CSS / SVG 兜底。
 */
/**
 * 初始层级：减少动效直接停在 poster，不做动画。
 */
export function initialStartupSplashLayer(reduced) {
  return reduced ? 'poster' : 'animated';
}

/** 加载失败时逐级回退；css 是最后一层，失败也只能留在 css。 */
export function fallbackStartupSplashLayer(layer) {
  if (layer === 'animated') return 'poster';
  return 'css';
}

/**
 * 当前应使用的阶段时间线。
 * @param {boolean} reduced 是否要求减少动效
 */
export function startupSplashTimeline(reduced) {
  if (reduced) {
    return {
      fadeOutAt: STARTUP_SPLASH_TIMING.reducedHoldMs,
      removeAt: STARTUP_SPLASH_TIMING.reducedHoldMs + STARTUP_SPLASH_TIMING.reducedFadeMs,
      skipFadeMs: STARTUP_SPLASH_TIMING.skipFadeMs,
    };
  }
  return {
    fadeOutAt: STARTUP_SPLASH_TIMING.fadeOutAt,
    removeAt: STARTUP_SPLASH_TIMING.removeAt,
    skipFadeMs: STARTUP_SPLASH_TIMING.skipFadeMs,
  };
}
