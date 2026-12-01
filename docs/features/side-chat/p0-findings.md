# 侧聊 P0 能力核对（DSH 0.2.3-alpha.3）

状态：**P0′ 已通过（DSH 0.2.3-alpha.3，2026-12-01），已完成复核整改并重跑全绿（S2 原生 `origin: 'side'` 版）**。首轮 P0（2026-11-30）未通过；2026-12-01 修订第 2 版合同并在整改后重跑 P0′ 探针全绿，读数见 §8。
核对日期：首轮 P0 `2026-11-30`；P0′ 补充与复核重跑 `2026-12-01`。对象：本机 `~/.dsh-xlink/dsh/desktop/kernels/0.2.3-alpha.3`（`@deepseek-ai/dsh@0.2.3-alpha.3`）。

## 1. 首轮 P0 探针与方法（2026-11-30，历史）

[`scripts/side-chat-p0-probe.mjs`](../../../scripts/side-chat-p0-probe.mjs)（`npm run probe:side-chat`）在临时 `DSH_HOME`、临时 profile 和两个同名假模型端点上真跑内核（§1–§2 记录的是 2026-11-30 首轮仅使用 Remote `session/*` 接口时的历史方法与读数；加入受管内置插件与 S2 路径的 P0′ 方法与最新读数见 §8）：

- 两个假端点 `fake-a` / `fake-b` 都声明同一个模型 `same-model`，各自记录收到的请求体；
- 内核按真实 `web` profile 启动，探针只用内核自己的公开 Remote 接口（`session/create`、`session/selectModel`、`session/prompt`、`session/list`、`session/fork`、`session/rename`、`session/events`）与 `client-request` 信封；
- 只读已安装内核目录，所有写入落在 `mkdtemp` 的临时 home，结束后删除；
- 退出码：0 通过、2 闸门未通过、1 环境失败；`--report <file>` 会连同两个端点收到的实际请求体一起落盘。

## 2. 首轮 P0 历史读数（2026-11-30，仅作背景）

| 条目 | 断言 | 结果 | 实际读数 |
| --- | --- | --- | --- |
| P0-1 | 打开侧聊与选模型不发请求 | ✓ | 两个假端点各 0 次请求 |
| P0-1 | 首问不启用工具 | ✗ | 请求体 `tools` 数组 32 项 |
| P0-1 | 首问不带主会话内容 | ✓ | 主会话标记未出现在请求体 |
| P0-2 | 两个同名模型按提供方独立路由 | ✓ | 侧聊请求到达 `fake-b` |
| P0-2 | 侧聊选模型不改 profile 默认 | ✗ | 默认值被改写为 `fake-b/same-model` |
| P0-2 | 「跟随默认」的会话不被改道 | ✗ | 新建会话被路由到 `fake-b` |
| P0-3 | 转正不调用模型生成标题 | ✗ | 同一问题触发 2 次模型请求（第二次为标题生成） |
| P0-3 | 临时会话不进正式列表 | ✗ | 列表行 `blank=false`、`origin` 缺省，会显示为正式会话 |
| P0-3 | 能创建空白 side 会话 | ✗ | 空白会话 fork 被拒：`session/fork-unavailable` |
| P0-3 | side 会话可从正式列表隐藏 | ✓ | fork 子会话 `origin=side`，工作台按此隐藏 |
| P0-3 | side 会话不复制父历史 | ✗ | fork 子会话带父会话已完成前缀 |
| P0-3 | 同 ID 转正 | ✗ | 改名后 `origin` 仍为 `side` |
| P0-3 | 重启后可找回临时会话 | ✓ | 重启后仍能从原生列表取回该会话 |

## 3. 结论：三个阻断项

| # | 设计条款 | 缺口 | 证据 |
| --- | --- | --- | --- |
| 1 | §3.2 会话级模型路由只写侧聊自己 | `session/selectModel` 同时后台保存 profile 默认值（`dsh-api-session-controller/lib/types/commands.js` `selectModel()` → `agentDefaultModel.saveSelection()`），全量 `session/*` 端点没有“只写会话”的变体 | 探针 P0-2 两项 |
| 2 | §3.2 侧聊不启用工具 | `session/create` 只能指定 `agentPreset`，不能按会话关闭工具；部署默认 preset 带 32 个工具 | 探针 P0-1 `tools` |
| 3 | §3.1/§3.3 空白临时会话 + 同 ID 转正 | `origin: 'side'` 只能由 `session/fork` 写入且不可清除；`session/create` 无 `origin`；`Session.header` 只读；归档可隐藏但 `agent/pre-step` 会拒绝归档会话的步骤 | 探针 P0-3 六项 |

补充：右栏 tab 与选区交互两个接入点可用（`ctx.sidebarRightTabs.register()`、`ctx.uiConversation.interactions.register()`），**UI 接入不是瓶颈**。

## 4. 为什么不能绕

- 靠 DOM/CSS 隐藏临时行：设计 §4 明确禁止“仅在 UI 隐藏”。
- 先改 profile 默认、发完再改回：设计 §3.2 明确禁止，并发窗口会读到瞬时错误值。
- 改内核文件、直接写会话库：AGENTS.md 与设计 §4 均禁止。
- 用归档隐藏：归档会拒绝该会话的所有步骤，侧聊无法继续。

## 5. 可选方案（需产品决策）

| 方案 | 内容 | 代价 |
| --- | --- | --- |
| A. 等内核 | 向上游登记三项需求：会话级模型路由不写默认、可按会话禁用工具、可创建并转正空白 side 会话。本仓暂不实现。 | 功能不落地 |
| B. 降级实现“右栏会话” | 右栏面板承载真实会话：选区引用、模型菜单、发送/追问照做；放弃“临时/正式”区分与默认隔离。 | 与设计 §3.1/§3.2 冲突，需改设计合同 |
| C. 保持关闭 | 只保留探针与本文，内核升级后重跑。 | 无用户可见功能 |

## 6. 内核升级后怎么重跑

```sh
npm run probe:side-chat                 # 自动选已安装的最高版本内核
npm run probe:side-chat -- --kernel ~/.dsh-xlink/dsh/desktop/kernels/<版本> --report /tmp/p0.json --keep
```

任一条目转为通过时，同步更新本文与 [design.md](design.md) 的状态。第 2 版合同下以 P0′ 全过为进入 P1 的条件。探针只读安装目录，不碰真实 home、凭据与浏览器 profile。

## 7. 复核（2026-12-01，源码核对，未实跑）

首轮探针只用 Remote `session/*` 接口，未装壳内置插件。按 0.2.3-alpha.3 源码复核三个阻断项：

| # | 复核结论 | 依据 |
| --- | --- | --- |
| 1 | Remote 路径成立；受管内置插件可能绕开 | `selectModel()` 先 `agent.model.select()`（只追加会话 `model/selection` 事件，`dsh-agent/lib/types/model-selection.js`），再后台 `saveSelection()`；插件进程内只调前者即可不写默认 |
| 2 | 结论过强 | `dsh-agent-preset` 支持 `plugins: []`，`session/create` 接受 `agentPreset`；首轮只用了默认 preset。preset 外的 MCP/hook 工具来源待测 |
| 3 | 成立 | `origin: side` 仅 fork 可写且不可清除，fork 还沿用源会话 preset。第 2 版合同改为原生 fork 转正（新 ID），不再要求同 ID |

另：「转正触发标题请求」一条归因不准，那次请求来自侧聊首问后的自动标题；标题服务对已有标题与 fork 出的会话不自动生成，可用首问前改名规避。首轮未覆盖壳内置 `memory` 插件的 `UserPromptSubmit` 注入。以上假设已在 §8 的 P0′ 补充探针中实跑验证。

## 8. P0′ 补充探针实跑（2026-12-01，S2 版全绿通过）

在 `0.2.3-alpha.3` 上挂载受管内置插件 `memory`（`agent/created` 命中 `xlink-side-chat` 时跳过注入并在 `memory_*` 工具入口拒绝）与 `side-chat`（注册 `plugins: []` 无工具 preset、`agent/created` 调 `tools.restrict({ allow: [] })`、exact fetch route `/api/xlink-side-chat` 提供原子 `send` 创建 S2 `origin: 'side'` 空白侧聊并串行 `selectModel`+`prompt`、`saveDraft`、`getForParent` 孤儿恢复与原生 `fork` 转正），并配环境白名单、假记忆桥、假同名模型端点与临时工作区 `AGENTS.md` 实跑 `npm run probe:side-chat`，**退出码 0（6/6 全部通过）**：

- **阳性对照（防假绿）**：默认 preset 主会话确实携带非空 `tools` 定义，并实际注入了假记忆桥内容与 `AGENTS.md` 项目标记。
- **P0′-1 工具、幂等、上限与上下文隔离（通过）**：原子 `send` 创建侧聊并支持同一 `requestId` 重试幂等（`alreadyAdmitted=true`）；首问请求体 `tools` 数量 = 0；不含主会话标记、不含记忆标记（记忆桥 `/v1/memory/context` 新增调用 = 0）、不含项目 `AGENTS.md` 标记；保留显式引用标记；56 KiB + 1 的超限发送被 host 以 `side-chat/content-too-large` 拒绝。
- **P0′-2 路由隔离与校验（通过）**：`/api/xlink-side-chat` `send` 对无效模型直接拒绝返回 `session/model-unavailable` 且发出 0 次模型请求；侧聊请求到达 `fake-b`；`profile` 默认模型保持 `fake-a/same-model`；新建「跟随默认」普通会话仍走 `fake-a`。
- **P0′-3 自动标题与零额外请求（通过）**：首问前在宿主写入临时标题后，跨 `fake-a + fake-b` 双端点统计同一问题仅产生 1 次模型请求；`promote` 转正过程新增模型请求数 = 0、记忆桥请求数 = 0。
- **P0′-4 原生 fork 转正、身份校验与孤儿恢复（通过）**：`registry clear` 后 `getForParent` 成功按 S2 `origin: 'side' && parentSession` 恢复原侧聊 ID；`promote(parent.sessionId)`、`promote(preset-only 普通会话)` 与 `promote(formalId)` 均被拒绝（分别返回 `side-chat/not-side-chat`、`side-chat/not-side-chat` 与 `side-chat/already-formal`）；合法 `promote` 生成新正式会话 ID（`origin` 缺省、`agentPreset=xlink-side-chat`），事件保留首问引用、第二问、2 次 `turn/end` 与 `fake-b` 的 `request/header`；源侧聊已归档且父会话未受影响；转正后正式会话第 3 问继续走 `fake-b`；重复 `promote` 与再次清空登记表后均幂等复用同一正式 ID（`reused=true`）。
- **P0′-5 S2 列表可见性与过滤核实（通过）**：实测侧聊列表行 `origin=side`、`parentSessionId=parent.sessionId`、`agentPreset="xlink-side-chat"`；工作台 `dsh-client-ui-workspace` 原生隐藏 side 行（源码核对）；`session/search` 在默认 `web` profile 下返回 `gateway/internal`（部署配置 `openAt: "never"`），**搜索出口未验证**；ACP 出口（`dsh-acp`）仅过滤 `origin === 'subagent'`，不隐藏 `origin === 'side'` 行。
- **P0′-6 集成方式（通过）**：全程仅通过受管插件与环境白名单下的临时 profile 跑通，对已安装内核目录做全量树快照（共 43,279 个文件），前后尺寸与 `mtime` 一致；未做内容哈希。

> 注：以上结论覆盖源码、单元测试与假端点真实内核 P0′ 协议实跑；尚未在 Windows / Intel macOS 真实 Tauri 桌面界面及真实外部模型上跑通 A10–A12，相关结论不外推至桌面端 UI 实机验收。


