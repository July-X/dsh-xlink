// 启动动画的边界判据：只播一次、2.2s 内结束、reduced-motion 走静态短版、
// 跳过入口监听任意点击 / 按键。渲染外观要浏览器，这里钉住能静态验证的行为契约。
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import {
  claimStartupSplash,
  fallbackStartupSplashLayer,
  initialStartupSplashLayer,
  startupSplashDeadline,
  startupSplashTimeline,
  STARTUP_SPLASH_SLOGAN,
  STARTUP_SPLASH_STORAGE_KEY,
  STARTUP_SPLASH_TIMING,
} from '../src/shell/startupSplash.js';
import {
  startupSplashAssets,
  startupSplashSrcset,
  STARTUP_SPLASH_ASSETS,
} from '../src/shell/startupSplashAssets.js';

const component = readFileSync(new URL('../src/shell/StartupSplash.vue', import.meta.url), 'utf8');
const app = readFileSync(new URL('../src/App.vue', import.meta.url), 'utf8');

function fakeStorage() {
  const values = new Map();
  return {
    getItem: (key) => (values.has(key) ? values.get(key) : null),
    setItem: (key, value) => values.set(key, String(value)),
  };
}

test('每次页面会话只领取一次播放权', () => {
  const storage = fakeStorage();
  assert.equal(claimStartupSplash(storage), true, '首次启动应该播放');
  assert.equal(storage.getItem(STARTUP_SPLASH_STORAGE_KEY), '1', '领取后要落下会话标记');
  assert.equal(claimStartupSplash(storage), false, '同一会话的第二次挂载 / 整页刷新不再播放');
});

test('存储不可用时不阻断启动，也不重复播放', () => {
  assert.equal(claimStartupSplash(undefined), true, '拿不到 storage 时本次仍应播放');
  const throwing = {
    getItem() {
      throw new Error('SecurityError');
    },
    setItem() {
      throw new Error('SecurityError');
    },
  };
  assert.equal(claimStartupSplash(throwing), true, '存储读写抛错不能把启动流程带崩');
});

test('动画从 load 起算：至少等满 2178ms + 100–200ms 缓冲才淡出', () => {
  assert.equal(STARTUP_SPLASH_TIMING.animatedDurationMs, 2178);
  const timeline = startupSplashTimeline('animated');
  assert.ok(timeline.holdMs >= 2178 + 100, '动画播完前不能开始淡出');
  assert.ok(timeline.holdMs <= 2178 + 200, '缓冲不能拖过用户可接受的范围');
  assert.equal(timeline.removeMs, timeline.holdMs + timeline.fadeMs);
  assert.equal(timeline.skipFadeMs, 200);
});

test('load 前没有截止时间，load 后才开始倒计时', () => {
  assert.deepEqual(startupSplashDeadline('animated', null), {
    started: false,
    startedAt: null,
    fadeOutAt: null,
    removeAt: null,
  });
  const timeline = startupSplashTimeline('animated');
  const loaded = startupSplashDeadline('animated', 1000);
  assert.equal(loaded.started, true);
  assert.equal(loaded.startedAt, 1000);
  assert.equal(loaded.fadeOutAt, 1000 + timeline.holdMs);
  assert.equal(loaded.removeAt, 1000 + timeline.removeMs);
});

test('慢加载整体后移，不会被挂载时刻提前移除', () => {
  const normal = startupSplashDeadline('animated', 0);
  const delayed = startupSplashDeadline('animated', 800);
  assert.equal(delayed.fadeOutAt - normal.fadeOutAt, 800);
  assert.equal(delayed.removeAt - normal.removeAt, 800);
  assert.ok(delayed.removeAt >= 800 + 2178, '800ms 才 load 的动画仍要完整播完');
});

test('poster / CSS 静态层 800ms + 200ms 淡出，reduced-motion 直接走 poster', () => {
  const expected = { holdMs: 800, fadeMs: 200, removeMs: 1000, skipFadeMs: 200 };
  assert.deepEqual(startupSplashTimeline('poster'), expected);
  assert.deepEqual(startupSplashTimeline('css'), expected);
  const reduced = startupSplashDeadline('poster', 500);
  assert.equal(reduced.fadeOutAt, 1300);
  assert.equal(reduced.removeAt, 1500);
  assert.equal(initialStartupSplashLayer(true), 'poster', '减少动效不播动画 WebP');
});

test('slogan 固定为两行英文原文', () => {
  assert.deepEqual(STARTUP_SPLASH_SLOGAN, [
    'The cockpit for your',
    'local agent workbench.',
  ]);
  assert.match(
    component,
    /v-for="line in STARTUP_SPLASH_SLOGAN"/,
    '组件必须逐行渲染 slogan 常量，不能写成一句或另抄一份文案'
  );
});

test('v3 手写体视觉：字标 / slogan 读 --font-hand，状态只留琥珀点', () => {
  assert.match(component, /--font-hand/, '字标与 slogan 的 CSS 兜底也要用手写体');
  assert.match(component, /startup-splash__status-dot/);
  assert.doesNotMatch(component, /SYSTEMS READY/, 'v3 已去掉状态字，只保留琥珀状态点');
});

function webpCanvasSize(bytes) {
  const chunk = bytes.toString('ascii', 12, 16);
  if (chunk === 'VP8X') {
    return {
      width: bytes.readUIntLE(24, 3) + 1,
      height: bytes.readUIntLE(27, 3) + 1,
    };
  }
  if (chunk === 'VP8 ') {
    assert.equal(bytes.toString('hex', 23, 26), '9d012a', 'VP8 关键帧起始码缺失');
    return {
      width: bytes.readUInt16LE(26) & 0x3fff,
      height: bytes.readUInt16LE(28) & 0x3fff,
    };
  }
  throw new Error(`不支持的 WebP chunk: ${chunk}`);
}

test('主题素材齐全：1x / 2x 动画多帧、poster 单帧，画布尺寸正确', () => {
  assert.notEqual(STARTUP_SPLASH_ASSETS.light.animated, STARTUP_SPLASH_ASSETS.light.poster);
  assert.notEqual(STARTUP_SPLASH_ASSETS.dark.animated, STARTUP_SPLASH_ASSETS.dark.poster);
  for (const [theme, assets] of Object.entries(STARTUP_SPLASH_ASSETS)) {
    const expected = [
      [assets.animated, 'animated', 1600, 1000, true],
      [assets.animated2x, 'animated2x', 3200, 2000, true],
      [assets.poster, 'poster', 1600, 1000, false],
      [assets.poster2x, 'poster2x', 3200, 2000, false],
    ];
    for (const [url, kind, width, height, animated] of expected) {
      const path = fileURLToPath(url);
      assert.ok(existsSync(path), `${theme} 的 ${kind} 素材不存在：${path}`);
      const bytes = readFileSync(path);
      assert.equal(bytes.toString('ascii', 0, 4), 'RIFF', `${theme}/${kind} 不是 RIFF`);
      assert.equal(bytes.toString('ascii', 8, 12), 'WEBP', `${theme}/${kind} 不是 WebP`);
      assert.deepEqual(
        webpCanvasSize(bytes),
        { width, height },
        `${theme}/${kind} 画布尺寸必须是 ${width}×${height}`
      );
      assert.equal(
        bytes.indexOf(Buffer.from('ANMF')) !== -1,
        animated,
        animated ? `${theme}/${kind} 必须包含 ANMF 多帧块` : `${theme}/${kind} 必须是单帧`
      );
    }
  }
});

test('DPR >= 1.5 用 2x：srcset 同时给出 1x / 2x，CSS 尺寸不变', () => {
  assert.equal(
    startupSplashSrcset('startup-light.webp', 'startup-light@2x.webp'),
    'startup-light.webp 1x, startup-light@2x.webp 2x'
  );
  assert.match(component, /:srcset="animatedSrcset"/);
  assert.match(component, /:srcset="posterSrcset"/);
  assert.match(
    component,
    /startupSplashSrcset\(assets\.animated, assets\.animated2x\)/,
    '动画层必须把 1x 与 2x 一起交给浏览器按 DPR 选择'
  );
  assert.match(
    component,
    /startupSplashSrcset\(assets\.poster, assets\.poster2x\)/,
    'poster 回退也要有 2x 源'
  );
  assert.match(
    component,
    /\.startup-splash__media\s*\{[\s\S]*?width: 100%;[\s\S]*?height: 100%;/,
    '2x 只换资源，不允许改 CSS 尺寸'
  );
  assert.doesNotMatch(component, /width:\s*3200px|height:\s*2000px/, '不能把原生像素写进 CSS');
});

test('按解析后的主题选亮 / 暗素材，未知值回退浅色', () => {
  assert.equal(startupSplashAssets('dark'), STARTUP_SPLASH_ASSETS.dark);
  assert.equal(startupSplashAssets('light'), STARTUP_SPLASH_ASSETS.light);
  assert.equal(startupSplashAssets(undefined), STARTUP_SPLASH_ASSETS.light);
  assert.match(
    component,
    /import \{ resolvedTheme \} from '\.\/theme\.js'/,
    '必须复用现有 resolvedTheme，而不是另造主题判定'
  );
  assert.match(component, /const splashTheme = resolvedTheme\.value/);
  assert.match(component, /startupSplashAssets\(splashTheme\)/);
});

test('正常播动画、减少动效或失败时逐级回退 poster / CSS', () => {
  assert.equal(initialStartupSplashLayer(false), 'animated');
  assert.equal(initialStartupSplashLayer(true), 'poster', '减少动效不播动画 WebP');
  assert.equal(fallbackStartupSplashLayer('animated'), 'poster');
  assert.equal(fallbackStartupSplashLayer('poster'), 'css');
  assert.equal(fallbackStartupSplashLayer('css'), 'css');

  assert.match(component, /v-if="activeLayer === 'animated'"/);
  assert.match(component, /v-else-if="activeLayer === 'poster'"/);
  assert.match(component, /@error="onMediaError"/, '两层图片失败都要有回退入口');
  assert.match(component, /:data-layer="activeLayer"/, '保留可观测的当前素材层');
});

test('动画计时只从 img load / complete 开始，挂载时只挂加载等待', () => {
  assert.match(component, /@load="onMediaLoad\('animated'\)"/, '动画层 load 要带上自己的层级');
  assert.match(component, /@load="onMediaLoad\('poster'\)"/, 'poster 层 load 要带上自己的层级');
  assert.match(component, /!image\?\.complete \|\| !image\.naturalWidth/, '缓存命中要补一次 complete 检查');
  assert.match(component, /layer !== activeLayer\.value/, '回退换层后旧图的 load 不能启动新层计时');
  assert.match(
    component,
    /function beginTimeline\(layer\)[\s\S]*?const startedAt = performance\.now\(\)[\s\S]*?startupSplashDeadline\(layer, startedAt\)/,
    'load 时刻要作为 startedAt 传给截止时间计算'
  );
  assert.match(
    component,
    /onMounted\(\(\) => \{[\s\S]*?armMedia\(\)/,
    '挂载时只 arm 加载等待，不能直接启动淡出计时'
  );
  assert.doesNotMatch(
    component,
    /onMounted\(\(\) => \{[\s\S]*?beginTimeline/,
    'onMounted 里直接 beginTimeline 会退回「从挂载开始计时」的旧 bug'
  );
});

test('1s 内不 load 回退 poster，poster 再失败回退 CSS', () => {
  assert.match(component, /timing\.mediaLoadTimeoutMs/);
  assert.match(
    component,
    /function fallbackToPoster\(\)[\s\S]*?activeLayer\.value = 'poster'[\s\S]*?armMedia\(\)/,
    '动画超时要换成同主题 poster 并等待 poster 的 load'
  );
  assert.match(
    component,
    /function fallbackToCss\(\)[\s\S]*?activeLayer\.value = 'css'[\s\S]*?beginTimeline\('css'\)/,
    'poster 失败后 CSS 兜底要按静态时长启动'
  );
  assert.match(
    component,
    /function onMediaError\(\)[\s\S]*?fallbackToPoster\(\)[\s\S]*?fallbackToCss\(\)/,
    'error 事件也要走同一套逐级回退'
  );
});

test('只挂在主壳 App，且点击 / 任意键可跳过', () => {
  assert.equal(
    app.match(/<StartupSplash\s*\/>/g)?.length,
    1,
    '启动遮罩只能在 App.vue 挂载一次'
  );
  assert.match(component, /addEventListener\('pointerdown',\s*skip,\s*true\)/);
  assert.match(component, /addEventListener\('keydown',\s*skip,\s*true\)/);
  assert.match(component, /removeEventListener\('pointerdown',\s*skip,\s*true\)/);
  assert.match(component, /removeEventListener\('keydown',\s*skip,\s*true\)/);
  assert.match(component, /setTimeout\(remove,\s*timing\.skipFadeMs\)/, '跳过要立即走同一套淡出移除');
});

test('减少动效时不做位移动画，遮罩仍是纯 CSS / SVG', () => {
  assert.match(
    component,
    /matchMedia\?\.\('\(prefers-reduced-motion: reduce\)'\)/,
    '要在挂载前读取 reduced-motion，决定 800ms / 1s 的时间线'
  );
  assert.match(component, /@media \(prefers-reduced-motion: no-preference\)/, '动画只在允许动效时声明');
  assert.doesNotMatch(component, /<(audio|video)\b/, '不加音效 / 视频');
  assert.doesNotMatch(component, /backdrop-filter|filter:\s*blur/i, '不做发光或背景模糊');
});
