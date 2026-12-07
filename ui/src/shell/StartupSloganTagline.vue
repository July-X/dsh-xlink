<script setup>
// 所有功能页底部常驻 slogan：启动视频结束后从画面中心偏下飞入，落位后不再播。
//
// 挂在 App 的 `.main-view` 里、动态面板之外：切页只换面板组件，这一层不重挂，
// 因此不会重复飞入、不会闪烁。绝对定位相对 `.main-view`，不跟 `main` 滚动；
// 横向由 CSS 的 50% 居中，不依赖侧栏宽度。
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import {
  STARTUP_SLOGAN_PHASES,
  STARTUP_SLOGAN_TIMING,
  isStartupSloganFlyEnd,
  landStartupSlogan,
  startupSloganStartBox,
  startupSloganState,
} from './startupSlogan.js';
import { startupSloganAsset } from './startupSplashAssets.js';
import { resolvedTheme } from './theme.js';

const host = ref(null);
const image = ref(null);
const flying = ref(false);
const positioned = ref(false);

const visible = computed(() => startupSloganState.phase !== STARTUP_SLOGAN_PHASES.idle);
const sloganSrc = computed(() => startupSloganAsset(resolvedTheme.value));

let fallbackTimer = null;
let disposed = false;
let animationStarted = false;

function clearFallback() {
  if (fallbackTimer) clearTimeout(fallbackTimer);
  fallbackTimer = null;
}

/// 静态落位：reduced-motion、跳过、页面刷新或量不到终点时都停在这里。
function settle() {
  positioned.value = true;
  flying.value = false;
  landStartupSlogan();
}

function finishFly() {
  clearFallback();
  settle();
}

/// 飞入起点按启动视频里 slogan 的实际位置换算：视频铺满整窗（cover），
/// 中心在画面 56.4% 高度、本身高约 7.4%。落位元素先按最终大小渲染，再
/// 反推它到起点的位移与缩放，动画只做 transform / opacity。
async function startFly() {
  if (animationStarted || disposed) return;
  await nextTick();
  const el = host.value;
  if (!el || disposed) return;

  const imageEl = image.value;
  if (imageEl && typeof imageEl.decode === 'function') {
    await imageEl.decode().catch(() => {});
  }
  // 图片解码期间状态可能已经落位（例如页面被刷新 / 外部强制落位），不能补播。
  if (disposed) return;
  if (startupSloganState.phase !== STARTUP_SLOGAN_PHASES.flying) {
    settle();
    return;
  }

  const rect = el.getBoundingClientRect();
  const start = startupSloganStartBox(window.innerWidth, window.innerHeight);
  if (!rect.width || !rect.height || !Number.isFinite(start.height)) {
    // 目标量不到（布局未就绪）就给静态结果，不能把 slogan 丢掉。
    settle();
    return;
  }

  const centerX = rect.left + rect.width / 2;
  const centerY = rect.top + rect.height / 2;
  const heightScale = Math.max(1, start.height / rect.height);
  // 宽窗口按高度匹配启动画面的字号；窄窗口再按可用宽度收住，避免起点横向出界。
  const widthScale = Math.max(1, (window.innerWidth - 32) / rect.width);
  el.style.setProperty('--tagline-dx', `${start.x - centerX}px`);
  el.style.setProperty('--tagline-dy', `${start.y - centerY}px`);
  el.style.setProperty('--tagline-scale', String(Math.min(heightScale, widthScale)));
  animationStarted = true;
  positioned.value = true;
  flying.value = true;
  // animationend 在窗口被遮挡 / reduce 下不一定来，超时直接落位。
  fallbackTimer = setTimeout(finishFly, STARTUP_SLOGAN_TIMING.flyMs + 400);
}

function onAnimationEnd(event) {
  if (!isStartupSloganFlyEnd(event.animationName)) return;
  finishFly();
}

function startIfNeeded() {
  if (startupSloganState.phase !== STARTUP_SLOGAN_PHASES.flying) return;
  // 页面被刷新时飞入窗口已经过去，直接静态落位，不补播。
  if (Date.now() - startupSloganState.startedAt > STARTUP_SLOGAN_TIMING.flyMs + 800) {
    settle();
    return;
  }
  startFly();
}

watch(
  () => startupSloganState.phase,
  (phase) => {
    if (phase === STARTUP_SLOGAN_PHASES.flying) startIfNeeded();
    else if (phase === STARTUP_SLOGAN_PHASES.landed) finishFly();
  }
);

onMounted(() => {
  if (startupSloganState.phase === STARTUP_SLOGAN_PHASES.landed) positioned.value = true;
  startIfNeeded();
});

onBeforeUnmount(() => {
  disposed = true;
  clearFallback();
  // 飞入途中整页卸载：落位标记已经写过，下次挂载直接静态显示。
  landStartupSlogan();
});
</script>

<template>
  <div
    v-if="visible"
    ref="host"
    class="overview-tagline"
    :class="{ 'is-flying': flying, 'is-positioned': positioned }"
    :style="{
      '--tagline-fly-ms': STARTUP_SLOGAN_TIMING.flyMs + 'ms',
      '--tagline-opacity': STARTUP_SLOGAN_TIMING.opacity,
    }"
    aria-hidden="true"
    @animationend="onAnimationEnd"
  >
    <img
      ref="image"
      class="overview-tagline__image"
      :src="sloganSrc"
      alt=""
      draggable="false"
    />
  </div>
</template>

<style scoped>
/* 所有功能页底部中央：绝对定位在 `.main-view` 内，不跟 `main` 滚动；横向居中
   由 CSS 完成，不依赖侧栏宽度。bottom 留出窗口下缘，panel 的底部内边距保证
   内容滚到底也不会被压住；首帧量到落位前不显示，避免先闪在目标位置。 */
.overview-tagline {
  position: absolute;
  left: 50%;
  bottom: var(--startup-tagline-inset);
  z-index: 3;
  display: block;
  max-width: 60vw;
  pointer-events: none;
  opacity: var(--tagline-opacity, 0.75);
  transform: translateX(-50%);
  transform-origin: 50% 50%;
  will-change: transform, opacity;
}

.overview-tagline:not(.is-positioned) {
  visibility: hidden;
}

.overview-tagline__image {
  display: block;
  width: auto;
  height: var(--startup-tagline-height);
  max-width: 60vw;
  user-select: none;
  -webkit-user-drag: none;
}

.overview-tagline.is-flying {
  animation: overview-tagline-fly var(--tagline-fly-ms, 600ms) cubic-bezier(0.16, 1, 0.3, 1) both;
}

/* 终态就是底部的静态落位；起点由 JS 写入的位移与缩放决定。 */
@keyframes overview-tagline-fly {
  from {
    opacity: 0;
    transform: translate(
        calc(-50% + var(--tagline-dx, 0px)),
        var(--tagline-dy, 0px)
      )
      scale(var(--tagline-scale, 1));
  }

  to {
    opacity: var(--tagline-opacity, 0.75);
    transform: translate(-50%, 0) scale(1);
  }
}

/* 系统要求减少动效时不做飞入；JS 侧通常已直接走静态，这里再兜一层。 */
@media (prefers-reduced-motion: reduce) {
  .overview-tagline.is-flying {
    animation: none;
  }
}
</style>
