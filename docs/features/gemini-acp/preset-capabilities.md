# Gemini · Antigravity 预设能力设计

状态：P0 已实现。P1 已接入显式技能和可选记忆，真实 Gemini 回答待复验。P2 首条链路接入只读的当前会话目标。
核对基线：dsh-xlink `488dfaf1`，DSH 内核 `0.2.3-alpha.3`，Windows agy `1.5.24`。

## 1. 背景

DSH 的「Agent 预设」页面可以查看各卡片的插件组合，例如 persona、项目规则、时间上下文、文件与终端工具、技能和计划模式。安装的 Web profile 用 Cordis patch 声明内置预设。

Antigravity 最初以代码方式注册空预设。P0 增加了项目规则、角色和时间，P1 增加了按需加载技能，以及取用工作台已生成的当轮记忆。

本文回答两件事：

1. 预设配置到底能给 Gemini 带来什么；
2. 在不锁死内核版本的前提下，按什么顺序把这些能力接进来。

## 2. 现状与约束

### 2.1 预设注册

内置插件在 `host/index.js` 中注册 `xlink-antigravity-native`，保留既有会话的预设 ID。预设挂载 DSH 的 `skill-filesystem`，现有实例级技能提供器也继续参与会话作用域的查找。工作台「Agent 预设」的组合查看器能读出该行。安装的 `0.2.3-alpha.3` 通过 `agentPresets/read` 返回只读的组合 YAML，包括它自带的声明式预设。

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

Windows agy 1.5.24 的 `session/new`、`session/resume`、`session/load` 已验证支持标准 ACP `mcpServers` 的 stdio 描述。

## 3. 预设配置能力清单

| 能力 | 载体 | 对 Gemini 是否可达 | 备注 |
| --- | --- | --- | --- |
| 预设名称/说明/排序 | `name` / `description` / `order` | 直接可用 | 只影响卡片 |
| 默认模型/思考强度 | 预设配置或插件默认值 | 需适配器支持 | 现在由 `agentDefaultModel` 全局值决定 |
| 项目规则（AGENTS.md） | 当前会话的工作目录 | P0 | 文件读取和截断由适配器处理 |
| 角色设定 | 内置插件 `role` | P0 | 仅用于 Gemini 预设 |
| 时间上下文 | 本地时间和时区 | P0 | 由适配器生成 |
| 记忆召回 | 记忆插件的当轮召回结果 | P1，可选 | 仅用于 Gemini 预设 |
| 技能 | 工作台 `/技能名`、DSH 技能注册表 | P1 | 用户显式引用后发送技能正文节选 |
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

- 技能：在工作台 `/` 菜单选择技能，或在当前消息输入 `/技能名`。适配器按会话作用域读取 DSH 注册表中允许用户调用的技能，按首次引用顺序去重。前缀包含技能名和正文节选，总计最多 8 KiB，UTF-8 截断会注明原字节数，因预算跳过的后续引用会记日志。ACP 已发布的命令优先。句首技能读取失败时，可从注册表确认的引用会保留其他上下文。未确认的句首斜杠和带固定引用材料的侧聊沿用原有发送边界。
- 记忆：在「设置 → Gemini · Antigravity」开启「召回工作台记忆」并保存，下次启动兼容的工作台时生效。默认关闭。记忆插件只向适配器交付对应当前用户输入、仍有效的召回结果，沿用原有工作区范围、开关与召回预算。本轮成功结束并携带记忆时确认送达。同一工作台 Agent 内，失败或取消后可重试仍适用的召回，已确认且未变化的内容不重复发送。
- 技能和记忆都走 P0 前缀，优先保留用户原文和已有的侧聊快照。前缀空间不足时依次移除时间、记忆、技能、角色。规则需要截断时保留尾部并标注。

### 4.3 P2：DSH 工具桥（MCP）

目标：让 Gemini 能使用 DSH 的工具与审批链，使预设里的工具名单有意义。

首条链路使用 ACP 的 `mcpServers`，由同一份定义贯穿新建、恢复和加载。Xlink 提供固定的 stdio 入口，工具名单只有 DSH 的 `get_goal`。用户在「设置 → Gemini · Antigravity」明确开启后，Gemini 预设在当前工具注册表可用的前提下才提供它。工具无需参数，经 `ctx.tools.execute` 读取当前 DSH 会话的目标和进度。

安全与审批：

- 普通权限沿用 ACP 审批卡。一次批准只在当前连接和当前轮次授权一次调用，拒绝后 MCP 工具也无法直接调用 DSH。
- 工作台以当前 Agent 身份交给 DSH 工具调度器执行，沿用其策略检查。ACP 的工具事件负责记录调用和结果。
- 经原有绑定确认的完全访问继续使用 `--dangerously-skip-permissions`。工具仍只读当前会话目标，调用方无法传入文件路径、程序、环境变量或 URL。

后续范围包括文件读取、搜索、终端、计划模式和更广的权限映射。当前 DSH 文件读取工具和只读沙箱没有限定在工作区内的读取契约。

### 4.4 预设形态

保留代码注册及预设 ID `xlink-antigravity-native`，既有会话可继续使用。DSH 工作台的预设卡片通过 `agentPresets/read` 查看组合。角色和记忆偏好在 Xlink「设置 → Gemini · Antigravity」编辑，作用于当前壳的默认 DSH 实例及其配置中的 profile。

- 保存时原子写入实例 DSH home 下的 `profiles/<profile>/xlink-gemini-preset.json`。兼容内核下次启动时把两项偏好写入该实例的 Gemini 插件接线，普通预设继续使用各自的设置。
- 首次读取时沿用旧的 `cordis.patch.yml` 中 Gemini 插件行的字符串 `config.role` 和布尔 `config.recallMemory`。启动时在重建或摘除插件行前保存有效旧值。保存后的 JSON 为偏好的来源。切到不兼容内核时摘除 Gemini 接线并保留偏好，切回兼容内核后自动恢复。
- 角色去除首尾空白，留空恢复默认行为。关闭记忆并保存会覆盖旧的开启状态。开发壳与正式壳的默认实例分开保存。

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

- 隔离工作台内核通过 `skills/list` 返回菜单候选，`session/prompt` 发送技能正文标记和本轮记忆标记到模拟 ACP 桥，下一轮不重放。
- 真实 agy 验收还需使用隔离项目和合成内容，分别检查引用、未引用、记忆开关关闭和 ACP 命令。

预设持久化：

- `npm run e2e -- --keep --spec e2e/specs/gemini-preset.spec.mjs` 验证 Windows 桌面设置读取、真实 IPC 保存、重新进入页面和清空恢复默认。
- `cargo test --locked --lib antigravity` 覆盖旧接线迁移、内核版本和兼容性切换、重建接线，以及实例、profile 和壳模式的数据隔离。

P2：

- 只读目标工具经 ACP 新建、恢复和加载时接入，关闭开关或缺少 DSH 工具组合时保持旧路径。
- 模拟 ACP 验证允许一次、拒绝后直接尝试调用也被拒绝、完全访问的既有授权和工具事件落盘。
- 读文件、搜索和终端纳入后，再分别验证工作区范围、结果记录和计划模式。

## 7. 分期与风险

| 阶段 | 工作量 | 主要风险 |
| --- | --- | --- |
| P0 | 1–2 天 | 前缀占用上下文；AGENTS.md 过大；与用户原文的边界要清晰 |
| P1 | 2–3 天 | 记忆插件的服务接口是否稳定；技能选择时机 |
| P2 | 1–2 周 | MCP 协议细节、工具重叠、审批链改造 |

## 8. 未决问题

1. 为文件和搜索工具确认可执行的工作区读取边界，再逐项接入。计划模式和其他 DSH 工具的权限联动继续单独验证。
2. 在 DSH 原生预设卡片直接编辑需要上游提供写入契约。预设级默认模型或权限属于后续设计，当前继续使用 DSH 默认模型和会话的 ACP 权限菜单。
