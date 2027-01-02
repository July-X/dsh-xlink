# AI 账号跨厂商接力设计（外齿轮）

更新于 2027-01-01。P0/P1/P2 已实现。Windows 隔离内核已跑通接力和复位，真实厂商账号仍待验收，见 §11。前置：[AI 账号自动切换设计](../account-switching/design.md)（内齿轮，已实现）。
核对基线：DSH 内核 `0.4.1-alpha.1`。本文引用的内核行为都来自该版本源码，升级内核时按 §2 复核。

## 1. 目标与已定结论

把用户已配置的 AI 账号按厂商顺序 A→B→C→D 接力完成一个任务；每个厂商内部沿用现有的账号切换逻辑。两个齿轮咬合：内齿轮（厂商内换号）卡住时，带动外齿轮（换到下一个厂商）。

| 项 | 决定 |
|---|---|
| 接力粒度 | 步与步之间。内核每步开始时固定厂商，步内重试不能换厂商 |
| 接力模型 | 环里按厂商固定，必填；没配的厂商不参与接力 |
| 思考档位 | 与模型一起固定，必填（模型没有档位列表时留空） |
| 会话 | 继续同一会话，不新开 |
| 环 | 不回绕；任务进行中只前进，任务结束回到环首第一个已配置模型的厂商 |
| 触发原因 | 只在额度类原因接力；凭据冲突、状态写失败、切换失败不接力 |
| 开关 | 全局「跨厂商接力」，默认关闭，与内齿轮的自动切换开关相互独立 |

## 2. 内核约束（改内核版本时必须复核）

| 约束 | 源码位置 | 影响 |
|---|---|---|
| 每步开始时捕获模型选择 | `dsh-agent-loop/src/agent.ts:296` | `agent/pre-step` 里改模型只影响下一步 |
| 步内重试沿用同一厂商 | `dsh-agent-loop/src/agent.ts:437,640` | `agent/request` 改 provider/model 会抛错；`retry` 不能换厂商 |
| `agent.model.select({ provider, model, reasoningEffort? })` 作用于下一步 | `dsh-agent/src/runtime-types.ts:75` | 外齿轮的唯一切换入口 |
| 省略 `reasoningEffort` 跟随适配器默认 | 同上 | 档位 id 是各厂商私有值，不能跨厂商沿用 |
| `agent/error` 是 emit 事件 | `dsh-agent/src/runtime-types.ts:499` | 步失败后驱动转 idle，可在这里兜底 |
| `agent/status` 是 emit 事件，载荷 `{ agent, status }` | `dsh-agent/src/runtime-types.ts:353` | 任务结束（`idle`）时把模型切回环首 |
| `agent.send(message, 'next-turn', true)` 重新投递并唤醒 | `dsh-agent/src/runtime-types.ts:288` | 步失败后自动继续的入口 |
| 跨厂商历史自动剥掉别的适配器的 `replayState` | `dsh-llm/src/index.ts:1029-1043`（`forAdapter`） | 同一会话续聊安全，不需要新开会话 |
| `llm.isModelInCatalog(provider, model)` | `dsh-llm/src/index.ts:749` | 目录里没有的模型界面无法提交 |
| `llm.resolveModelInfo(provider, model).reasoning.efforts` | `dsh-llm/src/index.ts:763` | 档位必须在这个列表里 |
| 不支持的档位在发请求前直接拒绝，不钳制、不别名 | `dsh-llm/src/index.ts:894`（内核注释，未实跑） | 失效档位必须跳过该厂商，不能静默降级 |

## 3. 机制

### 3.1 两个齿轮

```text
外齿轮（新增）：厂商接力环   A ──▶ B ──▶ C ──▶ D   （不回绕）
内齿轮（已有）：厂商内账号池  A1 ⇄ A2               （额度用尽换号 / 用量阈值提前换）
```

### 3.2 触发点

| 时机 | 钩子 | 动作 |
|---|---|---|
| 步间（主动） | `agent/request-finish` 每次尝试结束后 | 内齿轮卡住（该厂商没有可用账号）时，`agent.model.select(下一个厂商)`，下一步生效 |
| 步失败（兜底，P2） | `agent/error` | 切到下一个厂商，等到空闲后通过独立接力提示唤醒下一轮，保留已入历史的用户消息和工具结果 |
| 任务结束 | `agent/status` 变为 `idle` | 若当前选择是接力自己设的，切回环首第一个已配置模型的厂商并清空 visited |

步间触发让下一步直接跑在下一个厂商上，避免一次失败请求。步失败兜底是必须的：某一步里把 A 的号全试完仍失败，这一步会失败、这一轮就结束；不兜底任务会停在错误上等用户重发。

### 3.3 接力判定

broker 侧纯函数，不读 vault、不读账号池、不发网络；**接力只与厂商、模型和顺序有关，与账号池无关**：

```rust
fn next_relay_target(
    state: &SwitchState,
    current: Provider,
    visited: &[Provider],
) -> Result<RelayTarget, &'static str>
```

- 从环里 `current` 之后（不回绕）取第一个不在 `visited`、且已配置接力模型的目标。
- 不检查账号可用数、暂停、冷却、凭据冲突；账号池内能否换号完全由内齿轮决定。
- 未配置模型的厂商被跳过并记入 `skipped`；没有已配置目标返回 `no-target`，全部访问过返回 `all-visited`。

### 3.4 规则

- 只在额度类原因接力：`QUOTA` / `RATE_LIMIT`、`no-other-account`、`all-paused`、`all-cooling-down`、`all-reauth-required`。
- 不接力：`credential-conflict`、`switch-failed`、`state-save-failed`、`rate-limit-not-exhausted`、`rate-limit-unverified`、`usage-unavailable`。
- 每个厂商在一个任务里最多进入一次（按 agent 记 visited）。
- 用户手动选过模型（`agent.model.current()` 与接力上次设的值不一致）时不接力、不切回。
- 接力触发由插件按内齿轮结果决定；broker 的目标选择与 `reset` 均不依赖账号池状态。
- 模型或档位不在目录里 → 该厂商视为配置失效，跳过并记一行内核日志。

## 4. 状态模型

`SwitchState`（`src-tauri/src/account_switch/state.rs`）新增一个字段，camelCase 序列化，带 `serde(default)`，旧状态文件零迁移：

```text
relay: {
  enabled: boolean,
  order: ["chatgpt", "opencode", "minimaxCn", "opendesign"],
  targets: {
    chatgpt?:   { route: "xlink-openai-chatgpt", model: string, reasoningEffort?: string },
    opencode?:  { route: "opencode-go", model: string, reasoningEffort?: string },
    minimaxCn?: { route: "minimax-cn", model: string, reasoningEffort?: string }
  opendesign?: { route: "xlink-opendesign", model: string, reasoningEffort?: string }
  }
}
```

- `route` 是内核认识的 provider 路由；`model` 与 `reasoningEffort` 一起固定。
- 没有 `targets` 项的厂商不参与接力。
- 不新增任何账号级状态，也不在接力判定中读取暂停、冷却、floor、active；这些字段只服务账号池内切换。
- 额度接力记录写进现有 `history` / `lastResult`，`reason = "relay-switched"`，`from` / `to` 填厂商键；选目标阶段不写历史也不广播，插件 `model.select` 成功后调 `relayConfirm` 才落盘。目标校验失败、用户中途手动改模型或 `select` 抛错都不记账；任务结束复位的 `reset: true` 只返回目标，不写切换历史（插件写内核日志）。

## 5. 接口

### 5.1 bridge

`POST /v1/account-switch/relay`（`src-tauri/src/plugins/builtin/bridge.rs`，与现有四条路由并列，handler 同样校验 `req.instance == scope`）：

```text
入参 { instance, current: "chatgpt"|"opencode"|"minimax_cn"|"opendesign", visited: string[], reset?: boolean }
返回 { next?: { provider, route, model, reasoningEffort? }, reason, skipped?: string[] }
```

原因码：`ok`、`relay-disabled`、`instance-mismatch`、`unmanaged-provider`、`current-usable`（仅 reset 且环首就是当前厂商）、`state-untrusted`（仅状态读取/保存失败）、`no-target`、`all-visited`。

- `current`、`visited` 同时接受 `minimax_cn` 与 `minimaxCn`；返回的 `next.provider` 用配置键（`chatgpt` / `opencode` / `minimaxCn` / `opendesign`）。OpenDesign 路由固定 `xlink-opendesign`。
- `current` 之后的第一个已配置目标直接返回，不再检查该厂商有没有可用账号，也不再返回 `no-usable-account`。
- `reset: true` 是任务结束复位用的向后兼容扩展：忽略 current 之后的游标，从环首取第一个已配置目标；环首就是当前厂商时返回 `current-usable`。复位不写切换历史。
- `skipped` 列出扫描时因未配置接力模型而跳过的厂商（配置键），供插件写内核日志。

`POST /v1/account-switch/relayConfirm`：入参 `{ instance, from, to }`（`from` / `to` 用厂商键或路由名），只在插件 `agent.model.select` 成功后调用。返回 `{ reason: "ok" }`，或 `invalid-request` / `instance-mismatch` / `unmanaged-provider` / `same-provider` / `state-untrusted`；成功才写 `relay-switched` 历史并广播，失败不落盘不广播。`POST /v1/account-switch/relay` 本身只返回选中的目标，不写历史也不广播（`reset: true` 同样）。

### 5.2 Tauri 命令

- `account_switch_set_relay(enabled, order, targets)` → 返回 `AccountSwitchDashboard`。
- `account_switch_set_relay_order(order)` → 仅返回规范化后的顺序；只改 `relay.order` 并落盘，不加载各账号 vault / 钥匙串、不重建完整 dashboard，供拖拽/连线交换快速保存。
- `AccountSwitchDashboard` 新增 `relay` 字段：`{ enabled, order, targets, providers: { chatgpt, opencode, minimaxCn, opendesign: { catalogOk, catalogReason } }, catalogs }`（当前配置 + 目录校验结果 + 合并后的模型目录；不含账号可用数）。
- 命令注册到 `src-tauri/src/lib.rs` 与 capability 白名单。

### 5.3 握手扩展

插件在 `POST /v1/account-switch/handshake` 请求体上报各受管 route 的目录，桥存进 RuntimeState 并经 dashboard 提供给面板下拉：

```text
catalogs: { "opencode-go": [{ id, name, efforts: [{ id, name }], defaultEffort? }], ... }
```

插件用 `llm.listModels(route)` 与 `llm.resolveModelInfo(route, model)` 拼出这份数据；基础握手先发，目录在后台收集后补发一次握手，不阻塞自动切换就绪。面板始终用下拉选择模型与档位，不再提供手输：

- 运行时握手目录非空时优先（包含用户 profile 覆盖与常用模型过滤）。
- 工作台未运行或某路由目录缺失时，由 `account_switch/catalogs.rs` 用离线目录补齐：已安装内核自带的 `@earendil-works/pi-ai/dist/providers/data/{opencode-go,minimax-cn}.json`（按内核 `thinkingLevelMap` 规则生成档位与默认档位）、Shell 的 OpenAI 账号目录缓存/内置模型表、OpenDesign 路由声明的模型与档位。内核目录按当前壳模式的实例数据目录解析：**优先 `active.txt`**，其次注册表 `kernel_version`，最后已安装版本列表；每个候选都必须真的有 pi-ai data，避免注册表滞后（如 dev 记录 0.1.7-rc.1 而实际 active 为 0.4.0-rc.1）导致 OpenCode Go / MiniMax 目录消失。
- 目录仍不可用时模型下拉禁用并显示「模型目录不可用」，不退回手输。

握手上报的 relay 能力只有在 shell 探测到内核含 `agent/status` 且插件目录 API 可用时才成立；`credentials` 或 `llm` 服务晚就绪时都会补报握手。

## 6. 插件改动

`plugins/account-switch/host/index.js`：

1. `agent/request-finish`：内齿轮返回 `retry=false`、没有 `error`（状态写失败不接力）且原因在 §3.4 的接力集合里，或当前厂商按状态已无可用账号时，调 `relay`；有 `next` 就 `payload.agent.model.select({ provider: next.route, model: next.model, reasoningEffort: next.reasoningEffort })`，并记 `relaySet[agent.id]` 与 visited。首次接力等待期间用户手动改模型则不覆盖。
2. 接力前校验 `llm.isModelInCatalog(route, model)` 与 `resolveModelInfo(route, model).reasoning.efforts`；模型有档位列表但目标档位为空、或档位不在列表时跳过该厂商并 `ctx.logger.warn` 一行；未配置模型被 broker 跳过的厂商也按 `skipped` 写 warn 日志。
3. `agent/status` 变 `idle`：若 `agent.model.current()` 等于 `relaySet[agent.id]`，选环首第一个已配置模型的厂商，清空 visited；否则不动。新任务的首步清空上一任务 visited，自动续跑的新 turn 保留 visited。
4. P2 只为有用户输入或接力提示的回合记录首步模型选择。若请求期间用户改了模型或档位，保留用户选择。接力成功且本轮 `agent/error` 为 `QUOTA` 或 `RATE_LIMIT` 时，等到 `idle` 后在微任务里复查状态和选择，再用 `agent.send(接力提示, 'next-turn', true)` 唤醒。提示使用独立 ID 和 `xlink-account-relay` 来源。内核会复制消息，下一轮按 ID 识别续跑并保留已尝试厂商。
5. 任务结束复位通过 `relay` 的 `reset: true` 取环首已配置目标，并同样做目录校验；用户手动改过模型时不复位；复位返回前若新任务已开始则不改模型，等该任务结束再复位。
6. 每次接力写一行内核日志：厂商 from → to、模型、档位、原因；未配置被跳过的厂商写 warn。

内齿轮的 `agent/pre-step` 不用改：下一步的 `modelSelection.provider` 已经是新厂商，现有逻辑会同步它的 Key。

## 7. 面板改动

`ui/src/accounts/AccountsPanel.vue` 策略卡新增一行「跨厂商接力（Beta）」：

- 开关（默认关）；说明文案明确与账号池可用数无关。
- 四个厂商（ChatGPT / OpenCode / MiniMax-cn / OpenDesign）排成一行紧凑小卡片，不显示账号数量；MiniMax 接力卡显示名固定为 `MiniMax-cn`。厂商 logo 从卡头移除，改为卡片右侧 3/4 位置的半透明背景水印（浅色 opacity 0.22 / 暗色 0.28，暗色下 OpenAI/OpenCode 换纯白版本），不挡下拉交互；水印用百分比定位而非 `transform` 居中，避免 SVG 合成发虚。
- 卡片宽度随当前选中模型/档位文本自适应（`relayCardWidthFor`，168–300px），长模型名不被截断；容器不足时按比例收缩，≤720px 改为纵向排列。
- 卡片使用 pointer 事件拖拽（不能用 HTML5 `draggable`：Tauri WebView 默认接管原生拖放，实机上 `dragstart/drop` 会被吞掉），拖到另一张卡片前半/后半即插入其前/后并保存顺序；拖动时生成跟随指针的浮层卡片，源卡片半透明、目标卡片显示插入侧边线。下拉框、输入框与连线按钮保持原生交互。
- 拖拽/连线交换先在本地立即更新 `relay.order`（不等后端、不进入全局 busy），再通过轻量命令串行保存最新顺序；保存失败回滚到最后一次确认顺序并显示错误。
- 改序不提升全局读取代次：进行中的账号刷新仍会应用账号等其它数据；只有改序前或保存落定前发起的旧顺序快照会被独立的 `relayOrderEpoch` 拦下（含保存完成后才返回的读取与 dashboard 动作响应），不会回退已保存顺序。
- 卡片之间用带箭头的连线连接；点击连线交换相邻两张卡片的顺序（键盘可达，也作为拖拽的无障碍替代）。
- 每个厂商的接力路由固定（ChatGPT `xlink-openai-chatgpt`、OpenCode 仅 `opencode-go`、MiniMax-CN `minimax-cn`、OpenDesign `xlink-opendesign`），不给路线下拉；旧状态里的 `opencode` Zen 接力目标在读取时自动归一到 `opencode-go`。
- 每个厂商的模型下拉与档位下拉都来自内核目录；档位必填（模型没有 `efforts` 时留空），默认项标 `defaultEffort`，无默认项时默认选第一个档位；没配模型的厂商显示「未配置，不参与接力」。
- 切换记录里显示 `relay-switched`：「A 额度用尽，已接力到 B」；任务结束复位不写切换记录。

## 8. 实施顺序

三个可独立发版的阶段：

1. **P0 broker 与配置**（无行为变化）：`relay` 状态字段、`next_relay_target` 纯函数、`handle_relay`、bridge 路由、`account_switch_set_relay`、单测。*验收*：纯函数穷举通过；现有自动切换行为不变。
2. **P1 步间接力**：插件 `request-finish` 接力分支与 `agent/status` 复位、握手目录、面板配置。*验收*：厂商 A 全部冷却后，下一步跑在 B 上，任务不中断。
3. **P2 步失败自动继续**：`agent/error` 兜底 + 实机验收。*验收*：A 在一步内耗尽时任务自动继续，不停在错误上。

## 9. 验收合同

- 环与判定：按 `order` 从当前之后取第一个已配置目标（不回绕）；D 之后 `all-visited`；与账号池暂停/冷却/冲突/可用数无关。
- 未配接力模型的厂商被跳过并记日志。
- 模型不在目录、档位不在列表、模型有档位列表但目标档位为空 → 跳过该厂商，不发请求，不静默降级。
- 账号池凭据冲突不影响接力；仅接力历史保存失败时返回 `state-untrusted`，保留原错误。
- 非额度错误（超时、5xx、401/403、用户取消）不接力。
- 每个厂商一个任务只进入一次；同一 agent 的两个并发 turn 不互相覆盖 `relaySet`。
- 用户手动选模型后不接力；任务结束时不切回。
- 任务结束（`idle`）且模型是接力设的 → 回到环首第一个已配置模型的厂商。
- 接力后同一会话继续，历史里别的厂商的 `replayState` 不导致 B 报错。
- 内齿轮行为不变：接力关闭时与现在完全一致。
- 桥不可用、握手未就绪、broker 不可达 → fail-open，保留原错误。
- 旧内核没有 `agent/status` 或目录 API → 接力不可用，UI 显示原因；内齿轮关闭时额度失败仍能接力。
- 测试只用隔离 HOME / 实例与桩桥，不碰真实账号数据。

## 10. 不做

- 不做任务切分或并行，接力是串行的。
- 不自动挑模型，不做能力探测（接力目标要支持工具调用由配置者保证）。
- 不改内核（步内换厂商需要内核支持 `retry` 携带新 selection）。
- 不回绕，不跨厂商换号（内齿轮不跨 provider）。

## 11. 风险与待定

- **P2 会新增一个续跑回合**。前一轮的额度错误仍留在工作台历史里。接力提示要求新模型从已有结果继续，插件不会再次提交原文或附件，但无法保证模型一定不会重复执行有副作用的操作。
- **接力通知**：已定为切换历史加 `relay-switched` 一行（「A 额度用尽，已接力到 B」）+ 内核日志；任务结束复位只写内核日志；不做系统通知。
- **2027-01-01 隔离验收**。Windows 上使用真实 DSH `0.4.1-alpha.1`、Web 工作台、本地模型端点和模拟账号桥。甲读取中文带空格的样本文件后遇到额度错误，乙收到一份原始指令和对应的工具结果，完成后复位到甲。两家连续耗尽时保留已尝试列表。401 不接力。请求中手动从 high 改为 max 后保留 max。真实厂商限额、真实凭据和桌面壳端到端尚未验收。
- **上下文窗口差异**：接力目标的窗口更小时由内核压缩处理，接力不介入；若压缩放不下，请求会失败并按 §3.4 归为非额度错误，不接力。
- **长会话**：任务结束复位依赖 `agent/status`；内核若改事件语义，按 §2 复核。

## 12. 落点清单

| 文件 | 改动 |
|---|---|
| `src-tauri/src/account_switch/state.rs` | `RelayConfig` / `RelayTarget` 结构 + `SwitchState.relay` |
| `src-tauri/src/account_switch/broker.rs` | `next_relay_target` 纯函数、`handle_relay`、`relay-switched` 记录 |
| `src-tauri/src/account_switch/cmd.rs` | `account_switch_set_relay`、`AccountSwitchDashboard.relay` |
| `src-tauri/src/plugins/builtin/bridge.rs` | `POST /v1/account-switch/relay` 路由 |
| `src-tauri/src/lib.rs` | 命令注册与 capability 白名单 |
| `src-tauri/permissions/app-commands.json` | `account_switch_set_relay` 白名单 |
| `plugins/account-switch/host/index.js` | 接力分支、目录校验、`agent/status` 复位、`agent/error` 兜底 |
| `plugins/account-switch/test/host.test.mjs` | 接力分支与 fail-open 的桩桥测试 |
| `ui/src/accounts/accounts.js` | `relay` 状态与 `setRelay` |
| `ui/src/accounts/AccountsPanel.vue` | 接力配置行、切换记录文案 |
| `ui/test/accountsPanel.test.js` | 接力配置与文案的断言 |
