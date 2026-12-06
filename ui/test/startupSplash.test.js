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
  startupSplashTimeline,
  STARTUP_SPLASH_SLOGAN,
  STARTUP_SPLASH_STORAGE_KEY,
} from '../src/shell/startupSplash.js';
import {
  startupSplashAssets,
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

test('正常动效 2.2s 结束，reduced-motion 为 800ms 静态 + 200ms 淡出', () => {
  assert.deepEqual(startupSplashTimeline(false), {
    fadeOutAt: 1900,
    removeAt: 2200,
    skipFadeMs: 200,
  });
  assert.deepEqual(startupSplashTimeline(true), {
    fadeOutAt: 800,
    removeAt: 1000,
    skipFadeMs: 200,
  });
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

test('主题素材齐全：动画 WebP 多帧，poster 单帧', () => {
  assert.notEqual(STARTUP_SPLASH_ASSETS.light.animated, STARTUP_SPLASH_ASSETS.light.poster);
  assert.notEqual(STARTUP_SPLASH_ASSETS.dark.animated, STARTUP_SPLASH_ASSETS.dark.poster);
  for (const [theme, assets] of Object.entries(STARTUP_SPLASH_ASSETS)) {
    for (const [kind, url] of Object.entries(assets)) {
      const path = fileURLToPath(url);
      assert.ok(existsSync(path), `${theme} 的 ${kind} 素材不存在：${path}`);
      const bytes = readFileSync(path);
      assert.equal(bytes.toString('ascii', 0, 4), 'RIFF', `${theme}/${kind} 不是 RIFF`);
      assert.equal(bytes.toString('ascii', 8, 12), 'WEBP', `${theme}/${kind} 不是 WebP`);
    }
    const animated = readFileSync(fileURLToPath(assets.animated));
    const poster = readFileSync(fileURLToPath(assets.poster));
    assert.notEqual(
      animated.indexOf(Buffer.from('ANMF')),
      -1,
      `${theme} 动画 WebP 必须包含 ANMF 多帧块`
    );
    assert.equal(
      poster.indexOf(Buffer.from('ANMF')),
      -1,
      `${theme} poster 必须是单帧，不能误用动画文件`
    );
  }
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
