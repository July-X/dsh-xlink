// 启动画面的两套主题素材，来自 minimax-m4 车道 4710c9ad 的「驾驶舱」交付。
//
// 动画用 H.264 MP4 而不用 animated WebP：WKWebView 会把 animated WebP 的
// 播放起点拖到窗口真正可见之后，而 `<video>` 的 `ended` 事件只会在完整播完
// 后触发，遮罩可以据此移除，不再靠「load 后固定 2178ms」猜。旧的 animated
// WebP 已删除，启动链路只保留 MP4 与单帧 poster。
//
// 用 `new URL(..., import.meta.url)` 而不是 public + BASE_URL：素材会进入 Vite
// 构建、拿到内容哈希，并被改写成相对路径。壳用 `tauri://` 自定义协议加载
// 产物，相对路径不会把 `/assets/...` 拼到协议根上。
// 模块本身不 import 二进制，Node 单测可以直接读导出的 URL 校验文件。

const lightVideo = new URL('../assets/startup/startup-light-1x.mp4', import.meta.url).href;
const darkVideo = new URL('../assets/startup/startup-dark-1x.mp4', import.meta.url).href;
const lightVideo2x = new URL('../assets/startup/startup-light-2x.mp4', import.meta.url).href;
const darkVideo2x = new URL('../assets/startup/startup-dark-2x.mp4', import.meta.url).href;

const lightPoster = new URL('../assets/startup/startup-light-poster.webp', import.meta.url).href;
const darkPoster = new URL('../assets/startup/startup-dark-poster.webp', import.meta.url).href;
const lightPoster2x = new URL('../assets/startup/startup-light-poster@2x.webp', import.meta.url).href;
const darkPoster2x = new URL('../assets/startup/startup-dark-poster@2x.webp', import.meta.url).href;

const lightSlogan = new URL('../assets/startup/slogan-line-light.webp', import.meta.url).href;
const darkSlogan = new URL('../assets/startup/slogan-line-dark.webp', import.meta.url).href;

export const STARTUP_SPLASH_ASSETS = Object.freeze({
  light: Object.freeze({
    video: lightVideo,
    video2x: lightVideo2x,
    poster: lightPoster,
    poster2x: lightPoster2x,
  }),
  dark: Object.freeze({
    video: darkVideo,
    video2x: darkVideo2x,
    poster: darkPoster,
    poster2x: darkPoster2x,
  }),
});

// 所有功能页底部常驻的单行 slogan：从 2x poster 的两行裁切、按基线拼成一行，
// 抠掉纸色 / 夜色底，只保留文字。沿用启动画面的手写体与颜色，2x 输出。
export const STARTUP_SLOGAN_ASSETS = Object.freeze({
  light: lightSlogan,
  dark: darkSlogan,
});

/**
 * 1x / 2x 的 poster srcset。x 描述符按设备像素比选择：DPR 1 取 1x，高 DPR
 * （1.5 / 2）取 2x；CSS 尺寸仍由 `.startup-splash__media` 决定。
 * @param {string} oneX
 * @param {string} twoX
 */
export function startupSplashSrcset(oneX, twoX) {
  return `${oneX} 1x, ${twoX} 2x`;
}

/**
 * `<video>` 不支持 srcset，按 DPR 直接选 1x / 2x 文件；高 DPR 用 3200×2000
 * 的原生像素，普通 DPR 用 1600×1000，避免把 2x 文件塞给低 DPR 屏。
 * @param {{ video: string, video2x: string }} assets
 * @param {number} dpr
 */
export function startupSplashVideoSource(assets, dpr) {
  return dpr >= 1.5 ? assets.video2x : assets.video;
}

/**
 * 按当前解析后的主题取素材。未知值按浅色处理：启动画面不能因为一个坏主题
 * 值变成没有素材的空白。
 * @param {'light' | 'dark'} theme
 */
export function startupSplashAssets(theme) {
  return theme === 'dark' ? STARTUP_SPLASH_ASSETS.dark : STARTUP_SPLASH_ASSETS.light;
}

/**
 * 概览页底部 slogan 的透明图。与启动画面同一主题判定：未知值按浅色。
 * @param {'light' | 'dark'} theme
 */
export function startupSloganAsset(theme) {
  return theme === 'dark' ? STARTUP_SLOGAN_ASSETS.dark : STARTUP_SLOGAN_ASSETS.light;
}
