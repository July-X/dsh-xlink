# 官网截图复现

界面图基于当前主干的真实 `ui/src/main.js` 和 Vue 组件；Tauri 桥、运行状态、用量、插件及记忆均为公开虚构样例，不读取用户账户或记忆文件。Project Helper 是虚构自装插件。截图采用 macOS UI 用户代理，来自 Windows 上的 Edge 浏览器渲染，**不是 macOS 原生实机截图，也不是后端运行验收**。

已有项目依赖与 Edge 后，在仓库根目录执行：

```sh
node node_modules/vite/bin/vite.js build --config scripts/website-preview/vite.config.mjs
node scripts/website-preview/capture.mjs "theme=light" website/assets/overview-light.webp
node scripts/website-preview/capture.mjs "theme=dark" website/assets/overview-dark.webp
node scripts/website-preview/capture.mjs "theme=dark&family=mcode&mcodeRunning=1" website/assets/minimax-dark.webp
node scripts/website-preview/capture.mjs "theme=light&panel=插件" website/assets/plugins-light.webp
node scripts/website-preview/capture.mjs "theme=dark&panel=插件" website/assets/plugins-dark.webp
node scripts/website-preview/capture.mjs "theme=light&panel=记忆" website/assets/memory-light.webp
node scripts/website-preview/capture.mjs "theme=dark&panel=记忆" website/assets/memory-dark.webp
```

输出为 1040 × 748 CSS 像素、2x WebP。按顺序执行，脚本占用本地 38123 / 39333 端口。可用 `BROWSER_EXECUTABLE` 指定已有 Chromium 系浏览器，`PREVIEW_CDP_PORT` 更换调试端口。不要指向个人浏览器 profile。初次样例变更应检查截图和控制台，不把通过视觉截图解释为模型、原生窗口或插件能力验证。

样例数据里的版本号是固定的：界面版本 `0.8.3-rc.2`、MiniMax WebUI `0.1.9`，改版本时要同步 `scripts/website-preview/index.html`。截图脚本会先写入 `dsh-xlink:startup-splash` 会话标记，等于本次页面会话已经播过启动动画，避免截到驾驶舱封面。

## 响应式变体

站点按 1040 / 1560 / 2080 三档提供界面图，1x 小屏用小图、2x 用大图。变体由原图缩放得到，与原图同源：Pillow 的 LANCZOS 缩放加 WebP quality 82，例如 `resize_webp.py website/assets/overview-dark.webp website/assets/overview-dark-1040.webp 1040 82`。仓库不带这个脚本，本地按同样参数生成即可。

## 整页对比截图

网站自身的整页截图用另一个脚本，输出到 `docs/website-preview/`：

```sh
node scripts/website-preview/capture-site.mjs website index.html docs/website-preview/site-after-desktop.webp 1440
node scripts/website-preview/capture-site.mjs website features.html docs/website-preview/features-after-mobile.webp 390
```

脚本把视口拉到整页高度再截图（`captureBeyondViewport` 的大裁剪面会漏绘部分图片），并打印横向溢出检查结果。改版对比时，先 `git archive HEAD website` 取出旧版目录，再用同一个脚本截旧版。

Windows Edge 验证：网站 375、768、1440 宽度无横向溢出；图片加载正常；明暗图片切换、原图链接同步、放大、Escape关闭、焦点恢复和恢复滚动通过。网站单元测试通过。未做 macOS 原生运行或真实模型请求。
