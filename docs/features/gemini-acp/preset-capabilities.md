# Gemini · Antigravity 预设能力设计

状态：P0 已实现。P1 已接入显式技能和记忆，真实 Gemini 回答待复验。P2 已接入只读会话目标、Windows 工作区文本读取和限定目录搜索；2026-12-05 起记忆与三个只读工具固定开启，界面不再提供关闭入口；角色改为运行时跟随 DSH 当前 Agent 预设，不再保存独立角色文本。
核对基线：dsh-xlink `488dfaf1`，DSH 内核 `0.2.3-alpha.3`，Windows agy `1.5.24`。

## 1. 背景

DSH 的「Agent 预设」页面可以查看各卡片的插件组合，例如 persona、项目规则、时间上下文、文件与终端工具、技能和计划模式。安装的 Web profile 用 Cordis patch 声明内置预设。

Antigravity 最初以代码方式注册空预设。P0 增加了项目规则、角色和时间，P1 增加了按需加载技能，以及取用工作台已生成的当轮记忆；P0 的角色后来改为运行时跟随 DSH 当前 Agent 预设。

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
| 角色设定 | DSH 当前 Agent 预设的 `@deepseek-ai/dsh-persona` | P0；2026-12-05 起运行时跟随 | 读当前 `selectedDefault` 预设的 `config.prefix`，Gemini 不再保存独立角色文本 |
| 时间上下文 | 本地时间和时区 | P0 | 由适配器生成 |
| 记忆召回 | 记忆插件的当轮召回结果 | P1，固定开启 | 仅用于 Gemini 预设 |
| 技能 | 工作台 `/技能名`、DSH 技能注册表 | P1 | 用户显式引用后发送技能正文节选 |
| DSH 文件/终端工具 | `tool-fs` / `tool-bash` 等 | 不可达（当前） | 需 MCP 工具桥 |
| 计划模式 | `plan-mode` | ACP 提供 `plan` 时可选 | Gemini 权限菜单使用 ACP 模式目录和切换通路 |
| 会话标题/统计等 | 会话级插件 | 可用 | 不依赖模型 |

## 4. 方案

### 4.1 P0：上下文前缀注入（建议先做）

目标：让预设里的「规则 / 角色 / 时间」真正到达 Gemini，且不改变压缩与工具语义。

做法：

1. 适配器在发送前组装有界前缀（默认 32 KB，UTF-8）：
   - 工作目录的 `AGENTS.md`（读不到时尝试 `CLAUDE.md`、`GEMINI.md`）；
   - 当前本地时间与时区；
   - 当前 DSH Agent 预设的人设说明（见 4.4 / 4.5）。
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

实现中，`32 KiB` 还要受 ACP 总文本 `64 KiB` 的剩余空间约束。本轮用户文本和已有侧聊快照优先保留。文件只读取当前会话工作目录内的普通文件，超过 256 KiB、非 UTF-8 或读取超时则跳过。时间和角色按独立分隔块发送。角色来自运行时读取的 DSH 当前 Agent 预设 persona：host 每轮从 `ctx.agentPresets` 当前默认预设的 `@deepseek-ai/dsh-persona` 取 `config.prefix`，不读也不写 Gemini 插件行里的旧 `role`。`{{model}}` 用本轮模型 id 替换；预设没有 persona 时不发角色块。ACP 斜杠命令与纯图片输入沿用原始发送格式。

收益：Gemini 遵守仓库规则与角色设定；预设第一次有实际作用；成本最低、风险最小。

### 4.2 P1：技能与记忆注入

- 技能：在工作台 `/` 菜单选择技能，或在当前消息输入 `/技能名`。适配器按会话作用域读取 DSH 注册表中允许用户调用的技能，按首次引用顺序去重。前缀包含技能名和正文节选，总计最多 8 KiB，UTF-8 截断会注明原字节数，因预算跳过的后续引用会记日志。ACP 已发布的命令优先。句首技能读取失败时，可从注册表确认的引用会保留其他上下文。未确认的句首斜杠和带固定引用材料的侧聊沿用原有发送边界。
- 记忆：与三个只读工具一起固定开启，工作台「设置 → 模型」页尾的卡片只显示只读状态，不能关闭。下次启动兼容的工作台时生效。记忆插件只向适配器交付对应当前用户输入、仍有效的召回结果，沿用原有工作区范围、开关与召回预算。本轮成功结束并携带记忆时确认送达。同一工作台 Agent 内，失败或取消后可重试仍适用的召回，已确认且未变化的内容不重复发送。
- 技能和记忆都走 P0 前缀，优先保留用户原文和已有的侧聊快照。前缀空间不足时依次移除时间、记忆、技能、角色。规则需要截断时保留尾部并标注。

### 4.3 P2：DSH 工具桥（MCP）

目标：让 Gemini 能使用 DSH 的工具与审批链，使预设里的工具名单有意义。

工具桥使用 ACP 的 `mcpServers`，由同一份定义贯穿新建、恢复和加载。工作台「设置 → 模型」页尾的 Gemini · Antigravity 卡片里每项工具单独开启。工具可用时，普通权限下经 ACP 审批卡批准后，以当前 Agent 身份调用 `ctx.tools.execute`。ACP 工具事件记录调用和结果。

安全与审批：

- `get_goal` 读取当前 DSH 会话的目标和进度，无需参数。只有 DSH 目标服务与工具包可用，且已安装当前预设的只读白名单守卫时才提供。经原有绑定确认的完全访问仍可读取当前目标。
- `read_workspace_file` 只接受工作区相对路径，逐次批准绑定当前轮次与该路径。完全访问下若 CLI 跳过审批，文件工具拒绝调用。工作目录与当前 DSH 会话的原始项目不同、注册表不可用或会话切换途中均拒绝。
- 启用任一预设工具时，DSH 必须先实际安装预设守卫。完全访问模式的 CLI 不请求逐次审批，因此工具目录中只提供开启的目标读取，隐藏工作区读取和搜索。
- Windows 本地 NTFS 以已授权的当前项目为根，通过目录句柄逐级打开。联接点、符号链接、多重硬链接、上级路径与其他无法可靠打开的对象均拒绝。文件限制为 8 KiB 以内的 UTF-8 文本。其他平台没有验证过等效的文件打开实现，暂不提供该工具。
- `search_workspace` 默认关闭，逐次批准绑定目录与查询原文。仅在已授权的 Windows 本地 NTFS Git 仓库根提供，也支持标准 Git linked worktree。普通仓库检查 `.git` 目录。linked worktree 只读取根内不超过 4 KiB 的普通 `.git` 文件，识别指向 `.git/worktrees/<id>` 的布局。指针只用于识别布局，承载权限的是已授权工作区的目录句柄。搜索从不打开指针目标。 [Git worktree 布局](https://git-scm.com/docs/git-worktree#_details)
- 搜索限定到一个相对目录（`.` 表示根），跳过点路径、隐藏文件、链接和嵌套仓库，不递归。它只在 `.txt`、`.md`、`.rs`、`.js`、`.mjs`、`.ts`、`.vue` 的小型 UTF-8 文本中区分大小写查找单行字面文本。一次最多检查 128 个目录项、尝试打开 32 个文件、返回 12 个匹配行，每条片段最多 160 个字符。达到上限、文件名无法可靠解码或候选文件无法安全读取时，结果标为 `truncated`。
- Gemini 的 DSH、ACP 和 MCP 桥不提供终端。四项记忆 / 只读工具固定开启，也不会放开宿主注册的已识别终端工具；守卫始终拒绝它们，包括列出和读取用户侧栏终端的 `user_terminal_list`、`user_terminal_read`。真实 agy CLI 的内置终端行为尚未验收，CLI 权限仍由用户选择。Windows DSH 0.2.3-alpha.3 的 ACL 执行器报告 `partial`，约束写入和删除，读取和联网仍使用调用者可用的权限。工作区写入授权还受硬链接别名限制。jobs 服务可用且采用默认配置时，DSH 原生 `pwsh` 可将超时的前台调用转为后台作业。可配置禁用后台提交与超时转后台，真实进程及其子进程的取消和超时仍待验证。

Intel macOS 的 APFS 文件读取候选仅编入测试。它用已授权目录句柄锚定完整相对路径，由 Darwin 内核拒绝路径越界和任一层链接，读前读后核对句柄路径、卷、文件类型和链接数。较早的内核缺少所需的 `O_RESOLVE_BENEATH`。生产桥继续只在 Windows 提供工作区工具。 [Darwin openat 语义](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man2/open.2) [较早内核头文件](https://github.com/apple-oss-distributions/xnu/blob/xnu-11215.81.4/bsd/sys/fcntl.h)

在 Intel Mac 上将临时目录指到隔离的本地 APFS，再从 `src-tauri/` 运行 `cargo test --locked --lib macos_workspace_read_requires_pinned_apfs_scope -- --ignored`。用例先验证从夹具工作区向上查找 `..` 时返回 `EACCES`。旧内核返回 `EINVAL` 或忽略标志而允许向上查找时，用例会报告对应的失败原因。开放产品入口前，还需在同一机器用隔离 DSH 和假 ACP 核对工作区绑定与逐次审批。 [XNU 向上查找判据](https://github.com/apple-oss-distributions/xnu/blob/xnu-11417.101.15/bsd/vfs/vfs_lookup.c#L1259-L1262)

CLI 的 ACP 权限目录提供 `plan` 时，Gemini 权限菜单显示「计划」。选项沿用本会话的模式切换并在后续发送时传给 ACP，会话运行期间按钮保持禁用。DSH 的 `planMode` 使用独立状态。后续范围包括终端和更广的权限映射。DSH 原生文件读取工具与其只读沙箱暂无工作区内读取保证，因此 Xlink 将受约束的文件读取和搜索注册为独立 DSH 工具。

### 4.4 预设形态

保留代码注册及预设 ID `xlink-antigravity-native`，既有会话可继续使用。DeepSeek 工作台的预设卡片通过 `agentPresets/read` 查看组合。角色不再是 Gemini 预设的配置项：host 每轮读取 DSH 当前 Agent 预设（`agent-preset-registry` 的 `selectedDefault`，缺失时用 `default`）的 persona prefix；工作台卡片只显示只读跟随状态、当前预设名与人设摘要，无 persona 时说明「当前预设未配置人设，使用默认行为」。记忆与三个只读工具固定开启，只显示一行不可关闭的状态。配置作用于当前壳的默认 DSH 实例及其配置中的 profile；壳设置只保留启用开关、CLI / 内核 / 登录 / 授权摘要、刷新、选择 CLI，以及禁用态下的损坏预设恢复入口。工作台卡片在 `enabled=false` 时只读并提示已在壳设置中关闭；读取失败时显示错误与重试。

- 保存时原子写入实例 DSH home 下的 `profiles/<profile>/xlink-gemini-preset.json`。兼容内核下次启动时把偏好写入该实例的 Gemini 插件接线，普通预设继续使用各自的设置。
- 预设启用位与配置分开保存（`enabled`）：新装默认关闭，关闭时不写 Gemini 接线；旧版本写入的空接线行会在下次刷新时摘除。旧预设文件没有该字段时的迁移沿用历史规则（旧角色非空或旧记忆 / 工具为 true 视为开启，其余视为关闭）；启用位先按旧原值迁移，再把四项工具强制为 true，避免固定开启把新装误判成已启用。关闭前必须确认模型菜单项消失、运行中的工作台需重启回到默认模型、配置保留、未保存改动丢弃；关闭只摘接线并保留配置，重开不提交面板草稿。
- 新 DSH profile 使用空的 `[]` 补丁时，首次接线会写成块列表，保留注释和文件权限。
- 首次读取时沿用旧的 `cordis.patch.yml` 中 Gemini 插件行已有的记忆和工具开关；旧行的 `role` 只搬进偏好文件一次作为历史记录，不再参与发送，接线行里的 `role` 在下次接线时摘掉。切换到不兼容内核时，先把有配置的 Gemini 行保存在同 profile 的 `xlink-gemini-preset-detached.yml` 再摘除。切回兼容内核时恢复配置，包括额外插件键。摘线副本写不进去时，日志指出无法安全保存的文件。
- 旧偏好 JSON 缺项时优先沿用存量插件配置，显式关闭值优先。损坏或迁移写入失败时，兼容的工作台仍可使用有效值。工作台卡片或壳设置都可显式保留损坏原件并保存表单，原始字节备份到同目录；启用开关在损坏时先完成恢复再写启用位，避免禁用态没有工作台卡片时无法恢复。重复或无法安全识别的 Gemini 接线会提示检查具体文件。
- 工作台卡片根据当前 DSH 实例和 profile 成功加载的偏好显示应用状态；预设已在壳设置中关闭时卡片只读并提示重新开启、重启工作台后再改。工作台会有限重试暂时失败的应用状态回报。保存后由用户自行重启工作台。

在隔离开发目录准备 DSH 测试副本后，可通过 `DSH_E2E_GEMINI_KERNEL` 指定副本目录，运行 `npm run e2e -- --spec e2e/specs/gemini-preset.spec.mjs` 复验保存、异常配置和重启生效。该测试不调用模型。
- 角色跟随 DSH 当前 Agent 预设，不写入 Gemini 偏好；切换 DSH 默认预设后，host 下一轮发送即读取新值，工作台卡片重新读取时显示新预设名与人设摘要。旧偏好和旧接线里的记忆 / 工具 `false` 在读取时强制为 `true`，保存与接线写回固定 `true`；新装默认关闭只由 `enabled` 决定，不受四项固定值影响。旧 `xlink-gemini-preset.json` 的 `role` 保留原值，卡片明确显示「旧自定义角色已停用」，只有用户点击一次性停用才移除该键并写入 `legacyRoleRetired`。开发壳与正式壳的默认实例分开保存。

### 4.5 角色跟随 DSH 当前预设（2026-12-05 已实现）

所有者选择「运行时跟随」：Gemini 不再保存独立角色真值，host 在每轮发送前读取 DSH 当前 Agent 预设的 persona prefix。语义范围明确为 `agent-preset-registry` 的 `selectedDefault`，缺失时用 `default`；预设本体由 `@deepseek-ai/dsh-web-app/presets/*.patch.yml` 声明，每个预设内部挂一行 `@deepseek-ai/dsh-persona`，角色文本是它的 `config.prefix`。profile 用同 id 的 `preset-*` 行覆盖时，跟随覆盖后的值。

- **宿主运行时**：`host/index.js` 的发送路径每轮调用 `currentPersona(ctx.agentPresets, model)`，直接读注册表当前默认预设的插件配置；不缓存上一轮 prefix，不读 Gemini 插件行里的旧 `role`。`{{model}}` 用本轮模型 id 替换；没有 persona 或读不到注册表时按默认行为发送，不阻塞对话。
- **工作台卡片**：`acp_get_preset` 按 DSH 的组合顺序读取 profile 与 home patch 的 `selectedDefault`，再读内核预设文件（含 profile / home 的 `preset-*` 覆盖），解析当前预设名与 persona 摘要。摘要最多 160 字并折叠空白；无 persona 时显示「当前预设未配置人设，使用默认行为」。卡片不再渲染角色输入框，只显示跟随状态。
- **切换时机**：host 下一轮发送直接跟随新默认预设；工作台卡片重新读取（重新打开设置或重启工作台）后显示新预设名与摘要。该路径不把角色写回 `xlink-gemini-preset.json`，因此不存在第二份需要同步的文本。
- **旧自定义角色**：旧文件里的 `role` 原样保留；卡片显示「旧自定义角色已停用」和旧值，用户必须显式点击一次性停用，才会删除该键并写 `legacyRoleRetired: true`。旧接线行里的 `role` 在下次接线时摘除，并在迁移时搬进偏好文件供提示一次。
- **记忆不是角色来源**：本地记忆是已审核记录和按输入检索的召回结果，没有可稳定代表「角色」的导入产物；把记忆正文当角色仍会混淆语义并绕过审核。

已知边界：DSH 设置页没有角色编辑框，修改仍走 Agent 预设的组合覆盖；内置预设的默认人设只是通用的 coding agent 文本，价值取决于用户是否覆盖 persona。

## 5. 数据流（P0）

```
用户输入
  ↓
DSH agent loop（预设插件注入 system/context，当前被适配器忽略）
  ↓
antigravity-native stream()
  ├── 读取 cwd/AGENTS.md（有界、缓存）
  ├── 读取时间
  ├── 每轮读取 DSH 当前预设 persona（不缓存）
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
- 真实 agy 验收还需使用隔离项目和合成内容，分别检查引用、未引用、记忆召回不可用和 ACP 命令。

预设持久化与角色跟随：

- `npm run e2e -- --keep --spec e2e/specs/gemini-preset.spec.mjs` 验证 Windows 桌面设置读取、真实 IPC 保存、重新进入页面和清空恢复默认。
- `cargo test --locked --lib antigravity` 覆盖旧接线迁移、内核版本和兼容性切换、重建接线，以及实例、profile 和壳模式的数据隔离；角色跟随另覆盖当前预设、切换预设、无 persona 和旧自定义值。
- `node --test plugins/antigravity-native/test/model-selection.test.mjs plugins/antigravity-native/test/client.test.mjs` 覆盖每轮读取、切换预设、无 persona 不注入，以及卡片只读跟随状态与旧角色一次性停用。

P2：

- 只读目标工具经 ACP 新建、恢复和加载时接入，关闭开关或缺少 DSH 工具组合时保持旧路径。
- 模拟 ACP 验证允许一次、拒绝后直接尝试调用也被拒绝、完全访问的既有授权和工具事件落盘。
- 文件读取和文本搜索覆盖工作区范围、逐次审批和会话记录。搜索另测目录项、候选文件、结果行和片段上限。
- Windows 本地 NTFS 上，将进程的 `TEMP`、`TMP` 和 `DSH_E2E_GEMINI_KERNEL` 指向同一隔离任务目录中的临时目录及 DSH 内核副本，运行 `npm run e2e -- --keep --spec e2e/specs/gemini-search.spec.mjs`。需要本机 Git、兼容 DSH、可访问的 Windows 桌面，以及当前 Windows PowerShell 执行策略允许本地 `.ps1`。用例沿用主机执行策略，通过 Windows UI Automation 点击原生工作台审批卡，并用假 ACP 调用实际 stdio MCP。覆盖允许一次、替换查询或目录、拒绝、截断、会话结果，以及 UIA 不可达时的停止兜底。成功与失败收尾证据分别保存在本轮 `evidence/gemini-search.json` 和 `evidence/gemini-search-cleanup-failure.json`，无需登录或启动真实 CLI。

## 7. 分期与风险

| 阶段 | 工作量 | 主要风险 |
| --- | --- | --- |
| P0 | 1–2 天 | 前缀占用上下文；AGENTS.md 过大；与用户原文的边界要清晰 |
| P1 | 2–3 天 | 记忆插件的服务接口是否稳定；技能选择时机 |
| P2 | 1–2 周 | MCP 协议细节、工具重叠、审批链改造 |

## 8. 未决问题

1. 终端和其他 DSH 工具的权限联动继续单独验证。其他平台的文件读取与目录枚举需先验证同等的句柄边界。
2. 在 DSH 原生预设卡片直接编辑需要上游提供写入契约。预设级默认模型或权限属于后续设计，当前继续使用 DSH 默认模型和会话的 ACP 权限菜单。
