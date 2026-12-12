// 启动动画的一次性状态与时间线。
//
// 只负责「这次页面会话要不要播」与各阶段毫秒数，组件只管渲染和计时：
// 播放权必须在挂载前领取，否则首帧会先画一帧面板再盖上遮罩；时间线放在这里
// 也让单测能直接钉住「视频 ended 才淡出」与静态层的 800ms + 200ms，不必起浏览器。
import { reactive } from 'vue';

export const STARTUP_SPLASH_STORAGE_KEY = 'dsh-xlink:startup-splash';

export const STARTUP_SPLASH_SLOGAN = Object.freeze([
  'The cockpit for your',
  'local agent workbench.',
]);

export const STARTUP_SPLASH_TIMING = Object.freeze({
  /** 视频的兜底上限：ended 没来（解码 / 可见性异常）时也不能永远盖住。 */
  videoSafetyMs: 12000,
  /** 视频开始播放后的淡出时长；与旧动画层的 300ms 保持一致。 */
  videoFadeMs: 300,
  /** 视频等待 playing 的上限；超时回退到同主题 poster。 */
  videoLoadTimeoutMs: 2000,
  /**
   * 静态层等窗口可见 / 首帧上屏的上限。窗口一直不可见时按「用户看不到」
   * 处理，照常走时间线，避免遮罩把已经隐藏的窗口永远盖住。
   */
  paintWaitTimeoutMs: 5000,
  /**
   * 判定「rAF 已经在按屏幕刷新率跑」的相邻帧上限。窗口被遮住时 WKWebView
   * 会把 rAF 压到几百毫秒甚至 1 秒一帧；只有连续帧间隔回到这个值以内，
   * 才认为首帧真的开始上屏。
   */
  paintFrameGapMs: 120,
  /** poster 素材加载等待上限；超时回退到 CSS / SVG。 */
  mediaLoadTimeoutMs: 1000,
  /** 静态 poster / CSS 的停留时长。 */
  staticHoldMs: 800,
  /** 静态层与 reduced-motion 的淡出时长。 */
  staticFadeMs: 200,
  /** 点击 / 按键跳过时的淡出时长。 */
  skipFadeMs: 200,
});

/** 启动遮罩是否还盖着面板。装饰层（背景鲸鱼）据此把首播推迟到放行之后——
 * 遮罩盖着整窗的几秒里播，等于白播。 */
export const startupSplashState = reactive({ visible: false });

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
  let play = true;
  try {
    if (storage) {
      if (storage.getItem(STARTUP_SPLASH_STORAGE_KEY) !== null) play = false;
      else storage.setItem(STARTUP_SPLASH_STORAGE_KEY, '1');
    }
  } catch {
    // 隐私模式 / 禁用存储：存储不可用时每扇 webview 只挂载一次，仍然只播一次。
  }
  startupSplashState.visible = play;
  return play;
}

/** 遮罩淡出并从 DOM 移除：放行挂在它后面的装饰动画。 */
export function releaseStartupSplash() {
  startupSplashState.visible = false;
}

/**
 * 启动遮罩的素材层级：
 * - `video`：正常动效，当前主题的 MP4，播完靠 `ended`；
 * - `poster`：减少动效或视频不可用时的静态帧；
 * - `css`：poster 也不可用时的 CSS / SVG 兜底。
 */
/**
 * 初始层级：减少动效直接停在 poster，不做动画。
 */
export function initialStartupSplashLayer(reduced) {
  return reduced ? 'poster' : 'video';
}

/** 加载失败时逐级回退；css 是最后一层，失败也只能留在 css。 */
export function fallbackStartupSplashLayer(layer) {
  if (layer === 'video') return 'poster';
  return 'css';
}

/**
 * 静态素材层从「可见起点」到淡出、移除的时长。
 * 视频层不走固定时长：由 `<video>` 的 ended 触发淡出，videoSafetyMs 只兜底。
 * @param {'poster' | 'css'} layer
 */
export function startupSplashTimeline(layer) {
  const fadeMs = STARTUP_SPLASH_TIMING.staticFadeMs;
  return {
    holdMs: STARTUP_SPLASH_TIMING.staticHoldMs,
    fadeMs,
    removeMs: STARTUP_SPLASH_TIMING.staticHoldMs + fadeMs,
    skipFadeMs: STARTUP_SPLASH_TIMING.skipFadeMs,
  };
}

/**
 * 把素材实际可见的起点换算成绝对截止时间。`startedAt` 为 null / 非法值
 * （素材还没 load）时没有截止时间，调用方不能启动淡出计时。
 * @param {'poster' | 'css'} layer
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
