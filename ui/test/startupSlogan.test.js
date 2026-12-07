// 启动 slogan 的落位契约：视频延长到可读时长、透明资产、飞入只发生一次、
// 概览页底部常驻且 reduced-motion / 跳过不做位移动画。渲染外观要浏览器，
// 这里钉住能静态验证的几何、状态机与接线。
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import {
  beginStartupSlogan,
  isStartupSloganFlyEnd,
  landStartupSlogan,
  markStartupSloganSeen,
  startupSloganSeen,
  startupSloganStartBox,
  startupSloganState,
  STARTUP_SLOGAN_START_GEOMETRY,
  STARTUP_SLOGAN_STORAGE_KEY,
  STARTUP_SLOGAN_TIMING,
} from '../src/shell/startupSlogan.js';
import {
  startupSloganAsset,
  STARTUP_SLOGAN_ASSETS,
  STARTUP_SPLASH_ASSETS,
} from '../src/shell/startupSplashAssets.js';

const splash = readFileSync(new URL('../src/shell/StartupSplash.vue', import.meta.url), 'utf8');
const tagline = readFileSync(new URL('../src/shell/StartupSloganTagline.vue', import.meta.url), 'utf8');
const app = readFileSync(new URL('../src/App.vue', import.meta.url), 'utf8');
const theme = readFileSync(new URL('../src/theme.css', import.meta.url), 'utf8');

function fakeStorage() {
  const values = new Map();
  return {
    getItem: (key) => (values.has(key) ? values.get(key) : null),
    setItem: (key, value) => values.set(key, String(value)),
  };
}

/// MP4 的 mvhd 时长：version 0 的 timescale / duration 都在固定偏移上。
function mp4DurationSeconds(path) {
  const bytes = readFileSync(path);
  const index = bytes.indexOf(Buffer.from('mvhd'));
  assert.ok(index > 0, `${path} 缺少 mvhd`);
  assert.equal(bytes[index + 4], 0, `${path} 的 mvhd 版本不是 0`);
  return bytes.readUInt32BE(index + 20) / bytes.readUInt32BE(index + 16);
}

/// VP8L 头：签名 0x2f 后是宽度 / 高度 / alpha 标志 / 版本，按小端打包。
function vp8lInfo(bytes) {
  assert.equal(bytes.toString('ascii', 12, 16), 'VP8L', '透明 slogan 应是 VP8L 无损 WebP');
  const bits = bytes.readUInt32LE(21);
  return {
    width: (bits & 0x3fff) + 1,
    height: ((bits >>> 14) & 0x3fff) + 1,
    alpha: ((bits >>> 28) & 0x1) === 1,
  };
}

test('1x / 2x 视频放慢到 3.5s，仍无音轨且 ended 是唯一完成信号', () => {
  for (const theme of ['light', 'dark']) {
    for (const key of ['video', 'video2x']) {
      const path = fileURLToPath(STARTUP_SPLASH_ASSETS[theme][key]);
      const duration = mp4DurationSeconds(path);
      assert.ok(
        duration >= 3.3 && duration <= 3.6,
        `${theme}/${key} 时长 ${duration}s 不在 3.3–3.6s，slogan 停留不够可读`
      );
      assert.equal(
        readFileSync(path).indexOf(Buffer.from('soun')),
        -1,
        `${theme}/${key} 不应再带音轨`
      );
    }
  }
  assert.match(splash, /@ended="onVideoEnded"/);
  const ended = splash.slice(splash.indexOf('function onVideoEnded'), splash.indexOf('/// 窗口被遮住时'));
  assert.match(ended, /fadeOut\(timing\.videoFadeMs\)/);
});

test('单行透明 slogan 资产：亮 / 暗各一份 2x 无损 WebP，带 alpha', () => {
  assert.notEqual(STARTUP_SLOGAN_ASSETS.light, STARTUP_SLOGAN_ASSETS.dark);
  const sizes = [];
  for (const [theme, url] of Object.entries(STARTUP_SLOGAN_ASSETS)) {
    const path = fileURLToPath(url);
    assert.ok(existsSync(path), `${theme} 的单行 slogan 资产不存在：${path}`);
    assert.match(path, /slogan-line-(light|dark)\.webp$/, `${theme} 必须使用单行资产`);
    const info = vp8lInfo(readFileSync(path));
    assert.equal(info.alpha, true, `${theme} 的 slogan 必须带透明通道`);
    // CSS 显示 16px 高，资产按 2x 输出约 32px；高度一致时宽度应远大于高度。
    assert.ok(
      info.height >= 28 && info.height <= 36,
      `${theme} 的 slogan 应按 2x 输出（约 32px 高），实际 ${info.height}px`
    );
    assert.ok(info.width > 400, `${theme} 的单行 slogan 宽度异常：${info.width}px`);
    assert.ok(info.width / info.height > 12, `${theme} 的 slogan 不是单行排版`);
    sizes.push(info);
  }
  assert.deepEqual(sizes[0], sizes[1], '亮 / 暗两份必须同尺寸，换主题不能跳版');
  assert.equal(startupSloganAsset('dark'), STARTUP_SLOGAN_ASSETS.dark);
  assert.equal(startupSloganAsset('light'), STARTUP_SLOGAN_ASSETS.light);
  assert.equal(startupSloganAsset(undefined), STARTUP_SLOGAN_ASSETS.light, '未知主题回退浅色');
});

test('飞入起点按启动视频的 cover 画面换算：中心偏下、约 7.4% 高', () => {
  assert.equal(STARTUP_SLOGAN_START_GEOMETRY.videoAspect, 1.6);
  const wide = startupSloganStartBox(1366, 768);
  assert.equal(wide.x, 683);
  assert.ok(Math.abs(wide.y - 438.64) < 1, '1366×768 下 slogan 中心应在 57% 高度附近');
  assert.ok(Math.abs(wide.height - 63.18) < 1, '起点高度要跟视频里的 slogan 一致');

  const tall = startupSloganStartBox(800, 900);
  assert.equal(tall.x, 400);
  assert.ok(Math.abs(tall.y - 507.6) < 1, '窄高窗口按高度铺满，中心仍在画面 56.4%');
  assert.ok(Math.abs(tall.height - 66.6) < 1);
});

test('slogan 每次 App 启动只落位一次：先写标记，再进入 flying / landed', () => {
  const storage = fakeStorage();
  assert.equal(startupSloganSeen(storage), false);
  assert.equal(beginStartupSlogan('fly', storage), 'flying');
  assert.equal(storage.getItem(STARTUP_SLOGAN_STORAGE_KEY), '1', '飞入一开始就要落标记');
  assert.equal(startupSloganSeen(storage), true);
  assert.equal(beginStartupSlogan('static', storage), 'flying', '已开始飞入就不能被二次调用改成静态');
  landStartupSlogan();
  assert.equal(startupSloganState.phase, 'landed');
  assert.equal(beginStartupSlogan('fly', storage), 'landed', '落位后不再飞');
  markStartupSloganSeen(null);
});

test('所有功能页底部常驻：16px 高、0.75 透明、不拦截点击，切页不重挂', () => {
  assert.equal(STARTUP_SLOGAN_TIMING.flyMs, 600);
  assert.equal(STARTUP_SLOGAN_TIMING.opacity, 0.75);
  assert.match(tagline, /height: var\(--startup-tagline-height\)/);
  assert.match(tagline, /pointer-events: none/);
  assert.match(tagline, /--tagline-opacity/);
  assert.match(tagline, /position: absolute/);
  assert.doesNotMatch(tagline, /position: fixed/, 'tagline 要在 .main-view 内固定，不跟 main 滚动');
  assert.match(tagline, /@keyframes overview-tagline-fly/);
  assert.match(tagline, /@media \(prefers-reduced-motion: reduce\)/);
  assert.match(tagline, /@animationend="onAnimationEnd"/);
  assert.equal(
    isStartupSloganFlyEnd('overview-tagline-fly-8581f830'),
    true,
    'Vue scoped CSS 会给关键帧名加哈希后缀，落位必须按前缀认'
  );
  assert.equal(isStartupSloganFlyEnd('splash-line-2d0d79e7'), false);
  assert.match(
    tagline,
    /isStartupSloganFlyEnd\(event\.animationName\)/,
    'animationend 判据必须走同一函数，别回到裸名比较'
  );
  assert.match(tagline, /setTimeout\(finishFly, STARTUP_SLOGAN_TIMING\.flyMs \+ 400\)/);

  // 全局挂载：只有一处，且在动态面板之外（</main> 之后）；带页面条件就会在切页时重挂。
  assert.equal(app.match(/<StartupSloganTagline\b/g)?.length, 1, 'tagline 只能在 App 挂载一次');
  assert.match(app, /<StartupSloganTagline \/>/);
  assert.doesNotMatch(app, /<StartupSloganTagline v-if=/, '切页只换面板，tagline 不能跟着重挂');
  const mountAt = app.indexOf('<StartupSloganTagline />');
  assert.ok(mountAt > app.indexOf('</main>'), 'tagline 必须挂在滚动容器 main 之外');
  assert.ok(mountAt < app.indexOf('<HomeWhale'), 'tagline 必须留在 .main-view 内，才能贴着内容区底部');

  // 底部尺寸只有一份：组件按 .main-view 的变量落位，页面内容按同一组尺寸留白。
  assert.match(theme, /--startup-tagline-height: 16px/);
  assert.match(theme, /--startup-tagline-inset: 10px/);
  assert.match(theme, /\.main-view \.panel \{[^}]*padding-bottom: 16px/s);
  assert.match(tagline, /max-width: 60vw/, '单行 slogan 最宽不超过内容区的 60%');
});

test('遮罩开始淡出时放行 slogan；跳过与静态层直接落位，不做飞入', () => {
  const skip = splash.slice(splash.indexOf('function skip()'), splash.indexOf('/// 视频播完后淡出'));
  assert.match(skip, /beginStartupSlogan\('static', storage\)/);
  const fade = splash.slice(splash.indexOf('function fadeOut'), splash.indexOf('function onVideoPlaying'));
  assert.match(fade, /beginStartupSlogan\(reducedMotion\.value \? 'static' : 'fly', storage\)/);
  const timeline = splash.slice(splash.indexOf('function beginTimeline'), splash.indexOf('function onPosterLoad'));
  assert.match(timeline, /beginStartupSlogan\('static', storage\)/);
  const setup = splash.slice(0, splash.indexOf('const assets ='));
  assert.match(setup, /if \(!visible\.value\) beginStartupSlogan\('static', storage\)/);
});
