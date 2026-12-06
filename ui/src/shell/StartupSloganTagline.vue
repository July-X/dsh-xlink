<script setup>
// 概览页底部常驻 slogan：启动视频结束后从画面中心偏下飞入，落位后不再播。
//
// 只挂在概览页（App 按 activePanel 控制挂载）：切到其他页时整层隐藏，切回来
// 按模块状态直接静态显示。飞入的起点由 StartupSplash 触发，终点在这一层量
// 实际落位，两者都只经 startupSlogan.js 的模块单例通信。
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import {
  STARTUP_SLOGAN_PHASES,
  STARTUP_SLOGAN_TIMING,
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
let resizeObserver = null;
let disposed = false;
let animationStarted = false;

/// 终点在概览内容区底部中央：`.main-view` 的宽度不含侧栏，不能拿视口 50%。
/// fixed 让 tagline 不跟 main 滚动；侧栏收起 / 窗口缩放由 ResizeObserver 跟。
function updatePosition() {
  const el = host.value;
  if (!el) return;
  const view = document.querySelector('.main-view') || document.documentElement;
  const rect = view.getBoundingClientRect();
  el.style.setProperty('--tagline-center-x', `${rect.left + rect.width / 2}px`);
  positioned.value = true;
  if (!resizeObserver && typeof ResizeObserver !== 'undefined') {
    resizeObserver = new ResizeObserver(updatePosition);
    resizeObserver.observe(view);
  }
}

function clearFallback() {
  if (fallbackTimer) clearTimeout(fallbackTimer);
  fallbackTimer = null;
}

function finishFly() {
  if (!animationStarted) return;
  clearFallback();
  flying.value = false;
  landStartupSlogan();
}

/// 飞入起点按启动视频里 slogan 的实际位置换算：视频铺满整窗（cover），
/// 中心在画面 56.4% 高度、本身高约 7.4%。落位元素先按最终大小渲染，再
/// 反推它到起点的位移与缩放，动画只做 transform / opacity。
async function startFly() {
  if (animationStarted || disposed) return;
  await nextTick();
  const el = host.value;
  if (!el || disposed) return;
  updatePosition();

  const imageEl = image.value;
  if (imageEl && typeof imageEl.decode === 'function') {
    await imageEl.decode().catch(() => {});
  }
  if (disposed) return;
  updatePosition();

  const rect = el.getBoundingClientRect();
  const start = startupSloganStartBox(window.innerWidth, window.innerHeight);
  if (!rect.width || !rect.height || !Number.isFinite(start.height)) {
    // 目标量不到（布局未就绪）就给静态结果，不能把 slogan 丢掉。
    landStartupSlogan();
    return;
  }

  const centerX = rect.left + rect.width / 2;
  const centerY = rect.top + rect.height / 2;
  el.style.setProperty('--tagline-dx', `${start.x - centerX}px`);
  el.style.setProperty('--tagline-dy', `${start.y - centerY}px`);
  el.style.setProperty('--tagline-scale', String(Math.max(1, start.height / rect.height)));
  animationStarted = true;
  flying.value = true;
  // animationend 在窗口被遮挡 / reduce 下不一定来，超时直接落位。
  fallbackTimer = setTimeout(finishFly, STARTUP_SLOGAN_TIMING.flyMs + 400);
}

function onAnimationEnd(event) {
  if (event.animationName !== 'overview-tagline-fly') return;
  finishFly();
}

function startIfNeeded() {
  if (startupSloganState.phase !== STARTUP_SLOGAN_PHASES.flying) return;
  // 页面被刷新 / 切走再回来时飞入窗口已经过去，直接静态落位，不补播。
  if (Date.now() - startupSloganState.startedAt > STARTUP_SLOGAN_TIMING.flyMs + 800) {
    landStartupSlogan();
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

watch(visible, async (on) => {
  if (!on) return;
  await nextTick();
  updatePosition();
});

onMounted(() => {
  updatePosition();
  startIfNeeded();
  window.addEventListener('resize', updatePosition);
});

onBeforeUnmount(() => {
  disposed = true;
  clearFallback();
  window.removeEventListener('resize', updatePosition);
  if (resizeObserver) resizeObserver.disconnect();
  resizeObserver = null;
  // 飞入途中切走页面：落位标记已经写过，切回来直接静态显示。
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
/* 概览页底部中央：fixed 不跟 main 滚动；横向中心由 JS 量 `.main-view`
   写入（侧栏宽度不算进视口 50%）。pointer-events: none 保证不挡内容；
   首帧量到中心前不显示，避免从视口中线闪到内容区中线。 */
.overview-tagline {
  position: fixed;
  left: var(--tagline-center-x, 50vw);
  bottom: 30px;
  z-index: 3;
  display: block;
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
  height: 26px;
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
