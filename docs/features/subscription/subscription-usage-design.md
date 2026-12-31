# dsh-xlink 套餐 / Token Plan 用量展示设计

本机 Codex 登录许可、外部工具的 token 口径与增量缓存规则单独维护在[本机用量来源契约](local-usage-sources.md)；本文继续描述云端套餐接口与原设计。

> 2026-10-17 起，源码文件行数、全仓总行数和新文件预算登记限制已移除。本文旧预算条目仅作历史记录，实施时按 AGENTS.md 的职责拆分与代码复用约定执行；测试、安全检查和界面产物体积预算仍保留。

> 本文档描述桌面外壳的「云端套餐用量」功能：查询并展示 MiniMax Token Plan 的双窗口额度
> 进度、DeepSeek 按量余额、智谱 GLM 编程套餐的双窗口额度、OpenAI（ChatGPT 套餐）
> 的 5 小时 / 7 天窗口、opencode（厂商）Go 套餐的滚动 5 小时 / 周 / 月三窗口，以及
> 2api.store（TokenShop 中转）自定义 provider 的密钥剩余额度、Antigravity
> （Google）经本机官方 CLI 读取的 Gemini / Claude-GPT 两组套餐额度，以及 OpenDesign
> 控制面的档位 / 5h+7d 窗口 / 钱包余额。当前代码
> 实际接入 **9 个 provider**
> （`subscription.rs` 的 `PROVIDER_ORDER`：`deepseek` / `minimax_cn` / `minimax_en` /
> `zai_coding_cn` / `openai_codex` / `opencode_go` / `api2store` / `antigravity` / `opendesign`），下面各章按「套餐类（plan）/ 余额类
> （balance）」两种形态统一描述。OpenAI 一节（接口规格）单列了它与另外六家的三处差别：凭据来自壳
> 自己的 OAuth vault 而非内核凭据链、必须带账号上下文请求头、必须走代理路由。
> opencode 一节单列它与其余六家的一处差别：`resetsAt` 是 ISO 8601 字符串而不是
> epoch 毫秒，窗口按字段名认（没有自描述的时长的字段）。
> 2api.store 一节单列它与其余六家的两处差别：它是**用户在内核模型设置里自定义的
> provider**（没有官方 route 名，靠 route 名 / baseURL 主机识别），且**查询端点不是常量**
> ——由那一行的 `baseURL` 推导；它按余额类展示一个剩余额度读数。
> Antigravity 一节单列它与其余七家的两处差别：额度由**本机官方 CLI**（`agy usage
> --json`）读取而不是 HTTPS 端点，且没有 Key——能查询的前提是「设置 → Gemini ·
> Antigravity」里确认过该 CLI 路径（2026-12-03 起替换原先只展示 ACP 上下文占用的卡片）。
> 参考实现是
> [cc-switch](https://github.com/farion1231/cc-switch)（Rust + Tauri，MIT）的
> `services/coding_plan.rs` 与 `services/balance.rs`，接口字段以其源码为核对基准。
>
> 与现有「模型用量」（`usage.rs`，本地 token 统计）的关系：usage.rs 回答
> 「过去消耗了多少」，本功能回答「云端账户还剩多少、何时重置」。两层数据互相独立、
> UI 上同在「用量分析」页，分别位于「套餐额度」与「工作台用量」两个独立页签里，互不替代。

## 状态（2026-09-25）

**已实施**（本文当日完成实现；步骤 0 的接口与凭据真机验证仍需真实凭据后补跑，
见文末「遗留验证」）。规划阶段曾由 cc-switch 源码级核实接口字段；本文已吸收一轮
review 结论：能力边界前置、复用 dsh 内核模型凭据、按实例解析与缓存、重试语义统一、
HTTP 栈适配（ureq + spawn_blocking，非 reqwest）、原始凭据不跨壳传递作为新增验收项、
代码预算门禁纳入实施步骤。

### 实施落地与设计稿的差异（实现时的补充决策）

- **凭据解析以「直接只读」路线落地**（设计允许的两条路线之一）：`credentials.rs`
  解析 profile `apiKeyEnv` → 环境变量 → `.credentials.yaml` refs → `.env`，
  与内核同优先级；引用名缺省时按内核派生规则（route 大写 + `_API_KEY`）。内核
  受控代理路线需改内核，v1 未采用；因此**凭据解析在内核热更新凭据、加锁写
  `.credentials.yaml` 的瞬间可能读到旧值**——下次刷新自然收敛，不阻塞展示。
- **确定性失败不误标 expired**：仅 HTTP 401/403 置 `credential_status: expired`；
  `base_resp` 业务错误按确定性失败展示但不停自动刷新（status_msg 语义不可靠，
  宁可 5 分钟多试一次也不要把好凭据错标失效）。
- **每个 provider 自带状态**（`fetch_error` / `error` / `credential_status`）：
  多 provider 查询允许部分成功，单个网络失败不吞掉其它 provider 的新数据
  （「错误通道语义」一节中「瞬时失败返回顶层 Err」按此细化为 provider 级错误）。
- **结构不认识的响应**：截断摘要（≤200 字符）写入现有 Shell 日志
  （`<kind>-subscription-<日期>.log`）供「查看日志」反馈，不含凭据。
- **凭据值指纹**为 SHA-256 前 16 个 hex 字符（仓库已有 sha2 依赖），条目同时
  记录 credential reference 名（非秘密）供用户辨识。

### 遗留验证（步骤 0，需真实凭据）

1. MiniMax `/coding_plan/remains` 真实响应结构（字段名 / 时间戳格式 / 周层 status）。
2. 当前 profile 的 `apiKeyEnv` 与实际凭据来源能否被 Shell 与 DSH 解析成同一把 Key。
3. `platform.minimax.cn` 站配置的凭据能否查询 `api.minimaxi.com`；不通则改
   CN 入口常量并回写接口规格一节。
4. MiniMax Token Plan 接口是否接受当前 provider 的模型凭据；若拒绝，按本文
   「凭据设计」的硬前提暂停 MiniMax 展示（错误文案已按此口径实现）。

## 能力边界（先说清楚拿不到什么）

用户诉求是「套餐、token plan 的用量、剩余 token、限额情况」。其中**「剩余 token」
这个绝对数字在各家云端 API 里都不存在**，v1 不提供：

| 供应商 | 云端接口实际能给的 | 拿不到的 |
| --- | --- | --- |
| MiniMax Token Plan | 5 小时窗口与周窗口的**剩余百分比**、窗口重置时间 | 绝对剩余 token 数（官方额度口径甚至是「3-4 个 Agent」级别的模糊描述）；套餐档位名（Plus / Max / Ultra，API 不回传） |
| DeepSeek | 账户**货币余额**（总额 / 赠送 / 充值，CNY 与 USD）、余额是否可用 | 一切「额度」「限额」概念——DeepSeek 是纯按量计费，只有余额 |
| 智谱 GLM | 5 小时 / 周窗口的**剩余百分比**与重置时间 | 绝对剩余 token 数；套餐档位名 |
| OpenAI ChatGPT | 5 小时 / 7 天窗口的**剩余百分比**与重置时间 | 绝对剩余 token 数；套餐档位名（响应里带 `plan_type`，本版本不展示，见下）；`additional_rate_limits`（`gpt-reserve` 等额外额度桶，本版本不展示） |
| opencode（Go 套餐） | 滚动 5 小时 / 周 / 月三窗口的**剩余百分比**与重置时间（与 opencode 自己的用量界面同源） | 绝对剩余 token 数；套餐档位名；窗口的 `status` 字段（真机只见 `ok`，语义未经核实，本版本不透出，见下） |
| 2api.store（TokenShop 中转） | 密钥的**剩余额度**（USD；钱包模式给钱包余额，额度模式给总配额剩余）与凭据是否可用（`is_active` / `isValid`） | 绝对剩余 token 数；`rate_limits[]` 的 5h / 1d / 7d 周期窗口与消费明细（`usage` / `daily_usage` / `model_stats`）本版本不展示；套餐档位名（`planName` 本版本不透出） |
| Antigravity（Google） | Gemini 与 Claude/GPT 两组的 5 小时 / 周窗口**剩余百分比**与重置时间（官方 CLI 用它自己的登录态查询） | 绝对剩余 token 数；套餐档位名；CLI 的登录凭据（壳只运行 CLI，不读它的凭据文件） |
| OpenDesign | 套餐档位名、5h / 7d 窗口**剩余百分比**与重置时间、钱包 USD 余额（Control Key 调控制面只读 GET） | 绝对剩余 token 数；Top Model Credits 的单独窗口；推理 Key 不能查额度 |

注意 OpenAI 的窗口**可能缺席**：接口按账号返回，一次响应里可能只有 7 天窗口而没有
5 小时窗口（也可能反过来）。缺席的窗口不画进度条——分区里少那一行（两个窗口都缺席
时显示「暂无额度数据」），**任何情况下都不按 100% 补一行**：把「没数据」画成「额度
充足」是本功能最不能犯的错。

设置页与窗口文案按此口径措辞：MiniMax 展示「剩余 X%」，DeepSeek 展示金额；
不做任何绝对 token 数的估算或虚构档位标签。本地「已用 token」统计由现有
usage.rs 窗口承担（2026-10-28 起其内容内嵌在「用量分析」页下半部分），本功能的窗口里
放一行入口指过去即可。

## 术语

| 词 | 含义 |
| --- | --- |
| 订阅 Key | MiniMax Token Plan 接口要求的凭据类型；本功能不单独保存或输入它，是否与当前 dsh provider 的模型 Key 相同必须由步骤 0 真机验证。 |
| 模型凭据 | 当前 DSH profile 的 provider 通过 `apiKeyEnv` 引用的实际 API Key；查询优先复用这一凭据。 |
| credential reference | `.credentials.yaml` / 环境层中使用的引用名，例如 `MINIMAX_CN_API_KEY`；只传递引用名，不传递值。 |
| 额度窗口 | MiniMax Token Plan 的两层计量周期：5 小时固定窗口 + 周窗口；部分套餐无周限额。OpenAI 侧同为一层 5 小时（`limit_window_seconds = 18000`）+ 一层 7 天（`604800`） |
| tier | 一次查询里的一个额度层（5h / 周），含利用率与重置时间 |
| ChatGPT 账号 id | ID token 的 `https://api.openai.com/auth.chatgpt_account_id` 声明。查 chatgpt.com 用量端点时作 `ChatGPT-Account-Id` 请求头；**不在 access token 上**（访问令牌受众是 `api.openai.com/v1`），登录时随 vault 一起落库 |
| keep-last-good | 查询失败时保留并继续展示上一次成功数据，错误单独呈现，不清空旧值 |

## 接口规格

两家的查询端点均为**第一方但未文档化 / 轻文档化**的接口。MiniMax 端点没有公开
文档（cc-switch 以源码形式消费它，其注释记载同类接口有「上线当天就改形态」的
先例）；DeepSeek 端点有官方文档但有轻量变化空间。因此本设计的解析层必须
**逐字段防御式**：字段缺失或类型不合就跳过该字段，不做整体失败；上线路前抓真实
响应样张固化进单测（见实施步骤 0）。

### MiniMax Token Plan：`/v1/api/openplatform/coding_plan/remains`

| 项 | 值 |
| --- | --- |
| 端点（CN） | `GET https://api.minimaxi.com/v1/api/openplatform/coding_plan/remains` |
| 端点（EN） | `GET https://api.minimax.io/v1/api/openplatform/coding_plan/remains` |
| 认证 | `Authorization: Bearer <当前 profile 解析出的 provider 凭据>` |

域名注意：MiniMax 当前文档主推 `platform.minimax.cn` / `api.minimax.cn`，但额度
接口只在 `api.minimaxi.com` / `api.minimax.io` 有出处（cc-switch 注释称「同一账号
体系与 Key」，此为 cc-switch 单方注释、非官方承诺）。**minimax.cn 站的订阅 Key
能否查询 minimaxi.com 的接口，必须在实施步骤 0 真机验证**；若不通，CN 入口改指
可用的域名并在文档中记录。

响应结构（关键字段，以 cc-switch `parse_minimax_tiers` 消费口径为准）：

```json
{
  "model_remains": [
    {
      "model_name": "general",
      "current_interval_remaining_percent": 73.2,
      "current_weekly_status": 1,
      "current_weekly_remaining_percent": 41.5,
      "end_time": 1761308400000,
      "weekly_end_time": 1761900000000
    }
  ],
  "base_resp": { "status_code": 0, "status_msg": "success" }
}
```

解析规则：

- 只取 `model_remains[]` 中 `model_name == "general"` 的条目（编程套餐）；`video`
  等其它模型条目跳过。
- 5h 层：`current_interval_remaining_percent` 是**剩余**百分比，已用 = `100 - 剩余`。
  重置时间取 `end_time`（epoch 毫秒；容错兼容字符串 ISO 8601）。
- 周层：`current_weekly_status == 1` 时按百分比激活；`status == 3` 表示该套餐
  **无周限额**——产出显式的 `unlimited` 周层，前端渲染「7d ♾️ 无限周额度」
  （不渲染进度条，避免被当成「有周额度但恰好满格」）。
- 业务错误：`base_resp.status_code != 0` 时按确定性失败处理，文案取 `status_msg`。
- 空数组 / 字段缺失：返回空 tier 列表 + 「未查询到套餐额度」的确定性提示，不报错。

### DeepSeek 按量余额：`/user/balance`

| 项 | 值 |
| --- | --- |
| 端点 | `GET https://api.deepseek.com/user/balance` |
| 认证 | `Authorization: Bearer <当前 profile 解析出的 provider API Key>` |
| 文档 | [api-docs.deepseek.com/api/get-user-balance](https://api-docs.deepseek.com/api/get-user-balance) |

```json
{
  "is_available": true,
  "balance_infos": [
    { "currency": "CNY", "total_balance": "110.00", "granted_balance": "10.00", "topped_up_balance": "100.00" },
    { "currency": "USD", "total_balance": "5.21", "granted_balance": "0.00", "topped_up_balance": "5.21" }
  ]
}
```

解析规则：

- `balance_infos[]` 逐条展示：**总额（`total_balance`）、赠金（`granted_balance`，
  未过期）、充值（`topped_up_balance`）三个字段分别列出**——总额是三者之和，只显示
  总额看不出余额里有多少是会过期的赠金。金额是数字字符串，透传展示，不转浮点参与
  任何计算；某个字段缺失时**不补零**（不猜一个 0），明细行只列接口确实返回的项。
- `is_available == false` → 余额不足以发起调用的告警态，即使数字大于 0 也单独标红
  （可能处于赠送过期 / 欠费恢复期）。
- 401 / 403 → Key 失效（确定性），与网络错误严格区分。
- DeepSeek 的并发数限额（rate limit 文档中的 2500 / 500）是静态账号级参数，与本功
  能「还剩多少」无关，v1 不展示。

### 智谱 GLM 编程套餐：`/api/monitor/usage/quota/limit`

| 项 | 值 |
| --- | --- |
| 端点 | `GET https://bigmodel.cn/api/monitor/usage/quota/limit?type=<1\|2>`（个人 = 1，团队 = 2） |
| 认证 | `Authorization: <API key>`（**raw 形式，不带 Bearer**） |
| 必需请求头 | `bigmodel-organization: org-xxx`、`bigmodel-project: proj_xxx`（组织 / 项目上下文） |
| 出处 | 未文档化的 Web 端点；调用要件由社区实现 [pi-glm-quota](https://github.com/focksor/pi-glm-quota) 实测（2026-07-30 套餐改版后的积分制套餐） |

**当前版本仅支持个人套餐**（`type=1`，缺省）：个人查询只需 Key，不需要组织 /
项目头。`ZAI_CODING_CN_ORGANIZATION` / `ZAI_CODING_CN_PROJECT`（团队套餐要件）
与 `ZAI_CODING_CN_PLAN_TYPE` 仍走同一条解析链（环境变量 → `.credentials.yaml`
refs → `.env`）可选配置：两项都配置时才随请求发送；`PLAN_TYPE` 显式配成 2
（团队）是**确定性失败但不是凭据失效**（不标 expired，照常参与 TTL 刷新），
错误文案内联说明「当前版本仅支持个人套餐」。另：refs 标量统一字符串化——
`KEY: 2` 这类 YAML 数字写法也是合法值，只认字符串会静默丢掉。

响应结构（关键字段）：

```json
{
  "data": {
    "limits": [
      {
        "type": "CREDIT_LIMIT", "unit": 3, "number": 5,
        "percentage": 12.0, "usage": 4800, "currentValue": 576, "remaining": 4224,
        "nextResetTime": 1761308400000
      },
      { "type": "CREDIT_LIMIT", "unit": 6, "number": 1, "percentage": 48.0, "nextResetTime": 1761900000000 }
    ]
  }
}
```

解析规则：

- 只取 `limits[]` 中 `type == "CREDIT_LIMIT"` 的条目；`unit == 3` 是 5 小时滚动
  窗口（tier 名 `5h`），`unit == 6` 是周窗口（tier 名 `weekly`），其余 unit 跳过。
- `percentage` 是**已用**百分比（0-100，与 MiniMax 的剩余口径相反）——统一换算成
  剩余百分比（`100 - percentage`）后进入与 MiniMax 相同的 tier 展示路径（三档
  配色、重置倒计时同款）。
- `nextResetTime` 是 epoch 毫秒；积分数字（`usage` / `currentValue` /
  `remaining`）v1 不展示（与「不虚构绝对 token 数」的能力边界一致，字段保留
  待用户反馈后再决定）。
- `data` 缺失 / 非对象：顶层 `msg` / `message` 有可读文案则透出（业务拒绝），
  否则按结构不认识处理；`limits` 缺失或空数组返回空 tier 列表。

### OpenAI ChatGPT 套餐：`/backend-api/wham/usage`

| 项 | 值 |
| --- | --- |
| 端点 | `GET https://chatgpt.com/backend-api/wham/usage` |
| 认证 | 需要接口接受的 ChatGPT / Codex 凭据；SIWC 推理令牌不适用 |
| 必需请求头 | `ChatGPT-Account-Id: <chatgpt_account_id>`、`Accept: application/json` |
| 出处 | **第一方但未文档化**：OpenAI 没有公开承诺这个端点，它是 ChatGPT 官方 Web 客户端自己用的内部接口（2026-10-09 真机 HTTP 200 核实）。字段随时可能漂移，因此按逐字段防御式解析对待 |

**2026-10-10 根因核实**：同一账号、同一代理、同一端点、正确账号请求头，
壳的 SIWC 推理令牌返回 HTTP 401 / `no_matching_rule`，本机 Codex 令牌返回
HTTP 200 并包含两个额度窗口。因此此前把问题归为「账号 id 缺失」不成立；
补头与重新授权都不能解决令牌权限不兼容。[官方令牌说明](https://developers.openai.com/siwc/token-sharing-open-source/token-reference)
规定 SIWC access token 的受众为 `https://api.openai.com/v1`，认证元数据是 opaque，
不能猜测或解密其中的账号信息。Codex 返回的额度也不能冒充 SIWC 应用用量。

**默认行为**：只读本壳加密 vault 的模型登录状态；已登录保留分区，并说明 SIWC
不支持此额度接口，不误报登录失效、不追加 Codex 专用授权参数。

**显式可选来源**：「用量分析」页的套餐卡与详情窗口共用「使用本机 Codex 登录查询额度」开关，
默认关闭。许可保存在 `shell/<mode>/codex-usage-consent.json`（只存布尔值），
通过 `set_codex_usage_enabled` 保存，并用 `codex-usage-consent-changed` 同步窗口。
只有开启时才读 `CODEX_HOME/auth.json`；未配置 CODEX_HOME 则读用户 home 下的
`.codex/auth.json`。仅支持文件存储的 ChatGPT 登录，不搜索系统凭据库、不接受 API Key
登录，不使用刷新令牌，也不修改或复制 Codex 凭据。

查询前将 Codex 的已验证邮箱与本壳登录时留存的邮箱比较；本壳有账号 ID 时也必须
一致。Codex ID / access token 的 subject、账号 ID 与文件中的账号上下文必须相符，
访问令牌必须未过期。邮箱缺失、账号不一致、文件损坏或过期都在请求前拒绝，
且不显示旧账号额度。文件中的声明用于防误用，不是新的身份认证；接口仍负责
最终鉴权。开启时分区明确标为「Codex 额度」，不是 SIWC 应用用量。

凭据只解析一次，缓存与请求共用同一快照。指纹绑定来源、账号上下文与访问令牌；
读取失败也使用独立绑定，防止旧成功缓存串到不匹配账号。原始令牌、邮箱、账号 ID
及令牌片段都不进 UI、日志、缓存与事件，日志只记录来源名与不含身份信息的错误。

**读凭据前先看 vault 文件在不在**：没有它就没有账号条目可读，也就没有理由去碰
系统钥匙串。只允许取现有密钥；缺失就报错，不创建新密钥。整个额度查询路径
不触发 SIWC 或 Codex 的令牌刷新。单测的路径解析持有临时 home guard，不接触真实库。

**出网必须走 `net_proxy::routes()`**：这是本仓第一个境外 provider。国内网络上
`chatgpt.com` 的直连解析不可用（2026-10-09 实测本机即如此，DNS 解析被污染），
而壳是 GUI 程序、继承不到用户为命令行设的 `HTTPS_PROXY`。因此查询沿用
`pkg::net_proxy::routes()` 的「先代理、传输失败再直连、末位恒为直连」纪律，直连
显式 `.proxy(None)`（否则「回退直连」又被环境变量拉回代理），**只有传输层失败才
换路**——401 与结构不认识换一条路只会同样地失败。

响应结构（关键字段，2026-10-09 真机）：

```json
{
  "plan_type": "plus",
  "rate_limit": {
    "allowed": false, "limit_reached": true,
    "primary_window":   { "used_percent": 100, "limit_window_seconds": 18000,
                          "reset_after_seconds": 4264, "reset_at": 1791560754 },
    "secondary_window": { "used_percent": 82,  "limit_window_seconds": 604800,
                          "reset_after_seconds": 396145, "reset_at": 1791952635 }
  },
  "additional_rate_limits": [
    { "limit_name": "gpt-reserve", "metered_feature": "base_model_inference",
      "rate_limit": { "primary_window": { "used_percent": 27,
                                          "limit_window_seconds": 604800,
                                          "reset_at": 1792147135 },
                      "secondary_window": null } }
  ],
  "credits": { "has_credits": false }, "spend_control": { "reached": false }
}
```

解析规则（**窗口必须按时长分类，绝不按槽位**）：

- 遍历 `rate_limit.primary_window` / `rate_limit.secondary_window` 两个槽位，按窗口
  自带的 `limit_window_seconds` 认窗口：`18000` → 5 小时（tier 名 `5h`），
  `604800` → 7 天（tier 名 `7d`）。**槽位不恒定**：真机观察到「7 天窗口跑在 primary
  槽、`secondary_window` 为 `null`」的返回——按槽位认会把这一行标成 5h 并丢掉 7d。
- 认不出的窗口（将来新增的时长）**不呈现，更不按槽位硬套**成 5h / 7d。
- `used_percent` 是**已用**口径，统一换算成剩余百分比（`100 - used_percent`，
  clamp 0–100）后复用其余 provider 的同一条 tier 展示路径（三档配色 + 倒计时）。
- 重置时间优先取绝对时刻 `reset_at`，其次取相对秒数 `reset_after_seconds`
  （按查询时刻换算）；两者都缺就留空——前端不画倒计时，而不是画 0。
- **某个窗口缺席时仍画这一行、标「暂无数据」**（占位由 `planTierRows` 按
  provider id 分流，只对 OpenAI 开；两个窗口都缺席时显示「暂无额度
  数据」），**任何情况下都不把缺席窗口补成 100%**——那是最容易被读成「额度充足」
  的假数据。
- `additional_rate_limits[]`（`gpt-reserve` / `base_model_inference`，只有 7 天一档）
  是**另一个额度桶**，本版本范围限定在 codex 主桶，不展示、不参与换算——记录在
  此以免被当成漏解析。同理 `credits` / `spend_control` / 顶层的 `plan_type`（如
  `plus`）本版本都不展示：`plan_type` 要透出就得给 `ProviderView` 加字段并一路
  穿到缓存条目，而 `subscription.rs` 是反棘轮文件（预算 896 行、只许下调），为
  一个词挤出那几行不划算——用户的账号页本来就写着自己是哪个套餐。
- `rate_limit` 缺失 / 非对象按结构不认识处理：截断摘要写进 Shell 日志，分区给出
  带下一步的错误文案。HTTP 401/403 → `credential_status: expired`（文案指向
  「重新登录 OpenAI 账户」，与另外六家的「更新 API Key」不同源）。

### 厂商 opencode 的 Go 套餐：`/zen/go/v1/usage`

| 项 | 值 |
| --- | --- |
| 端点 | `GET https://opencode.ai/zen/go/v1/usage` |
| 认证 | `Authorization: Bearer <内核模型设置里 opencode-go provider 的凭据>`（引用名 `OPENCODE_GO_API_KEY`，与 opencode 自己的 `auth.json` 无关，见「凭据设计」） |
| 出处 | **第一方但未文档化**：社区实现（[opencode-plan-usage](https://github.com/uoiszero/opencode-plan-usage)、CodexBar 的 `OpenCodeGoUsageFetcher`）消费这个端点；2026-10-12 真机 HTTP 200 核实。**它家自己的用量界面不是这条取数路径**：2026-10-13 实测同一分钟它家界面 weekly 已显示 `1% used`、端点给的却是 `0`（见解析规则第二条） |

响应结构（2026-10-12 真机，原样；样张不含身份信息，密钥不进仓库）：

```json
{"usage":{"rolling":{"status":"ok","percent":1,"resetsAt":"2026-10-12T18:03:17.000Z"},
          "weekly": {"status":"ok","percent":0,"resetsAt":"2026-10-19T00:00:00.000Z"},
          "monthly":{"status":"ok","percent":0,"resetsAt":"2026-11-12T12:34:27.000Z"}}}
```

解析规则：

- 窗口**按字段名认**：`rolling` = 滚动 5 小时、`weekly` = 周、`monthly` = 月。三个窗口没有
  `limit_window_seconds` 那样的自描述字段，字段名本身就是语义，因此**不按时长猜、更不按
  槽位猜**（与 OpenAI 那节同一条纪律：认窗口要靠窗口自己说的话）。
- `percent` 是**已用**百分比，统一换算成剩余（`100 - percent`，clamp 0–100）后复用其余
  provider 的同一条 tier 展示路径（三档配色 + 重置倒计时）。窗口短名直接给显示形态：
  `5h` / `7d` / `1mo`——套餐卡的名称列只有 22px。
- **`percent` 是整数百分比：不足 1% 的用量在端点里就是 `0`，而且可能比它家界面晚一拍**
  （2026-10-13 实测：08:14–08:19 连查三次都是 `0/0/0`，08:37 变成 `1/1/0`；四种请求头
  形状——`User-Agent: dsh-xlink/<版本>` / 追加 `Accept: application/json` / curl 默认 UA /
  gzip——返回逐字节相同，**差别只在时间**。同一分钟用户截到的它家界面已经是 weekly
  `1% used`）。所以卡上显示「剩余 100%」时真值可能是「已用 0.6%」：**这是端点的整数
  截断与更新时机，不是解析缺陷**，改这一条之前先按上面的样张复测。它家界面读的是
  **带登录态**的 `/workspace/<id>/go` 页面（社区实现 CodexBar 从它的 SSR 里抓
  `usagePercent`，那个值可以带小数；该实现还踩过「把 ≤1 的整数百分比当分数乘 100」的
  坑），两条路径不是同一个取数精度，**不要期待逐点一致**。为了让用户能直接和它家界面
  比对，套餐卡的额度行在倒计时旁显式给出「已用 X%」（与接口同向；主数字与进度条仍是
  剩余口径，见「前端展示」一节）。
- `resetsAt` 是 **ISO 8601 字符串**而不是 epoch 毫秒，走共享的时间戳容错解析（RFC 3339；
  数值形态同样兼容）。读不出来就留空——前端不画倒计时，而不是画 0。
- 某个窗口字段缺失 / 类型不合只跳过该窗口；`usage` 缺失或不是对象 = 结构不认识（截断摘要
  写进 Shell 日志 + 确定性提示）。三个窗口都读不出来时返回空 tier 列表 → 分区显示
  「暂无额度数据」，**绝不补一行 100%**。
- `status`（真机 `ok`，社区实现记过 `rate-limited`）本版本不透出：窗口的核心读数已经是
  「已用百分比 + 重置时刻」，额度用尽时 percent 到 100（剩余 0 → 红条），再加一个语义未经
  核实的徽章只会让人猜它是干什么的。等第二处证据再决定。
- HTTP 401/403 → `credential_status: expired`，文案指向「到工作台的模型设置更新
  opencode-go 的 API Key」（Go 套餐密钥在 opencode.ai 的 Zen 控制台生成）。**这个域名在
  Cloudflare 后面**，按出口签名拦人时同样是 403（2026-10-12 实测 Python-urllib 的 UA 被
  拦，curl / node 的 UA 都过）；壳发的请求统一带 `dsh-xlink/<版本>` 的 UA。若某天出现
  「密钥明明有效却报凭据无效且 HTTP 403」，先怀疑出口签名，别让用户去重发密钥。
- **route 归类认 `opencode-go` 与 `opencode` 两个官方 route 名，不按前缀猜**
  （2026-10-13 修订，此前只认 `opencode-go`）：内核目录里 `opencode-go`（Go）与
  `opencode`（Zen）是并列两行，引用名分别是 `OPENCODE_GO_API_KEY` /
  `OPENCODE_API_KEY`。**两行都认的判据是实测**：容量端点认的是 workspace 的那把
  Key，与 route 名无关——只配了 Zen 行的账号，同一把 Key 打 `/zen/go/v1/usage`
  得到 HTTP 200 与三窗口（2026-10-13 真机；opencode 自己的模型也是「一个
  workspace 一把 Key，Go 是 workspace 的订阅」）。旧写法只认 `opencode-go`，于是
  route 叫 `opencode` 的账号**整条分区不显示**（2026-10-13 用户报的就是这个）。
  `opencode-ox` / `opencode-zen` 这类自建 route 仍然不认——按前缀猜等于替用户
  猜账号。取凭据时用的是**那一行自己写的 `apiKeyEnv`**，所以两行同时存在时命中
  哪一行都能查到同一个账号的容量。
- **官方文档里没有「Go 套餐余额」接口**（2026-10-13 核对 opencode v2 文档）：
  `/v2/docs/console/go` 只给「每模型月度美元上限 + 5h/周/月 = 20%/50%/100% 的
  折算规则」，`/v2/docs/console/billing` 说余额看 Console 的 Credits 卡片，
  而 `/v2/docs/console/api` 那套 Console API 是**服务账号**（`oc_sk_`）的
  workspace 配置与预算，不是个人订阅的余额端点。所以本功能继续用这个第一方
  用量端点（社区插件同源），**不引入新的凭据来源**。
- **残留缺口（如实记）**：两行 route 都没配、只往环境里 export 了
  `OPENCODE_API_KEY` 的用户，本功能按默认派生名 `OPENCODE_GO_API_KEY` 去找，
  判成未配置（分区不出现）——宁可少一个分区，也不拿猜出来的名字去查别人的账号。
  走模型设置页配置的用户（profile 里会写下 `apiKeyEnv`）不受影响。另一处未核实：
  **没有 Go 订阅的 workspace** 打这个端点会拿到什么状态码（手上没有那种账号）；
  无论哪种失败路径都不会补数据（见上一条 401/403 的处置）。第三处是**端点精度**：
  `percent` 只有整数、不足 1% 记 0，且可能比它家界面晚一拍（2026-10-13 实测，
  见解析规则第二条）。想和它家界面逐点一致只能去读它自己的登录态
  （`/workspace/<id>/go` 的会话 cookie），那与「不读另一个应用的凭据库」这条
  纪律冲突，**不做**；卡上改为并排给出「已用 X%」，让用户自己对照。

### 2api.store（TokenShop 中转）：`<origin>/v1/usage`

| 项 | 值 |
| --- | --- |
| 端点 | `GET <origin>/v1/usage`；**由内核模型设置里那一行自定义 provider 的 `baseURL` 推导**（`https://2api.store/v1` → `https://2api.store/v1/usage`；只填 origin 或直接填完整用量地址也认；只接受 HTTPS，推不出来就报可操作错误且**不发请求**） |
| 认证 | `Authorization: Bearer <该自定义 provider 行自己写的 apiKeyEnv 解析出的 Key>`（本机实测 route 名 `z-2api`、引用名 `Z_2API_API_KEY`、`baseURL: https://2api.store/v1`） |
| 出处 | 2api.store 官方文档「用量与计费」（2026-10-18 核对）与 cc-switch 自定义脚本提取器（用户提供）；2026-10-18 用钱包模式真机 HTTP 200 核实字段形状。国内优化线路只换域名、路径不变 |

识别规则（`usage/credentials.rs::classify_route`）：route 名含 `2api` **或** `baseURL` 主机是
`2api.store`（含子域）时归到本 provider。**不做通用的「任意自定义 provider 都试一下
/v1/usage」**：哪个中转站跑着带这个端点的服务无从得知，认错等于拿用户的 Key 去打一个
不相干的地址。凭据取那一行自己写的 `apiKeyEnv`（没有默认派生名可回落）。

响应（官方文档 + 2026-10-18 真机字段形状；金额为示例 / 虚构值）：

```json
{"balance":149.74,"mode":"unrestricted","planName":"钱包余额","remaining":149.74,
 "unit":"USD","isValid":true,
 "usage":{"today":{"requests":0,"total_tokens":0,"cost":0},"total":{"requests":2,"total_tokens":19114,"cost":0.048}},
 "daily_usage":[{"date":"2026-08-28","requests":2,"total_tokens":19114,"cost":0.048}]}
```

解析规则（与用户提供的 cc-switch 自定义脚本口径一致）：

- 剩余额度：`remaining` → `quota.remaining` → `balance`；数字与数字字符串都接受。
- 单位：`unit` → `quota.unit` → `"USD"`。
- 凭据是否可用：`is_active` → `isValid` → 缺省 `true`。false 时视图 `is_available: false`，
  前端显示「密钥已停用或已过期，无法发起调用」——**与 DeepSeek 的「余额不足」文案分开**
  （这条接口的 false 来自密钥状态，不是欠费）。
- 金额展示：`>= 1` 保留两位小数，`< 1` 保留至多 4 / 6 位并裁掉末尾零（余额只剩几美分时
  不画成 0.00）；只做展示取整，不参与任何计算。
- 额度模式（`mode: "quota_limited"`）额外返回 `quota`（limit / used / remaining）与
  `rate_limits[]`；**本版本只展示一个剩余额度读数**：`rate_limits[]` 的 5h / 1d / 7d
  窗口、`subscription`、`usage` / `daily_usage` / `model_stats` 都不透出。真机这把 Key 是
  钱包模式，没有窗口样张可核；用户提供的那份提取器同样只取一个 `remaining`——没有真实
  样张的窗口语义不在这里猜。将来要展示窗口时，把它按 `CacheTier` 换算并复用套餐类的
  展示路径。
- 端点推导失败 / 响应没有剩余额度字段 / 非 JSON 都按确定性失败处理：保留上次数据、把
  截断摘要写进 Shell 日志，**绝不画成 0 余额**。
- HTTP 401/403 → `credential_status: expired`，文案指向「到工作台的模型设置更新这个
  自定义 provider（Base URL 指向 2api.store）的 API Key」。
- **不执行自定义脚本**：cc-switch 的 `extractor: function(response) {...}` 是它自己的脚本
  引擎能力；本壳只实现上面这份内置语义（原因见「不在 v1 范围」）。

### Antigravity（Google）：本机 `agy usage --json`

| 项 | 值 |
| --- | --- |
| 调用 | `agy usage --json`（2026-12-03 真机 agy 1.5.23；1.5.22 起才有这个子命令，不建会话、`num_turns = 0`，不消耗额度） |
| 认证 | 不归壳：CLI 用它自己的 Google 登录（Windows 凭据管理器 / macOS 钥匙串 / 文件存储）。壳不读、不解析、不保存该凭据 |
| 前置条件 | 「设置 → Gemini · Antigravity」里由用户确认过的 CLI 路径通过 `check_program`。没确认或路径失效时分区的 `configured` 为 false、整个分区不出现（2026-12-02 起没有单独的 ACP 启用开关） |
| 出处 | 官方 CLI 的第一方命令；响应形状 2026-12-03 真机核实（`command.data.groups`）。Orca（`stablyai/orca`）用同一条 CLI 路径（它用 `-p /usage` 兼容更旧的版本） |

响应（真机，节选）：

```json
{"status":"SUCCESS","num_turns":0,"command":{"name":"usage","data":{"groups":[
  {"name":"Gemini Models","buckets":[
    {"id":"gemini-weekly","window":"weekly","remaining_fraction":0.5158,"reset_time":"2026-12-08T09:26:33Z"},
    {"id":"gemini-5h","window":"5h","remaining_fraction":0.4090,"reset_time":"2026-12-03T11:30:22Z"}]},
  {"name":"Claude and GPT models","buckets":[
    {"id":"3p-weekly","window":"weekly","remaining_fraction":0.7469,"reset_time":"1970-01-01T00:00:00Z"},
    {"id":"3p-5h","window":"5h","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"}]}]}}}
```

- 行名 = 分组短名 + 窗口：`Gemini 7d` / `Gemini 5h` / `Claude/GPT 7d` / `Claude/GPT 5h`
  （分组名去掉 agy 的 `Models` 后缀，`Claude and GPT` 压成 `Claude/GPT`）。一组一行的
  短名放不下分组前缀，卡片给这四行加宽名称列，其余 provider 仍是 22px。
- `remaining_fraction` 是**剩余**比例；`disabled: true` 的桶跳过；未知 `window` 跳过
  （没有可靠时长语义，不猜名字）。
- `reset_time` 为 `1970-01-01T00:00:00Z` 表示「已经刷新过」，按没有重置时间展示，
  不画一个每次刷新都「即将重置」的倒计时。
- 未登录 / CLI 过旧（没有 `usage` 子命令）给可操作提示；超时按瞬时失败保留上次结果。
  不把 CLI 原文回显到面板（可能带账号信息），未知失败只指向「终端运行 `agy usage`」。

### OpenDesign：控制面 `billing/preflight` + `wallet/balance`（2026-12-31）

| 项 | 值 |
| --- | --- |
| 凭据 | Control Key（`vela_ctrl_…`）+ workspace ID；由「AI账号 → 连接 OpenDesign」的 vela 设备码登录取得并存入壳侧加密 OpenDesign vault。模型推理 Key（`sk-amr-…`）不能查额度，不用于这里。 |
| 端点（只读 GET） | `https://amr-api.open-design.ai/api/v1/workspaces/current`（解析工作区）、`/api/v1/workspaces/{id}/billing/preflight`、`/api/v1/workspaces/{id}/wallet/balance`；Bearer Control Key + `x-vela-workspace-id`，不发 Cookie、不跟随重定向。 |
| preflight | `codingPlan.eligible` / `tier` / `windows[]`（`durationSeconds` 18000→`5h`、604800→`weekly`；`usedCredits` / `limitCredits` / `remainingCredits` 为十进制字符串；`resetsAt` ISO 或 null）。`tier` 映射为档位（Go / Go Plus / Go Pro / Go Max / Go Ultra）；`eligible:false` 不显示窗口，不猜零额度。 |
| 钱包 | 要求 `billingScopeVersion == 2`、工作区与成员身份匹配、`balanceUsd` 为金额字符串（数字也透传）。钱包失败时用 preflight 顶层 `balanceUsd` 兜底；身份不一致拒绝展示；钱包和额度独立查询，不互相伪造 0。 |
| 设备码授权 | 用户点击按钮后 POST `/api/v1/cli/device-authorizations` 与轮询 `.../{deviceId}/token` 建授权会话，成功后响应顶层返回 `controlKey` 与 `runtimeKey`。这是仅有的两个授权 POST；不写订阅、钱包、API Key 或工作区，也不把 Control Key 发往模型网关 `amr-link`。Control Key 是控制面凭据、目前无网页自助吊销入口，日志与 UI 绝不回显。 |

## 凭据设计

### 复用当前内核模型凭据

查询 Key 不由 dsh-xlink 重新收集，也不写入 Shell 自己的 `settings.json`。查询时复用当前
DSH 实例 / profile 已配置的模型凭据：

- 当前实例由 Shell 的默认实例解析器确定；凭据根目录是
  `paths::instance_dsh_home(family, instance_id)`，即该实例的 `DSH_HOME`。
- DSH 的本地凭据提供方默认把引用值存于 `<DSH_HOME>/.credentials.yaml`。旧版
  `settings.yaml` 只作为内核迁移输入，不能作为新实现的凭据来源。
- provider 到 credential reference 的解析必须沿用当前 profile 的 `apiKeyEnv`；只有
  profile 没有显式引用时，才使用内核模型页同样的派生规则，例如 provider route
  `minimax-cn` 的默认引用为 `MINIMAX_CN_API_KEY`。DeepSeek 的实际引用以 profile
  `apiKeyEnv` 为准，不能从 route 名称臆造。
- 凭据优先级必须与 DSH 一致：启动环境快照优先，其次是 `.credentials.yaml`，再其次是
  DSH 支持的 `.env` 回退层。若 Shell 无法完整复现该解析优先级，就必须通过内核提供的
  受控代理完成查询，不能声称使用的是“当前模型 Key”。
- dsh-xlink 只读取当前实例实际引用的值，用于构造 HTTPS 请求头；不把原始值返回给 UI、
  不写入缓存、不写入 Shell 日志，也不提供独立的保存 / 清空凭据操作。

DSH 的 `credentials.describe` 只返回 `configured`、来源和可写性，不返回秘密值；因此不能
通过工作台 Remote API “提取” Key。若采用直接读取凭据文件，必须在 Rust 侧实现严格的
只读、路径约束、权限检查和格式解析，并覆盖环境层 / 文件层的优先级；若采用内核代理，
则代理必须只返回查询结果，不能把 Key 回传给 Shell。

**OpenAI 是唯一的例外，例外是刻意的**：它的额度查询用不到任何内核模型 Key，用的是壳
自己那次 Sign-in-with-ChatGPT 授权的 access token（`crate::openai` 的加密 vault，
文件密钥在系统凭据库）。因此该 provider 不走上面这条解析链，`subscription.rs` 也
**不在自己这里解密**——读取入口是 `openai::refresh::ensure_fresh_access`（顺带保证
令牌新鲜，过期时先走既有刷新链），由 `usage/subscription_openai.rs` 调它。其余六家
的「复用当前内核模型凭据」前提一字未改。

**Antigravity 是第二个例外，且与 OpenAI 的例外不同**：它既不用内核模型 Key，也不用壳
自己的 OAuth vault，而是调用**用户在设置里确认过的本机官方 CLI**。壳只以
`usage --json` 读一次 JSON：不读 CLI 的凭据文件、不接收令牌、不保存任何账号信息；
确认过的 CLI 路径就是这条查询的显式许可（没确认或路径失效时整个分区不出现）。

这条兼容性是本功能的硬前提：如果 MiniMax Token Plan 接口拒绝当前 dsh provider 的模型凭据，
就不能通过 Shell 另加一个“订阅 Key”输入框绕过；应暂停 MiniMax 展示，并在 dsh 内核增加
只返回额度结果的查询能力后再接入。错误提示必须明确说明“当前模型凭据不能用于该接口”，
不能把一个按量 Key 当成 Token Plan Key 继续重试。

**opencode 的 Go 套餐也只走这条内核凭据链，不读 opencode 自己的登录文件**（2026-10-12 用户要求
接入 opencode 的容量展示时明确下来的）。用户机器上确实存在
`~/.local/share/opencode/auth.json`（opencode CLI 自己的凭据库），读它技术上可行——社区
的 opencode 插件就是这么做的——但那是**另一个应用的凭据库**：读它等于本功能多一条用户没
同意过的凭据来源，而 Codex 额度那条已经为「跨应用凭据读取要显式许可」立过规矩。因此
opencode 的密钥取内核模型设置里这家那两行取源各自写的 `apiKeyEnv`
（`opencode-go` → `OPENCODE_GO_API_KEY`，Zen 的 `opencode` → `OPENCODE_API_KEY`；后者
2026-10-13 起也认，实测同一把 workspace Key 能查 Go 容量），用户配一次两处都在用；
`auth.json` 一个字都不读，面板与文档也不提它（避免用户以为「在 opencode 里登录就够了」）。

### 设置页交互（`SettingsPanel.vue`）

设置页**不设「套餐用量查询」卡**（真机反馈：与「用量分析」页的套餐卡重复——
展示、刷新、测试入口都由那张卡承担），也不把 Key 加入 Shell `Settings`。当前 dsh
模型设置页仍是唯一的凭据编辑入口：

- 「用量分析」页的套餐卡承担原本规划给设置页的入口：「刷新」即
  `get_subscription_usage(force=true)` 的逐 provider 测试；凭据未配置时卡头提供
  「前往模型设置」（打开工作台）。
- Key 失效时错误横幅提示用户回到工作台模型设置更新对应 provider；错误信息不得回显
  Key 或凭据文件内容。
- 由于凭据属于实例，切换实例后必须重新解析凭据、重新判定 configured 状态，并读取该
  实例自己的订阅缓存。

## 架构落点

新增独立模块 `src-tauri/src/subscription.rs`，与 `usage.rs` 同级同风格：

| 关注点 | usage.rs（本地统计） | subscription.rs（本功能） |
| --- | --- | --- |
| 数据源 | 实例 sessions 目录（zstd 增量扫描） | 七家云端 HTTPS 接口（六家第一方未文档化 / 轻文档化 + 用户自定义中转 2api.store）+ 一家本机官方 CLI（Antigravity） |
| 持久化 | `<instance>/usage/state.json` | `<instance>/subscription-cache.json`（Key 跟随当前 DSH 实例 / profile，缓存必须按实例隔离） |
| 状态文件 | `state.rs` 容错读 + 原子写，`STATE_SCHEMA = 1` | 同一套路，`CACHE_SCHEMA = 2`；缓存绑定实例、profile 与 credential fingerprint；「条目不存在」（未配置）与「条目存在但 `credential_status: expired`」（凭据失效）是两个互斥状态 |
| 并发控制 | `SCAN_LOCK` | `FETCH_LOCK`：同 provider 在途请求去重（singleFlight 的 Rust 侧形态） |
| 新鲜度 | 45s 扫描窗口 + UI 60s TTL | **5 分钟缓存 TTL**；force 越过 |

### HTTP 栈适配（与 cc-switch 的关键差异）

cc-switch 用 reqwest async；本仓库用 **ureq 3 阻塞式**（`default-features = false`，
`features = ["json", "rustls"]`，无 gzip——见 `Cargo.toml` 既有注释）。因此：

- 查询函数写成阻塞函数，由 Tauri 命令经 `tauri::async_runtime::spawn_blocking` 调用
  （与 `usage_view` 同款），不引入新依赖、不动 Cargo.toml。
- 超时 15 秒；错误处理对照 `releases.rs` / `pkg.rs` 的既有惯例（连接失败、超时、
  非 2xx、响应非法 JSON 各自有明确文案）。

### 错误通道语义（统一版，替代规划稿的两处矛盾表述）

沿用 cc-switch 的二分，但**重试语义只有一条规则**：

- **瞬时失败**（网络不可达 / 超时 / 读体中断）→ 命令返回 `Err(文案)`；**缓存不写、
  不删**——前端 keep-last-good 继续展示旧值 + 一条「查询失败」横幅。绝不把失败
  渲染成「0 余额 / 0%」误导用户（与 `state.rs`「不存在 ≠ 损坏」同一哲学）。
- **确定性失败**（Key 失效 / 业务错误码 / 响应结构不认识）→ 命令返回
  `Ok(success=false, error=…)`；缓存条目**保留旧 tiers 但置 `credential_status`，
  并写入 `error` 字段**。
- **重试规则**：`credential_status == "expired"` 的条目**不参与自动刷新**（避免拿失
  效 Key 反复打接口），卡片 mount 的 TTL 拉取跳过它；**用户 force（点刷新 / 测试
  连接）永远重试**。余额不足（`is_available == false`）不算 expired，照常参与 TTL
  刷新。

### 缓存文档（`<instance>/subscription-cache.json`）

```json
{
  "schema": 2,
  "instance": { "family": "dsh", "id": "default", "profile": "web" },
  "providers": {
    "minimax_cn": {
      "credential_ref": "MINIMAX_CN_API_KEY",
      "credential_fingerprint": "sha256:…",
      "kind": "plan",
      "tiers": [
        { "name": "5h", "remaining_percent": 73.2, "resets_at_ms": 1761308400000 },
        { "name": "weekly", "remaining_percent": 41.5, "resets_at_ms": 1761900000000 }
      ],
      "credential_status": "valid",
      "queried_at_ms": 1761308400000,
      "error": null
    },
    "deepseek": {
      "credential_ref": "DEEPSEEK_API_KEY",
      "credential_fingerprint": "sha256:…",
      "kind": "balance",
      "is_available": true,
      "balances": [
        { "currency": "CNY", "total": "110.00", "granted": "10.00", "topped_up": "100.00" }
      ],
      "credential_status": "valid",
      "queried_at_ms": 1761308400000,
      "error": null
    }
  }
}
```

- `credential_ref` 只能记录当前 profile 使用的引用名，不能记录 Key 值。
- `credential_fingerprint` 是用于判断缓存是否仍属于当前凭据的不可逆摘要，不参与 UI 展示；
  当前引用解析出的值或来源发生变化时，旧数据必须先标记为 stale，不能当作当前账号数据。
- 未配置模型凭据的 provider **不产生缓存条目**（UI 据此区分「未配置」与「失效」）。
- `tiers` / `balances` 存的是**上一次成功**的数据；确定性失败时旧数据不动，只更新
  `credential_status` 与 `error`。
- 文件损坏按 `usage_ctx()` 同款文案处理（提示可删除重建），绝不静默清空。

### 多账号逐账号额度（OpenCode / MiniMax 国内站 / OpenDesign）

账号池里有 ≥ 2 个账号时（`usage/subscription_accounts.rs`），除主查询外再给出逐账号额度：

- 缓存：逐账号条目以 `<provider>::<账号 id>` 为键存进同一份缓存文档的 `account_quotas`，
  条目结构、5 分钟 TTL、keep-last-good 与凭据指纹绑定都和 `providers` 相同。
- 查询与增删账号、切换共用当前提供商的锁，在锁内先读账号库，再持状态锁读取顺序和当前账号。发出额度请求前释放两把锁。状态文件缺失按首次使用处理，损坏或不可读取时在受影响的额度卡片显示错误，不清理该池缓存，不改写状态文件，修复后刷新即可。
- 谁是「使用中」：状态文件里有当前账号 id 就用它；没有时用主查询结果的凭据指纹去匹配池里的 Key。
  匹配到的账号直接复用主查询结果（零额外请求），其余账号并发各发一次请求，结果按账号顺序写回。
- 少于 2 个账号时返回空列表并清掉该 provider 的逐账号缓存。**读账号库失败（钥匙串锁着 / 拒绝授权）
  不等于没有账号**：保留 `account_quotas` 且不写盘，下次查询成功自然收敛。
- 明文 Key 不进缓存、日志或视图；视图只带账号 id、标签、是否使用中、查询时间、错误文案与各窗口剩余百分比。
- 展示：套餐卡与账号面板按账号列出额度。会话顶栏额度条支持鼠标悬停，或用 Tab 选中提供商后按 Enter / 空格打开详情。用 Tab 选择「解冷」「切换」，Enter / 空格执行，Esc 返回原按钮。浮窗按账号显示卡片
  （独立窗口 `session-quota-popover`，权限见[窗口架构](../../architecture/window-architecture.md)）。

### Tauri 命令（2 条，不单独设计 test 命令）

```
get_subscription_usage(provider: Option<String>, force: Option<bool>) -> Result<SubscriptionView, String>
open_subscription_window(app: AppHandle) -> Result<(), String>
```

- `provider = None` 返回全部已配置 provider；`Some(id)` 只查一个——「测试连接」直接
  复用 `Some(id) + force=true`，不另设命令。
- `SubscriptionView`：`providers: Vec<ProviderView>`，每个含 `id` / `kind` / 
  `configured` / `credential_status` / `error` / `queried_at_ms` / `tiers` 或
  `balances`。全部字段 `serde::Serialize`，前端零推导。
- `open_subscription_window` 与 `open_usage_window` 同一条路：新 OS 线程建窗
  （Windows 主线程同步建 webview 会死锁）、mpsc 回传结果、20s 超时兜底；已有窗口
  先 `destroy()` 再重建（窗口只读，重建即顺手 force）。

## 前端设计

### 状态模块（`ui/src/subscription.js`，与 usage.js 同构）

**keep-last-good 在前端显式落地**（cc-switch 靠 react-query 天然行为，本仓库的
`async.js` 没有这层，必须自己写）：

```js
export const subscription = reactive({
  loading: false,
  data: null,     // 上一次成功结果；失败时不清空
  error: null,    // 最近一次失败的用户文案；成功时置 null
  loadedAt: 0,    // Date.now()，60s 内免重复请求（与 usage 卡片同款 TTL）
});
```

`loadSubscriptionSummary()`（TTL 内复用）、`refreshSubscription(provider)`（force）、
`openSubscriptionWindow()` 三个动作，失败路径只写 `error` 不动 `data`。2026-10-28 起
`openSubscriptionWindow()` 不再被任何面板调用（卡片入口已移除），函数与 Rust 命令保留。

### 用量分析页（`ui/src/usage/UsageAnalysisPanel.vue`，2026-10-28；2026-12-06 拆页签；2026-12-26 套餐与工作台再拆分）

页面顶部有四个页面级页签：「套餐额度」「工作台用量」「三方工具」「AI 账号」，默认打开「套餐额度」。
「套餐额度」放这张套餐卡（组件 `ui/src/subscription/SubscriptionUsageCard.vue`）；「工作台用量」放内嵌
`UsageWindow` 的工作台用量；「三方工具」只放外部工具（ChatGPT / MiniMax / Orca 来源页签、覆盖条与统计），
不含套餐卡，也不含工作台那一份账。各页签用 `v-show` 保持挂载，工作台用量与三方工具各自保留时间范围与刷新按钮，
来回切换不重置已加载的数据与选择。卡仍是**独立的只读卡**、内容**直接展示、
无折叠**——真机反馈折叠态摘要行会被错误文案挤成多行，且与横幅、分区三处重复。卡内
「查看详情」入口已移除。

2026-10-28 复核两扇独立窗口的实际内容（模型用量窗 = 同一个 `UsageWindow` 组件 +
窗口 chrome；套餐窗 = 本卡 + 窗口 chrome）后决定：**不恢复入口、不新增详情弹窗**。
套餐窗比卡多出的有效信息只有两处，已并进卡：卡头 ⓘ 的 tooltip 末尾补「当前查询
实例 `dsh/<id> · profile <name>`；失败时保留上一次成功的数据」（数据来源
`subscription.data.instance`），分区年龄胶囊在从未查询成功时显示「尚未查询」并给出
正确悬停说明。其余差异（纵向全宽分区、tier 全名、底部状态条、跨窗口跳转）属窗口
排版或已过时，不搬。

```
套餐用量
  ⚠ DeepSeek：凭据无效或无权限（HTTP 401）。请到工作台的模型设置更新…
  MiniMax Token Plan                     查询于 2 分钟前
  5 小时窗口   ███████░░░░  剩余 73%   3 小时 47 分后重置
  本周窗口     ████░░░░░░░  剩余 42%   4 天 11 小时后重置
  DeepSeek 按量余额
  CNY 余额：¥110.00  凭据失效
      赠金 ¥10.00 · 充值 ¥100.00
  [刷新] [前往模型设置]
```

- 完整可操作错误文案只出现在卡顶的错误横幅；provider 分区与横幅不重复铺长文，
  仅用**短状态词**（「凭据失效」「查询失败」）就近标注。
- 「查询于 X 分钟前」由 `queried_at_ms` 派生——5 分钟 TTL 内数据会陈旧，必须给用户
  时间坐标。
- 未配置任何模型凭据：不发请求，只显示「未配置可查询的模型凭据 · 前往模型设置」。
- 「查看详情」按钮已随卡片迁入时删除；`open_subscription_window` 与独立窗口仍保留，
  但面板不再调用（入口隐藏 ≠ 能力删除）。

### 独立窗口（`ui/src/subscription/SubscriptionWindow.vue` + capability）

**界面入口已于 2026-10-28 移除**（卡片与详情都并进「用量分析」页）；本节保留为
组件 / capability 的维护说明，窗口模式（`?subscription=1`）行为不变。

完全复刻 usage-viewer 范式：

- URL `?subscription=1` 挂载；`src-tauri/capabilities/subscription-viewer.json`
  仿照 `usage-viewer.json`，只授予 `get_subscription_usage`。
- 尺寸直接复用 `window::USAGE_VIEWER_SIZE`（760×800，min 720×520），不新增常量；
  吸附 / 拖动跟随（`dock_position_logical` + `attach_dock_listener`）白拿。
- 窗口内容：各 provider 分区 + 「刷新」（force）。v1 不画历史曲线（要曲线得在
  缓存里保留快照序列，等用户反馈再决定），但窗口底部放一行链接说明「本地 token
  用量统计见模型用量窗口」，用 `open_usage_window` 互跳；「前往模型设置」跳回工作台的
  provider 设置页。
- 窗口打开即 `refreshSubscription()`（force 全量）。

### 展示规则

- **进度条三档配色**（按**剩余**百分比，与 cc-switch 的已用口径相反，tooltip 里
  双向注明「已用 X% · 剩余 Y%」）：

  | 剩余 | 颜色 |
  | --- | --- |
  | ≥ 50% | 主题绿 `--accent` |
  | 20–49% | `--el-color-warning` |
  | < 20% | `--el-color-danger` |

  不做闪烁 / 脉冲动画（项目静态优先的既有哲学）。
- **重置倒计时**：紧凑格式 `1d15h` / `3h47m`，前置倒计时 icon（Timer）；
  完整中文描述（`1 天 15 小时后重置`）放 hover title。格式化函数在
  `ui/src/labels.js`（时间相关展示的既有去处），供卡片与窗口共用。
- **额度行同时给出「已用 X%」**（2026-10-13 用户拿 opencode 界面截图报「weekly
  的 1% 没显示出来」后补）：主数字与进度条仍是**剩余**口径，但厂商自己的界面
  基本都写已用（opencode 的界面上就是 `1% used`），只给剩余时用户拿自家界面
  一比就会以为我们算错了。已用读数与倒计时同处条下那行小字，两个读数互补、
  和恒为 100；由 `tierRow` 的 `usedPercent` 产出（`percent` 仍是剩余，套餐卡与
  独立窗口共用同一份纯函数）。opencode 那家的 hover title 另附「接口只给整数
  百分比（不足 1% 记 0，可能比 opencode 自己的界面晚一拍）」——那句话是这条
  差值的唯一解释，别删。
- **tier 短名**：进度条行名用 `5h` / `7d`（真机反馈「5 小时窗口 / 本周窗口」
  过长）；无限周额度以「♾️ 无限周额度」文本替代进度条。
- DeepSeek `is_available == false`：金额照常展示，右侧红色「余额不足，无法发起调用」。
- **余额行的三口径**（套餐卡与独立窗口同款，由 `ui/src/subscription.js` 的
  `balanceRow` 产出，两处共用）：主行 `余额：¥110.00`；次行（`flex` 独占一行、
  弱化色）`赠金 ¥10.00 · 充值 ¥100.00`；hover title 用等式口径
  `总余额 ¥110.00 ＝ 赠金（未过期）：¥10.00 ＋ 充值：¥100.00`。接口没返回明细则
  次行不渲染，title 写明「接口未返回赠送 / 充值明细」——**缺数据说缺数据，不补零**。
- MiniMax 国内 / 国际两个 provider 凭据都已配置时两个分区上下排列；只配置一个就只显示一个。

### 错误文案口径

本功能的错误详情（HTTP 状态码 + 截断后的响应摘要）直接内联展示在卡片 / 窗口上；
不得写入原始凭据或凭据文件内容。查询事件与错误仍应落入现有 Shell 日志，以便用户
通过「查看日志」反馈问题。文案统一为：

- 瞬时失败：「查询失败（网络不可达或超时）。已保留上次结果，可点击刷新重试。」
- 凭据失效：按 provider 定制——DeepSeek：「DeepSeek 凭据无效或无权限（HTTP 401）。
  请到工作台的模型设置更新 DeepSeek 的 API Key。」；MiniMax：「MiniMax 凭据无效或
  无权限（HTTP 401）。请到工作台的模型设置更新对应 provider 的 API Key（注意：
  查询套餐需用 Token Plan 页的订阅 Key，不是接口密钥页的按量 Key）。」
- 结构不认识：「接口返回了无法识别的数据结构，可能已改版。请到项目仓库反馈。」

## 实施步骤（4 步 + 1 步前置，每步独立可验证）

> 每步合并前跑 `cargo clippy --all-targets && cargo fmt`（Rust）与
> `npm run build:ui`（前端）；**每步涉及的新文件必须在同一提交里在
> `scripts/check-code-budget.mjs` 登记预算条目**（AGENTS.md 硬门禁）；文档随步同步，
> 步骤 4 做整体校对。

### 步骤 0：接口与凭据解析真机验证（先行）

使用当前 DSH 实例 / profile 已在模型设置中配置的真实凭据验证三件事；不得把 Key
复制到 Shell 设置或测试夹具中。样张只保存脱敏后的响应，原始响应不得进入仓库：

1. MiniMax `/coding_plan/remains` 的真实响应结构（字段名 / 时间戳格式 / 周层 status 取值）。
2. 当前 profile 的 `apiKeyEnv`、默认 provider reference 和实际凭据来源（环境、
   `.credentials.yaml`、`.env`）能否被 Shell 与 DSH 解析成同一把 Key。
3. `platform.minimax.cn` 站配置的凭据能否查询 `api.minimaxi.com`；不通则记录验证通过
   的入口，并回写本文档 3.1 节。
4. 直接读取凭据文件是否能满足权限、锁、热更新和跨平台要求；否则改为在内核侧增加
   只返回查询结果的受控代理，不能通过 Remote API 返回秘密值。

DeepSeek 侧用当前模型设置中的实际 provider 配置验证余额接口；错误响应按实际行为
对齐文案。

### 步骤 1：模块骨架 + DeepSeek 余额

- `subscription.rs`：当前实例 / profile 的 provider 与 credential reference 解析、
  只读凭据读取、不可逆 fingerprint、缓存文档读写（`state.rs` 容错读 + 原子写）、
  `FETCH_LOCK`、`query_deepseek`、错误通道实现。
- `paths.rs`：`instance_subscription_cache_file(family, instance_id)`，缓存与模型
  用量一样跟随实例，不放到 Shell 全局设置目录。
- `commands.rs`：`get_subscription_usage` 注册，并确保命令只使用当前实例解析出的凭据。
- 设置页只增加当前 provider 的 configured 状态、「测试连接」和「前往模型设置」，不增加
  Key 输入框、不增加 Shell Settings 字段。
- 概览页收起态「套餐用量」行（先只有 DeepSeek 金额）。
- 预算条目：`subscription.rs`、`SettingsPanel.vue` 增量。

验收：在 dsh 模型设置中配置凭据 → 概览显示 CNY / USD 余额；模型设置中改坏凭据 →
「凭据已失效」+ 旧值保留；断网 → 「查询失败」+ 旧值保留；切换实例后不会显示另一个
实例的余额。

### 步骤 2：MiniMax Token Plan

- `subscription.rs`：`query_minimax(resolved_credential, is_cn)`、`parse_minimax_tiers`
  （纯函数，步骤 0 样张做单测，覆盖：正常双窗口、无周限额 status=3、`model_remains`
  空、`base_resp` 业务错误、字段类型漂移）。
- MiniMax provider 与当前 profile 的凭据 reference 接线，不在 Shell 设置页复制 Key。
- 概览卡展开态：双进度条 + 重置倒计时 + 三档配色。

验收：在 dsh 模型设置中配置对应 provider → 双进度条正确；无周限额套餐 → 周条不渲染；
凭据失效 → 横幅 + 旧值保留。

### 步骤 3：独立窗口 + 体验打磨

- `SubscriptionWindow.vue` + capability + `open_subscription_window`。
- keep-last-good、`credential_status == expired` 跳过自动刷新、陈旧度展示。
- 「前往模型设置」「模型用量窗口互跳」以及主面板 / 独立窗口的数据同步。
- 独立窗口和主面板均显示当前实例与 profile，避免用户误解余额所属账号。

验收：窗口打开即 force；断网后窗口仍显示缓存 + 横幅；expired 后点刷新才重试；切换
实例或 profile 后不会继续展示原实例缓存。

### 步骤 4：文档与单测收口

- `docs/architecture/architecture.md` 模块清单加 `subscription.rs` 段（与 `usage.rs` 段并排）。
- `README.md` 在「模型用量」旁补「套餐 / Token Plan 用量」一节（含能力边界声明、
  dsh 模型设置是唯一凭据入口、实例作用域和错误处理说明）。
- 单测补齐：credential reference 解析与优先级、凭据文件容错读、缓存 schema / fingerprint、
  两个 parse 纯函数（MiniMax 样张 + DeepSeek 官方样张）。
- 安全验收：grep 新增路径确认原始 Key 不出现在 Shell UI、日志、事件、缓存、toast 或
  测试样张中。

## 风险与对策

| 风险 | 对策 |
| --- | --- |
| MiniMax 未文档化接口改版 | 步骤 0 真机样张固化单测；解析逐字段防御（缺字段跳过不整体失败）；错误文案引导用户反馈 |
| minimax.cn 账号体系与 minimaxi.com 不互通 | 步骤 0 首项验证；不通则换域名并回写文档 |
| 当前 profile 的 provider reference 与默认派生规则不一致 | 步骤 0 读取实际 `apiKeyEnv`；查询只使用 profile 解析出的引用，不按 provider 名硬编码覆盖 |
| 凭据来源在环境 / 文件 / .env 之间不一致 | 复用 DSH 的同一解析优先级；无法复现时改用内核侧只返回查询结果的受控代理 |
| 失败被渲染成 0 余额误导用户 | 错误通道硬约束：缓存不写不删，UI keep-last-good |
| 拿失效凭据反复打接口 | expired 条目跳过自动刷新，仅 force 重试 |
| 代码预算门禁拦住新模块 | 每步在同一提交登记预算（见实施步骤引言） |
| 多实例下不同账号 | 查询凭据、缓存和展示都绑定当前实例 / profile，不允许 Shell 全局缓存串用 |

## 不在 v1 范围

- Claude / Gemini 官方订阅配额、GitHub Copilot。Codex 仅支持上文明确许可的
  本机文件凭据查询，不支持拦截请求、刷新凭据或其它存储后端。
- Kimi / 火山方舟 / StepFun / SiliconFlow / OpenRouter / Novita 等其它 provider
  ——模块已按「每家一个 query + parse 纯函数」预留扩展位，逐家接入各约 100–200 行
  （智谱 GLM 编程套餐、opencode 的 Go 套餐与 2api.store 自定义中转已按此模式接入，见
  「接口规格」一节；`usage/subscription_api2store.rs` 即该模式的最新一例：`subscription.rs`
  只留下 provider 常量、展示顺序、标签与一条 dispatch，端点推导 / 响应解析 / 样张单测
  全在新文件里。它是唯一端点不写死的 provider，因此多收一份 baseURL 上下文）。
- 自定义 JS 查询脚本（cc-switch 的高级能力）——避免在桌面壳里引入 JS 沙箱。
- 用量历史曲线、自动刷新间隔设置、绝对 token 数估算——见能力边界与缓存章节。
- Key 加密存储——本功能不新增凭据存储；凭据安全策略由 dsh 内核的 credentials provider 负责，
  dsh-xlink 只读并使用，不复制、不修改、不在缓存中保存原始 Key。
