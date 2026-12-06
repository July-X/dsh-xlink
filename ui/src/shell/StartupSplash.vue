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
  startupSplashDeadline,
  STARTUP_SPLASH_SLOGAN,
  STARTUP_SPLASH_TIMING,
} from './startupSplash.js';
import { startupSplashAssets, startupSplashSrcset } from './startupSplashAssets.js';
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
const leaving = ref(false);
const skipping = ref(false);
const reducedMotion = ref(prefersReducedMotion);
// 正常动效先播当前主题的动画 WebP；减少动效直接停在海报。
const activeLayer = ref(initialStartupSplashLayer(prefersReducedMotion));
// 主题在挂载时取一次：system 档的原生主题校正可能晚几十毫秒返回，跟随
// resolvedTheme 会让动画 WebP 换 src、从第一帧重播。启动画面只有几秒，
// 期间没有可操作的侧栏入口，固定在启动时的主题即可。
const splashTheme = resolvedTheme.value;
const assets = startupSplashAssets(splashTheme);
// 2x 只影响浏览器选哪份资源，不改 CSS 尺寸：DPR >= 1.5 由 srcset 的
// x 描述符自动取 2x，1x 仍保留给普通 DPR。两份素材同构图、同 2178ms。
const animatedSrcset = startupSplashSrcset(assets.animated, assets.animated2x);
const posterSrcset = startupSplashSrcset(assets.poster, assets.poster2x);

// 当前 <img> 节点：load / complete 的检查都要落在真正在渲染的那一层。
const mediaEl = ref(null);

let loadTimeoutTimer = null;
let fadeTimer = null;
let removeTimer = null;
// 时间线已经在走（load 已触发或 CSS 兜底已显示），后续 load / error 不再改档。
let timelineStarted = false;

function clearLoadTimeout() {
  if (loadTimeoutTimer) clearTimeout(loadTimeoutTimer);
  loadTimeoutTimer = null;
}

function clearTimers() {
  clearLoadTimeout();
  if (fadeTimer) clearTimeout(fadeTimer);
  if (removeTimer) clearTimeout(removeTimer);
  fadeTimer = null;
  removeTimer = null;
}

function remove() {
  visible.value = false;
  clearTimers();
  window.removeEventListener('pointerdown', skip, true);
  window.removeEventListener('keydown', skip, true);
}

/// 点击任意位置或按任意键：不等待当前阶段，直接淡出。
function skip() {
  if (!visible.value || leaving.value) return;
  leaving.value = true;
  skipping.value = true;
  clearTimers();
  removeTimer = setTimeout(remove, timing.skipFadeMs);
}

/// 素材真正可见的起点：load 事件，或挂载时已经 complete 的缓存图。
/// 淡出计时只从这里开始，挂载本身不计时。
function beginTimeline(layer) {
  if (!visible.value || leaving.value || timelineStarted) return;
  timelineStarted = true;
  clearLoadTimeout();
  const startedAt = performance.now();
  const deadline = startupSplashDeadline(layer, startedAt);
  fadeTimer = setTimeout(() => {
    if (!visible.value || leaving.value) return;
    leaving.value = true;
  }, deadline.fadeOutAt - startedAt);
  removeTimer = setTimeout(remove, deadline.removeAt - startedAt);
}

function onMediaLoad(layer) {
  if (!visible.value || leaving.value || timelineStarted) return;
  // 回退换层后旧 <img> 的 load 可能才到；只认当前层，避免静态计时提前开跑。
  if (layer !== activeLayer.value) return;
  beginTimeline(layer);
}

/// 图片已在缓存里时 load 可能在监听器挂上之前就完成了，挂载后补一次检查。
function startCompleteImage() {
  const image = mediaEl.value;
  if (!image?.complete || !image.naturalWidth) return false;
  onMediaLoad(activeLayer.value);
  return true;
}

function fallbackToPoster() {
  if (!visible.value || leaving.value || timelineStarted) return;
  if (activeLayer.value !== 'animated') return;
  clearLoadTimeout();
  activeLayer.value = 'poster';
  nextTick(() => {
    if (activeLayer.value !== 'poster' || leaving.value || timelineStarted) return;
    if (!startCompleteImage()) armMedia();
  });
}

function fallbackToCss() {
  if (!visible.value || leaving.value || timelineStarted) return;
  clearLoadTimeout();
  activeLayer.value = 'css';
  beginTimeline('css');
}

/// 动画 WebP 加载失败 → 海报；海报也失败 → 现有 CSS / SVG 兜底。
function onMediaError() {
  if (!visible.value || leaving.value || timelineStarted) return;
  const next = fallbackStartupSplashLayer(activeLayer.value);
  if (next === 'poster') fallbackToPoster();
  else if (next === 'css') fallbackToCss();
}

/// 给当前素材层挂加载等待：load 前不计时；1s 内没 load 就按层级回退。
function armMedia() {
  if (!visible.value || leaving.value || timelineStarted) return;
  if (activeLayer.value === 'css') {
    beginTimeline('css');
    return;
  }
  if (startCompleteImage()) return;
  clearLoadTimeout();
  loadTimeoutTimer = setTimeout(() => {
    loadTimeoutTimer = null;
    if (activeLayer.value === 'animated') {
      fallbackToPoster();
      return;
    }
    if (activeLayer.value === 'poster') fallbackToCss();
  }, timing.mediaLoadTimeoutMs);
}

onMounted(() => {
  if (!visible.value) return;
  window.addEventListener('pointerdown', skip, true);
  window.addEventListener('keydown', skip, true);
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
      'is-static': activeLayer !== 'animated',
    }"
    :data-layer="activeLayer"
    aria-hidden="true"
  >
    <div class="startup-splash__backdrop"></div>

    <!-- 正常动效优先播放当前主题的动画 WebP；减少动效或动画图加载失败时
         换成同主题的静态海报；两者都失败才落到下面的 CSS / SVG 兜底。 -->
    <img
      v-if="activeLayer === 'animated'"
      ref="mediaEl"
      class="startup-splash__media"
      :src="assets.animated"
      :srcset="animatedSrcset"
      alt=""
      draggable="false"
      @load="onMediaLoad('animated')"
      @error="onMediaError"
    />
    <img
      v-else-if="activeLayer === 'poster'"
      ref="mediaEl"
      class="startup-splash__media"
      :src="assets.poster"
      :srcset="posterSrcset"
      alt=""
      draggable="false"
      @load="onMediaLoad('poster')"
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
/* 驾驶舱启动序列：正常动效播放 M4 的亮 / 暗动画 WebP；这一层是 WebP 与
   poster 都不可用时的 CSS / SVG 兜底。黄铜只出现在指针与基准刻度，背景保持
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
