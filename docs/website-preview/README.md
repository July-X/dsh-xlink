# 官网界面更新与前后对比

基线：`380be44b`（2026-12-07，v0.8.3-rc.2）。

> 2026-12-07：随 v0.8.3-rc.2 重出七张界面图（界面版本 0.8.3-rc.2），新增 1040 / 1560 响应式变体与分享用封面图；首页新增「最新版本」板块与安装问答，功能页新增 08「显示细节」。

## 关键修改

- 首页新增发布板块：按 `desktop-v0.8.3-rc.2` 的真实 Release 资产给出 Windows 安装包、Intel macOS 磁盘映像、macOS 自动更新包与更新器清单入口，并说明两项显示实验的边界。
- 功能页新增 08「显示细节」：字体显示优化与灰度抗锯齿的默认值、生效范围与重启要求，配 Windows 主干预收的对比图。
- 七张界面图按当前主干重出，示例版本更新到 0.8.3-rc.2 与 MiniMax WebUI 0.1.9；每张补 1040 / 1560 两档变体，页面用 `srcset` 按屏幕挑选。
- 分享与检索：两页补 Open Graph 大图、Twitter 大图与 SoftwareApplication 结构化数据；新增 `robots.txt` 与 `sitemap.xml`。
- 排版与可访问性：侧栏小字与次要文字对比度提升，FAQ 用 `details` 折叠，页面保留 `prefers-reduced-motion` 与 `:focus-visible` 处理。

## 前后对比

| 页面 | 修改前 | 修改后 |
| --- | --- | --- |
| 首页 | ![首页修改前](site-before-desktop.webp) | ![首页修改后](site-after-desktop.webp) |
| 功能说明 | ![功能页修改前](features-before-desktop.webp) | ![功能页修改后](features-after-desktop.webp) |

移动端：[首页](site-after-mobile.webp) · [功能说明](features-after-mobile.webp)。

## 来源与验证边界

应用图片来自真实 Vue 前端，使用公开虚构桥响应、插件和记忆样例；没有读取用户账户、会话或记忆数据。Windows Edge 模拟 macOS 外观，不是 macOS 原生截图，也不代表真实模型、插件或桌面后端验收。显示实验对比图来自 Windows 主干预收（界面版本 0.8.2-rc.7 dev），只覆盖设置页与文字渲染，不是 macOS 截图。复现步骤见 [截图脚本](../../scripts/website-preview/README.md)。

Windows Edge 上以 1440 与 390 宽度整页截图，横向溢出检查为零；网站单元测试 10/10 通过，覆盖主题对比、原图回退、导航锚点、本地资源引用与下载链接的版本一致性；`npm run check:invariants` 与 `npm run check:duplicates` 通过。未做 macOS 原生验收或真实模型请求。
