// 启动动画的一次性状态与时间线。
//
// 只负责「这次页面会话要不要播」与各阶段毫秒数，组件只管渲染和计时：
// 播放权必须在挂载前领取，否则首帧会先画一帧面板再盖上遮罩；时间线放在这里
// 也让单测能直接钉住「从 load 起算的 2178ms + 缓冲」与静态层的 800ms + 200ms，
// 不必起浏览器。

export const STARTUP_SPLASH_STORAGE_KEY = 'dsh-xlink:startup-splash';

export const STARTUP_SPLASH_SLOGAN = Object.freeze([
  'The cockpit for your',
  'local agent workbench.',
]);

export const STARTUP_SPLASH_TIMING = Object.freeze({
  /**
   * 动画 WebP 的实际时长：63 帧，其中一帧 132ms，其余 33ms，合计 2178ms。
   * 计时必须从 <img> load 时刻开始，不能从遮罩挂载开始。
   */
  animatedDurationMs: 2178,
  /** 动画播完后的缓冲，避免最后一帧解码抖动被截断。 */
  animatedBufferMs: 150,
  /** 动画层淡出时长；动画播完 + 缓冲之后才开始。 */
  animatedFadeMs: 300,
  /** 素材加载等待上限；超时按 poster → CSS 逐级回退。 */
  mediaLoadTimeoutMs: 1000,
  /** 静态 poster / CSS 的停留时长。 */
  staticHoldMs: 800,
  /** 静态层与 reduced-motion 的淡出时长。 */
  staticFadeMs: 200,
  /** 点击 / 按键跳过时的淡出时长。 */
  skipFadeMs: 200,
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
 * 某一素材层从「可见起点」到淡出、移除的时长。
 * - animated：起点是 WebP 的 load 事件，必须等满 2178ms + 缓冲；
 * - poster / css：静态层，停留 800ms 后淡出。
 * @param {'animated' | 'poster' | 'css'} layer
 */
export function startupSplashTimeline(layer) {
  const animated = layer === 'animated';
  const holdMs = animated
    ? STARTUP_SPLASH_TIMING.animatedDurationMs + STARTUP_SPLASH_TIMING.animatedBufferMs
    : STARTUP_SPLASH_TIMING.staticHoldMs;
  const fadeMs = animated
    ? STARTUP_SPLASH_TIMING.animatedFadeMs
    : STARTUP_SPLASH_TIMING.staticFadeMs;
  return {
    holdMs,
    fadeMs,
    removeMs: holdMs + fadeMs,
    skipFadeMs: STARTUP_SPLASH_TIMING.skipFadeMs,
  };
}

/**
 * 把素材实际可见的起点换算成绝对截止时间。`startedAt` 为 null / 非法值
 * （素材还没 load）时没有截止时间，调用方不能启动淡出计时。
 * @param {'animated' | 'poster' | 'css'} layer
 * @param {number | null | undefined} startedAt 通常是 performance.now()
 */
export function startupSplashDeadline(layer, startedAt) {
  if (!Number.isFinite(startedAt) || startedAt < 0) {
    return { started: false, startedAt: null, fadeOutAt: null, removeAt: null };
  }
  const { holdMs, fadeMs } = startupSplashTimeline(layer);
  return {
    started: true,
    startedAt,
    fadeOutAt: startedAt + holdMs,
    removeAt: startedAt + holdMs + fadeMs,
  };
}
