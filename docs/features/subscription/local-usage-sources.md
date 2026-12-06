# 本机用量来源契约

本文描述本机 Codex 登录和外部 agent 用量的读取许可、统计与缓存规则，承接根 `AGENTS.md` 的跨前后端约束。云端套餐接口见[套餐用量设计](subscription-usage-design.md)，调查过程与测量数据见[复盘 §22–23、§33、§35–36](../../reviews/agent-lessons.md)。

## Codex 额度与登录许可

`usage/subscription_codex.rs` 只在用户显式开启后读取本机 Codex 登录文件；账号不一致、过期或身份无法确认时拒绝。不得刷新、修改或复制凭据。许可按壳模式隔离；前端共用 `CodexUsageConsent.vue`，通过 `codex-usage-consent-changed` 同步。切换来源先清除旧额度，显示名称为「Codex 额度」，不能称为 SIWC 应用用量。

新增读取本机 Codex 登录的消费方统一使用 `subscription_codex::chatgpt_web_available()`，同时要求 `enabled()` 与 `active_usage()`，不能各自拼许可条件。官网 ChatGPT 条件页签表 `OFFICIAL_CHAT_OPTIONAL_TABS` 在开窗时求值并快照到 `AppState::official_chat_tabs`：下标用于内容 webview label，不能随令牌轮换改变。

本机 Codex 登录不作为网页会话凭据；官网页签仍通过壳内网页登录，见[官网对话指南](../official-chat/official-chat-agent-guide.md#34-认证弹窗与浏览器档案)。

## 外部工具来源与展示

「用量分析」页顶部是「套餐与工作台」和「三方工具」两个页面级页签（默认前者；切换不重置已加载数据与时间范围）。三方工具页签里是**三个单选来源页签**：ChatGPT、MiniMax、Orca，映射为后端来源 `codex` / `minimax` / `orca`。默认选中第一个来源页签 ChatGPT；切换只换来源，不叠加展示。选中来源按壳模式持久化（`shell/<mode>/usage-external-sources.json`），未选中来源的完整账**一个字节都不读**。唯一例外是 ChatGPT 页签：为了按启动入口排除 Orca 启动的会话，它只读 Orca Codex 账的 `sessions[].sessionId` 索引（按大小 + mtime 缓存），不读 Orca 的日聚合与其它账。所有外部数据只读，`set_usage_external_sources` 只写本壳偏好；选中与缓存按 dev / release 壳模式隔离，不按实例分家，因为外部工具数据属于本机用户。

三个来源页签的文字用与品牌字标同一手写体，并按厂商品牌色显示：ChatGPT 与 MiniMax 各有亮 / 暗两套文本色 token，Orca 复用 `--brand-wordmark`。选中态是品牌色淡底加同色描边，亮暗两套主题下文字对比度都不低于 4.5:1；只作用于这三个页签，页面级页签不换字体与颜色。

三个来源页签按本机安装情况显示：`coverage` 状态不是 `not_installed` 的来源才出现（`no_data` 也算已安装，显示空态），顺序仍是 ChatGPT → MiniMax → Orca；三个都未安装时不渲染页签与统计面板，只显示支持范围提示并保留刷新与时间范围。没有 coverage（加载中 / 扫描失败）时 fail open 保留全部三个；后端保存的选中来源在本机不可用时，展示层回退到第一个可用页签，并在数据到达后把选择落盘、重扫。

旧版文件里是三个布尔值（可多选）。读取时按固定顺序 **ChatGPT → MiniMax → Orca** 取第一个 `true` 的来源作为选中页签；三个都为 `false` 时默认 ChatGPT。迁移结果直接落盘，升级不丢用户原来的选择。单次刷新只可缩小扫描范围，不可越过当前已保存的选中来源。后端持久化的单选值是唯一真值，前端每次拉取后以返回值为准。

外部来源和工作台用量独立展示，不能混合序列。两类卡片的汇总数字与图表共同跟随时间范围，用同一套 `sliceDays` + `summarizeDays`，不能将 90 天总数配在 7 天图表旁。

页头刷新按钮左侧显示精简更新时间（当天 `18:15 更新`，跨天 `12月5日 18:15 更新`；扫描中 / 无时间戳分别显示「扫描中…」「尚未更新」），完整时间与会话数放 tooltip；不再有底部状态条。会话数只属于工作台账，external 页签不带。

| 页签 | 后端来源 | 统计口径 |
| --- | --- | --- |
| ChatGPT | `codex` | `cached_input_tokens` 是 `input_tokens` 的子集，总量取来源自报 `total_tokens`；按启动入口排除 Orca Codex 账里出现过的 sessionId |
| MiniMax | `minimax` | `input` 不含 `cache_read`，总量为四个分量相加；读本机 MiniMax 运行时共用的 SQLite 用量库（含 Orca 启动的 mcode） |
| Orca | `orca` | 同时读 Orca 的 OpenCode 账与 Orca 启动的 Codex 账；`inputTokens` 含缓存读写，总量取来源自报 `totalTokens` |

### MiniMax 页签的统计范围（2026-12-06 本机只读核对）

MiniMax 页签沿用 `~/.minimax/v2/sqlite/runtime-state.sqlite` 的 `local_runtime_token_usage` 表（老版本另读 `~/.minimax/sqlite.db` 的 `token_usage` 表），**不按 agent 过滤**。这份库不是桌面端专属：

- MiniMax Desktop 与 mcode CLI 共用同一个数据主目录。`.mavis` 在本机是指向 `.minimax` 的符号链接；mcode CLI 默认数据目录遵循 `MINIMAX_DATA_DIR` / `MAVIS_DATA_DIR`，未设置时落在同一 `~/.minimax`；`~/.minimax-code` 只放安装树与 Node 运行时，没有第二份 `v2/sqlite/runtime-state.sqlite`。mcode 0.8.2 的运行时代码把 `<dataDir>/v2/sqlite/runtime-state.sqlite` 当作 `runtimeStateDb`，与桌面端同表。
- `agent_name` 分布覆盖桌面内置 agent、mcode 内置 agent 与两者派生的子 agent：`mavis`、`bunny`、`worker`、`explore`、`verifier`，全部 `framework_type = pi-agent`。表结构里没有「客户端」列，因此现有来源必然统计整张表；这正是 MiniMax 页签的口径。
- 本机只读查询（2026-12-06）：全表 **114,291 行**，`input_tokens` 合计 **714,773,704**。按 agent 的分布见下；`cache_read_tokens` 另计，不并入 `input`。

| agent_name | 行数 | input_tokens | 最近记录（UTC） |
| --- | ---: | ---: | --- |
| `mavis` | 107,684 | 673,562,861 | 2026-12-05T01:04:32Z |
| `bunny` | 2,408 | 26,004,408 | 2026-12-05T08:34:24Z |
| `worker` | 1,697 | 5,284,488 | 2026-11-23T10:35:43Z |
| `explore` | 1,354 | 6,318,141 | 2026-11-24T03:38:19Z |
| `verifier` | 1,148 | 3,603,806 | 2026-12-04T13:19:04Z |

因此 MiniMax 页签覆盖桌面端与 mcode CLI（含其内置 / 派生 agent）共用本机运行时的用量，不再写「暂未统计 MiniMax 工作台用量」。唯一未覆盖的是**本壳另外启动的 MiniMax 工作台实例**：壳启动 mcode 时把 `MINIMAX_DATA_DIR` 指向该实例自己的 `home`（`~/.dsh-xlink/mcode/<mode>/instances/<id>/home`），它的 `v2/sqlite/runtime-state.sqlite` 不在 `~/.minimax` 下。界面只在 MiniMax 页签下用一句话说明这条边界，不恢复旧提示。

### Orca 来源的边界（2026-12-06 本机核对）

按启动入口归因：**每条 Codex 会话只归一个页签**。Orca 启动的会话整条归 Orca，其余归 ChatGPT，避免同一段用量数两遍。

- **Orca 页签读两份账**：`orca-opencode-usage.json`（`schemaVersion` 7 / 8）与 `orca-codex-usage.json`（`schemaVersion` 7），都位于 Orca 的 userData 目录（Windows `%APPDATA%\orca`，macOS `~/Library/Application Support/orca`，Linux `$XDG_CONFIG_HOME/orca`）。`dailyAggregates` 已由 Orca 按「日 × 模型 × 项目」聚合，项目名取 `projectLabel`，模型键取 `model`；Codex 账的模型没有 provider 前缀时补 `openai/`，所以 Orca 页签会同时出现 OpenCode 与 OpenAI 模型。`estimatedCostUsd` 为 `null` 时保留空值，不由本壳估算。
- **ChatGPT 页签排除 Orca 启动的会话**：join 键是 rollout 文件名里的 uuid（形如 `rollout-2026-10-18T18-52-59-<uuid>.jsonl[.zst]`；fork / 继续会话的文件名可能同时带父、子两个 uuid），与 Orca Codex 账的 `sessions[].sessionId` 同构。文件名里**任意一个** uuid 命中 Orca 账，整个会话文件就归 Orca；排除只发生在建视图时，Codex 逐文件缓存原样保留，Orca 账更新后只换排除集合，不重扫 `~/.codex`。本机 2026-12-06 核对：`sessions/` + `archived_sessions/` 共 54 个会话文件、54 个唯一 uuid，Orca 账 16 个 sessionId 全部命中，0 个 join 不上；按 uuid 计剩余 38 个归 ChatGPT（1 个 fork 文件的文件名同时带 Orca 父 uuid，整条归 Orca）。Orca 的日聚合合计与会话列表合计相等（1,174,063,555 tokens），没有无法归因的旧账；若 Orca 账里有本机原生账找不到的会话，或文件名解析不出 uuid，ChatGPT 页签会显示未匹配数，不静默跳过。
- **join 不上时不猜**：Orca 的 `sessions` 列表与日聚合合计不一致时，ChatGPT 页签与 Orca 页签都会提示「部分旧会话无法按 sessionId 排除」；Orca Codex 索引读失败时沿用上一轮排除集合并提示，不把「读不到」当成「没有 Orca 会话」。差额数字只来自这两份账的对账，不用文件名或时间猜。
- **更新时机与稳定性**：Orca 在它自己的用量视图请求时刷新，正常路径有 5 分钟节流，显式刷新才越过；`scanState.lastScanCompletedAt` / `lastScanStartedAt` / `lastScanError` 记录 Orca 侧扫描状态。`schemaVersion` 是 Orca 的内部缓存契约而非稳定 API，版本不匹配时本壳不猜字段，保留上一份账并提示。本壳目前接受 OpenCode 账 v7 / v8（两版的 `dailyAggregates` / `sessions` 字段同构），更高版本仍然拒绝。Orca 应用代码还定义了 Claude / Muse 用量缓存（`orca-claude-usage.json` / `orca-muse-usage.json`），本机不存在，本次不纳入。
- **增量**：每份 JSON 都整体重写，按各自的文件大小 + mtime 复用；变了就整份重读并替换。读失败保留那一份的上一轮账并标 `stale`，下一轮强制重读；一份失败不影响另一份。

### 来源覆盖

页面公共页头右侧（独立窗口位于页头刷新按钮旁）提供紧凑的「来源覆盖」chip 与摘要（只统计实际有数据的可见来源，如 `3 精确 · 1 仅额度`；无可见来源时整枚 chip 不渲染），两个页签共享可见；点击或悬停弹出 popover，只列出状态为「精确」或「仅额度」的来源并保留「仅精确来源计入合计」与 ⓘ，不再显示「无数据」「未安装」来源或底部缺口行，也不暴露本机路径、内部库名或会话文件数。后端探测状态仍为四种：**精确 / 仅额度 / 无数据 / 未安装**，**由本机实际数据存在性得出**，不写死：

- **ChatGPT**：`CODEX_HOME` / `~/.codex` 目录存在才精确。
- **MiniMax**：`v2/sqlite/runtime-state.sqlite` 或老版 `sqlite.db` 存在才精确；只有数据目录没有用量库时标「无数据」。
- **Orca**：`orca-opencode-usage.json` / `orca-codex-usage.json` 至少一份存在才精确；只有目录没有账时标「无数据」。
- **Gemini**：检测到已确认的 agy CLI 或 Antigravity 数据目录时标「仅额度」（Antigravity 套餐，没有逐会话 token）；否则「未安装」。
- **Copilot**：`~/.copilot` 存在时标「无数据」（未接入本机用量记录）；否则「未安装」。
- **Claude**：`CLAUDE_CONFIG_DIR` 或 `~/.claude` 存在时标「无数据」（尚未接入 token 统计）；否则「未安装」。

MiniMax 的说明明确「含 Orca 启动的 mcode」，并保留「本壳另起的 MiniMax 工作台实例不在本库」这条边界。`CODEX_HOME` / `CLAUDE_CONFIG_DIR` 设成相对路径时覆盖探测标为路径无效/无法检测，不回退到 `~/.codex` / `~/.claude`（与扫描器拒绝相对路径的行为一致）。覆盖条的条目不参与合计；合计只覆盖标为「精确」的来源，前端呈现只保留有数据的可见来源（「精确」「仅额度」），不给假完整的总数。

## 文件收集与失败语义

Codex 会话收集同时支持 `.jsonl` 和 `.jsonl.zst`；同一逻辑会话两种形态并存时只读普通文件。不能只扫压缩文件，否则会漏掉近期会话。

读失败的文件标为 `stale` / 没读全，下轮必重扫；不能写成空账后缓存为已完成。整源读取不完整时也不能将缓存标为新鲜。

## 新鲜度与增量

开窗先用缓存，用户显式刷新或切换页签才强制扫描。前端 `refreshUsage(external, externalForce)` 的第二个参数与 Rust `external_force` 对应。

概览只读内核用量，并与用量详情分开缓存。概览刷新不会改写详情结果或加载状态。

`external::FRESH_SCAN_INTERVAL_MS` 为 90 秒。只有窗口内、同一本地日历日、上一轮读全三个条件同时满足，才直接从缓存账目建视图，不接触来源磁盘；`external_force` 无视该窗口。本壳仍会读取自己的派生缓存文件，命中时直接借用账目，不复制整份来源状态；需要重扫时也借用上一轮账目，增量与失败重扫语义不变。

- Codex 按文件 `size` + `mtime` 复用；带响应 ID 的记录在汇总新旧文件时统一去重。缓存仅额外保留去重所需的响应 ID、日期、模型与数值，不保存会话正文；旧 schema 升级后重扫一次。没读全的文件下轮重扫。
- MiniMax 按 `ts` 高水位只取新增行，同时核对日志总行数与新增行数；不符合只增不改的身份条件（换库、重写等）时整表重扫，不能只依赖时间戳。
- Orca 按聚合 JSON 的 `size` + `mtime` 复用；变了就整份重读并替换（不做加法）。读失败保留上一份账并标 `stale`，下一轮强制重读。

日历归属按记录发生时的本地时区偏移计算，不用当前夏令时偏移套历史记录。**平台边界**：Unix 走 tzdata 的逐年历史规则；Windows 走 `GetTimeZoneInformationForYear`，取**当年**的规则与当年的 UTC 偏移——系统自带的 `SystemTimeToTzSpecificLocalTime` 按**当前生效**的规则换算，跨年与规则变更过的年份会算错（MSDN 明写），因此不采用。Windows 侧只知道该时区「现行规则的形状」与「历年偏移变更」：当年若改过切换日本身，仍按现行形状算。用量窗口 90 天，暴露面集中在每年 1 月初与夏令时切换错位的那一周。内核账目因写盘节流未保存时，下次请求须从旧 offset 重扫，不能拿进程内的新鲜度跳过而返回旧数。

**口径变更后的存量回填**：两份账目（内核自己的 `usage/state.json`、外部工具的 `usage-external-state.json`）的日桶都是**按某一版偏移规则**算出来的派生聚合，所以状态里必须记着「这些桶是按哪一版算的」（`attribution` 字段；旧状态文件没有这个字段，按 v1 处理）。口径版本与当前版本不一致时，按两版口径的**本地午夜位置**算出窗口内归属确实变过的那几天：午夜挪了就重算两侧完整日桶，即使其中一桶已是窗口末日的次日；回读范围不改变视图的日期范围规则。v3 沿用 v2 的逐年偏移规则，但 v2 可能已写下不完整的迁移结果，因此升级时也按 v1 与当前规则的差异补算一次。MiniMax 只回读受影响时段的行、按当前口径重建那几天的桶；Codex 与内核那份只重读/重解码受影响日子所在的会话文件（压缩流只能从头解，按文件为最小单位）；其余的桶原样保留。不抬 `STATE_SCHEMA`、不整表重扫、不要求用户手工清缓存。旧口径（Windows 上套用当前生效规则的那套换算）留在 `shell::localtime::legacy_offset_at`，两版口径的判定与「哪几天变了」的算法在 `usage::attribution`（两份账目共用）。

## MiniMax 模型名回补

显式 `model` 优先；缺失时从同库 `local_runtime_message_rows.data_json` 的 `$.context_usage_telemetry.model` 按 `(session_id, turn_id)` 回补；两边都没有才标「未标注」，不猜测。

只查缺名字的轮次并走索引，不全表提取 JSON，不按消息时间裁剪。用量行可能早于消息落库，时间窗口无法替代轮次关联。历史空值集中在哪段时间、回补可信度和性能测量保留在[复盘 §35–36](../../reviews/agent-lessons.md)，不作为固定性能承诺。

## 前缀缓存诊断

使用 `npm run analyze:prompt-cache`（`scripts/analyze-prompt-cache.mjs`）核对命中率、键稳定性和前缀变化。内核 assistant 消息的 `replayState.response` 保存上游原始响应，是该路线取证来源，只读访问。

该套餐路线没有 `prompt_cache_diagnostics`；分字段缓存量来自 `usage.attribution.request_fields`。整体前缀命中时，`instructions` / `tools` 的 `cached_tokens` 等于各自 token 数。参考实现的缓存亲和契约同时涉及请求体 `prompt_cache_key` 和同值 `session-id` 请求头，复核时须检查完整请求。案例和源码依据见[复盘 §22–23](../../reviews/agent-lessons.md)。
