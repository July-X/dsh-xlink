# Antigravity 会话统计合并（2026-12-05）

> 2026-12-07：所有者要求按 DSH 回退为 `activity` / `usage` / 上下文三段式，并让 `activity` / `usage` 跟随「性能与用量」设置、`usage` 改为本会话累计。现行契约见 [design.md](../features/gemini-acp/design.md)；本文与截图保留当时的合并决定。

基线 `cd85083c`。所有者要求把底部「1 轮 1 步」「207 tok/s」「23.3K tok · 缓存命中 0% · 2%」合并为一个统计入口和一个详情面板，并沿用 DSH 内核对话的统计结构与贴合方式。

## DSH 参考实现

参考内核 `0.2.3-alpha.3` 的 `@deepseek-ai/dsh-client-ui-chat`：

- 底部统计由两个 `conversation.composer.dock` 条目组成：`activity`（order 0，`{turns} 轮 {steps} 步 · {speed}`，详情「会话统计」含模型用时、工具调用用时、TTFT、输出速度）和 `usage`（order 1，`{total} tok · 缓存命中 {percent}%`，详情「Token 用量」含缓存命中、未缓存输入、缓存读取、缓存写入、输出）。
- 详情外观：`stat-dialog` 固定定位在触发按钮正上方 8px，12px 视口边距；标题行「名称 + 头条读数」、0.5px 分隔线、`minmax(76px, auto) minmax(0, 1fr)` 的 6px × 16px 明细栅格；背景、圆角、阴影、字号取 `--dsw-*` 语义 token。
- 胶囊读数用 K/M 紧凑格式；详情用千分位原值。所有者要求本轮仍统一 K/M/B，因此详情也改走 `formatTokens`。

`ActivityPill` / `UsagePill` 没有从 `@deepseek-ai/dsh-client-ui-chat/client` 导出，无法直接 import；本轮按源码复刻同一套表面与分区，复用其 locale key：`stats.counts`、`stats.dialog.*`、`stats.cacheHit`、`message.turnUsage.*`、`context.used`、`duration.compact*`。

## 实现

- 以同 id / order、`priority: -1` 替换原生 `activity` 与 `usage` 两个 dock 条目。
  - Gemini：`activity` 渲染唯一合并入口；`usage` 返回 `null`，不再出现第二个统计入口。
  - 非 Gemini：两个替换条目把 props 原样交还原生 `ActivityPill` / `UsagePill`，不改变 DSH 对话。
- 合并详情分两段：
  - 「会话统计」：标题值 `1 轮 1 步`；行依次为模型用时、工具调用用时、首 token 平均（TTFT）、输出速度（TPS）、上下文已用（`2% · 23.3K / 1.0M`）。
  - 「Token 用量」：标题值 `23.3K tok`；行依次为缓存命中、未缓存输入、缓存读取、缓存写入、输出。
- 轮次 / 步数优先读 `sessionStats`，缺席时用窗口节点回退；速度、token 桶、缓存与上下文仍取 Antigravity 投影。
- 浮层继续用真实触发按钮定位：底边距按钮顶部 8px，左缘优先、右侧放不下改右缘，夹在 12px 视口内，窗口缩放后重算。
- 删除原本的 speed / usage / context 三个自定义入口。

与 DSH 的差异（有意保留）：

1. DSH 原生是两个入口、两个面板；本轮按所有者要求合并为一个入口、一个双分区面板。
2. DSH 详情展示千分位原值；本轮遵守前一轮要求统一 K/M/B（`1,029 → 1.0K`、`23,284 → 23.3K`）。
3. DSH 的上下文占用是独立圆环；Antigravity 没有 `contextPressure` 投影，本轮把 2% 折进统计面板。
4. 缓存命中详情沿用上一轮的 1 位小数（DSH 详情默认整数）；接近 100% 时两边都会自动加精度，避免把部分命中显示成 100%。

## 截图

对照由隔离静态复现页生成：Gemini 侧加载真实 `plugins/antigravity-native/client/client.js`；DSH 侧按内核源码的 `StatsPills` / `stat-dialog` 结构与样式静态复刻。不是内核实机运行。

| 场景 | 对照图 |
| --- | --- |
| 830 宽深色 · DSH 会话统计 vs Gemini 合并详情 | [compare-830-dark-activity.png](../images/gemini-usage-detail-2026-12-05/compare-830-dark-activity.png) |
| 830 宽深色 · DSH Token 用量 vs Gemini 合并详情 | [compare-830-dark-usage.png](../images/gemini-usage-detail-2026-12-05/compare-830-dark-usage.png) |
| 1366 宽浅色 · DSH 会话统计 vs Gemini 合并详情 | [compare-1366-light-activity.png](../images/gemini-usage-detail-2026-12-05/compare-1366-light-activity.png) |
| 1366 宽浅色 · DSH Token 用量 vs Gemini 合并详情 | [compare-1366-light-usage.png](../images/gemini-usage-detail-2026-12-05/compare-1366-light-usage.png) |

## 验证

- `node --test plugins/antigravity-native/test/client.test.mjs`：40 过 / 0 失败；新增「统计与速度只保留一个入口」「非 Gemini 交还原生组件」「sessionStats 缺席回退」等用例。
- `npm run test:plugin`：641 过 / 0 失败 / 3 跳过。
- `npm run build:ui`：通过。
- `npm run test:ui`：925 过 / 1 跳过 / 0 失败。
- `cargo check --locked`：通过。
- `npm run check:static`：先 `prep:builtin` 后通过。

## 未验证

- 未在真实工作台里验证 `priority: -1` 替换原生两个 dock 条目、以及 `ctx.slots.entries` 取到原注入面；单测覆盖了同 id 注册、Gemini 只渲染一个入口和非 Gemini 交还原生组件。
- 未在真实 Antigravity 会话里验证 `sessionStats` 投影的轮次 / 步数、模型用时、工具用时与 TTFT 是否都有值；缺席时会回退到窗口节点或省略对应行。
- 未验证 DSH 的 compact 偏好对本插件合并入口的影响。
