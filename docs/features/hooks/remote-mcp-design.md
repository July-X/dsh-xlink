# 让远程 AI 调用 Hook 收件箱

2026-12-02 · 首版实现与验收契约。客户端设置见[部署指南](lan-deployment.md#远程-ai-客户端通过-mcp-投递)。

远程 AI 在对话里收到「把本次构建结果发给我的 XLink」后，可以发现投递工具，调用一次，拿到可核对的入箱回执。这里的「远程」先覆盖另一台能访问接收器的可信内网机器，或能访问团队 HTTPS 入口的客户端。云端代连的 AI 服务还需要从它的网络到达该入口，并支持相应的鉴权方式。

## 用户怎么用

1. 在 XLink 的「Hook → 接入点」为 AI 建一个独立来源，例如「构建助手」。确认可信网卡、开启接收，并对这个来源启用「允许 MCP 调用」。
2. 面板展示 MCP 地址和凭据配置说明。用户把地址填入 AI 客户端，把接入点 Bearer 令牌填入客户端的密钥配置。配置模板只引用密钥变量。启用 MCP 的动作只修改来源设置，轮换令牌须单独操作。
3. 用户在远程 AI 中说「把 Win64 第 128 次构建的失败摘要发到 XLink」。工具发现后，AI 一次调用完成投递，显示事件编号。桌面收件箱按现有刷新机制展示同一条记录。
4. 用户稍后问「那条消息送到了吗」，AI 用事件编号查同一来源的回执。需要本机 DeepSeek 协助分析时，仍由桌面用户在详情页选择材料，检查工作台草稿后发送。[现有分析流程](deepseek-analysis-design.md)

## 接入位置

```text
远程 AI 客户端 ── Streamable HTTP ──→ /mcp/hooks/{endpoint_id} ────────┐
已有脚本、Jenkins ── Hook v1 HTTP ──→ /hooks/v1/endpoints/{id}/… ──┤
                                                                 ▼
                                       同一 Hook 接收器、来源校验与入箱事务
                                                                 ▼
                                            当前壳的 inbox.db → 桌面收件箱
```

MCP 服务由桌面壳提供。两种入口使用同一监听端口、已确认网卡和来源策略，壳运行且接收器开启时才可用。DSH、MiniMax 内核均无须启动。MCP 路径放在现有反代白名单 `/hooks/v1/*` 之外，已有部署可以单独决定是否对外转发它。[接收器](../../../src-tauri/src/hooks/server.rs) · [服务启停](../../../src-tauri/src/hooks/service.rs) · [局域网部署](lan-deployment.md)

仓库里已有 MiniMax 官网对话的 stdio MCP 实现，它由本机客户端启动并使用壳注入的回环凭据。远程接入的目标是填一次 URL 即可发现工具，故首选壳原生 Streamable HTTP。若目标客户端仅支持本机子进程，才考虑在客户端机器上加 stdio 转接器。[现有 stdio 实现](../../../plugins/official-chat/minimax/mcp/server.mjs) · [MCP 传输](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports)

## 首版工具契约

| 工具 | AI 提供 | 工具返回 |
| --- | --- | --- |
| `hook_submit` | 必填 `external_id`、`occurred_at`（RFC 3339）和非空 `text`。选填 `title`、`parameters` 对象 | `event_id`、`state`。无附件的首次成功投递在事务提交后直接返回 `ready` |
| `hook_receipt` | `event_id` | 同来源事件的 `event_id`、`state`、`received_at`（Unix 毫秒）。保留已清理、已过期等真实状态 |

举例，构建助手调用 `hook_submit` 时只需提供业务参数。工具发现、认证和 JSON-RPC 封装交给客户端处理。

```json
{
  "external_id": "win64-128-summary",
  "occurred_at": "2026-12-02T09:15:00+08:00",
  "title": "Win64 #128 构建失败",
  "text": "链接阶段找不到 app.lib，编译阶段已完成。"
}
```

预期业务结果为 `{"event_id":"evt_…","state":"ready"}`。AI 可以告诉用户「已入箱」并附事件号。服务端固定填写 `schema_version="1.0"`、`event_type="ai.message"`、`commit=true`。来源由认证决定，工具参数不含令牌、接入点选择、本机路径或附件 URL。文本和参数分别沿用现有 64 KiB 上限以及接入点允许的内容类型。[Hook 协议与限制](../../../src-tauri/src/hooks/protocol.rs)

**响应丢失时，重放原参数。** `external_id` 取稳定的业务标识，如构建号加消息用途。临时投递由调用方生成一次唯一值并保留本次调用的参数。发生时间参与现有内容指纹，因此重试必须保留原时间。同一来源、同 ID、同内容返回原事件，同 ID 不同内容返回 `event_conflict`。去重受现有事件及墓碑保留期约束。声明工具的输入和输出 schema，成功返回 `structuredContent` 及兼容用的文本结果。鉴权失败使用 HTTP 错误，未知方法使用协议错误，投递冲突等业务失败用 `isError: true` 和可读错误码表示。仅对限流、暂时不可用或响应丢失做有界重试。[入箱事务](../../../src-tauri/src/hooks/store.rs) · [MCP 工具契约](https://modelcontextprotocol.io/specification/2026-07-28/server/tools)

## 权限与部署

- 以接入点为授权单位，增加一个默认关闭的 MCP 开关，现有来源升级后保持关闭。发现和调用每次均验证来源开关、令牌、接入点归属及启用状态；轮换、停用或删除后，下一个请求即生效。每个 AI 使用独立来源，复用现有一次展示、只存摘要的 Bearer 机制。这个令牌仍具有该来源已配置的 v1 投递权限，面板应写明，并默认给新 AI 来源选文本与参数。
- 首版面向能配置 Bearer 请求头的客户端。可信内网直连 HTTP 会明文传输令牌与正文。需要加密时用团队已有 HTTPS 反代，单独放行 MCP 路径、限制真实来源，并按已有部署约定改写上游 Host。若客户端仅支持 OAuth 发现及登录，需另行接入授权服务，按 MCP 的资源元数据、资源受众与令牌校验规则联调。[授权规范](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization)
- 在现有 TCP 对端和 Host 校验之外，MCP 路由还须校验 Origin。首版只面向原生客户端，接受无 Origin 的已鉴权请求，拒绝带 Origin 的浏览器请求并返回 403。保留网络变化后暂停、请求大小和超时上限；避免工具枚举和回执读取耗尽工作线程，对 MCP 请求实施有界限流，写入与 v1 共用来源投递额度。[Streamable HTTP 安全要求](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http)
- 远程投递沿用 Hook 的被动收件边界。查回执只给状态和时间。收件箱枚举、读取正文或附件、删除、管理凭据及发起模型分析都留在本机。若产品下一步要支持「远程 AI 帮我看最近一次构建失败」，建议单独设计只读凭据，限定来源、可读字段、分页和日志片段长度；投递凭据不继承历史内容读取权。

## 设计阶段约定的验收范围

| 阶段 | 交付与通过条件 |
| --- | --- |
| 1. 验证真实客户端 | 选一个目标 AI 客户端，以隔离实例实测 URL、Bearer、工具发现和一次短 JSON 响应。以 MCP 2026-07-28 的 `server/discover`、`tools/list`、`tools/call` 及逐请求元数据为基线。如果目标客户端仍使用 `initialize`，按它协商的已验证版本补兼容，记录客户端和协议版本。当前 Hook HTTP 解析器按 Content-Length 读请求体，拒绝分块上传；用真实客户端核对实际 framing，再决定是否引入成熟协议库。只声明已验的能力。[协议版本与兼容](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning) |
| 2. 接入壳和面板 | 在 `hooks/server.rs` 认证分支后增加 MCP 路由。抽出 v1 与 MCP 共用的创建和回执业务，保留 `protocol::normalize`、内容白名单、磁盘余量检查、事务、淘汰文件清理、审计及真实来源地址。协议层只映射参数、短响应与错误，无须回环自调 HTTP。接入点开关由 SQLite 兼容迁移保存，UI 经现有 store、bridge 和管理 IPC 配置。UI 复制地址时使用当前实际监听状态。[接收器](../../../src-tauri/src/hooks/server.rs) · [接入点管理](../../../src-tauri/src/hooks/cmd.rs) |
| 3. 验证投递与隔离 | 两台机器完成工具发现、一次投递、桌面定位同一事件和同来源回执。模拟事务提交后响应丢失、并发同 ID 重试、同 ID 不同内容及墓碑重放。验证旧来源默认关闭、错来源事件号不泄漏存在性、撤销后下一次调用失败、非法 Origin 被拒、网卡变化后暂停、旧 Jenkins/v1 仍能入箱。对比已发现工具后的 MCP 与 v1 文本投递往返次数、p50/p95，单列首次发现耗时。 |

首版的成功判据是异机 AI 客户端仅配置 URL 和密钥，就能在一次业务调用后得到与桌面一致的持久化回执。客户端与实机验证结果见下节。

## 2026-12-02 验证记录

| 链路 | 本轮结果 |
| --- | --- |
| Windows 隔离桌面壳 | 在 Hook 面板启用测试来源，核对实际 LAN 地址。通过 2026-07-28 的发现、工具列表、投递、原参数重试和回执，从桌面 IPC 核对正文、来源、事件号和接收时间，并在收件箱页面看到同一条消息。[可重跑用例](../../../e2e/specs/hooks-mcp.spec.mjs) |
| Codex CLI 0.169.0 | 原生 MCP 客户端列出两个工具，完成投递和回执查询，得到同一事件号及 `ready`。验证使用隔离配置，通过 app-server 的工具调用接口完成，没有向模型发送聊天消息。 |
| 官方 TypeScript SDK 1.32.2 | Streamable HTTP 客户端协商 `2025-11-25`，完成工具发现、投递及回执查询。 |
| 独立网络来源 | Ubuntu 22.04 WSL2 虚拟机通过独立私网 IP 向 Windows 宿主发送 MCP 2026-07-28 请求。接收器绑定 WSL 网卡，仅信任选中接口的子网。桌面记录的 TCP 对端为虚拟机 IP，事件号、`ready` 状态及接收时间与远端回执一致。 |
| 回归 | 123 项 Hook Rust 测试通过，包含并发重试、内容冲突、墓碑、来源隔离、旧库迁移、令牌轮换和网络撤销。三个 Hook UI 测试文件通过 57 项，Windows 跳过 1 项既有 Bash 命令用例。 |

在这台 Windows 机器上，官方 SDK 首次连接并列出工具耗时 87 ms。工具发现后，交替投递 10 对相同大小的短文本，MCP 往返耗时中位数 21.2 ms、p95 为 30.1 ms，v1 分别为 20.1 ms、21.2 ms。两种入口每条消息各用一次请求。样本取自同机私网地址，跨物理机器和 HTTPS 代理的延迟待测。

WebDriver 首次运行逐元素点击时被驱动的窗口聚焦检查拖至超时。用例改为触发可见页面控件，再用同一个隔离二进制复验。独立物理机器、macOS 接收端及团队的 HTTPS 代理部署仍待验收。
