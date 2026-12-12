// 启动动画的边界判据：视频 ended 才移除遮罩、只播一次、reduced-motion 走静态
// 短版、跳过入口监听任意点击 / 按键。渲染外观要浏览器，这里钉住能静态验证的
// 行为契约。
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import {
  claimStartupSplash,
  fallbackStartupSplashLayer,
  initialStartupSplashLayer,
  releaseStartupSplash,
  startupSplashState,
  startupSplashDeadline,
  startupSplashTimeline,
  STARTUP_SPLASH_SLOGAN,
  STARTUP_SPLASH_STORAGE_KEY,
  STARTUP_SPLASH_TIMING,
} from '../src/shell/startupSplash.js';
import {
  startupSplashAssets,
  startupSplashSrcset,
  startupSplashVideoSource,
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

test('遮罩盖着时装饰层不首播，移除后放行', () => {
  releaseStartupSplash();
  const storage = fakeStorage();
  assert.equal(claimStartupSplash(storage), true);
  assert.equal(startupSplashState.visible, true, '遮罩还盖着整窗时鲸鱼首播等于白播');
  releaseStartupSplash();
  assert.equal(startupSplashState.visible, false, '遮罩从 DOM 移除后要放行');
  assert.equal(claimStartupSplash(storage), false);
  assert.equal(startupSplashState.visible, false, '本次会话不播遮罩，装饰层立即首播');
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

test('视频层不按固定时长收尾：ended 是唯一完成信号，另设兜底上限', () => {
  assert.ok(STARTUP_SPLASH_TIMING.videoSafetyMs >= 8000, 'ended 没来时不能 2s 就把遮罩收掉');
  assert.ok(STARTUP_SPLASH_TIMING.videoSafetyMs <= 20000, '兜底不能长到让用户以为卡死');
  assert.ok(
    STARTUP_SPLASH_TIMING.videoLoadTimeoutMs >= 1000 &&
      STARTUP_SPLASH_TIMING.videoLoadTimeoutMs <= 4000,
    '视频播放等待上限要覆盖冷启动解码，又不能把静态海报扣太久'
  );
  assert.match(component, /@ended="onVideoEnded"/);
  assert.match(component, /function onVideoEnded\(\)/);
  const ended = component.slice(component.indexOf('function onVideoEnded'), component.indexOf('/// 窗口被遮住时'));
  assert.match(ended, /fadeOut\(timing\.videoFadeMs\)/);
  assert.doesNotMatch(component, /animatedDurationMs|2178/, '不能回到按 WebP 固定时长猜测的实现');
});

test('静态 poster / CSS 800ms + 200ms 淡出，reduced-motion 直接走 poster', () => {
  const expected = { holdMs: 800, fadeMs: 200, removeMs: 1000, skipFadeMs: 200 };
  assert.deepEqual(startupSplashTimeline('poster'), expected);
  assert.deepEqual(startupSplashTimeline('css'), expected);
  assert.deepEqual(
    startupSplashDeadline('poster', null),
    { started: false, startedAt: null, fadeOutAt: null, removeAt: null }
  );
  const loaded = startupSplashDeadline('poster', 500);
  assert.equal(loaded.fadeOutAt, 1300);
  assert.equal(loaded.removeAt, 1500);
  assert.equal(initialStartupSplashLayer(true), 'poster', '减少动效不播视频');
});

test('素材层级：正常视频，失败逐级回退 poster → css', () => {
  assert.equal(initialStartupSplashLayer(false), 'video');
  assert.equal(initialStartupSplashLayer(true), 'poster');
  assert.equal(fallbackStartupSplashLayer('video'), 'poster');
  assert.equal(fallbackStartupSplashLayer('poster'), 'css');
  assert.equal(fallbackStartupSplashLayer('css'), 'css');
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

test('主题素材齐全：1x / 2x MP4 与 1x / 2x poster，画布尺寸正确', () => {
  assert.notEqual(STARTUP_SPLASH_ASSETS.light.video, STARTUP_SPLASH_ASSETS.light.poster);
  assert.notEqual(STARTUP_SPLASH_ASSETS.dark.video, STARTUP_SPLASH_ASSETS.dark.poster);
  for (const [theme, assets] of Object.entries(STARTUP_SPLASH_ASSETS)) {
    for (const [url, kind, minBytes] of [
      [assets.video, 'video', 50_000],
      [assets.video2x, 'video2x', 100_000],
    ]) {
      const path = fileURLToPath(url);
      assert.ok(existsSync(path), `${theme} 的 ${kind} 素材不存在：${path}`);
      const bytes = readFileSync(path);
      assert.ok(bytes.length >= minBytes, `${theme}/${kind} 太小，可能不是完整视频`);
      assert.equal(bytes.toString('ascii', 4, 8), 'ftyp', `${theme}/${kind} 不是 MP4`);
      assert.match(path, /\.mp4$/, `${theme}/${kind} 必须是 mp4`);
    }
    for (const [url, kind, width, height] of [
      [assets.poster, 'poster', 1600, 1000],
      [assets.poster2x, 'poster2x', 3200, 2000],
    ]) {
      const path = fileURLToPath(url);
      assert.ok(existsSync(path), `${theme} 的 ${kind} 素材不存在：${path}`);
      const bytes = readFileSync(path);
      assert.equal(bytes.toString('ascii', 0, 4), 'RIFF', `${theme}/${kind} 不是 RIFF`);
      assert.equal(bytes.toString('ascii', 8, 12), 'WEBP', `${theme}/${kind} 不是 WebP`);
      assert.deepEqual(webpCanvasSize(bytes), { width, height }, `${theme}/${kind} 画布尺寸必须是 ${width}×${height}`);
      assert.equal(bytes.indexOf(Buffer.from('ANMF')) === -1, true, `${theme}/${kind} 必须是单帧 poster`);
    }
  }
});

test('视频按 DPR 选 1x / 2x，poster 用 srcset，CSS 尺寸不变', () => {
  const { light } = STARTUP_SPLASH_ASSETS;
  assert.equal(startupSplashVideoSource(light, 1), light.video);
  assert.equal(startupSplashVideoSource(light, 1.5), light.video2x);
  assert.equal(startupSplashVideoSource(light, 2), light.video2x);
  assert.equal(
    startupSplashSrcset(light.poster, light.poster2x),
    `${light.poster} 1x, ${light.poster2x} 2x`
  );
  assert.match(component, /startupSplashVideoSource\(assets, window\.devicePixelRatio \|\| 1\)/);
  assert.match(component, /:src="videoSrc"/);
  assert.match(component, /:srcset="posterSrcset"/);
  assert.match(
    component,
    /\.startup-splash__media\s*\{[\s\S]*?width: 100%;[\s\S]*?height: 100%;/,
    '1x / 2x 只换资源，不允许改 CSS 尺寸'
  );
  assert.doesNotMatch(component, /width:\s*3200px|height:\s*2000px/, '不能把原生像素写进 CSS');
});

test('视频元素必须静音、内联、自动播放，并分别处理 playing / ended / error', () => {
  const video = component.slice(component.indexOf('<video'), component.indexOf('</video>'));
  assert.match(video, /v-if="activeLayer === 'video'"/);
  assert.match(video, /:poster="assets\.poster"/);
  assert.match(video, /\bmuted\b/);
  assert.match(video, /\bautoplay\b/);
  assert.match(video, /\bplaysinline\b/);
  assert.match(video, /@playing="onVideoPlaying"/);
  assert.match(video, /@ended="onVideoEnded"/);
  assert.match(video, /@error="onMediaError"/);
  assert.doesNotMatch(component, /assets\.animated|animatedSrcset/, '启动链路不再依赖 animated WebP');
});

test('窗口被遮住时等可见再 play，不把视频时钟放在后台跑', () => {
  assert.match(component, /function tryPlayVideo\(\)/);
  const play = component.slice(component.indexOf('function tryPlayVideo'), component.indexOf('function onVisibilityChange'));
  assert.match(play, /document\.visibilityState !== 'visible'/, '隐藏时只挂起，不 play');
  assert.match(play, /waitingForVisible = true/);
  assert.match(component, /document\.addEventListener\('visibilitychange', onVisibilityChange\)/);
  assert.match(component, /if \(waitingForVisible\) tryPlayVideo\(\)/);
  assert.match(component, /video\.play\(\)\.catch\(\(\) => fallbackToPoster\('video play rejected'\)\)/);
  assert.match(component, /timing\.videoLoadTimeoutMs/, 'playing 迟迟不来时回退 poster');
});

test('静态层也等首帧上屏：decode + 连续 rAF 帧，超时兜底', () => {
  assert.ok(
    STARTUP_SPLASH_TIMING.paintWaitTimeoutMs >= 3000 &&
      STARTUP_SPLASH_TIMING.paintWaitTimeoutMs <= 8000,
    '窗口一直不可见时必须有 3–8s 的安全超时，遮罩不能永远盖住'
  );
  assert.ok(
    STARTUP_SPLASH_TIMING.paintFrameGapMs >= 33 && STARTUP_SPLASH_TIMING.paintFrameGapMs <= 250,
    '相邻帧间隔阈值要能区分 60Hz / 30Hz 与窗口被遮挡后的秒级节流'
  );
  assert.match(component, /function scheduleTimeline\(layer\)/);
  assert.match(component, /image\.decode\(\)\.then\(markDecoded, markDecoded\)/);
  assert.match(component, /painted >= 3/);
  assert.match(component, /gap <= timing\.paintFrameGapMs/);
  assert.match(component, /document\.visibilityState === 'visible'/);
  assert.match(component, /paintWaitTimer = setTimeout\(start, timing\.paintWaitTimeoutMs\)/);
  const posterLoad = component.slice(component.indexOf('function onPosterLoad'), component.indexOf('function startCompleteImage'));
  assert.match(posterLoad, /clearLoadTimeout\(\)/);
  assert.match(posterLoad, /scheduleTimeline\(layer\)/);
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

test('只挂在主壳 App，且点击 / 任意键可跳过', () => {
  assert.equal(
    app.match(/<StartupSplash\s*\/>/g)?.length,
    1,
    '启动遮罩只能在 App.vue 挂载一次'
  );
  assert.match(component, /window\.addEventListener\('pointerdown', skip, true\)/);
  assert.match(component, /window\.addEventListener\('keydown', skip, true\)/);
  assert.match(component, /removeTimer = setTimeout\(remove, timing\.skipFadeMs\)/);
});

test('减少动效时不做位移动画，遮罩仍是纯 CSS / SVG', () => {
  assert.match(component, /@media \(prefers-reduced-motion: no-preference\)/);
  assert.doesNotMatch(
    component,
    /@media \(prefers-reduced-motion: no-preference\)[\s\S]*\.startup-splash__media/,
    '减少动效时不能给视频 / 图片加位移动画'
  );
  assert.match(component, /'is-static': activeLayer !== 'video'/);
});
