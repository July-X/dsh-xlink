# Gemini · Antigravity 预设能力设计

状态：P0 已实现，P1/P2 为设计稿（2026-12-04）。
基线：dsh-xlink `9f1b1e88`，DSH 内核 `0.2.3-alpha.3`，agy `1.5.21`。

## 1. 背景

DSH 的「Agent 预设」页面里，每个预设卡片都可以打开配置（`agent.cordis.yml`），配置项包括插件名单（persona、agent-instructions、time-context、文件/终端工具、技能、计划模式等）与可选 `skills/` 目录。内置的「标准模式」「PTC 模式」「极简模式」「创造模式」都是这样组装的。

Antigravity 目前以代码方式注册预设，`plugins: []`、描述为「仅支持文本」。因此预设配置对 Gemini 实际上没有作用：插件名单是空的，卡片上的配置入口也改不出任何能力。

本文回答两件事：

1. 预设配置到底能给 Gemini 带来什么；
2. 在不锁死内核版本的前提下，按什么顺序把这些能力接进来。

## 2. 现状与约束

### 2.1 预设注册

`plugins/antigravity-native/host/index.js:141`：

```js
ctx.agentPresets.register({
  id: name, name: label,
  description: "使用已确认的官方 Antigravity CLI 和个人登录；仅支持文本。",
  plugins: [],
});
```

预设是内存注册，没有目录、没有 `agent.cordis.yml`、没有 `skills/`。Web 编辑器对它的覆盖写在 profile patch 里，但 `plugins` 为空，覆盖不出能力。

### 2.2 P0 前的适配器

`plugins/antigravity-native/host/index.js` 的 `stream()`：

- 要求 `options.messages` 里存在本轮 `binding.input`；
- 只把 `binding.input.text`（以及图片）发给回环桥；
- DSH 注入的 system / persona / instructions / 记忆 / 技能文本都不会进 prompt。

所以即使预设里挂了 `agent-instructions`、`persona`、`time-context`，Gemini 也看不到。

### 2.3 工具在 agy 内部执行

Gemini 的工具调用由 agy 自己执行，DSH 不参与。预设里挂 `tool-fs`、`tool-bash` 等 DSH 工具，模型无法调用它们，挂了也不会执行。

### 2.4 已验证的 agy 能力

`agy --help` 与 `agy acp --help` 实测：

- `agy mcp` 子命令：管理 MCP servers（add/remove/list/enable/disable）；
- `agy acp --ide-mcp-port <port>`：为宿主 IDE 工具开 MCP server 端口；
- `--settings <json|file>`：仅本会话生效的 settings；
- `--gemini-dir`、`--add-dir`、`--mode`、`--model`、`--effort` 等启动参数。

这为 P2 的工具桥提供了入口，但协议细节（尤其 `--ide-mcp-port` 是标准 MCP 还是 IDE 私有扩展）仍需单独验证。

## 3. 预设配置能力清单

| 能力 | 载体 | 对 Gemini 是否可达 | 备注 |
| --- | --- | --- | --- |
| 预设名称/说明/排序 | `name` / `description` / `order` | 直接可用 | 只影响卡片 |
| 默认模型/思考强度 | 预设配置或插件默认值 | 需适配器支持 | 现在由 `agentDefaultModel` 全局值决定 |
| 项目规则（AGENTS.md） | `agent-instructions` | 需注入通道 | 适配器目前丢弃 |
| 角色设定 | `persona` | 需注入通道 | 同上 |
| 时间上下文 | `time-context` | 需注入通道 | 可低成本直接拼进 prompt |
| 记忆召回 | memory 插件 | 需注入通道 | 同上 |
| 技能 | `skills/` + `skill-filesystem` | 需注入通道 | 技能是文本说明，不是工具 |
| DSH 文件/终端工具 | `tool-fs` / `tool-bash` 等 | 不可达（当前） | 需 MCP 工具桥 |
| 计划模式 | `plan-mode` | 不可达（当前） | 依赖 DSH 工具与模式切换 |
| 会话标题/统计等 | 会话级插件 | 可用 | 不依赖模型 |

## 4. 方案

### 4.1 P0：上下文前缀注入（建议先做）

目标：让预设里的「规则 / 角色 / 时间」真正到达 Gemini，且不改变压缩与工具语义。

做法：

1. 适配器在发送前组装有界前缀（默认 32 KB，UTF-8）：
   - 工作目录的 `AGENTS.md`（读不到时尝试 `CLAUDE.md`、`GEMINI.md`）；
   - 当前本地时间与时区；
   - 预设可选的角色说明（见 4.4）。
2. 前缀以明确分隔块拼到用户文本前：

   ```
   [Gemini 上下文 · 项目规则]
   ...（截断时标注「已截断，共 N 字节」）
   [Gemini 上下文结束]

   ...用户原文
   ```

3. 单轮只拼一次；`stream()` 的 `options.messages` 校验与停止/重连边界不变。
4. 读取失败、文件过大、编码异常时跳过该段并记日志，绝不阻塞发送。
5. 前缀计入 prompt 字节上限，超出时按优先级裁剪：时间 → 角色 → 项目规则（保留尾部）。

实现中，`32 KiB` 还要受 ACP 总文本 `64 KiB` 的剩余空间约束。本轮用户文本和已有侧聊快照优先保留。文件只读取当前会话工作目录内的普通文件，超过 256 KiB、非 UTF-8 或读取超时则跳过。时间和角色按独立分隔块发送。可选角色来自插件配置的 `role` 字段，仅在 Antigravity 预设会话使用，P0 保留代码注册。ACP 斜杠命令与纯图片输入沿用原始发送格式。

收益：Gemini 遵守仓库规则与角色设定；预设第一次有实际作用；成本最低、风险最小。

### 4.2 P1：技能与记忆注入

- 技能：用户在输入中引用技能时，把该技能 `SKILL.md` 的摘要（默认 8 KB）拼进前缀；不引用不注入。
- 记忆：读取记忆插件的召回结果（若内核暴露服务），按同一条通道注入，标注来源与截断。
- 两者都受统一预算约束，超限时优先保留用户原文。

### 4.3 P2：DSH 工具桥（MCP）

目标：让 Gemini 能使用 DSH 的工具与审批链，使预设里的工具名单有意义。

候选路径（按优先级）：

1. **`agy mcp add` + 本地 MCP server**：壳在回环地址起一个 MCP server，暴露 DSH 工具子集（读文件、搜索、终端），agy 的会话配置指向它；
2. **`--ide-mcp-port`**：若该端口实现标准 MCP over HTTP/SSE，可直接复用；先做协议探针再决定。

安全与审批：

- MCP 工具调用必须回到 DSH 的权限系统（请求批准 / 接受编辑 / 完全访问），审批卡与现在一致；
- 工具输出与参数进入会话记录，敏感字段沿用现有脱敏规则；
- 完全访问模式下才允许 `--dangerously-skip-permissions`，与现有三档权限一致。

风险：agy 自带工具与 DSH 工具功能重叠；MCP 协议版本与工具命名需要实测；Windows 上 `--ide-mcp-port` 依赖 `nc` 的提示需要核对。

### 4.4 预设形态

两条路线：

- **A（推荐）文件夹预设**：壳把 Gemini 预设作为目录安装到预设根（`agent.cordis.yml` + `skills/`），Web 编辑器可以真正打开和修改；适配器读取预设里的注入开关与角色说明。
- **B 代码注册保留**：维持 `register()`，把注入开关做成插件设置项。改动小，但卡片上的配置入口仍改不出内容。

建议：P0 先用 B 快速验证注入通道；P1 起迁移到 A，让预设配置可编辑、可版本化。

## 5. 数据流（P0）

```
用户输入
  ↓
DSH agent loop（预设插件注入 system/context，当前被适配器忽略）
  ↓
antigravity-native stream()
  ├── 读取 cwd/AGENTS.md（有界、缓存）
  ├── 读取时间/角色说明
  └── 组装前缀 + 用户文本
  ↓
回环桥 → agy acp（prompt）
  ↓
流式 text / reasoning / tool 帧（现状不变）
```

## 6. 验收

P0：

- 在隔离项目放一个带唯一标记的 `AGENTS.md`，Gemini 的回答能引用该标记；
- 前缀超限时截断且发送成功；AGENTS.md 缺失时行为与现在一致；
- Rust/Node 测试覆盖前缀组装、截断、读取失败；
- Windows 实机一次真实对话。

P1：

- 引用技能后，回答能命中 `SKILL.md` 中的唯一标记；不引用时不注入。

P2：

- Gemini 通过 MCP 调用一次 DSH 读文件工具，审批卡出现并可批准/拒绝；
- 工具调用进入会话记录，完全访问与请求批准两种模式行为一致。

## 7. 分期与风险

| 阶段 | 工作量 | 主要风险 |
| --- | --- | --- |
| P0 | 1–2 天 | 前缀占用上下文；AGENTS.md 过大；与用户原文的边界要清晰 |
| P1 | 2–3 天 | 记忆插件的服务接口是否稳定；技能选择时机 |
| P2 | 1–2 周 | MCP 协议细节、工具重叠、审批链改造 |

## 8. 未决问题

1. Web 编辑器能否编辑代码注册的预设？若不能，P1 前必须迁移到文件夹预设。
2. `agy acp --ide-mcp-port` 是标准 MCP 还是 IDE 私有协议？需要协议探针。
3. 记忆插件是否暴露可读的召回结果；若没有，P1 的记忆部分延后。
4. 预设级别的默认模型/权限是否由 `agentPresets` 配置承载，还是继续走全局默认值。
