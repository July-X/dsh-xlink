# 侧边提问与会话转正：设计与验收合同

状态：第 2 版合同 P0′ 已通过（0.2.3-alpha.3，2026-12-01），第一轮与第二轮复核发现的问题已修复并补充单元测试与 P0′ 探针（S2 原生 `origin: 'side'` + 原子发送 + 转正边界 + 身份/恢复边界）；P0′ 6/6 再次通过，详见 [第二轮复核](review-2026-12-01-r2.md) §8。第三轮复核发现的「无工作区未归类」与「58 KiB 引用包装余量」已修复并复核通过，见 [第三轮复核](review-2026-12-01-r3.md) §5；真实桌面 UI 与真实模型验收（A10–A12）待执行：隔离壳、真实内核与插件启用链路已实跑通过，但 E2E 内嵌驱动在打开工作台子 webview 后丢失窗口表，页面级操作无法继续，见 [实机验收尝试记录](acceptance-2026-12-01.md)；插件保持默认关闭。壳代码核对基线：`58e402d`（v0.8.0-rc.3）。§4 外链指向 DSH 源码样本 `3f321d3`（dsh-v0.2.2-rc.4）仅作接口说明；可行性以探针实跑的已安装包为准（当前 0.2.3-alpha.3）。源码存在不等于商店包可用，也不代表支持所有可安装版本。

历程：

- 2026-11-30 首轮 P0（`npm run probe:side-chat`）：**未通过**，读数见 [P0 能力核对](p0-findings.md)。该探针只用 Remote `session/*` 接口、未装壳内置插件。
- 2026-12-01 源码复核后修订本合同（第 2 版）：放弃「同一原生 ID 转正」，改为**原生 fork 转正**；工具隔离改走 agent preset，模型路由改走受管内置插件的会话级写入。
- 2026-12-01 P0′ 补充探针实跑（`npm run probe:side-chat`）：**6/6 通过**（退出码 0，读数见 [P0 能力核对 §8](p0-findings.md#8-p0-补充探针实跑2026-12-01通过)），解除闸门进入 P1/P2 实现。

## 1. 目标与首版范围

主会话保持在原处。在右侧用已配置的另一个模型临时提问、连续追问，问得有价值再把整段侧聊显式转为正式会话。典型场景：左侧 DeepSeek 写方案，选中一段，右侧选同一 DSH 实例中配置的 MiniMax 模型挑风险；结果值得保留时，从左侧会话列表继续。

- 首版目标为 Windows、Intel macOS 的 **DSH 工作台**，覆盖嵌入与独立工作台两种布局。支持范围以已验收的 DSH 包版本为准；不声明对所有版本兼容。
- 「已配置」指当前 DSH 实例、当前 profile 的可用模型目录，不等于所有厂商产品或所有内核私有配置。在正式 UI 显示实际模型与服务商；示例文案不是支持清单。尚不合并独立 MiniMax 工作台或官网账户的模型目录，不读取其凭据、不自动启动另一个工作台。
- 不加入新的侧栏一级导航，不做多模型并发、批量转发、自动摘要、自动分析，也不接管右侧文件和终端标签。目标不是复制另一窗口的草稿。
- 「转正」承诺：用内核原生 `session/fork` 把侧聊的完整事件前缀复制为一条**新的正式会话**，保留问答顺序、已发送引用与各轮实际模型；不是复制摘要或导出文本。新会话 ID 与侧聊 ID 不同，壳侧记录二者映射。侧聊源会话转正后归档保留，不删除。

## 2. 交互分镜

| 画面 | 用户动作 | 即时反馈 |
| --- | --- | --- |
| ① 主会话 | 选中已完成消息内的一段文字，点「侧边提问」。也可用工作台头部同名入口空开 | 右侧打开「临时侧聊」，左侧不切会话、不清草稿；只把选区作为可移除引用卡，空开不带上下文 |
| ② 侧聊空态 | 点模型下拉，选已配置的模型，在右侧输入问题 | 选项按服务商分组；同名模型靠服务商和可区分的配置标记分辨；输入框获得焦点，打开与选模型均不发送 |
| ③ 侧聊对话 | 发送第一问；追加一段主会话选区或独立追问 | 回复只出现在右侧。左侧原草稿和模型不动。可停止本轮；必要时清除**尚未发送**的引用 |
| ④ 暂时离开 | 收起右侧、再从原主会话展开 | 找回原侧聊和草稿，不重新请求模型。切到其他主会话时不带入原侧聊 |
| ⑤ 转为正式会话 | 点「转为正式会话」，检查或编辑标题，确认 | 左侧增加唯一一条正式记录，右侧临时入口退出；保持当前主会话。提示「已转为正式会话」，可主动打开 |
| ⑥ 继续 | 点击左侧刚生成的记录 | 打开转正生成的正式会话，保留问答顺序、已发送引用、各轮实际模型以及侧聊最后所选模型，可正常继续；其工具集见 §3.3 |

**界面细节**

- 用现有右侧标签容器，不加永久列。宽窗下复用工作台右栏自带宽度分配（内核 `dsh-client-ui-layout` 默认比例 `RIGHTBAR_DEFAULT_RATIO = 0.45`、最小 `300` CSS px，支持用户拖拽；`sidebarRightTabs.register` 不开放每标签独立初始宽度；原 36% 要求已改为复用工作台默认 45%，属产品决策），侧聊面板响应适应柱宽；中间区不够同时维持两侧可用宽度时，复用工作台已有的窄窗右栏呈现方式，不挤压主输入框。窄窗关闭/返回后恢复原主会话焦点与位置，以实测为准。
- 每个主会话在本期只有一个进行中的侧聊。已有侧聊时，选区动作的文案改为「引用到侧聊」，追加而不清空已有问题。一次只接受同一条已完成消息内的有效选区；跨消息分次添加，不读取正在生成但尚未完成的文本。
- 顶部显示「临时侧聊」、所选模型与收起按钮。转正动作在至少一轮回复正常完成后显示，生成中禁用并提示先等回复或停止；已实际入库的中止轮次按原样保留，不自动补答。收起与「丢弃侧聊」分开；后者放菜单，有内容时先确认，不能影响主会话。
- 引用卡支持展开核对、移除与键盘操作；模型菜单可搜索。Esc 优先关闭当前菜单/确认框，不误关工作台。IME 组合输入及 `Ctrl`/`Meta`/`Alt+Enter` 不误触发发送；快捷键、焦点归还沿用原生输入约定。
- 发送前总能看见当前选择。首次主动选模型；之后可预选同一实例及 profile 上次选的侧聊模型，但必须仍可用。仅在 0 个可用项时给出「前往模型设置」按钮（优先直达设置面板 `models` 分区，受限环境回退至原生配置文档）并禁发。模型失效保留草稿，不回退主会话默认。生成中锁定选择，完成后改选只作用于下一轮。
- 侧聊专用 agent preset 不应作为普通选项出现在工作台的预设选择器里；若无法用受支持方式隐藏，至少以名称标明「侧聊专用」，并在验收中记录（A12）。
- 原型确认的是操作路径，不是像素规范。实现复用工作台排版、主题和字号，不改官网对话或现有 Windows 外壳渲染开关。

## 3. 会话、上下文与模型契约

### 3.1 生命周期与身份

界面状态：空态 → 侧聊草稿 → 已创建临时会话 → 可转正 → 转正中 → 正式（新 ID）+ 源侧聊已归档。收起/展开独立于会话状态。点击打开、选择模型或取消都不创建会话、不触发模型；首个有效 Send 才创建侧聊原生会话并绑定。发送使用持久化的 `requestId` 并在客户端写入 `pendingRequest`；失败时保留同一 ID、草稿与引用快照，再次发送由宿主机先查 `agent.inbox` 与会话事件日志确认是否已接收，已接收则返回 `alreadyAdmitted: true`，禁止盲目重发。

建议标记的身份组合：`shell mode + kernel family + instance ID + profile ID + workspace identity + parent session ID`，会话已创建后绑定 `side session ID`，转正后再绑定 `formal session ID`。工作区身份优先使用宿主标识，不按文件夹显示名匹配；缺失或切换到不同实例/profile 时不自动复用，不寻址他人的会话。项目归属沿用主会话的精确工作区标识，仅作为归属，不意味着允许注入项目文件或历史。没有工作区时保留原生未归类状态。

**创建侧聊会话（已采用路径：S2 原生 `origin: 'side'`）**：

| 路径 | 状态 | 做法与边界 |
| --- | --- | --- |
| **S2（已采用）** | **已实现并通过 P0′** | 受管内置插件在进程内调用 `ctx.agents.create`，以空白历史、`origin: 'side'`、`parentSession: parentSessionId` 与 `agentPreset: 'xlink-side-chat'` 创建并挂载侧聊专用 preset；仅通过受支持的插件 `ctx` 服务（zero static `@deepseek-ai/*` import），每个已发行内核版本继续由 P0′ 复验。 |
| S1（未采用） | 保留说明 | `session/create` 默认 `origin` 缺省，会把临时侧聊混入工作台正式列表，不再作为默认创建路径。 |
| 不采用 | 已否决 | `session/fork({ origin: 'side', atSeq })` 从父会话切极短前缀：fork 沿用父会话 preset（`presetForObservation(source)`），工具隔离无法成立；且父会话须已有事件。 |

**列表可见性与导出边界**：S2 下临时会话在创建时带有 `origin: 'side'` 与 `parentSession`：工作台左侧列表（`dsh-client-ui-workspace` `tree.ts:255`）原生隐藏 `origin === 'side'` 行；会话搜索在当前默认 `web` profile 因 `openAt: "never"` 关闭，尚未实测，启用后需补验（`dsh-api-session-controller` 的搜索实现按 `origin === 'side'` 隐藏，属源码核对）；ACP 导出（`dsh-acp`）仅排除 `origin === 'subagent'`，因此在 ACP 列表与原始 `session/list` 中仍可见，统一以 `临时侧聊：...` 标题标识。`selectModel` / `bindParent` / `send` / `discard` / `promote` 均强制校验侧聊身份（要求 `origin === 'side'`、`agentPreset === 'xlink-side-chat'`，拒绝父会话、`isSeeded` 已正式化会话与未带 S2 origin 的 preset-only 普通会话），每个父会话同时只允许一条未结束的侧聊。

**状态存放**：原生会话存储是问答真值。壳内置 `side-chat` 插件按壳注入的 `DSH_HOME` 与 `DSH_PROFILE` 将原子登记表持久化到 `$DSH_XLINK_SIDE_CHAT_ROOT/registry.json` 或 `$DSH_HOME/side-chat/<profile>/registry.json`（与壳 `paths::*` 的 `DSH_HOME`/dev-release 隔离一致；不做第二份聊天库，不写内核数据库）。登记表保存侧聊条目（父 ID、side ID、formal ID、状态 `active`/`promoting`/`formal`/`discarded`）以及 `parentStates`（未发送 `draft`、有限长 `quotes` 快照、`pendingRequest` 幂等请求、转正结果横幅 `promotedFormalId`），并记有实例/profile 维度上次成功选择的 `lastModel`。读取登记表失败时 fail-closed 展示重试入口，不静默允许双建。登记表丢失时，宿主自动扫描未归档的 `origin: 'side' && agentPreset === 'xlink-side-chat' && parentSession === parentSessionId` 会话重建「孤儿临时会话」入口。

### 3.2 上下文和实际请求

- 新侧聊使用空白会话，不 fork 主会话。首问的材料只包含显式选择并在侧栏可见的引用快照和本次输入；之后仅继续自身问答及本轮新追加的引用。前端事件投影仅渲染 `source.kind === 'user'` 且非 `surfaceOp === 'replace'` 的用户输入与助手回复，严格排除 `runtime-context`、`agent-instructions`、`model-selection` 等隐藏注入节点；引用保留纯文本和原换行，当作材料而非系统指令。不得读取整个主会话、DOM 隐藏字段、工具输出或附件。关闭/移除尚未发送的引用不改已发送历史。
- 侧聊首次读取沿内核给出的同一截点翻完历史，轮询只补齐此后新增的事件。排队中的本地消息通过请求 ID 与已入库消息配对。
- 初始上限每段 8 KiB、每次发送最多 50 条引用、引用合计 24 KiB（UTF-8），草稿上限 32 KiB（UTF-8）。客户端校验单段/条数/合计/草稿，登记表保存层再次校验，host `send` 与发送前客户端以 58 KiB（含 2 KiB 引用格式包装余量）总上限兜底；超出报错并保留编辑状态，不静默裁切。模型上下文超限单独报错，不隐式换模型或读取更多。
- **工具隔离走 agent preset**：内部 host 模块注册侧聊专用 preset（`xlink-side-chat`，`plugins: []`）并在 `agent/created` 时调用 `agent.ctx.tools.restrict({ allow: [] })`。壳为曾启用侧聊的 profile 保留该模块的接线。启停开关管理侧聊客户端和操作路由，旧会话继续解析原预设。该内核会在普通预设列表中显示已注册的「侧聊专用」预设。
- **记忆与注入隔离**：临时侧聊不得自动召回主会话、共享记忆和项目文件。壳内置 `memory` 插件在 `agent/created` 命中 `xlink-side-chat` preset 时直接跳过注册 `systemPrompt.context` 与 `agent/pre-step`（不生成记忆状态、不触发抽取），并在 `memory_*` 工具入口追加拒绝；其他已装插件若在请求阶段注入且无法用受支持方式隔离，该组合不开放。转正不触发记忆写入或任何模型请求；后续显式发起的正式对话按正式会话设置处理。
- **自动标题**：首问前在宿主通过 `sessionController.rename` 写入临时标题（默认取首问前若干字），利用标题服务「已有标题的会话不自动生成」的约定，避免把侧聊内容再发一次给模型。P0′ 已实测首问跨双端点合计仅 1 次请求。
- 模型使用宿主给出的精确 `provider ID + model ID`，带实例/profile 归属，不按名称解析，不把 token、密钥或浏览器登录信息传进壳。发送前复核并捕获所选路由，结果与该次选择绑定；失效或切 profile 后保留草稿且不发送。旧请求回执不能覆盖新会话或新选择。
- **会话级路由与发送原子化**：不调用 Remote `session/selectModel`（它会后台 `saveSelection()` 改写 profile 默认）。所有侧聊发送走受管内置插件 `/api/xlink-side-chat` `send`，与 `selectModel` / `discard` / `promote` 共享同一套按 `sideSessionId` 串行的队列（`sessionChains`），依次执行身份校验、幂等查重、`llm` 目录与 `resolveCallConfig` 校验、`agent.model.select()`（只写本会话 `model/selection` 事件）以及 `sessionController.prompt()`。侧聊切换不改变主会话的显式选择，也不改变该 profile 为**未显式选模型的会话**提供的默认值。不要先改全局再恢复。

### 3.3 转正与失败处理

- 转正步骤：① 在同一 `sideSessionId` 串行队列内校验侧聊身份，拒绝 `running === true`（`side-chat/session-running`）与无已完成轮次的会话（`session/fork-unavailable`），锁定最近一次 `turn/end` 的 `atSeq` 边界；② 登记表写入 `promoting`；③ 调用 `sessionController.fork({ sessionId: sideSessionId, atSeq })`（不传 `origin`，只截到最近一次已完成的轮次）；④ 立即落盘 `formalSessionId`；⑤ 对新会话 `sessionController.rename` 写入用户确认的标题（默认标题自动剥离 `[引用材料]` 块提取首个非空问题行）；⑥ 调用 `workspaceRegistry.archiveSession(sideSessionId)` 归档侧聊源会话；⑦ 登记 `formal` 并持久化父会话成功横幅快照（可关闭）。标题不调用模型生成，P0′ 实测转正过程模型请求与记忆桥请求均为 0。
- 新会话继承侧聊的无工具 preset，转正确认框会说明这一点。历史模型随原生 fork 保留。最近一次 `turn/end` 后的显式选模另行登记，在转正收尾时写入正式会话，转正中断后可以继续这一步。
- 已完成的转正重试直接返回已有会话。登记表丢失后，如果回查命中正式会话且源侧聊已归档，只恢复映射。两种路径都保留正式会话的现有标题与父会话的新草稿。
- 幂等：以 `side session ID` 为键。重复点击、刷新、两窗口竞态只出现一条正式记录：转正前先查登记表 `formalSessionId`，已记录但当前不可访问时返回 `side-chat/formal-missing` 而不是再次 fork；登记表缺失 `formalSessionId` 时，优先按 `header.parentSession === sideSessionId && header.origin === undefined && header.isSeeded === true && agentPreset === 'xlink-side-chat'` 回查，在 `0.2.3-alpha.3` 普通 fork 省略 `parentSession` 时回退匹配 `isSeeded === true && origin === undefined && agentPreset === 'xlink-side-chat'` 且侧聊已完成用户消息是候选正式会话用户消息前缀的派生会话，命中则补登记而不再 fork。保留「转正中（`promoting`）」独立恢复 UI 与「重试转正」按钮，直到收到明确成功或回查成功后才退出。
- 工作区不存在、会话不再可访问、内核不兼容：在原侧聊内说明原因，不导航到同名记录，不重建替代会话。暂时网络失败不清草稿。点「丢弃」校验侧聊身份后仅归档当前临时侧聊并清理对应 `parentStates`；不得丢弃或删除已正式化的会话或父会话。内核不提供安全删除时不暴露「删除」，只提供归档。
- 停用后无法从工作台入口新建侧聊。已转正会话可以在兼容内核上继续使用。重启并重新启用入口后，通过登记表和 S2 孤儿回查找回未完成的临时侧聊。

## 4. 已核实的接入点与开发闸门

| 能力 | 当前证据 | 开发约束 |
| --- | --- | --- |
| 选区与右栏 | [DSH 选区交互扩展](https://github.com/deepseek-ai/deepseek-harness/blob/3f321d3/packages/client/ui-chat/README.md#L197-L201)、[右栏标签 API](https://github.com/deepseek-ai/deepseek-harness/blob/3f321d3/packages/client/ui-sidebar-right/README.md#L90-L99)；0.2.3-alpha.3 源码有 `ctx.sidebarRightTabs.register()`、`ctx.uiConversation.interactions.register()` | 优先走内核自身受支持扩展，不从外壳通用右键菜单反查网页，不监听系统剪贴板。尚无实际 UI 探针 |
| 模型目录与路由 | [DSH 会话模型目录](https://github.com/deepseek-ai/deepseek-harness/blob/3f321d3/packages/client/ui-model-selection/README.md#L74-L82)；0.2.3-alpha.3 `selectModel()` = `agent.model.select()` + 后台 `saveSelection()`，前者只写会话事件 | 复用目录和菜单表现；路由写入走内置插件的会话级调用（§3.2），不用 Remote `selectModel` |
| 工具隔离 | `@deepseek-ai/dsh-agent-preset` 支持 `plugins: []` 的预设；`session/create` 接受 `agentPreset`；fork 沿用源会话 preset | 侧聊会话必须用侧聊 preset 创建；preset 外的工具来源需实测排除 |
| 临时身份和转正 | `origin: side` 只能由 fork 写入且不可清除；会话头只读；fork 支持 `atSeq`；归档会拒绝后续步骤；workspace 有 `archiveSession` | 不追求同 ID 转正；按 §3.1 S1/S2 与 §3.3 fork 转正。不修改内核文件、不读写内核数据库 |
| 独立 MiniMax 工作台 | [多内核接入计划](../../architecture/multi-kernel/minimax-webui-integration-plan.md) 描述独立实例与账号 | 与「在 DSH 配置一个 MiniMax 模型」不是同一能力；独立工作台以后另立适配与验收 |

### P0：首轮能力验证（已执行，未通过）

2026-11-30 在 0.2.3-alpha.3 上执行，读数与原始断言见 [P0 能力核对](p0-findings.md)。其中「同 ID 转正」「空白 side 会话」两项在第 2 版合同中不再作为要求；其余结论由 P0′ 重新判定。

### P0′：第 2 版合同补充探针（已执行，通过：2026-12-01，DSH 0.2.3-alpha.3）

`scripts/side-chat-p0-probe.mjs` 在临时 `DSH_HOME`、临时 profile 与两个同名假端点上运行，装入内置的 `memory`、`side-chat-preset` 和 `side-chat`。记录包版本、使用的接口与实际请求。必须同时证明：

1. 工具：以侧聊 preset 创建的会话，首问请求体 `tools` 为空或缺省；memory hook 未注入；主会话标记不出现。
2. 路由：插件会话级选择后，侧聊请求到达所选端点；profile 默认值与「跟随默认」的新会话仍走原端点；插件对不可用模型的拒绝与 `selectModel` 一致。
3. 标题：首问前改名的侧聊，同一问题只产生 1 次模型请求；fork 转正后零额外请求。
4. 转正：fork 出的新会话事件含侧聊全部已完成轮次、引用文本与各轮 `request/header`；下一轮模型为侧聊最后所选；新会话的 preset 记录；源侧聊归档后不再出现在正式列表；重复转正（含登记表丢失后）只产生一条正式会话。
5. 可见性：验证 S2 `origin: 'side'` 与 `parentSession` 属性、工作台侧栏过滤；`session/search` 在当前默认 `web` profile 关闭时记录为未验证，启用后补验；并列明 ACP 等其余消费方可见性边界。
6. 集成方式：全程不改已安装包，不依赖未来上游发版。

任一条不成立，先在 [P0 能力核对](p0-findings.md) 记录具体缺口，**不开始发布实现**。仅复制文字或导出 Markdown 不计作转正通过。

### P1 → P2：在 P0′ 后分段开发

- P1：侧聊 preset 与内置插件（会话级路由、memory 跳过）、右栏入口、引用、模型目录、发送与追问、生成失败恢复。可使用测试开关；为侧聊与正式会话的上下文注入路径分别补负例。
- P2：侧聊登记表、临时态恢复、标题、fork 转正与幂等回查、归档、重试和功能关停。按 [开发验证](../../operations/development.md) 准备隔离桌面构建，遵循 [运行时边界](../../architecture/runtime-boundaries.md) 和 [磁盘布局](../../architecture/kernel-data-layout.md)。内置扩展改动后核对实际物化文件而非只看版本号。
- RC 或正式包放行：通过下面矩阵后才开启入口；对未验收的内核版本隐藏或明确标记不支持。由于路由依赖内核进程内服务，每个放行的内核版本都须重跑 P0′。若 Windows 和 Intel macOS 的结果不同，用真实可用范围，不借另一平台的流水线成绩放行。

## 5. 验收矩阵

| ID | 场景 | 通过证据 |
| --- | --- | --- |
| A01 | 未选中/选中一段/跨消息选区/主回复流式输出 | 空开无材料；有效选区可见且可移除；非法或未完成选区不被捕获；打开和取消均零请求 |
| A02 | 主会话草稿未发、滚动到中段时开侧聊 | 主草稿、模型、原会话 ID 不变；收起恢复位置；键盘与鼠标均可完成 |
| A03 | 同名模型两提供者，侧聊第二轮更换模型 | 实际请求送到正确端点；回执按轮绑定；主会话与 profile 默认前后相同 |
| A04 | 配置删除、无可用模型、发前断开 | 可恢复错误、草稿保留、无暗中回退或重复请求；Ctrl/Enter 及中文 IME 不误触 |
| A05 | 装入壳内置插件后注入测试标记 | 检查出站消息与工具配置：只含显式选区、问题及侧聊自身上下文；主历史、记忆、项目标记不出现；`tools` 为空；无额外标题请求 |
| A06 | 生成中收起/展开、手动停止、断线重试 | 不重发；终态与宿主一致；重新打开仍是同一个侧聊 ID |
| A07 | 不同目录同名、不同 profile、dev/release 并行 | 不能互串；同身份重启可恢复临时状态；工作台正式列表不露临时行；其他出口的可见性与 §3.1 决策一致 |
| A08 | 成功转正、双击、转正回执丢失/重启、登记表丢失 | 左侧不强制切走；恰好一条正式记录；新会话含两轮历史、引用与各轮模型；源侧聊已归档；零额外模型请求 |
| A09 | 目标工作区失效、侧聊找不到、关闭/降级 | 提示与可恢复性符合契约；保留原数据，不跳到同名会话、不删除父/正式会话 |
| A10 | Windows 与 Intel macOS 的实际桌面构建 | 嵌入/独立工作台、宽/窄窗、明暗、键盘焦点；Windows 补 125%/150% 缩放；实际观察转正前后左右布局 |
| A11 | 真实已配置模型端到端 | 经授权使用非敏感样例验证至少一次真实选择、发送、回复和转正；写明提供者、版本与不支持的组合，不记录凭据、私有正文 |
| A12 | 侧聊 preset 的外露面 | 工作台预设选择器、会话 preset 标签中的呈现符合 §2；转正后的正式会话工具集与确认框说明一致 |

验收记录须区分：源码核对、假端点协议验证、真实 Tauri 界面、真实模型。不得把渲染原型、测试通过或模型列表可见当作端到端已可用。

## 6. 复核记录

- [2026-12-01 第一轮实现复核](review-2026-12-01.md)：复核提出的 §2（身份校验、S2 工作台列表过滤、运行中转正拦截、requestId 幂等防重发、草稿/引用跨重启恢复、严格谱系/前缀回查、选模型与发送串行）、§3 UI 细节与 §4 探针覆盖问题已按本合同第 2 版整改并完成单元测试与 S2 版 P0′ 实跑；A10–A12 真机桌面 UI 与真实模型验收待执行。
- [2026-12-01 第二轮整改复核](review-2026-12-01-r2.md)：主路径与第一轮问题已基本修复；复核发现的 preset-only 缺 `origin` 身份校验、`promoting` 与归档处理顺序、seeded side fork 孤儿恢复、发送上限与转正失败回退等边界已修复，验证见 §8；A10–A12 真机与真实模型仍待验收。
- [2026-12-01 第三轮复核](review-2026-12-01-r3.md)：`a4073820` 的 cwd 合同、2 KiB 包装余量、already-formal 确认框与保存错误边界已修复，验证见 §5；A10–A12 真机与真实模型仍待验收。
- [2026-12-01 A10–A12 实机验收尝试](acceptance-2026-12-01.md)：隔离壳、真实内核、侧聊插件启用与工作台真实打开已跑通；E2E 内嵌 WebDriver 在创建 `harness` 子 webview 后丢失窗口表，A10–A12 仍无页面级证据，另登记 `install_kernel` 在 Node 26 上的 `rrule` 冒烟失败。
