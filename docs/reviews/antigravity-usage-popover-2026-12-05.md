# Antigravity 本轮用量浮层修正（2026-12-05）

基线 `9d33f6d7`。所有者截图反馈：深色、窄窗约 830 宽时，点开输入栏上方状态行的「本轮用量」后，浮层悬在输入框上方很远，且明细里出现了不需要的「提供方 / 模型」，token 仍是千分位原值。

## 改动

- `plugins/antigravity-native/client/client.js`
  - `StatPill` 改为用真实触发按钮的 `getBoundingClientRect()` 定位：浮层底边距按钮顶部 8px；左缘优先对齐，右侧放不下时改按右缘对齐，并夹在视口 12px 边距内。监听 `window` resize 与按钮 `ResizeObserver`，缩放后重新贴合；测量前保持 `visibility: hidden`，避免首帧跳到错误位置。
  - 用量明细删除「提供方 / 模型」行，完整值与去前缀模型名都不再进入浮层。
  - `formatTokens` 统一为 K / M / B 缩写，千级以下保留整数、K/M/B 保留一位小数（`1,029 → 1.0K`、`23,284 → 23.3K`、`2,250,000 → 2.3M`），`0 tok` 保持原样。本轮用量头部、未缓存输入、缓存读取、缓存写入、输出与推理 token 都走该函数。
- `plugins/antigravity-native/test/client.test.mjs`
  - 新增模型行删除断言（完整 `xlink-antigravity-native/...` 与去前缀模型名都不出现）。
  - 新增 token 缩写断言（0 / 999 / 1.0K / 23.3K / 2.3M / 1.3B / 推理）。
  - 新增定位断言：8px 间距、左缘对齐、右缘溢出时改右缘、窄窗夹在视口内、resize 后更新、关闭时移除监听。
- `docs/features/gemini-acp/design.md`：补充浮层定位与数字口径。

## 截图

截图来自隔离的静态复现页（加载真实 `client.js`，用模拟 DSH 主题与样例数据），不是内核实机运行。`before` 按不支持 CSS anchor positioning 的引擎回退态复现所有者看到的「浮层远离触发区」；`after` 是本次实现。

| 场景 | 改动前 | 改动后 |
| --- | --- | --- |
| 830 宽 · 深色 | [before-830-dark.png](../images/gemini-usage-detail-2026-12-05/before-830-dark.png) | [after-830-dark.png](../images/gemini-usage-detail-2026-12-05/after-830-dark.png) |
| 1366 宽 · 浅色 | [before-1366-light.png](../images/gemini-usage-detail-2026-12-05/before-1366-light.png) | [after-1366-light.png](../images/gemini-usage-detail-2026-12-05/after-1366-light.png) |

## 验证

- `node --test plugins/antigravity-native/test/client.test.mjs`：37 项全过。
- `node --test plugins/antigravity-native/test/model-selection.test.mjs` 等其余 Antigravity 插件测试：42 项全过。
- `npm run build:ui`：通过。
- `npm run test:ui`：925 过、1 跳过、0 失败。
- `cargo check --locked`：通过（未改 Rust）。
- `npm run check:static`：通过（不变量、重复代码、cfg 门禁、WebDriver 门禁、内置插件资源校验）。

## 未验证

- 未在 Windows WebView2 / macOS WKWebView 的内核实机上跑真实 Antigravity 会话；截图是静态复现页。
- 窄窗极端宽度（小于 344px，浮层宽度被压缩到视口内）只有单测，未有截图。
- 真实模型名长度对状态栏胶囊宽度的影响未逐项截图。
