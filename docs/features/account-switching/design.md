# AI 账号自动切换设计

日期：2026-12-24。状态：**设计稿，尚未实现**。实现前需在目标 DSH 内核版本上确认 `agent/request` / `agent/request-finish` hook 与 `ctx.credentials` 的实际接口；旧内核缺少 hook 时必须降级为手动切换。

本设计参考 Orca 当前的多账号热切换实现：保留它“只在确认限额后切号、按 provider 适配、账号顺序与暂停、冷却/手动操作边界、提交前复核”的设计；DSH 已有原生请求重试边界，因此不搬 Orca 的会话 journal 扫描、终端重启和额度预测。具体对照见 §2。

## 1. 范围与结论

首期只支持两个账号池：

- **ChatGPT**：`xlink-openai-chatgpt` OAuth 路线，复用现有 dsh-xlink OpenAI vault。
- **OpenCode**：DSH 的 `opencode` / `opencode-go` 路线，账号就是 workspace API Key。

明确不做：

- 不读取 Codex CLI 的 `~/.codex`、OpenCode CLI 的 `~/.local/share/opencode/auth.json` 或其他 CLI 凭据。
- 不跨 provider 回退（ChatGPT 失败后不会自动切到 OpenCode 模型），也不自动改模型。
- 不做余额轮询驱动的“看到用量高就提前换号”；自动切换只响应真实模型请求确认的 `QUOTA` 错误。
- 不把 Orca 的终端 agent 管理搬进 dsh-xlink；这里管理的是 dsh-xlink / DSH 的模型提供方账号。

核心结论：**壳侧负责账号、凭据、策略和持久化；DSH 内置插件只做请求前后的薄接线；不修改已安装内核代码。**

## 2. 参考的 Orca 实现与取舍

### 2.1 核对基线

核对对象：Orca `main`，提交 `40db7be68a`（2026-12-24）；远端为 `https://github.com/July-X/orca.git`（upstream：`https://github.com/stablyai/orca.git`）。以下 Orca 路径均为该仓库内的相对路径。

### 2.2 Orca 的产品行为和真实实现

1. **用户主动开启，手动切换与自动切换并存。** 设置页有 `Switch accounts automatically`（Beta，`automaticAccountSwitching` 默认 false，按运行 agent 的主机保存）。账号有拖动优先级、暂停参与自动切换；暂停账号仍可手动选择。手动选号或关闭开关会写 `automaticAccountSwitchFloors`，旧限额事件不能把选择抢回去。相关代码：`src/shared/settings/host-owned-settings.ts`、`src/renderer/src/components/settings/accounts/providers/AutomaticAccountSwitchingSetting.tsx`。
2. **限额来自现有恢复流程，不是余额轮询。** `src/main/native-chat/agent-session-wire/recovery/structured-agent-session-usage-limit-sweep.ts` 从会话恢复状态读出 `HostUsageLimitCut`；`createAccountSwitchController()` 的 `collect/apply` 只在 turn 结束、限额已确认后消费候选。聊天、终端、worker 的重启/续跑各自由 provider adapter 完成。
3. **provider 差异收在 adapter seam。** `src/main/providers/accounts/automatic-switch-adapter.ts` 定义 `AutomaticSwitchAdapter`：`after()`（允许切换的时间地板）、`idle()`、`stateKey()`（重复探测/状态变化判断）、`targetHold()`（目标账号是否仍不可用）、`hasOtherAccount()`、`switch()`；可选 `terminal`、`followHostMove`、`onwardAccount` 等处理续跑与账号失败后的下一跳。`src/main/runtime/agent-session/installation/automatic-switch-host-adapters.ts` 注册 Claude、Codex、Antigravity、OpenCode、OpenCode2、Devin；共享同一账号池的 agent 共用 adapter，controller 按 adapter 实例批量决策（`switchBatches`）。
4. **选择下一账号有明确优先级和状态。** Claude/Codex 走 `src/main/providers/accounts/automatic-account-switch.ts` → 同目录 `next-account-resolution.ts`：从当前账号之后按保存顺序循环（`accountsAfterInOrder`），跳过暂停、退出登录、冷却中、历史不能迁移、没有可用额度的账号；有新读数确认有额度的账号优先于 unknown。失败账号记录 `accountCooldowns`（没有具体 reset 时用 5 小时回退冷却，`DEFAULT_ACCOUNT_COOLDOWN_MS`），已处理事件写 `automaticAccountSwitchHandledCuts` 防重复触发。Antigravity 还按配额组记录 reset、`agy` 忙时延后、选择提交后回滚等特殊处理。
5. **提交前复核，失败回滚，拒绝并发重入。** `src/main/native-chat/agent-session-wire/recovery/structured-agent-session-account-switch-controller.ts` 通过 `commitAtCut` 按 session 串行；重新读当前 cut 并校验 fence、provider、lease、取消/休眠/被新 run 取代、设置变化等，然后再调用 adapter 的 commit。adapter 的 `select` 回调前会再次检查目标仍是最初状态；选择失败/超时/冲突时用 rollback recorder 恢复之前写入的冷却与 handled 标记。失败选择、未变的扫描有 1 分钟 / 5 分钟跳过缓存（`FAILURE_SKIP_MS` / `UNCHANGED_SKIP_MS`），不会每个 sweep 都打 provider。
6. **给用户解释为什么不切，并记录可观测结果。** adapter 返回 `moved` 或 `reasons`；controller/Orca note 把跳过原因写进当前会话，telemetry 记录切换尝试，其中主动取消/未继续等不会伪装成成功。

### 2.3 Orca 是怎么一步步开发出来的

Orca 不是一次写成一个大而全的“账号调度器”，而是先跑通再收紧边界：

- `eafe249170`（2026-12-03，`Add opt-in automatic account switching (#55258)`）先做默认关闭的最小闭环，只覆盖 Claude/Codex 的确认限额切换；
- `f696224dc2`（12-04）把 Claude/Codex/Antigravity 统一成冷却模型；
- `c998e5792e`（12-06）抽 `AutomaticSwitchAdapter` seam，之后新增 provider 不改 session sweep 核心；
- `8f9c7b64d1`（12-13）用同一 seam 扩到 OpenCode/Devin；12-15/16 再补 onward hop、账号归属、手动 floor、按终端独立限额、统一冷却 codec。

对应的场景测试主要在 `src/main/native-chat/agent-session-wire/host/testing/structured-agent-session-automatic-account-switch.test.ts`、`src/main/providers/accounts/automatic-account-switch.test.ts`、`src/main/providers/accounts/automatic-antigravity-account-switch.test.ts`。覆盖的关键场景包括：重启/Stop 后不重复触发、失败回滚与丢失竞态、并发 lease 更新和设置变化 supersede、“只通过 adapter 新增 provider 不改核心”、Antigravity 配额组/忙碌延后，以及“切换路径零网络请求/CLI 探测/凭据写入”的 ban-safety 测试。

### 2.4 本设计采用什么、替换什么

| Orca 的真实做法 | dsh-xlink 的采用方式 |
| --- | --- |
| 确认限额后才动作，额度读数不是触发器 | 相同；只认 DSH 实际模型请求返回的 `failure.code === "QUOTA"` |
| adapter seam 隔离 provider 差异 | 壳侧 broker 保留 ChatGPT/OpenCode 两个小 adapter；provider 差异不进入 DSH hook 插件 |
| 账号顺序、暂停、冷却、handled 去重、手动 floor | 全部采用；放在 `shell/<mode>/account-switch/state.json`，冷却先按 5 小时回退 |
| controller 串行提交、切前复核、失败回滚 | broker 按 provider 串行；attempt 快照 + floor + active 复核；ChatGPT vault 写操作纳入现有 `refresh_lock()` |
| 通过会话恢复流程重启 chat/终端/worker | **替换**：DSH 已有 `agent/request-finish` waterfall 和原生 retry；插件返回 `{ kind: "retry" }`，DSH 丢弃失败 attempt 后在同一 turn/step 重发，无需改内核或重启进程 |
| 从会话 journal 读 `HostUsageLimitCut`；per-session cut 状态机 | **不搬**：本设计用 DSH 的请求前后 hook + 一次 attempt 的账号快照 + broker 持久状态实现等价边界，代码少一层恢复协议 |
| 切换路径不发探测请求 | 同样作为硬约束和测试项，不为了找 reset 或验证 Key 发额外网络请求 |

本设计不复制 Orca 的 journal cut 解析、reader、终端 pane 迁移和 worker 重启；也不做跨 provider 回退。账号模型仍是本仓自己的：ChatGPT 用 OAuth vault，OpenCode 用 DSH 凭据引用。

## 3. dsh-xlink 的现实约束与可复用件

- **ChatGPT vault 已经是多账号结构**：[openai/vault.rs](../../../src-tauri/src/openai/vault.rs) 的 `Accounts` 已有 `entries: HashMap<sub, AccountTokens>` 和 `active`；当前 UI/命令只展示 active，而且 `openai_logout` 会清空全部账号。需要补的是列表、按账号移除/重登、切换 active，以及按实例的 active 覆盖，不是重写凭据库。
- **ChatGPT 令牌刷新是旋转式 refresh token**：[openai/refresh.rs](../../../src-tauri/src/openai/refresh.rs) 已用 `refresh_lock()` 串行化整个读-改-写周期。任何切号/改 active 也必须在这个锁内完成，否则并发刷新会把旧令牌写回。
- **ChatGPT 推理已经经壳侧 bridge**：[openai/bridge.rs](../../../src-tauri/src/openai/bridge.rs) 每个实例一个本地桥，插件 [openai-oauth/host/adapter.js](../../../plugins/openai-oauth/host/adapter.js) 把 `QUOTA` 翻成 DSH 的 `LlmError(code=QUOTA)`。目录缓存按 `sub` 分账号；切号后的 409 目录过期已有刷新重试。
- **OpenCode 的 Key 在 DSH 凭据层**：现有 profile 配置的 `apiKeyEnv` 指向 `OPENCODE_API_KEY` / `OPENCODE_GO_API_KEY`（或显式自定义引用）；[usage/credentials.rs](../../../src-tauri/src/usage/credentials.rs) 只读解析它们。shell 目前不写 DSH 凭据；[openai-keys/host/index.js](../../../plugins/openai-keys/host/index.js) 给出了用 `ctx.credentials.set` 接管一个固定引用并检查当前值的现成模式。
- **用量读数不能当触发器**：[usage/subscription_openai.rs](../../../src-tauri/src/usage/subscription_openai.rs) 已记录 ChatGPT OAuth 推理令牌查不了额度接口；[usage/subscription_opencode.rs](../../../src-tauri/src/usage/subscription_opencode.rs) 的百分比是整数且会滞后。它们只做展示。
- **DSH 原生重试边界可复用**：每次尝试前 `agent/request` 都会重新执行；`agent/request-finish` 监听 `RequestFinishPayload.reason`。失败尝试已记为 `assistant/attempt`，监听器返回 `{ kind: "retry" }` 后，DSH 会丢弃失败尝试、在同一个 turn/step 重发完整请求，半截输出不会进入模型上下文或工具分发。默认 `llm-retry` 普通策略不接管 `QUOTA`；切换插件只接管 `QUOTA`，其余错误继续交给 `llm-retry`。
- **多实例**：DSH 账号选择不能只写一个全局 active。OpenCode 的凭据本来就是实例/profile 级；ChatGPT 的 vault 共享 entries，但 active 选择需要按实例。

## 4. 总体结构

```text
管理面板「用量分析 → AI 账号」
        │ Tauri commands
        ▼
Rust account-switch broker（新模块）
  ├─ ChatGPT    复用 openai::vault 多账号；按 scope 选 active
  ├─ OpenCode   独立加密 vault；key 只经受控路径取出
  ├─ state.json enabled / order / paused / cooldowns / floors / activeByScope
  └─ 每实例 loopback bridge（127.0.0.1 随机端口 + 仅经子进程环境传入的令牌）
        ▲
        │ prepare / quotaHit
DSH 内置插件 xlink-account-switch（host）
  ├─ agent/request：记录本次尝试的账号；OpenCode 发送前同步 key 到 ctx.credentials
  └─ agent/request-finish：QUOTA → broker 选择 → 成功则返回 { kind: "retry" }
```

职责边界：

- **broker** 拥有账号列表、密钥、用户设置、排序/暂停、冷却、floor、当前 active、最近结果。所有写操作在 provider 级串行锁里；ChatGPT 操作另受 `refresh_lock()` 保护。
- **host 插件**不保存业务状态，不直接读系统钥匙串。它只从 bridge 取本实例的当前账号/待写入凭据，调 `ctx.credentials.set`，把 DSH hook 转成两个 broker 动作。bridge 不可用或响应不合规时 fail-open：不切换、不重试，保留 DSH 原错误。
- **壳 UI**不直接接触 DSH 凭据库；它调用 broker 的 Tauri 命令查看/管理账号。

## 5. 作用域和状态模型

`scope` 用 `dsh/<instanceId>`（或包含 profile 的实例键，和现有实例解析同一口径）。每个 scope 独立保存 active：

```text
SwitchState = {
  enabled: boolean,
  order: { chatgpt: accountId[], opencode: accountId[] },
  paused: { chatgpt: accountId[], opencode: accountId[] },
  cooldowns: { chatgpt: { accountId: untilMs }, opencode: { accountId: untilMs } },
  floors: { chatgpt: { scopeKey: atMs }, opencode: { scopeKey: atMs } },
  activeByScope: { scopeKey: { chatgpt?: accountId, opencode?: accountId } },
  lastResult?: { at, provider, scope, from?, to?, reason? }
}
```

- 状态文件：`shell/<mode>/account-switch/state.json`，原子写、容错读。只存非敏感元数据，不放 token/Key。
- ChatGPT 的 `Accounts.active` 保留为旧代码/默认回退；bridge 和 UI 按 scope 读 `activeByScope`，无覆盖时回退 `Accounts.active`。手动登录仍写入 vault，同时把该 scope 的 active 指向新账号并推进 floor。
- ChatGPT 账号 ID 用 vault 的 `sub`；OpenCode 账号 ID 用 vault 内生成的不透明 ID（不要拿 Key 本身作 ID 或写日志）。
- OpenCode 的 Key 存独立的加密文件（复用现有 XOV1 / AES-256-GCM / 系统钥匙串文件密钥做法）；DSH 的 `.credentials.yaml` 仍保存当前生效引用值，二者都不得进 state.json。

## 6. 一次自动切换的时序

1. 每个模型尝试开始时，插件在 `agent/request` 调 bridge `prepare(provider, scope)`，取得当前账号 `accountId`，并按 `(agent, turn, step)` 保存快照。
2. 对 OpenCode，`prepare` 同时返回该账号对应的 `apiKeyEnv` 引用及目标 Key（只在 revision 变化时取完整值）。插件在发送前调用 `ctx.credentials.set(ref, key)`，并用 `resolve` 验证引用已解析成目标 Key；不要求重启内核。
3. 上游返回真实额度错误。DSH 归一化 failure；插件只在 `reason.kind == "error"` 且 `failure.code == "QUOTA"`、且 `config.provider` 属于两个受管 provider 时处理。其他 code 直接 `next()`。
4. 插件调 bridge `quotaHit(provider, scope, failedAccountId, attemptStartedAt, attemptId)`。
5. broker 在 provider 锁内检查：设置已开启；该 scope 的当前 active；attempt 是否早于手动 floor；是否已处理过。
6. 如果 active 就是失败账号：把它标成冷却（有可靠 reset 时间就用，否则 `now + 5h`），按用户顺序循环选**当前账号之后**的下一个非 paused、非冷却、已登录、凭据存在的账号；持久化 active 后返回 `retry=true`。
7. 如果 active 已被另一个并发请求换走：不再冷却当前 active；在 attempt 不早于手动 floor 时允许本次失败请求在新 active 上重试一次；不额外切号。
8. 没有候选账号：返回 `retry=false` 和原因（`no-other-account` / `paused` / `coolingDown` / `notSignedIn` / `credential-conflict` 等），写 `lastResult`；原 `QUOTA` 错误照常呈现，不循环重试。
9. 插件只有拿到 `retry=true` 才返回 `{ kind: "retry" }`。下一轮 `agent/request` 重新 prepare；新账号失败则重复上述流程。每个失败账号先冷却，重试次数受可用账号数约束。

手动切号、关闭开关、外部修改凭据都把该 scope 的 `floor` 设置为当前时间并持久化。早于 floor 的失败 attempt 不触发自动切号；自动切换不能覆盖用户刚做出的选择。暂停只影响自动目标，用户仍可手动切到暂停账号。

## 7. Provider 适配

### ChatGPT

- 复用 [openai/vault.rs](../../../src-tauri/src/openai/vault.rs) 的 entries，不新增第二套 OAuth token 存储。
- 补命令：列出脱敏账号、切 active（scope 级）、按账号移除、单账号重登。现有 `openai_logout` 清空全部账号的行为保留为“全部退出”，不要拿它做单账号删除。
- 切 active/刷新/登录回写都在 `refresh_lock()` 内做完整的读-改-写；令牌不进状态文件、日志、bridge 响应中的非必要字段。
- [openai/bridge.rs](../../../src-tauri/src/openai/bridge.rs) 的 per-instance bridge 捕获 scope，按 scope active 取令牌；目录按 `sub` 缓存。切换后插件现有 409 逻辑刷新新账号目录；若新账号没有当前模型，显示模型错误，不悄悄换模型。
- ChatGPT OAuth 无法查订阅额度；首期不显示剩余额度，只显示当前账号、冷却到何时、上次切换原因。若用户另有 Codex 本地用量许可，现有用量读数保持原样。

### OpenCode

- 账号 = workspace API Key。新增账号时写进壳侧加密 vault；当前 DSH 凭据引用由 profile 的 `apiKeyEnv` 决定，默认是 `OPENCODE_API_KEY` / `OPENCODE_GO_API_KEY`。
- 只处理 `opencode` / `opencode-go` 两个已知路由（不按名字前缀猜自定义 route）。如果两个路由指向不同 Key，或凭据来源是环境变量/不可写，首期不自动切换并在 UI 写明原因，不能覆盖用户模型设置。
- 插件写入后实际 `resolve` 校验：若写入被环境变量覆盖、或引用值已不是 broker 上次写入的值，说明用户在模型设置里外部改过；调用 broker 标记 `credential-conflict`，暂停该 provider 的自动切号，绝不静默改回去。
- 用量接口按账号 Key 可查 5h/周/月三窗口，但只用于展示；触发仍只看真实请求返回的 `QUOTA`。

## 8. 壳-内核 bridge 与插件接线

沿用 [openai/bridge.rs](../../../src-tauri/src/openai/bridge.rs) 的本地桥模式，但做一个独立、总可为账户服务使用的 per-instance bridge（不要让 OpenCode 依赖 openai-oauth 插件是否启用）。bridge 只监听 `127.0.0.1:0`，令牌只经内核子进程环境传入；所有请求先验 Bearer 令牌。最小接口：

- `POST /v1/prepare` — 入参 `{ provider, scope, appliedRevision? }`；返回 `{ accountId, revision, credentialWrites? }`。`credentialWrites` 只包含当前 scope 的引用名和目标 Key，且仅在 revision 变化时返回。
- `POST /v1/quotaHit` — 入参 `{ provider, scope, failedAccountId, attemptStartedAt, attemptId }`；返回 `{ retry, activeAccountId?, reason? }`。

内置插件 `plugins/account-switch/`（host）：注册 `agent/request` 与 `agent/request-finish`，读取 bridge 环境；无 bridge、hook 不存在或请求格式不合规时直接放行原流程。插件不把 `beforeResend` 当作唯一切换点：下一轮 `agent/request` 会重新 prepare，仍可覆盖。

需要登记到 [scripts/prepare-builtin-plugins.mjs](../../../scripts/prepare-builtin-plugins.mjs) 和 [plugins/builtin/builtins.rs](../../../src-tauri/src/plugins/builtin/builtins.rs)，并在启动 DSH 时注入 bridge 的 URL/token/scope 环境变量。UI 命令接入 `src-tauri/src/lib.rs`、capability 白名单和前端 `shell/bridge.js`。新插件是否默认安装可沿用内置插件规则，但**自动切换开关默认关闭**。

## 9. UI 最小形态

放在现有管理面板「用量分析 → 套餐与工作台」中的一个「AI 账号」卡，不新增顶层导航：

- 全局（host-owned）开关：**自动切换账号（Beta）**，默认关闭；下面按 ChatGPT / OpenCode 分组。
- 每个账号行：脱敏身份/标签、当前实例 active 标记、暂停自动切换开关、状态（可用 / 冷却至… / 需要重新登录 / 凭据冲突）、手动「切换」、移除；拖拽调整顺序。
- 管理操作：ChatGPT 复用现有 `openai_authorize_start` 登录流程增加账号；OpenCode 提供只写输入框添加 Key，不展示明文。
- 不显示“剩余额度”的地方不要伪造：ChatGPT OAuth 无法查额度；OpenCode 读数可展示但明确不是切换触发器。
- 手动切换成功后写明「下一次模型请求生效」；OpenCode 的 DSH 凭据同步发生在下一次 `agent/request` 的 prepare 阶段。

## 10. 安全与一致性

- 不把 token/Key 写进日志、Tauri 事件、state.json 或错误信息；错误只给引用名/原因码。
- 写 ChatGPT vault、切 active、刷新 token 共用 `refresh_lock()`；OpenCode 引用写入在 provider 锁内串行，写完校验。
- bridge 只接受 loopback 和有效令牌；不新增对外监听端口。
- 不接管 `RATE_LIMIT`、超时、5xx、401/403、用户取消/停止；不重新登录；不跨 provider。
- 切换路径不做网络探测（不请求 balance、不请求模型列表、不试 Key）；失败来自实际模型请求。
- 手动 floor、暂停、关闭开关、外部凭据改动都必须立即影响后续决策；旧事件不可回滚用户选择。

## 11. 实施顺序与落点

1. **broker + ChatGPT 手动多账号**：新增 `src-tauri/src/account_switch/`（state 原子读写、按 scope active、ChatGPT vault 适配、OpenCode 加密 vault、bridge、Tauri 命令）；扩展 `openai/{vault,flow,refresh,bridge,cmd}.rs`；补 UI 账号列表/手动切换/排序/暂停。先验证不破坏现有登录、模型目录、令牌刷新。
2. **DSH hook 插件 + ChatGPT 自动切换**：新增 `plugins/account-switch/`；完成 `prepare` / `quotaHit`；确保 `agent/request-finish` 返回 retry 后不走 `llm-retry` 的 `QUOTA` 分支；补并发、partial output、无候选不重试测试。
3. **OpenCode 自动切换**：完成 OpenCode vault、`ctx.credentials` 同步、`credential-conflict` 检测；验证两个已知 route、环境变量来源和自定义 route 的拒绝/降级。
4. **收口**：更新 `docs/README.md` 和架构入口摘要，补运行时日志/诊断，做旧 DSH 内核版本降级检查与实机验收。

预计改动面：新增 `src-tauri/src/account_switch/` 和 `plugins/account-switch/`；修改 `src-tauri/src/openai/{vault,flow,refresh,bridge,cmd}.rs`、`src-tauri/src/usage/{credentials,subscription_openai,subscription_opencode}.rs`（只读展示接入 active 账号时）、`src-tauri/src/lib.rs`、capability 白名单、`scripts/prepare-builtin-plugins.mjs`、`src-tauri/src/plugins/builtin/builtins.rs`、`src-tauri/src/plugins/builtin/mod.rs`，以及管理面板用量页和前端桥。

## 12. 验收合同

至少覆盖：

- 两个账号：A 返回 `QUOTA` 后，同一 turn 只重试一次到 B，A 进入冷却并记 lastResult；B 成功时失败 attempt 的不完整输出不出现在会话表面，之前的工具调用不重放。
- 两个并发 fail 在同一 A：只切一次，不能把新 active B 冷却；后到的失败可在 B 重试。
- 没有可用账号 / 全部暂停 / 全部冷却：不返回 retry，保留原 `QUOTA` 错误，不无限循环。
- 手动切号、关闭开关或外部改 Key 之后，旧 attempt 不切回；手动切换到冷却账号可用。
- `RATE_LIMIT`、超时、5xx、401/403、用户取消不触发切号。
- OpenCode 的环境变量来源、不同 `apiKeyEnv` 两个 Key、写入被覆盖都进入明确原因，不静默覆盖。
- ChatGPT 多账号手动切换、刷新并发、单账号移除/重登、旧 vault 兼容；bridge 令牌无效时 401；状态文件损坏不静默清空账号。
- 旧 DSH 内核缺 hook / 缺 credentials 接口时，账号管理仍可读、自动切换明确不可用，回退原错误路径。
- 测试只用隔离 HOME/实例与桩上游/桩 DSH；真实账号验收必须用户明确提供测试账号，不能碰真实用户数据。

## 13. 未决风险

- 已核对的 `agent/request-finish` / `agent/request` 接口来自本机 DSH `0.4.0-alpha.1`；要确认支持窗口内每个内核版本都有等价 hook，否则按版本关闭自动切换。
- ChatGPT 的额度 reset 时间通常不在错误里，首期只能默认 5 小时冷却并要求手动切回；后续若拿到可靠 reset 时间再升级。
- OpenCode 的“配额耗尽”是否在所有返回形态都被 pi-ai 归为 `QUOTA` 需用真实/桩响应验证；未被归类的错误不会被误切。
- ChatGPT 切换账号后模型目录可能不同；目标账号没有当前模型时只会得到明确错误，首期不做自动跳模型/跳过到其他模型兼容的账号。
