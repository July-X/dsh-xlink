// 启动画面的两套主题素材，来自 minimax-m4 车道 4710c9ad 的「驾驶舱」交付。
//
// 用 `new URL(..., import.meta.url)` 而不是 public + BASE_URL：素材会进入 Vite
// 构建、拿到内容哈希，并被改写成相对路径。壳用 `tauri://` 自定义协议加载
// 产物，相对路径不会把 `/assets/...` 拼到协议根上。
// 模块本身不 import 二进制，Node 单测可以直接读导出的 URL 校验文件。

const lightAnimated = new URL('../assets/startup/startup-light.webp', import.meta.url).href;
const darkAnimated = new URL('../assets/startup/startup-dark.webp', import.meta.url).href;
const lightPoster = new URL('../assets/startup/startup-light-poster.webp', import.meta.url).href;
const darkPoster = new URL('../assets/startup/startup-dark-poster.webp', import.meta.url).href;

// 2x 由同一份 SVG 重新栅格化，不是 1x 放大；动画仍为 63 帧 / 2178ms。
const lightAnimated2x = new URL('../assets/startup/startup-light@2x.webp', import.meta.url).href;
const darkAnimated2x = new URL('../assets/startup/startup-dark@2x.webp', import.meta.url).href;
const lightPoster2x = new URL('../assets/startup/startup-light-poster@2x.webp', import.meta.url).href;
const darkPoster2x = new URL('../assets/startup/startup-dark-poster@2x.webp', import.meta.url).href;

export const STARTUP_SPLASH_ASSETS = Object.freeze({
  light: Object.freeze({
    animated: lightAnimated,
    animated2x: lightAnimated2x,
    poster: lightPoster,
    poster2x: lightPoster2x,
  }),
  dark: Object.freeze({
    animated: darkAnimated,
    animated2x: darkAnimated2x,
    poster: darkPoster,
    poster2x: darkPoster2x,
  }),
});

/**
 * 1x / 2x 的 srcset。x 描述符按设备像素比选择：DPR 1 取 1x，高 DPR
 * （1.5 / 2）取 2x；CSS 尺寸仍由 `.startup-splash__media` 决定。
 * @param {string} oneX
 * @param {string} twoX
 */
export function startupSplashSrcset(oneX, twoX) {
  return `${oneX} 1x, ${twoX} 2x`;
}

/**
 * 按当前解析后的主题取素材。未知值按浅色处理：启动画面不能因为一个坏主题
 * 值变成没有素材的空白。
 * @param {'light' | 'dark'} theme
 */
export function startupSplashAssets(theme) {
  return theme === 'dark' ? STARTUP_SPLASH_ASSETS.dark : STARTUP_SPLASH_ASSETS.light;
}
