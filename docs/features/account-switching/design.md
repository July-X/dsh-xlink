# AI 账号自动切换设计

日期：2026-12-24。状态：**已实现**（2026-12-25 更新）。自动切换依赖 DSH 内核的 `agent/request-finish` hook（已确认 `0.4.0-alpha.1` 提供，`0.3.0-rc.5` 不提供）。壳启动时扫描不可变内核包确认 hook 是否存在，再结合插件的 `agent/pre-step` 握手显示实例能力；缺少 hook 或 `ctx.credentials` 所需能力时降级为仅手动切换。

本设计参考 Orca 当前的多账号热切换实现：保留它“只在确认限额后切号、按 provider 适配、账号顺序与暂停、冷却/手动操作边界、提交前复核”的原则；DSH 已有原生请求重试边界，因此不搬 Orca 的会话 journal 扫描、终端重启和额度预测。具体对照见 §2，Orca 提交号与源码路径见附录 A。

## 1. 范围与结论

当前支持三个账号池（每个厂商最多配置 2 个账号，`MAX_ACCOUNTS_PER_PROVIDER = 2`）：

- **ChatGPT**：`xlink-openai-chatgpt` OAuth 路线，复用现有 dsh-xlink OpenAI vault。
- **OpenCode**：仅 DSH 的 `opencode-go` 路线（OpenCode Go 订阅），账号就是 workspace API Key。
- **MiniMax 国内站**：仅 DSH 内核的国内站路由 `minimax-cn`（`api.minimaxi.com/anthropic`，默认环境变量 `MINIMAX_CN_API_KEY`）；账号为国内站 Token Plan / 按量 API Key，独立加密 vault 与独立用量阈值配置。

明确不做：

- 不纳管 MiniMax 国际站 `minimax` / `minimax-en` 池，不接管 `minimax-2api` 等中转路由，也不改 mcode 内核；provider 路由只严格精确匹配 `minimax-cn` / `minimax_cn`，绝不按前缀或包含关系匹配 `minimax`。
- 不读取 Codex CLI 的 `~/.codex`、OpenCode CLI 的 `~/.local/share/opencode/auth.json` 或其他 CLI 凭据。
- 不跨 provider 回退（ChatGPT / OpenCode / MiniMax 彼此不回退），也不自动改模型。跨厂商接力见独立设计 [account-relay-design](../subscription/account-relay-design.md)（默认关闭，需单独开启并固定目标模型/档位）。
- 不做余额轮询驱动的“看到用量高就提前换号”；自动切换只响应真实模型请求确认的 `QUOTA` 错误，用量阈值仅在用户显式开启后按预检触发。
- 不把 Orca 的终端 agent 管理搬进 dsh-xlink；这里管理的是 dsh-xlink / DSH 的模型提供方账号。

核心结论：**壳侧负责账号、凭据、策略、全局 active 和持久化；DSH 内置插件只做能力握手、`agent/pre-step` 同步与 `agent/request-finish` 重试接线；不修改已安装内核代码。**

## 2. 参考的 Orca 实现与取舍

### 2.1 Orca 保留下来的核心原则

- **默认关闭、用户主动开启**：手动切号与自动切换并存；手动选号或关闭开关会推进时间地板（floor），旧限额事件不能把选择抢回去。
- **只在确认限额后动作**：额度读数只做展示，不作为切换触发器。
- **provider 差异收在 adapter seam**：账号池共享同一策略核心，provider 各自适配凭据和续跑方式。
- **明确的顺序、暂停、冷却与去重**：从当前账号之后循环选下一个可用账号；跳过暂停、退出登录、冷却中账号；失败账号写冷却（缺可靠 reset 时间时回退 5 小时）；已处理事件防重复触发。
- **串行提交、切前复核、失败回滚**：切换前重新校验状态、设置和并发更新，拒绝重入，失败时回滚。切换路径不发额外探测请求。

### 2.2 本设计采用什么、替换什么

| Orca 的真实做法 | dsh-xlink 的采用方式 |
| --- | --- |
| 确认限额后才动作，额度读数不是触发器 | 相同；只认 DSH 实际模型请求返回的 `failure.code === "QUOTA"` |
| adapter seam 隔离 provider 差异 | 壳侧 broker 保留 ChatGPT/OpenCode 两个小 adapter；provider 差异不进入 DSH hook 插件 |
| 账号顺序、暂停、冷却、handled 去重、手动 floor | 全部采用；放在 `shell/<mode>/account-switch/state.json`，冷却先按 5 小时回退 |
| controller 串行提交、切前复核、失败回滚 | broker 按 provider 串行，用 `startTime` 与 `activeChangedAt` 判定是否已被其他请求切换；ChatGPT vault 写操作纳入现有 `refresh_lock()` |
| 通过会话恢复流程重启 chat/终端/worker | **替换**：`agent/request-finish` 返回 `{ kind: "retry", beforeResend }`，DSH 丢弃失败 attempt 后在同一 turn/step 重发，无需改内核或重启进程 |
| 从会话 journal 读 `HostUsageLimitCut`；per-session cut 状态机 | **不搬**：本设计用 `agent/request-finish` + `activeChangedAt` + broker 持久状态实现等价边界，代码少一层恢复协议 |
| 切换路径不发探测请求 | 同样作为硬约束和测试项，不为了找 reset 或验证 Key 发额外网络请求 |

本设计不复制 Orca 的 journal cut 解析、reader、终端 pane 迁移和 worker 重启；也不做跨 provider 回退。账号模型仍是本仓自己的：ChatGPT 用 OAuth vault，OpenCode 用 DSH 凭据引用。

## 3. dsh-xlink 的现实约束与可复用件

- **ChatGPT vault 已经是多账号结构**：[openai/vault.rs](../../../src-tauri/src/openai/vault.rs) 的 `Accounts` 已有 `entries: HashMap<sub, AccountTokens>` 和 `active`；当前 UI/命令只展示 active，而且 `openai_logout` 会清空全部账号。需要补的是列表、按账号移除/重登、切换 active，不是重写凭据库。
- **ChatGPT 令牌刷新是旋转式 refresh token，且存在隐藏覆盖问题**：[openai/refresh.rs](../../../src-tauri/src/openai/refresh.rs) 已用 `refresh_lock()` 串行化整个读-改-写周期，但 `ensure_fresh_access` 目前只会刷新 `accounts.active` 并在回写时强制写入 `accounts.active = Some(sub)`。支持多账号前必须改为按传入 `sub` 刷新且不覆盖 `active`；任何切号/改 active 也必须在 `refresh_lock()` 内完成。
- **ChatGPT 推理路径已按全局 active 工作**：[openai/bridge.rs](../../../src-tauri/src/openai/bridge.rs) 的 `production_models_source` / `production_inference_source`、`catalog::load_catalog_with_cache` 和 `flow::account_view` 都读全局 active；首期采用全局 active 时这几处无需按实例改造。插件 [openai-oauth/host/adapter.js](../../../plugins/openai-oauth/host/adapter.js) 把 `QUOTA` 翻成 DSH 的 `LlmError(code=QUOTA)`；目录缓存按 `sub` 分账号，切号后的 409 目录过期已有刷新重试。
- **OpenCode 的 Key 在 DSH 凭据层**：现有 profile 配置的 `apiKeyEnv` 指向 `OPENCODE_API_KEY` / `OPENCODE_GO_API_KEY`（或显式自定义引用）；[usage/credentials.rs](../../../src-tauri/src/usage/credentials.rs) 只读解析它们。`dsh-llm-pi-ai` 每次请求都会通过 `ctx.credentials.resolve` 实时解析 `apiKeyEnv`，因此写入后下一次请求即生效。[openai-keys/host/index.js](../../../plugins/openai-keys/host/index.js) 给出了用 `ctx.credentials.describe` 查 `source` / `writable`、用 `ctx.credentials.set` 写入固定引用、并判断当前值是否仍由自己管理的现成模式。
- **用量读数不能当触发器**：[usage/subscription_openai.rs](../../../src-tauri/src/usage/subscription_openai.rs) 已记录 ChatGPT OAuth 推理令牌查不了额度接口；[usage/subscription_opencode.rs](../../../src-tauri/src/usage/subscription_opencode.rs) 的百分比是整数且会滞后。它们只做展示。
- **不用已弃用的 `agent/request`**：`dsh/docs/subsystems/llm-streaming.md` 已明确标注 `agent/request` 为 deprecated，本设计不使用它。
- **复用 `agent/request-finish` + `beforeResend`**：`RequestFinishPayload` 已自带 `agent`、`attemptId`、`config.provider`、`startTime`、`reason`、`retryPolicy`。监听器返回 `{ kind: "retry", beforeResend }` 后，DSH 会丢弃失败的 `assistant/attempt`、await `beforeResend`、再在同一 turn/step 重发完整请求，半截输出不会进入模型上下文或工具分发。注意内核**不**限制插件主动发起的重试次数，插件必须自己兜底。
- **与 `llm-retry` 的交互已核实（`dsh-llm-retry`）**：
  - `normal` 模式下，`QUOTA` 默认不在 `retryableCodes` 中，直接透传给 `next()`；
  - 若用户显式把 `QUOTA` 加进 `retryableCodes`，`llm-retry` 会先在原账号重试 `maxRetries` 次，用完再交给下游；
  - `always` 模式会先调用下游，下游返回 retry 就采用下游决定（若下游无候选账号返回不重试，则 `llm-retry` 仍会在原账号上无限退避重试）。
  因此无需特殊排序改造，只需为这三种策略补测试，并在 UI 提示 `always` 模式无候选时的行为。
- **旧内核缺少自动能力握手**：内置插件登记表 [builtins.rs](../../../src-tauri/src/plugins/builtin/builtins.rs) 没有内核版本门槛；在缺少 `agent/request-finish` 的旧内核（如 `0.3.0-rc.5`）上注册监听只会静默不触发，因此必须由插件启动时做能力握手。
- **多实例共享账号池**：每个 DSH 实例拥有独立的 `DSH_HOME` 和 DSH 凭据文件，但账号池与 active 为全局单例；一个实例触发限额切换后，全局 active 和冷却立即对所有实例生效，避免其他实例再撞一次已限额账号。

## 4. 总体结构

```text
管理面板「用量分析 → AI 账号」
        │ Tauri commands
        ▼
Rust account-switch broker（新模块）
  ├─ ChatGPT    复用 openai::vault 多账号（active 以 vault 为准）
  ├─ OpenCode   独立加密 vault（opencode-keys.bin，ID 前缀 oc-）；按版本与当前凭据指纹决定是否同步
  ├─ MiniMax-CN 独立加密 vault（minimax-cn-keys.bin，ID 前缀 mmcn-），与 OpenCode 故障隔离
  ├─ state.json enabled / usageGuard / minimaxCnUsageGuard / chatgptAliases / order / paused /
  │             cooldowns / opencodeActive / opencodeOwnedKeyHashes / opencodeConflict /
  │             minimaxCnActive / minimaxCnOwnedKeyHashes / minimaxCnConflict /
  │             revision / activeChangedAt / floors / lastResult
  └─ 复用内置插件共享 loopback bridge（127.0.0.1:0 + 按实例绑定 Bearer 令牌）
        ▲
        │ /v1/account-switch/{handshake,sync,quotaHit,usageGuard}
DSH 内置插件 xlink-account-switch（目录 plugins/account-switch/，host）
  ├─ 启动：POST /v1/account-switch/handshake 上报 hook 与 credentials 能力
  ├─ 启动：POST /v1/account-switch/handshake 上报 hook 与 credentials 能力
  ├─ agent/pre-step：OpenCode / MiniMax 国内站版本变化、引用指纹偏离或用量阈值命中时同步 Key 到 ctx.credentials
  └─ agent/request-finish：QUOTA → /v1/account-switch/quotaHit → retry + beforeResend(同步 Key)
```

职责边界：

- **broker** 拥有账号列表、密钥、用户设置、排序/暂停、冷却、floor、全局 active、`activeChangedAt`、已处理事件与最近结果。所有写操作在 provider 级串行锁里（固定全局锁序 ChatGPT → OpenCode → MiniMax-CN）；ChatGPT 写操作另受 `refresh_lock()` 保护。
- **host 插件**（`xlink-account-switch`）不保存业务状态，不直接读系统钥匙串。它只在启动时上报能力，在 `agent/pre-step` 和 `beforeResend` 里按账号池同步 OpenCode / MiniMax 国内站 Key，在 `agent/request-finish` 里转发 `quotaHit` 并维护每步重试上限兜底；`appliedRevision` 按账号池隔离保存。bridge 不可用或响应不合规时 fail-open：不切换、不重试，保留 DSH 原错误。
- **壳 UI**不直接接触 DSH 凭据库；它调用 broker 的 Tauri 命令查看/管理账号及各实例的握手能力状态。

## 5. 状态模型

每个 provider 只有一个全局 active，不再按实例维护 active 或 floor：

```text
SwitchState（state.json，字段按 camelCase 序列化；全部新增字段带 serde(default) 做零迁移兼容） = {
  enabled: boolean,
  autoSwitchExplicit: boolean, // 本壳是否手动切换过全局开关；旧状态缺省 false，仅用于一次性跨壳迁移
  order: { chatgpt: accountId[], opencode: accountId[], minimaxCn: accountId[] },
  paused: { chatgpt: accountId[], opencode: accountId[], minimaxCn: accountId[] },
  cooldowns: { chatgpt: { accountId: untilMs }, opencode: { accountId: untilMs }, minimaxCn: { accountId: untilMs } },
  opencodeActive?: accountId,
  opencodeOwnedKeyHashes: sha256Hex[], // 已纳管 / 已移除 Key 指纹，最多 64 个
  opencodeConflict?: string,
  minimaxCnActive?: accountId,
  minimaxCnOwnedKeyHashes: sha256Hex[], // MiniMax 国内站独立指纹集合，最多 64 个
  minimaxCnConflict?: string,
  activeChangedAt: { chatgpt?: atMs, opencode?: atMs, minimaxCn?: atMs },
  floors: { chatgpt?: atMs, opencode?: atMs, minimaxCn?: atMs },
  revision: number, // 账号切换状态版本号，同步与任何 API Key 池切换时递增
  usageGuard: { enabled, fiveHourPercent, sevenDayPercent }, // OpenCode 专用，默认关闭，阈值默认 80
  minimaxCnUsageGuard: { enabled, fiveHourPercent, sevenDayPercent }, // MiniMax 国内站专用，与 OpenCode 独立
  opencodeUsageGuardHold?: accountId, // 用量阈值换号后「用到用完再换」的账号
  minimaxCnUsageGuardHold?: accountId,
  chatgptAliases: { [sub]: string }, // 仅用户起的显示名；API Key 池别名在 vault label
  lastResult?: { at, provider, instance?, from?, to?, reason }
}
```

- 状态文件：`shell/<mode>/account-switch/state.json`，原子写、容错读。只存非敏感元数据，不放 token/Key。dev / release 状态独立；当前壳从未手动切换过全局开关（旧状态无 `autoSwitchExplicit` 且没有全局关闭写出的统一 floor）时，首次读取状态会一次性继承另一壳 `enabled: true` 的偏好并标记 `autoSwitchExplicit`，避免切版本后要重新开启。
- **OpenCode 与 MiniMax 国内站的配置完全独立**：各自有 `order / paused / cooldowns / floors / activeChangedAt / active / ownedKeyHashes / conflict` 与 `usageGuard / minimaxCnUsageGuard`；一方的阈值、开关、冲突、冷却或 vault 读取失败不影响另一方。旧 `state.json` 缺少 `minimaxCn*` 字段时按默认值加载。
- 配额切换写状态失败时，该次请求不重试，重复事件仍去重。若回读确认替换已完成，按磁盘上的账号和版本通知界面。否则密钥池维持旧账号，ChatGPT 在原锁内恢复凭据库中的旧账号，不发布切换事件或冷却。恢复也失败时另报 `rollbackError`，回读实际账号（不可读则另报 `readError`），通知界面刷新，并在进程内保留变更时间，避免在途请求误冷却新账号。
- **ChatGPT active 以 vault 的 `Accounts.active` 为唯一真相**，所有修改在 `refresh_lock()` 内完成，`state` 只持久化 API Key 池（OpenCode / MiniMax-CN）的 active。`activeChangedAt.chatgpt` 在每次切号（手动或自动）后更新。
- **`handled` 不进入 `state.json`**：它保存在壳进程内存的 `RuntimeState` 中，是有上限（512）的 LRU，键为 `instanceId + 重启代次 + attemptId`，并与实例能力表、代次表同处运行时状态。实例重启时推进该实例的重启代次并清掉它的 `handled` 记录；等待 provider 锁后再次核对代次与能力，旧代事件直接中止，不继承已处理状态。
- 账号 ID：ChatGPT 用 vault 的 `sub`；OpenCode 用 vault 内生成的不透明 ID（前缀 `oc-`）；MiniMax-CN 用独立 vault 生成的不透明 ID（前缀 `mmcn-`）；绝不拿 Key 本身作 ID 或写日志。
- 两个 API Key 池各存独立加密文件（复用现有 XOV1 / AES-256-GCM / 系统钥匙串文件密钥做法）：OpenCode 为 `shell/<mode>/account-switch/opencode-keys.bin`，MiniMax-CN 为 `shell/<mode>/account-switch/minimax-cn-keys.bin`；单库损坏或读取失败只显示在对应分区，不拖垮 ChatGPT / 另一 Key 池。DSH 的凭据文件仍保存当前生效引用值，二者都不得进 `state.json`。

## 6. 一次自动切换的时序

1. **能力握手**：插件启动时调 `POST /v1/account-switch/handshake`，上报 `{ protocol, instance, hooks: { preStep }, credentials: { describe, set, resolve, unset } }`。`requestFinish` 由壳扫描内核包登记；broker 合并两者记录该实例的能力。凭据服务晚于插件激活或重载时，插件通过 `ctx.inject(['credentials'], …)` 重发握手并更新缓存结果；同实例握手串行发送，轮到发送时读取最新能力。握手失败，或 OpenCode / MiniMax 国内站尚未就绪但本地已具备四个凭据方法时，限额事件会触发补握手，兼容缺少 `ctx.inject` 的宿主。缺 `requestFinish`（或 API Key 池缺 `credentials` 能力）时，UI 显示自动切换不可用。
2. **`agent/pre-step` 同步（OpenCode 与 MiniMax 国内站）**：同实例的预同步和重发前强制同步共用串行队列，每次重新读取当前凭据。插件从配置表 `KEY_POOLS` 管理两个 API Key 池（`opencode`：仅 `opencode-go`；`minimax_cn`：`minimax-cn`），先从 DSH 的 `llm` 与 `settings` 服务读取当前实例该池路由实际声明的 `apiKeyEnv`（内置路由 profile 已配置但未显式写 `apiKeyEnv` 且 `nativeAuth.env` 只有一个唯一默认 env 时才安全回退该默认 env，不猜测自定义路由），再调 `POST /v1/account-switch/sync`，传 `{ provider, instance, appliedRevision, refs, fingerprints }`。`appliedRevision` 在插件内按账号池隔离保存，防止两池相互覆盖同步版本。`fingerprints` 是各引用当前非空值（trim 后）的 SHA-256，用于校验归属与当前账号。仅当 revision 未变且所有引用都匹配当前账号时跳过写入；其余通过归属校验的情况返回 `{ revision, writes?: [{ ref, key }] }` 或移除后的 `clears`。插件先校验所有 `describe`（必须可写；已配置时来源只能是 `file`）并复核当前值指纹，再逐个 `set`、`resolve`；任一步失败会恢复已写入的引用并上报 `credential-conflict`。
2b. **用量阈值提前切换（默认关闭，OpenCode 与 MiniMax-CN 各自独立）**：每次 `pre-step` 在同步凭据前循环调 `POST /v1/account-switch/usageGuard`（传当前 provider 路由），每次最多切换一个账号，直到没有命中；随后再同步最终 active 的 Key。只有全局自动切换与**该 provider 自己**的用量阈值开关都开启时生效；OpenCode 使用 `usageGuard`，MiniMax 国内站使用 `minimaxCnUsageGuard`，阈值互不共用。比较各 provider 返回的 5h 与周窗口**已用**百分比（`100 - remaining_percent`；OpenCode 为 `5h` / `7d`，MiniMax 为 `5h` / `weekly`，`unlimited` 周层自动跳过），默认阈值均为 80%，不做 `1mo`。当前号命中阈值后按量选号：读候选号（未暂停、未冷却、有指纹）的用量，换到**最紧窗口剩余最多**且比当前号剩余更多的那个；没有更好的候选就保持当前号且不冷却它。换过去的号记为该 provider 的「用到用完再换」账号（`opencodeUsageGuardHold` / `minimaxCnUsageGuardHold`），不再按阈值提前换，一直用到额度用尽命中 `QUOTA` 再换下一个；手动换号、切换全局开关或该 provider 的用量开关会清空这个标记。OpenCode 复用 `subscription_opencode::fetch`；MiniMax 复用 `subscription::fetch_minimax` 查询国内站 Token Plan 5h / weekly 剩余额度。用量按 Key 指纹在内存缓存 60 秒；查询失败或无可靠读数也在 60 秒内不重复查询、不切换，不拿过期旧读数猜；按量 Key 查询失败走现有 60 秒失败缓存静默降级（不切号、不报错阻塞）。旧账号冷却到命中窗口中较晚的重置时刻（缺失时 5h/周 各自回退）。成功后更新对应 provider 的 `activeChangedAt` / `revision` / `lastResult`（`usage-threshold-switched`）；`QUOTA` 切换与重试兜底不变。
3. **捕获真实限额错误**：插件在 `agent/request-finish` 处理 `reason.kind === "error"` 且 `failure.code` 为 `QUOTA` 或 `RATE_LIMIT`、`config.provider` 属于受管 provider（`xlink-openai-chatgpt`、`opencode-go`、`minimax-cn`）的情况；其余全部直接 `next()`。`RATE_LIMIT` 也要接管，因为 MiniMax 等把套餐额度用尽报成 429 `rate_limit_error`，DSH 内核只按英文额度措辞与 429 归类，不会给出 `QUOTA`。
4. **上报限额**：插件调 `POST /v1/account-switch/quotaHit`，传 `{ provider, instance, attemptId, startTime, rateLimited? }`。带 `rateLimited` 时 broker 先读当前号用量（仅 API Key 池）：任一可靠窗口已用 ≥98% 才放行换号，并把该窗口的重置时刻作为冷却到期时间；读数不可用、剩余超过 2% 或没有用量读数的池直接返回 `retry=false`（`usage-unavailable` / `rate-limit-not-exhausted` / `rate-limit-unverified`），不冷却、不换号，避免临时限流误冷却账号。
   仅 MiniMax 国内站：429 正文写明「用量上限 / 用量达到上限 / 余额不足」（2067 / 2056 / 1008）时插件带 `quotaExhausted?`，其他账号池不带、仍一律按上面的读数门槛（这条措辞判断只对 MiniMax 成立，不能推广到别的厂商）。用量读数会滞后于限流判定（额度刚用尽时读数常还不到 98%，接口也可能读不到），所以带标记时读数只用来定冷却到期时间，读不到或未达门槛也放行换号（冷却回退默认 5 小时）。插件放弃换号的每个分支（握手未就绪、模型配置不可用、broker 不可达、broker 返回原因）都写一行内核日志，下一次不用再猜。
5. **broker 在 provider 锁内决策**：
   - 握手、同步和限额事件都必须匹配桥绑定的实例。握手按服务返回可用性，ChatGPT 要求请求结束钩子和成功握手，OpenCode 还要求 pre-step 与完整凭据接口。插件只上报已就绪服务，壳再按实例核验。
   - 自动切换已关闭 / 该实例缺少必需能力 / `startTime < floor` / `(instance, attemptId)` 已在 `handled` 中 → 返回 `retry=false`；
   - 壳为每个实例维护重启代次。限额事件先取 provider 锁，ChatGPT 再取 `refresh_lock`。读完钥匙串和凭据库后才取运行时锁，复验代次、能力和去重状态，再取状态锁提交。ChatGPT 复用已加载的密钥和账号，释放全部锁后广播变更。旧代事件立即中止，不写冷却、active 或 `lastResult`；
   - `startTime <= activeChangedAt`（说明该请求发出后 active 已被其他并发或手动操作换走）→ 不冷却当前 active，返回 `retry=true` 让本次失败请求在新 active 上重试；
   - 否则将当前 active 标为冷却（有可靠 reset 时间就用，否则 `now + 5h`），按用户顺序循环选**当前账号之后**的下一个非 paused、非冷却、已登录、凭据存在的账号；持久化新 active 与 `activeChangedAt = now`，记 `handled` 和 `lastResult`，返回 `retry=true`；
   - 没有候选账号 → 返回 `retry=false` 及原因（`no-other-account` / `paused` / `coolingDown` / `notSignedIn` / `credential-conflict` 等），写 `lastResult`，保留原 `QUOTA` 错误。
6. **返回重试**：插件只有拿到 `retry=true` 才返回 `{ kind: "retry", beforeResend }`。
   - **OpenCode / MiniMax-CN**：`beforeResend` 强制执行第 2 步的 `sync` + `describe` / `set` / `resolve` 校验；若接口失败、没有写入或校验失败则抛错/中止重试，绝不拿旧 Key 重发。
   - **ChatGPT**：`beforeResend` 为空（下一次推理时壳侧 bridge 直接按 vault `active` 取新账号令牌）。
7. **次数边界与可接受竞态**：正常情况下每次失败要么冷却一个账号、要么被 `activeChangedAt` 吸收，重试次数自然受账号数约束。插件另维护按 `(agent, turn, step)` 的兜底计数器，重试次数超过当前账号总数时不再返回 `retry`。若手动切号恰好落在 `startTime` 与 bridge 实际取令牌之间，可能多触发一次重试，影响有界、可接受。

手动切号、关闭开关、外部修改凭据都会把对应 provider 的 `floor` 设为当前时间并持久化。早于 `floor` 的失败 attempt 不触发自动切号；自动切换不能覆盖用户刚做出的选择。暂停只影响自动目标，用户仍可手动切到暂停账号。

## 7. Provider 适配

### ChatGPT

- 复用 [openai/vault.rs](../../../src-tauri/src/openai/vault.rs) 的 entries，不新增第二套 OAuth token 存储。
- 补命令：列出脱敏账号、切全局 active、按账号移除、单账号重登。现有 `openai_logout` 清空全部账号的行为保留为“全部退出”，不要拿它做单账号删除。三个入口都在退出前显示账号数量，并把确认的数量作为 `expectedAccountCount` 传给 `openai_logout`；后端在 provider 锁与 `refresh_lock` 内、清空前核对数量，不一致就拒绝且不取消正在进行的登录。已有凭据库缺密钥时拒绝退出，不创建新密钥。数量匹配且清空落盘成功（或库本就不存在）后才在锁内取消登录，随后尝试吊销远端授权。
- 修改 [openai/refresh.rs](../../../src-tauri/src/openai/refresh.rs) 的 `ensure_fresh_access`，支持按传入 `sub` 刷新且**不回写覆盖 `accounts.active`**；切 active、刷新、登录回写都在 `refresh_lock()` 内做完整的读-改-写。令牌不进状态文件、日志或不必要的 bridge 响应字段。
- ChatGPT 账号别名只存 `state.chatgptAliases`（按 `sub`，脱敏邮箱仍用于识别）；移除/全部退出时清掉对应别名。OpenCode 别名复用 vault 中的 `label`，留空恢复为脱敏 Key 尾号。
- [openai/bridge.rs](../../../src-tauri/src/openai/bridge.rs) 的推理源按 vault `active` 取令牌；目录按 `sub` 缓存。切换后插件现有 409 逻辑刷新新账号目录；若新账号没有当前模型，显示模型错误，不悄悄换模型。
- ChatGPT OAuth 无法查订阅额度；首期不显示剩余额度，只显示当前账号、冷却到何时、上次切换原因。若用户另有 Codex 本地用量许可，现有用量读数保持原样。

### OpenCode

- 账号 = workspace API Key，存壳侧加密 vault（统一 UI、跨实例共享账号池）。只对接 OpenCode Go 订阅：每次同步都从当前实例的 DSH 模型配置读取 `opencode-go` 实际声明的 `apiKeyEnv`；不写死的默认引用，自定义引用同样支持。
- **首次接管**：升级后首次读取账号状态时，若某个 Key 池的加密 vault 为空，且当前模式任一注册实例的 DSH 当前凭据存在、指纹不在用户已移除记录（`ownedKeyHashes`）中，壳会自动把当前工作台 Key 纳管为首个账号（不覆盖工作台原有凭据），无需再次手动导入。若 vault 已有账号但当前凭据不在池中，或该 Key 曾被用户主动移除，UI 仍提示手动导入，不静默覆盖用户原有 Key；“导入当前 Key”会导入所有尚未纳管的实例 Key。添加首个账号时若已有不同的未纳管 Key，不自动设为 active。
- 只处理 `opencode-go` 这个已知路由（不按名字前缀猜自定义 route）；`opencode`（Zen）不纳管、不同步、不清凭据。
- 用 `ctx.credentials.describe(ref)` 判断 `source` 与 `writable`：已配置但来源不是 `file`（含环境变量与 `.env`）或不可写时上报 `credential-conflict` 并暂停该 provider 的自动切号。
- 写入前把当前值的 SHA-256 发给壳；只有空值、池内已有 Key、或历史已管理的 Key 才允许覆盖。写入后用 `resolve(ref)` 校验生效；若写入被覆盖、或当前值已变，报 `credential-conflict`，绝不静默改回去。移除最后一个账号时，壳只对仍匹配历史管理指纹的引用返回 `clears`，插件用 `unset` 清理，不碰未纳管 Key。
- 用量接口按账号 Key 可查 5h/周/月三窗口。默认只展示；开启 OpenCode 自己的用量阈值后只用 5h/7d 已用百分比做提前切换，查询失败仍保留真实请求返回的 `QUOTA` 兜底。

### MiniMax 国内站（minimax-cn，仅 DSH 内核）

- 只接管 DSH 的 `minimax-cn` 路由与默认凭据引用 `MINIMAX_CN_API_KEY`（profile 显式声明的 `apiKeyEnv` 优先；内置路由已配置且 `nativeAuth.env` 恰好只有一个默认 env 时才回退该默认名，自定义路由不猜）。`Provider::from_route` 严格精确匹配 `minimax-cn` / `minimax_cn`，`minimax`、`minimax-en`、`minimax-2api` 等一律不纳管；不改 mcode 内核对国际站的逻辑。
- 账号 = 国内站 Token Plan 订阅 Key 或按量 API Key，存独立加密 vault `shell/<mode>/account-switch/minimax-cn-keys.bin`（ID 前缀 `mmcn-`），与 OpenCode vault 故障隔离；同步流程复用通用的 API Key 池同步（SHA-256 指纹校验、ownedKeyHashes 上限 64、多引用一致性、`writes` / `clears`、冲突暂停、floor 推进），但 active / 冲突 / 冷却 / 顺序 / 用量配置全部独立。
- 用量阈值独立配置 `minimaxCnUsageGuard`（默认关闭、阈值默认 80）：复用 `src-tauri/src/usage/subscription.rs` 的 `fetch_minimax` 查询国内站 Token Plan 5h / weekly 剩余额度；`unlimited` 周层自动跳过；按量 Key 查询失败走 60 秒失败缓存静默降级，不切号、不报错阻塞真实请求，仍由 `QUOTA` 兜底。
- DSH 凭据引用由插件在 `agent/pre-step` / `beforeResend` 按同一套 `describe` / `set` / `resolve` 归属校验写入；桥路由复用现有 `/v1/account-switch/*`，不新增端点。
- UI 与 OpenCode 共用数据驱动账号卡模板，但拥有独立卡片、独立用量保护开关与 5h/周阈值（提示「MiniMax Token Plan 5h / 周限额，按量 Key 自动跳过」）。

### OpenDesign（opendesign，`xlink-opendesign` 路由）

- 首次迁移保留旧 home 中自定义的显示名、模型清单与其他路由配置。若 profile 已有该路由，以实例设置为准。仅在 profile 成功就位后清理旧行。2027-01-01 在 Windows 隔离 DSH `0.4.1-alpha.1` 的模型设置里修改一个模型 ID、删除另一个，重启后目录由 64 项变为 63 项，修改和删除均保留。模型端点和凭据为本地测试配置。
- 账号 = 一个 OpenDesign 订阅工作区；推理 Key（`sk-amr-…`）与 Control Key（`vela_ctrl_…`）+ workspace 一起保存在独立加密 vault `shell/<mode>/account-switch/opendesign-keys.bin`（ID 前缀 `od-`）。添加账号只走「连接 OpenDesign」的 vela 设备码登录：成功后响应顶层同时返回两把 Key，壳解析当前工作区并落盘；同一 workspace 再登录会更新已有账号，不再新增。
- 只把推理 Key 同步到 DSH 凭据引用 `OPENDESIGN_API_KEY`（模型路由 `xlink-opendesign` 由内核 `dsh-llm-pi-ai/provider` 自定义 provider 行声明，壳在 `prepare_instance` 写入实例 profile 的 `cordis.patch.yml`，这样模型设置页可以编辑/移除模型；旧版落在 home patch 的受管行启动时自动迁出）；Control Key 永不下发到模型凭据层。`key_account_add` / 导入当前 Key 不接受 OpenDesign，避免只有推理 Key 的半配置账号。
- 额度查询/用量阈值/429 确认走 Control Key + workspace 的控制面只读 GET（preflight），不走模型 Key；control key 缺失或查询失败时保留原账号，仍由真实 `QUOTA` 兜底。Go 有 5h/7d 窗口，Plus 及以上只有 7d，缺席窗口自动跳过。
- 每厂商最多 2 个账号；切换/暂停/冷却/顺序与 OpenCode 共用同一套状态字段（独立的 `opendesignActive` / `opendesignUsageGuard` 等）。`relay` 配置键为 `opendesign`，默认路由 `xlink-opendesign`。

## 8. 壳-内核 bridge 与插件接线

复用 [plugins/builtin/bridge.rs](../../../src-tauri/src/plugins/builtin/bridge.rs) 的内置插件共享回环桥，不为账号切换单独起桥，也不依赖 openai-oauth 插件是否启用。每个内核实例起一代只监听 `127.0.0.1:0` 的共享桥（作用域键为 `family:instance`）；所有请求先校验 Bearer 令牌，令牌与地址经内核子进程环境变量 `DSH_XLINK_BUILTIN_BRIDGE_URL` / `DSH_XLINK_BUILTIN_BRIDGE_TOKEN` 传入，实例标识经 `XLINK_ACCOUNT_SWITCH_INSTANCE` 传入。壳还会把同一份地址与令牌以 0600 权限写入各已物化插件根目录的 `.xlink-bridge.json`（当前只写给自带 `adapter/update.mjs` 的物化插件），桥换代时按令牌归属清理；令牌不写入 `state.json`。所有账号切换路由的 handler 都会在桥作用域内校验 `req.instance == bridge scope`，不匹配时返回 `instance_mismatch` / `instance-mismatch`。最小接口：

- `POST /v1/account-switch/handshake` — 入参 `{ protocol, instance, hooks: { preStep }, credentials: { describe, set, resolve, unset } }`；返回 `{ ok, protocol, chatgpt, opencode, minimaxCn }`。
- `POST /v1/account-switch/sync` — 入参 `{ provider, instance, appliedRevision?, refs, fingerprints }`；`provider` 受管值包括 `opencode-go` 与严格匹配的 `minimax-cn` / `minimax_cn`（ChatGPT 返回 `revision: 0`）；返回 `{ revision, accountCount, writes?, clears?, conflict?, conflictDetail? }`。`writes` 仅在版本变化、强制同步或引用指纹不匹配当前 active 并通过归属校验时返回；`clears` 仅用于清理移除后仍属于已管理指纹的引用。两个 Key 池各自读取自己的 vault 与状态字段。
- `POST /v1/account-switch/quotaHit` — 入参 `{ provider, instance, attemptId, startTime }`；`provider` 可为 `xlink-openai-chatgpt`、`opencode-go`、`minimax-cn` / `minimax_cn`；返回 `{ retry, activeAccountId?, revision?, accountCount?, reason? }`。
- `POST /v1/account-switch/usageGuard` — 入参 `{ provider: "opencode-go" | "minimax-cn" | "minimax_cn", instance }`；按 provider 读取各自独立的用量保护配置并调用对应额度查询，每次最多判断并切换一个账号，返回 `{ switched, activeAccountId?, revision?, reason? }`。

内置插件目录为 `plugins/account-switch/`，登记名为 `xlink-account-switch`（host）：启动时上报能力，注册 `agent/pre-step` 与 `agent/request-finish`，从上述环境变量读取共享桥地址、令牌与实例标识；无 bridge、hook 不存在或请求格式不合规时直接放行原流程。

需要登记到 [scripts/prepare-builtin-plugins.mjs](../../../scripts/prepare-builtin-plugins.mjs) 和 [plugins/builtin/builtins.rs](../../../src-tauri/src/plugins/builtin/builtins.rs)，并在启动内核时复用 `plugins::builtin::bridge::launch` 注入 URL/token/instance 环境变量。UI 命令接入 [src-tauri/src/lib.rs](../../../src-tauri/src/lib.rs)、capability 白名单和前端 [ui/src/shell/bridge.js](../../../ui/src/shell/bridge.js)。**自动切换开关默认关闭**。

## 9. UI 最小形态

放在现有管理面板「用量分析 → AI 账号」页签，不新增顶层导航：

- 账号库读取失败时仅在对应分区显示原因，暂停添加和导入，其他分区仍可使用。恢复后点击“刷新”重新读取。
- 每个账号池最多新增/导入 2 个账号（`MAX_ACCOUNTS_PER_PROVIDER = 2`）；达到上限时 UI 禁用添加按钮并提示，后端同样校验。已有历史数据若超过 2 个账号仍可正常轮询与移除，直至低于上限后再新增。
- 全局（host-owned）开关：**自动切换账号（Beta）**，默认关闭；旁边显示各运行中实例的握手能力状态（自动切换可用 / 当前内核不支持）。下面按 ChatGPT / OpenCode / MiniMax（国内站）分组。
- 「按用量提前切换」关闭时只显示该行开关与说明，5h / 周阈值输入默认隐藏；用户开启该厂商的用量保护后才渲染阈值输入（全局自动切换未开启时仍提示「需先开启上方自动切换」）。
- OpenCode 与 MiniMax（国内站）账号卡由数据驱动的 `KEY_SECTIONS` 复用同一套卡片 / 告警条 / 列表 / 操作栏模板；每张卡片内各有独立的「按用量提前切换」开关与 5h / 周已用阈值（默认 80%），互不干扰。MiniMax 卡提示「MiniMax Token Plan 5h / 周限额，按量 Key 自动跳过」；任一窗口达到该 provider 自己的阈值就在下一次对应请求前换号。
- 厂商账号区采用紧凑卡片模式：ChatGPT / OpenCode / MiniMax 国内站 / OpenDesign 在宽屏下排成两列卡片网格（窗口 ≤1240px 退回单列）；下方账号卡只保留卡头小 logo，不再叠加半透明背景水印（品牌水印只用于上方接力卡片）；每张卡内的账号条目也各自是一张小卡片。
- 每个账号行：脱敏身份/标签、全局 active 标记、暂停自动切换开关、状态（可用 / 冷却至… / 需要重新登录 / 凭据冲突）、手动「切换」、移除；拖拽调整顺序。
- 全局开关关闭时行内「自动」开关显示为关且禁用，悬停提示「需先开启上方自动切换」；开启后恢复各账号自己的暂停状态。
- ChatGPT 与各 API Key 池每行都可编辑别名（最多 40 字，留空恢复默认显示）；ChatGPT 有别名时仍显示脱敏邮箱作为副标题。
- 管理操作：ChatGPT 复用现有 `openai_authorize_start` 登录流程增加账号；OpenCode / MiniMax 提供动态标题、说明与占位符的同一只写输入弹窗添加 Key，不展示明文；首次接管提示见 §7。后端提供通用 `key_account_{add,switch,remove,import_current}`（按 `provider` 参数区分 `opencode` / `minimax_cn`）并保留旧 `opencode_account_*` 薄委托兼容；`account_switch_set_usage_guard` 与 `account_switch_clear_conflict` 增加可选 `provider` 参数（缺省 `opencode`）。单库读取异常只在对应分区显示，不影响其他分区。
- 文案提示：在 `llm-retry` 的 `always` 模式下，若已无可用候选账号，内核仍会在原账号上退避重试。
- 不显示“剩余额度”的地方不要伪造：ChatGPT OAuth 无法查额度；OpenCode 读数可展示但明确不是切换触发器。
- 手动切换成功后写明「下一次模型请求生效」；OpenCode 的 DSH 凭据同步发生在下一次 `agent/pre-step`。

## 10. 安全与一致性

- 不把 token/Key 写进日志、Tauri 事件、`state.json` 或错误信息；错误只给引用名/原因码。
- OpenCode / MiniMax-CN Key 只通过 `POST /v1/account-switch/sync` 响应传输，在版本变化、强制同步或引用指纹偏离当前账号时按归属校验结果返回。
- 写 ChatGPT vault、切 active、刷新 token 共用 `refresh_lock()`；OpenCode / MiniMax 状态与引用写入在各自 provider 锁内串行（全局锁序固定 ChatGPT → OpenCode → MiniMax-CN），写完校验；两个 API Key vault 文件独立、故障隔离。
- bridge 只接受 loopback 和有效令牌；不新增对外监听端口。
  - 不接管超时、5xx、401/403、用户取消/停止；`RATE_LIMIT` 只在用量读数确认额度用尽时接管；不重新登录；不跨 provider。
   - 不接管超时、5xx、401/403、用户取消/停止；`RATE_LIMIT` 只在用量读数确认额度用尽、或供应商正文写明额度用尽时接管；不重新登录；不跨 provider。
- 切换路径不做网络探测（不请求 balance、不请求模型列表、不试 Key）；失败来自实际模型请求。
- 手动 floor、暂停、关闭开关、外部凭据改动都必须立即影响后续决策；旧事件不可回滚用户选择。

## 11. 实施顺序与落点

按可独立发版的 4 个阶段推进：

1. **ChatGPT 手动多账号**（不依赖内核 hook）：扩展 `openai/{vault,flow,refresh,cmd}.rs`（列表、切全局 active、按账号移除、单账号重登；修复 `ensure_fresh_access` 覆盖 `active` 的问题）与管理面板账号列表 UI。*验收*：不影响现有登录、模型目录、令牌刷新，刷新非 active 账号不改写 active。
2. **`request-finish` 插件 + 能力握手 + ChatGPT 自动切换**：新增 `src-tauri/src/account_switch/`（state 原子读写、冷却、floor、`activeChangedAt`、loopback bridge、`quotaHit`）和 `plugins/account-switch/`（`xlink-account-switch` 握手与 `agent/request-finish`）；接通 `lib.rs`、builtins 和前端桥。*验收*：双账号切换、并发不误冷却、三种 `llm-retry` 策略均符合预期。
3. **OpenCode 自动切换**：补 OpenCode 加密 vault、`POST /v1/account-switch/sync`、`agent/pre-step` + `beforeResend`、`ctx.credentials.describe` 检查、首次接管与 `credential-conflict`。*验收*：已知双路由、环境变量来源、不同 Key 与外部覆盖均进入预期分支。
4. **收口**：更新 `docs/README.md` 和架构入口摘要，补运行时诊断日志，做旧内核（`0.3.0-rc.5`）降级检查与实机验收。

预计改动面：新增 `src-tauri/src/account_switch/` 和 `plugins/account-switch/`；修改 `src-tauri/src/openai/{vault,flow,refresh,cmd}.rs`、`src-tauri/src/usage/{credentials,subscription_openai,subscription_opencode}.rs`（只读展示接入 active 账号时）、`src-tauri/src/lib.rs`、capability 白名单、`scripts/prepare-builtin-plugins.mjs`、`src-tauri/src/plugins/builtin/builtins.rs`、`src-tauri/src/plugins/builtin/mod.rs`，以及管理面板用量页和 `ui/src/shell/bridge.js`。

## 12. 验收合同

至少覆盖：

- 两个账号：A 返回 `QUOTA` 后，同一 turn 只重试一次到 B，A 进入冷却并记 `lastResult`；B 成功时失败 attempt 的不完整输出不出现在会话表面，之前的工具调用不重放。
- 并发失败：两个并发 attempt 失败在 A，后到的请求满足 `startTime < activeChangedAt`，只切一次且不把新 active B 冷却；后到的失败可在 B 重试。
- `llm-retry` 三策略：`normal` 默认透传 `QUOTA`；`QUOTA` 加入 `retryableCodes` 时原账号耗尽 `maxRetries` 后再切号；`always` 模式下优先采用下游切换重试，无候选时保留原行为。
- 没有可用账号 / 全部暂停 / 全部冷却：不返回 retry，保留原 `QUOTA` 错误，不无限循环。
- 重试兜底计数器：异常情况下超过账号总数的重试被插件截断。
- 手动切号、关闭开关或外部改 Key 之后，旧 attempt（`startTime < floor`）不切回；手动切换到冷却账号可用。
  - 超时、5xx、401/403、用户取消不触发切号；`RATE_LIMIT` 仅在用量读数确认额度用尽时触发。
   - 超时、5xx、401/403、用户取消不触发切号；`RATE_LIMIT` 仅在用量读数确认额度用尽、或供应商正文写明额度用尽时触发。
- OpenCode 的环境变量来源、不同 `apiKeyEnv` 两个 Key、写入被覆盖都进入明确原因，不静默覆盖；`beforeResend` 校验失败时中止重试，不拿旧 Key 重发。
- ChatGPT 多账号手动切换、刷新并发、单账号移除/重登、旧 vault 兼容；`ensure_fresh_access` 刷新非 active 账号不改写 `Accounts.active`。
- 双实例共享账号池：实例 X 触发切号后，实例 Y 的下一步使用新账号。
- 旧 DSH 内核（`0.3.0-rc.5`）：壳扫描不到 `agent/request-finish` → UI 显示不可用，原错误路径不受影响。
- 安全与容错：bridge 令牌无效时 401；状态文件损坏不静默清空账号；切换路径零额外网络探测。
- MiniMax 国内站：`minimax-cn` / `minimax_cn` 严格纳管，而 `minimax`、`minimax-en`、`minimax-2api` 不触发同步、用量阈值或 QUOTA 切号；`minimaxCn` 独立状态、独立 vault（`mmcn-` 前缀 / `minimax-cn-keys.bin`）与 `minimaxCnUsageGuard` 不读写 OpenCode 字段；`weekly` 窗口与 `unlimited` 跳过、按量 Key 查询失败 60 秒失败缓存静默降级不切号；两个 Key 池 `appliedRevision` 互不覆盖；单库读取失败只影响其所在分区。
- 测试只用隔离 HOME/实例与桩上游/桩 DSH；真实账号验收必须用户明确提供测试账号，不能碰真实用户数据。

## 13. 未决风险与备选方案

- **ChatGPT reset 时间待确认**：Codex 后端的 `usage_limit_reached` 错误体可能携带 `resets_at` 或 `resets_in_seconds` 字段；待用真实限额错误原文确认。若存在且可靠，优先用它计算冷却截止时间，缺省时才回退 5 小时。
- **OpenCode 的 `QUOTA` 分类待验证**：内核靠 `isQuotaExceededError`（`dsh-llm/src/error.ts`）做错误文本匹配；需用真实或桩响应确认 OpenCode 的各种限额形态都能被归为 `QUOTA`，未归类的错误不会被误切。
- **ChatGPT 模型目录差异**：切换账号后模型目录可能不同；目标账号没有当前模型时只会得到明确错误，首期不做自动跳模型。
- **`agent/pre-step` 未来变更风险**：已通过 handshake 上报 `preStep` 能力，内核调整时可降级。
- **备选方案：壳侧 bridge 直接重试（ChatGPT）**：若实测确认 ChatGPT 的限额是在 HTTP 打开阶段直接返回 429（而非流内终止包络），壳侧推理源可以在 bridge 内直接换号重发，从而不依赖内核 hook、旧内核也能用。错误形态确认前暂不采用。
- **已定：OpenCode Key 池存储位置**沿用壳侧加密 vault（统一 UI、跨实例共享）；各实例的 DSH 凭据仍由插件按实际 `apiKeyEnv` 写入。本轮已补凭据归属校验与移除后的清理。

## 附录 A：Orca 参考位置

核对基线：Orca `main`，提交 `40db7be68a`（2026-12-24）；远端 `https://github.com/July-X/orca.git`（upstream：`https://github.com/stablyai/orca.git`）。以下路径为该仓库内相对路径：

- 设置与 UI：`src/shared/settings/host-owned-settings.ts`、`src/renderer/src/components/settings/accounts/providers/AutomaticAccountSwitchingSetting.tsx`
- 限额扫描与控制器：`src/main/native-chat/agent-session-wire/recovery/structured-agent-session-usage-limit-sweep.ts`、`src/main/native-chat/agent-session-wire/recovery/structured-agent-session-account-switch-controller.ts`
- Adapter 与选号：`src/main/providers/accounts/automatic-switch-adapter.ts`、`src/main/runtime/agent-session/installation/automatic-switch-host-adapters.ts`、`src/main/providers/accounts/automatic-account-switch.ts`、`src/main/providers/accounts/next-account-resolution.ts`
- 关键演进提交：`eafe249170`（2026-12-03，最小闭环）、`f696224dc2`（12-04，统一冷却模型）、`c998e5792e`（12-06，抽 `AutomaticSwitchAdapter` seam）、`8f9c7b64d1`（12-13，扩到 OpenCode/Devin）
- 场景测试：`src/main/native-chat/agent-session-wire/host/testing/structured-agent-session-automatic-account-switch.test.ts`、`src/main/providers/accounts/automatic-account-switch.test.ts`、`src/main/providers/accounts/automatic-antigravity-account-switch.test.ts`
