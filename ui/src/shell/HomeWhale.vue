<script setup>
// 面板背景的像素鲸鱼：随面板常驻（切换菜单不重挂），每个菜单页点空白都能重播。
// 所有样式在 theme.css（`.layout` / `.home-whale`）：这是壳级装饰层，不是页面组件样式。
import { onBeforeUnmount, onMounted, ref, watch } from 'vue';
import { attachHomeWhale, isBlankClick } from './homeWhale.js';
import { startupSplashState } from './startupSplash.js';

const ATLAS_URL = '/whale-breach.webp';

const canvas = ref(null);
let handle;
let stopWaitingSplash;

/**
 * 面板里点空白背景 → 重播一次；控件与「拖选文字结束」的点击不算。
 * @param {MouseEvent} event 主区域容器的点击事件（currentTarget 即背景容器）
 */
function playOnClick(event) {
  if (isBlankClick(event, event.currentTarget, window.getSelection())) handle?.play();
}

// 等首帧布局落定再播：mounted 里 canvas 尺寸可能还是 0。
function playFirst() {
  requestAnimationFrame(() => handle?.play());
}

onMounted(() => {
  handle = attachHomeWhale(canvas.value, ATLAS_URL);
  // 整个 webview 生命周期只自动播这一次；之后靠点空白重播。
  // 启动遮罩（fixed、z-index 5000）还盖着整窗时先别播：播了也看不见，
  // 等它淡出并从 DOM 移除后再开始。
  if (!startupSplashState.visible) {
    playFirst();
    return;
  }
  stopWaitingSplash = watch(
    () => startupSplashState.visible,
    (visible) => {
      if (visible) return;
      stopWaitingSplash?.();
      stopWaitingSplash = undefined;
      playFirst();
    },
  );
});

onBeforeUnmount(() => {
  stopWaitingSplash?.();
  handle?.dispose();
  handle = undefined;
});

defineExpose({ playOnClick });
</script>

<template>
  <canvas ref="canvas" class="home-whale" aria-hidden="true" />
</template>
