---
name: dsh-xlink-ui
description: >-
  Guidelines, visual hierarchy rules, compact Bento layout conventions, motion/material
  standards, and verification checklist for designing or refactoring Vue/CSS UI panels
  in dsh-xlink (Kami paper-and-ink light theme and "蓝墨夜航" dark theme). Use whenever
  creating, redesigning, polishing, or reviewing UI components, layouts, copy, or styles
  in ui/src/.
---

# dsh-xlink UI 开发与优化规范

在修改 `ui/src/` 下的组件布局、样式、动效或文案时遵循以下约定，避免重复纠偏。

## 1. 布局与空间密度（优先减少纵向滚动条）

1. **统一 Kami Bento 卡片语言**：
   - 内容模块统一收进 `--surface-raised` + `1px solid var(--border-soft)` + `border-radius: var(--radius-card)` 卡片；悬停仅做轻微描边/投影反馈（`border-color: var(--border)`）。
   - **禁止「半框半裸」混排**：同页不要同时出现透明底无边框主列表和带框侧栏/子块；侧栏卡片独立成卡，不再依赖外层 `border-left` 竖线分隔。
   - 卡片内多行条目统一收入单一内嵌容器（如 `background: var(--surface); border: 1px solid var(--border-soft); border-radius: var(--radius-control)`），行间用 `border-top: 1px solid var(--border-soft)` 分隔。
2. **以桌面一屏呈现为目标**：
   - 桌面内容区可用高度有限（约 `540–580px`），改版时优先用 **双列网格** 或 **同行弹性排布** 压缩纵向高度，避免无意义的单列长卷轴：
     - 独立指标/厂商模块优先 `repeat(2, minmax(0, 1fr))`（余额类与额度类、趋势图与模型分布等）。
     - 列表行在宽屏下优先保持同行展示（`flex-direction: row; flex-wrap: wrap`），仅在窄容器下自然换行。
     - 次要明细（如赠金/充值明细）优先并入主行左侧，与右侧主读数保持齐平。
     - **不得为消除外层滚动而制造内层滚动条**：如模型明细列表必须全量展开，由外层统一滚动。
3. **容器查询响应式**：
   - 可嵌入多处或兼容独立副窗（如 `760px`）的组件，在根容器声明 `container-type: inline-size;`，用 `@container`（如 `≤799px` 退回单列、`≤639px` 再折叠次级分栏）而不是仅依赖视口媒体查询。
4. **数字与对齐**：
   - 金额、百分比、倒计时、计数、序号统一使用 `font-variant-numeric: tabular-nums;`。
   - 进度条行与倒计时列保持等高对齐（如固定 `min-height` 与一致的 `gap`）。

## 2. 视觉层级、降噪与交互细节

1. **主次按钮降噪**：
   - 已有数据/条目的分组卡头，次级「添加」按钮使用 `:plain` 描边态（仅空态保持实底主按钮），避免满屏深色实底抢夺视觉焦点。
   - 列表行内的高频时间戳/局部刷新按钮（如 `.age-pill`）默认去边框、弱色显示，悬停时再显现淡底与细边。
2. **去掉无信息增量的标签**：
   - 默认基线状态无需重复标注（如 DeepSeek 端口组不显示「稳定内核」；激活行已有「当前生效」标签时，右侧不再重复显示禁用的「使用中」按钮）。
3. **解释性长文案收敛到 `ⓘ`**：
   - 页面与卡片说明统一收进 `el-tooltip`（`placement="bottom-start"`、`:show-after="80"`、`.head-tip-icon`、`tabindex="0"`、`role="note"`、`:aria-label` 与 `:content` 共用同一变量）。
4. **非阻断提醒克制且不重复**：
   - 仅保留一处轻量可关闭提示（含必要的一键恢复操作如「重新开启接收」），不要在主页面横幅和弹窗内重复渲染同一条提示。

## 3. 术语与文案口径

- **实验功能徽标统一写 `Beta`**：所有实验性功能标签/芯片统一为首字母大写的 `Beta`，并在样式上显式声明 `text-transform: none` 防止被全大写转换；**不要**混用「实验」或全小写「beta」（A/B 效果对照实验等统计专词除外）。
- 修改任何文案或术语时，全局检索 `ui/src/` 与 `ui/test/` 确认无遗漏旧词。

## 4. 动效与质感准则

1. **动画必须绑定真实运行态**：
   - 仅在状态真正进行中时播放连续动画（例如局域网雷达扫描环仅在 `networkReady && receiving && !peers.length` 时激活）。
2. **几何精准，宁删不偏**：
   - 装饰性同心圆/扫描环若难以在各尺寸下保持严格共圆心，优先移除静态冗余底板而非强留错位视觉。
3. **拟物与材质质感（如火漆印章）**：
   - 使用 `::before` / `::after` 配合 `z-index: -1` 时，宿主元素必须声明 `isolation: isolate`，避免伪元素被不透明渐变背景遮盖。
   - 保持颜料饱和度与纯正色相：**收紧左上高光面积与透明度**，避免大面积半透明白光导致「发白/漂白」感。
   - 阴刻/印面文字确保前景与背景两档色阶的 WCAG AA 对比度均 `≥ 4.5:1`。
4. **无障碍动效开关**：
   - 新增 CSS 过渡或关键帧动画时，同步在 `@media (prefers-reduced-motion: reduce)` 中关闭对应元素的 `transition` / `animation`。

## 5. dsh-xlink 工程红线与验证清单

1. **Design Token 与双主题纪律**：
   - 字号一律使用 `var(--fs-*)`（禁止字面量 `px`）；颜色一律使用语义 CSS 变量（如 `--surface-raised`、`--border-soft`、`--text-muted`、`--accent-soft`），禁止写死 hex。
   - 所有自定义 `var(--custom)` 须提供兜底值（满足 `check-invariants.mjs` 的 `[css-var]` 检查）。
   - `html.dark` 选择器内**只允许换色**，禁止出现 `padding`、`gap`、`font-size`、`border-radius` 等几何声明。
2. **单测契约边界**：
   - `ui/test/lib/css-cascade.mjs` 的 `effectiveDeclaration` 是祖先盲的；修改局部样式前先检索 `ui/test/` 是否锁定了同名基线规则或布局数值。
   - 修改 Vue 模板结构前先检查是否有 SSR AST 测试（如 `renderUsageCardTiers` 依赖直接挂在 `.plan-tier-col` 上的 `v-for`）。
3. **改后最小验证**：
   - 运行受影响的 UI 定向单测：`node --test ui/test/<related>.test.js`
   - 运行不变量、构建与体积预算检查：
     `npm run check:invariants && npm run build:ui && npm run check:ui-bundle`
   - 若 `check:ui-bundle` 超出 `CSS_BUDGET`，先清理冗余规则；确属必要扩容时按仓库约定在 `scripts/check-ui-bundle-budget.mjs` 记录实测依据。
4. **交付提醒**：
   - 若用户反馈「截图里还是旧文字/旧样式」但构建产物已更新，先核对 `ui/dist/assets/`，并提醒刷新或重启应用窗口以清 WebView 缓存。
