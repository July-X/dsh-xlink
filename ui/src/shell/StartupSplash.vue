<script setup>
// App 启动动画：驾驶舱启动序列，只在主壳每次启动时播一次。
//
// 面板在遮罩下面照常挂载与加载，动画只做视觉层，不参与任何初始化 await。
// 播放权在 setup 阶段领取（见 startupSplash.js），所以首帧就是遮罩，不会先
// 露出一帧面板再盖上。路由切换只换 App 里的动态组件，App 本身不重挂；窗口
// 收起 / 恢复也不销毁 webview，因此都不会重播。
import { nextTick, onBeforeUnmount, onMounted, ref } from 'vue';
import {
  claimStartupSplash,
  fallbackStartupSplashLayer,
  initialStartupSplashLayer,
  releaseStartupSplash,
  startupSplashDeadline,
  STARTUP_SPLASH_SLOGAN,
  STARTUP_SPLASH_TIMING,
} from './startupSplash.js';
import {
  startupSplashAssets,
  startupSplashSrcset,
  startupSplashVideoSource,
} from './startupSplashAssets.js';
import { beginStartupSlogan } from './startupSlogan.js';
import { resolvedTheme } from './theme.js';

const prefersReducedMotion = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false;
const timing = STARTUP_SPLASH_TIMING;

let storage = null;
try {
  storage = window.sessionStorage;
} catch {
  // 存储不可用（隐私模式 / 禁用存储）时按「这次 webview 只播一次」降级。
}

const visible = ref(claimStartupSplash(storage));
// 遮罩已在本会话播过（页面在启动过程中被刷新）：slogan 不补播，直接静态落位。
if (!visible.value) beginStartupSlogan('static', storage);
const leaving = ref(false);
const skipping = ref(false);
const reducedMotion = ref(prefersReducedMotion);
// 正常动效播 MP4；减少动效直接停在海报。
const activeLayer = ref(initialStartupSplashLayer(prefersReducedMotion));
// 主题在挂载时取一次：system 档的原生主题校正可能晚几十毫秒返回，跟随
// resolvedTheme 会让视频换源、从第一帧重播。启动画面只有几秒，期间没有可
// 操作的侧栏入口，固定在启动时的主题即可。
const splashTheme = resolvedTheme.value;
const assets = startupSplashAssets(splashTheme);
// <video> 不支持 srcset：按 DPR 直接选 1x / 2x 文件，CSS 尺寸不变。
const videoSrc = startupSplashVideoSource(assets, window.devicePixelRatio || 1);
const posterSrcset = startupSplashSrcset(assets.poster, assets.poster2x);

// poster 的 <img> 节点：complete / load 的检查要落在真正渲染的那一层。
const mediaEl = ref(null);
const videoEl = ref(null);

let loadTimeoutTimer = null;
let videoLoadTimer = null;
let videoSafetyTimer = null;
let fadeTimer = null;
let removeTimer = null;
let paintWaitTimer = null;
// 静态层时间线（poster / CSS）已经在走。
let timelineStarted = false;
// 已经排了「等首帧」的队列，避免 load / complete 双路径重复排队；
// generation 让「等待中又回退到 CSS」时能作废旧队列。
let timelineScheduled = false;
let timelineScheduledLayer = null;
let timelineScheduleGeneration = 0;
// 视频状态：playing 后才允许 ended 触发淡出；窗口不可见时等可见再 play。
let videoStarted = false;
let waitingForVisible = false;

function clearLoadTimeout() {
  if (loadTimeoutTimer) clearTimeout(loadTimeoutTimer);
  loadTimeoutTimer = null;
}

function clearVideoLoadTimeout() {
  if (videoLoadTimer) clearTimeout(videoLoadTimer);
  videoLoadTimer = null;
}

function clearVideoSafety() {
  if (videoSafetyTimer) clearTimeout(videoSafetyTimer);
  videoSafetyTimer = null;
}

function clearPaintWait() {
  if (paintWaitTimer) clearTimeout(paintWaitTimer);
  paintWaitTimer = null;
}

function clearTimers() {
  clearLoadTimeout();
  clearVideoLoadTimeout();
  clearVideoSafety();
  clearPaintWait();
  if (fadeTimer) clearTimeout(fadeTimer);
  if (removeTimer) clearTimeout(removeTimer);
  fadeTimer = null;
  removeTimer = null;
}

function remove() {
  visible.value = false;
  releaseStartupSplash();
  clearTimers();
  window.removeEventListener('pointerdown', skip, true);
  window.removeEventListener('keydown', skip, true);
  document.removeEventListener('visibilitychange', onVisibilityChange);
}

/// 点击任意位置或按任意键：不等待当前阶段，直接淡出。
function skip() {
  if (!visible.value || leaving.value) return;
  leaving.value = true;
  skipping.value = true;
  beginStartupSlogan('static', storage);
  clearTimers();
  removeTimer = setTimeout(remove, timing.skipFadeMs);
}

/// 视频播完后淡出；视频不再用「load 后固定时长」猜，ended 是唯一完成信号。
/// 遮罩开始淡出的同一时刻放行 slogan：正常动效飞入，减少动效直接落位。
function fadeOut(fadeMs) {
  if (!visible.value || leaving.value) return;
  clearTimers();
  leaving.value = true;
  beginStartupSlogan(reducedMotion.value ? 'static' : 'fly', storage);
  removeTimer = setTimeout(remove, fadeMs);
}

function onVideoPlaying() {
  if (!visible.value || leaving.value) return;
  videoStarted = true;
  clearVideoLoadTimeout();
  clearVideoSafety();
  videoSafetyTimer = setTimeout(() => fadeOut(timing.videoFadeMs), timing.videoSafetyMs);
}

function onVideoEnded() {
  if (!visible.value || leaving.value) return;
  clearVideoLoadTimeout();
  clearVideoSafety();
  fadeOut(timing.videoFadeMs);
}

/// 窗口被遮住时不 play：等可见后再从头播，避免视频时钟在后台跑完。
function tryPlayVideo() {
  if (!visible.value || leaving.value || activeLayer.value !== 'video') return;
  if (document.visibilityState !== 'visible') {
    waitingForVisible = true;
    return;
  }
  waitingForVisible = false;
  const video = videoEl.value;
  if (!video) return;
  video.play().catch(() => fallbackToPoster('video play rejected'));
  if (videoStarted) return;
  clearVideoLoadTimeout();
  videoLoadTimer = setTimeout(() => {
    videoLoadTimer = null;
    if (!videoStarted) fallbackToPoster('video playing timeout');
  }, timing.videoLoadTimeoutMs);
}

function onVisibilityChange() {
  if (document.visibilityState !== 'visible') return;
  if (waitingForVisible) tryPlayVideo();
}

/// 静态层（poster / CSS）等首帧真的上屏再起算：冷启动时 WKWebView 会把
/// rAF 暂停到窗口可见，按 load 时刻起算会让 800ms 的静态帧提前结束。
function scheduleTimeline(layer) {
  if (!visible.value || leaving.value || timelineStarted) return;
  if (timelineScheduled && timelineScheduledLayer === layer) return;
  timelineScheduled = true;
  timelineScheduledLayer = layer;
  const generation = ++timelineScheduleGeneration;

  let decoded = layer === 'css';
  let painted = 0;
  let lastFrameAt = 0;
  let settled = false;

  const isStale = () =>
    settled ||
    generation !== timelineScheduleGeneration ||
    layer !== activeLayer.value ||
    !visible.value ||
    leaving.value ||
    timelineStarted;

  const start = () => {
    if (isStale()) return;
    settled = true;
    clearPaintWait();
    beginTimeline(layer);
  };

  const maybeStart = (gap) => {
    if (isStale()) return;
    const paintedEnough = painted >= 3;
    const smooth = gap > 0 && gap <= timing.paintFrameGapMs;
    const visible = document.visibilityState === 'visible';
    if (decoded && paintedEnough && smooth && visible) start();
  };

  const image = mediaEl.value;
  if (!decoded && image) {
    const markDecoded = () => {
      decoded = true;
      maybeStart(0);
    };
    if (typeof image.decode === 'function') image.decode().then(markDecoded, markDecoded);
    else markDecoded();
  }

  const tick = (now) => {
    if (isStale()) return;
    const gap = lastFrameAt === 0 ? 0 : now - lastFrameAt;
    lastFrameAt = now;
    painted += 1;
    maybeStart(gap);
    if (!settled) requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);

  clearPaintWait();
  paintWaitTimer = setTimeout(start, timing.paintWaitTimeoutMs);
}

function beginTimeline(layer) {
  if (!visible.value || leaving.value || timelineStarted) return;
  timelineStarted = true;
  clearPaintWait();
  clearLoadTimeout();
  const startedAt = performance.now();
  const deadline = startupSplashDeadline(layer, startedAt);
  fadeTimer = setTimeout(() => {
    if (!visible.value || leaving.value) return;
    leaving.value = true;
    // 静态层（poster / CSS / reduced-motion）没有可对齐的视频时刻，直接落位。
    beginStartupSlogan('static', storage);
  }, deadline.fadeOutAt - startedAt);
  removeTimer = setTimeout(remove, deadline.removeAt - startedAt);
}

function onPosterLoad(layer) {
  if (!visible.value || leaving.value || timelineStarted) return;
  if (layer !== activeLayer.value) return;
  clearLoadTimeout();
  scheduleTimeline(layer);
}

/// 图片已在缓存里时 load 可能在监听器挂上之前就完成了，挂载后补一次检查。
function startCompleteImage() {
  const image = mediaEl.value;
  if (!image?.complete || !image.naturalWidth) return false;
  onPosterLoad(activeLayer.value);
  return true;
}

function fallbackToPoster(reason) {
  if (!visible.value || leaving.value || timelineStarted) return;
  if (activeLayer.value === 'poster') return;
  clearVideoLoadTimeout();
  clearVideoSafety();
  activeLayer.value = 'poster';
  nextTick(() => {
    if (activeLayer.value !== 'poster' || leaving.value || timelineStarted) return;
    if (!startCompleteImage()) armPoster();
  });
}

function fallbackToCss() {
  if (!visible.value || leaving.value || timelineStarted) return;
  clearLoadTimeout();
  activeLayer.value = 'css';
  scheduleTimeline('css');
}

/// 视频 / poster 都失败 → 同主题 poster / CSS 兜底。
function onMediaError() {
  if (!visible.value || leaving.value || timelineStarted) return;
  const next = fallbackStartupSplashLayer(activeLayer.value);
  if (next === 'poster') fallbackToPoster('media error');
  else if (next === 'css') fallbackToCss();
}

function armPoster() {
  if (startCompleteImage()) return;
  clearLoadTimeout();
  loadTimeoutTimer = setTimeout(() => {
    loadTimeoutTimer = null;
    if (activeLayer.value === 'poster') fallbackToCss();
  }, timing.mediaLoadTimeoutMs);
}

function armMedia() {
  if (!visible.value || leaving.value || timelineStarted) return;
  if (activeLayer.value === 'video') {
    tryPlayVideo();
    return;
  }
  if (activeLayer.value === 'css') {
    scheduleTimeline('css');
    return;
  }
  armPoster();
}

onMounted(() => {
  if (!visible.value) return;
  window.addEventListener('pointerdown', skip, true);
  window.addEventListener('keydown', skip, true);
  document.addEventListener('visibilitychange', onVisibilityChange);
  armMedia();
});

onBeforeUnmount(remove);
</script>


<template>
  <div
    v-if="visible"
    class="startup-splash"
    :class="{
      'is-leaving': leaving,
      'is-skipping': skipping,
      'is-reduced': reducedMotion,
      'is-static': activeLayer !== 'video',
    }"
    :data-layer="activeLayer"
    aria-hidden="true"
  >
    <div class="startup-splash__backdrop"></div>

    <!-- 正常动效播当前主题的 MP4，ended 是唯一完成信号；减少动效、视频不可用
         或播放被拒绝时换成同主题的静态海报；两者都失败才落到 CSS / SVG 兜底。 -->
    <video
      v-if="activeLayer === 'video'"
      ref="videoEl"
      class="startup-splash__media"
      :src="videoSrc"
      :poster="assets.poster"
      muted
      autoplay
      playsinline
      preload="auto"
      aria-hidden="true"
      @playing="onVideoPlaying"
      @ended="onVideoEnded"
      @error="onMediaError"
    ></video>
    <img
      v-else-if="activeLayer === 'poster'"
      ref="mediaEl"
      class="startup-splash__media"
      :src="assets.poster"
      :srcset="posterSrcset"
      alt=""
      draggable="false"
      @load="onPosterLoad('poster')"
      @error="onMediaError"
    />

    <div v-else class="startup-splash__stage">
      <div class="startup-splash__dial">
        <span class="startup-splash__horizon"></span>
        <span class="startup-splash__meridian"></span>

        <svg class="startup-splash__gauge" viewBox="0 0 320 320" fill="none" aria-hidden="true">
          <!-- 底圈只做「仪表盘」的物理边界，真正读数由下面 270° 的细弧给出。 -->
          <circle class="startup-splash__ring" cx="160" cy="160" r="126" />
          <!-- 起点在左下（135°），顺时针画 270°，留出正下方 90° 的开口。 -->
          <circle
            class="startup-splash__arc"
            cx="160"
            cy="160"
            r="126"
            pathLength="360"
            transform="rotate(135 160 160)"
          />
          <!-- 正上方的基准刻度：指针最终停在这里。 -->
          <line class="startup-splash__index" x1="160" y1="22" x2="160" y2="32" />
          <line class="startup-splash__index" x1="78" y1="242" x2="71" y2="249" />
          <line class="startup-splash__index" x1="242" y1="242" x2="249" y2="249" />
        </svg>

        <span class="startup-splash__needle"></span>

        <div class="startup-splash__wordmark">dsh-xlink</div>
      </div>

      <p class="startup-splash__slogan">
        <span
          v-for="line in STARTUP_SPLASH_SLOGAN"
          :key="line"
          class="startup-splash__slogan-line"
        >{{ line }}</span>
      </p>

      <p class="startup-splash__status">
        <span class="startup-splash__status-dot"></span>
      </p>
    </div>
  </div>
</template>

<style scoped>
/* 驾驶舱启动序列：正常动效播放 M4 的亮 / 暗 MP4；这一层是视频与 poster
   都不可用时的 CSS / SVG 兜底。黄铜只出现在指针与基准刻度，背景保持
   平面，不做发光、粒子或视频。所有位移只有「字距收拢 / 文字上移 / 指针旋转」，
   全部走 transform / opacity / stroke-dashoffset。 */

.startup-splash {
  position: fixed;
  inset: 0;
  z-index: 5000;
  display: grid;
  place-items: center;
  overflow: hidden;
  color: var(--text);
  opacity: 1;
  cursor: default;
  transition: opacity 300ms ease;
}

.startup-splash.is-skipping {
  transition-duration: 200ms;
}

/* poster / CSS 静态层与 reduced-motion 都按 200ms 淡出；只有动画层保留 300ms。 */
.startup-splash.is-static.is-leaving {
  transition-duration: 200ms;
}

.startup-splash.is-leaving {
  opacity: 0;
}

.startup-splash__backdrop {
  position: absolute;
  inset: 0;
  background:
    radial-gradient(ellipse 72% 64% at 50% 46%, var(--surface) 0%, var(--canvas) 74%);
  opacity: 1;
}

.startup-splash__media {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  /* 素材是 1600×1000，内容安全区按 16:9 裁上下各 50px 设计；cover 填满主窗
     不会切到字标 / slogan，窗口比例极端时宁可裁边也不留色带。 */
  object-fit: cover;
  object-position: 50% 50%;
  user-select: none;
  -webkit-user-drag: none;
  pointer-events: none;
}

.startup-splash__stage {
  position: relative;
  display: flex;
  flex-direction: column;
  align-items: center;
  padding: 24px;
  text-align: center;
}

.startup-splash__dial {
  position: relative;
  width: min(320px, 52vmin);
  height: min(320px, 52vmin);
}

.startup-splash__gauge {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
}

.startup-splash__ring {
  stroke: var(--border);
  stroke-width: 1;
  opacity: 0.55;
}

.startup-splash__arc {
  stroke: var(--warning);
  stroke-width: 1.5;
  stroke-linecap: round;
  stroke-dasharray: 360;
  /* 默认 / reduced-motion 的静态终态：270°。 */
  stroke-dashoffset: 90;
}

.startup-splash__index {
  stroke: var(--warning);
  stroke-width: 1.5;
  stroke-linecap: round;
  opacity: 0.85;
}

.startup-splash__needle {
  position: absolute;
  left: 50%;
  bottom: 50%;
  width: 1px;
  height: 78px;
  margin-left: -0.5px;
  background: var(--warning);
  transform: rotate(0deg);
  transform-origin: 50% 100%;
}

.startup-splash__needle::before {
  content: '';
  position: absolute;
  left: 50%;
  bottom: -3px;
  width: 7px;
  height: 7px;
  margin-left: -3.5px;
  border: 1px solid var(--warning);
  border-radius: 50%;
  background: var(--canvas);
}

.startup-splash__needle::after {
  content: '';
  position: absolute;
  left: 50%;
  top: -3px;
  width: 5px;
  height: 5px;
  margin-left: -2.5px;
  background: var(--warning);
  transform: rotate(45deg);
}

.startup-splash__wordmark {
  position: absolute;
  left: 0;
  right: 0;
  top: calc(50% + 30px);
  font-family: var(--font-hand);
  font-size: var(--fs-11);
  font-weight: 600;
  line-height: 1.1;
  letter-spacing: 0.04em;
  padding-left: 0.04em;
  color: var(--text);
}

.startup-splash__horizon,
.startup-splash__meridian {
  position: absolute;
  top: 50%;
  left: 50%;
  pointer-events: none;
}

.startup-splash__horizon {
  width: 100vw;
  height: 1px;
  transform: translate(-50%, -50%);
  background: linear-gradient(
    90deg,
    transparent 0%,
    var(--border) 18%,
    var(--accent-line) 50%,
    var(--border) 82%,
    transparent 100%
  );
}

.startup-splash__meridian {
  width: 1px;
  height: 128%;
  transform: translate(-50%, -50%);
  background: linear-gradient(
    180deg,
    transparent 0%,
    var(--border-soft) 22%,
    var(--accent-line) 50%,
    var(--border-soft) 78%,
    transparent 100%
  );
  opacity: 0.8;
}

.startup-splash__slogan {
  display: flex;
  flex-direction: column;
  gap: 3px;
  margin: 16px 0 0;
  font-family: var(--font-hand);
  font-size: var(--fs-6);
  font-weight: 600;
  line-height: 1.35;
  letter-spacing: 0.01em;
  color: var(--text-secondary);
}

.startup-splash__slogan-line {
  display: block;
  opacity: 1;
}

.startup-splash__status {
  display: flex;
  justify-content: center;
  margin: 18px 0 0;
}

.startup-splash__status-dot {
  width: 4px;
  height: 4px;
  border-radius: 50%;
  background: var(--warning);
}

/* 减少动效：默认样式就是静态终态，800ms 后由组件加 is-leaving 做 200ms 淡出。
   这里不再声明任何 keyframes，避免「系统偏好改了但动画还在跑」。 */
@media (prefers-reduced-motion: no-preference) {
  .startup-splash__backdrop {
    animation: splash-backdrop 420ms ease-out both;
  }

  .startup-splash__horizon,
  .startup-splash__meridian {
    animation: splash-line 520ms cubic-bezier(0.2, 0.7, 0.2, 1) both;
  }

  .startup-splash__ring {
    animation: splash-line 520ms ease-out 80ms both;
  }

  .startup-splash__arc {
    animation: splash-arc 700ms cubic-bezier(0.25, 0.7, 0.25, 1) 200ms both;
  }

  .startup-splash__index {
    animation: splash-line 280ms ease-out 760ms both;
  }

  .startup-splash__wordmark {
    animation: splash-wordmark 500ms cubic-bezier(0.2, 0.7, 0.2, 1) 600ms both;
  }

  .startup-splash__slogan-line {
    animation: splash-slogan 440ms cubic-bezier(0.2, 0.7, 0.2, 1) both;
  }

  .startup-splash__slogan-line:nth-child(1) {
    animation-delay: 1000ms;
  }

  .startup-splash__slogan-line:nth-child(2) {
    animation-delay: 1060ms;
  }

  .startup-splash__needle {
    animation: splash-needle 300ms cubic-bezier(0.2, 0.8, 0.2, 1) 1500ms both;
  }

  .startup-splash__status {
    animation: splash-status 320ms ease-out 1550ms both;
  }

  .startup-splash__status-dot {
    animation: splash-dot 320ms ease-out 1550ms both;
  }
}

@keyframes splash-backdrop {
  from {
    opacity: 0;
  }

  to {
    opacity: 1;
  }
}

@keyframes splash-line {
  from {
    opacity: 0;
  }

  to {
    opacity: 1;
  }
}

@keyframes splash-arc {
  from {
    stroke-dashoffset: 360;
  }

  to {
    stroke-dashoffset: 90;
  }
}

@keyframes splash-wordmark {
  from {
    opacity: 0;
    letter-spacing: 0.18em;
  }

  to {
    opacity: 1;
    letter-spacing: 0.04em;
  }
}

@keyframes splash-slogan {
  from {
    opacity: 0;
    transform: translateY(10px);
  }

  to {
    opacity: 1;
    transform: translateY(0);
  }
}

@keyframes splash-needle {
  from {
    transform: rotate(-90deg);
  }

  to {
    transform: rotate(0deg);
  }
}

@keyframes splash-status {
  from {
    opacity: 0;
    transform: translateY(4px);
  }

  to {
    opacity: 1;
    transform: translateY(0);
  }
}

@keyframes splash-dot {
  from {
    opacity: 0;
    transform: scale(0.6);
  }

  to {
    opacity: 1;
    transform: scale(1);
  }
}
</style>
