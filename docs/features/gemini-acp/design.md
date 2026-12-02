# Gemini · Antigravity ACP：设计与验收合同

状态：**P0/P1 已通过测试桩自动验收。P2 在 Windows x64 已验证 CLI 发现与握手，在 macOS（agy 1.5.21、真实账号）已部分实机验收。写入边界仍未通过。** 架构核对基线：dsh-xlink `main@14d255a`，实现状态与偏差见 §9。发布平台沿用本仓：Windows x64 优先验收，Intel macOS 单独验收。

## 1. 决策与范围

让用户从 dsh-xlink「会话」使用 Gemini，同时保留原来的工作台、工作目录和对话入口。dsh-xlink 扮演 ACP 客户端，官方 Antigravity 负责模型访问、Agent 循环、工具和原生会话。协议通了不等于账号合规，两个条件均须满足。

| 场景 | 首版 |
| --- | --- |
| 在壳里新建 Gemini 会话、选项目和模型、看流式回复、停止、重开续聊 | 支持 |
| 工具进度、命令和改文件审批、文本差异 | 支持最低可读视图；复杂差异不阻断基本操作 |
| Gemini 作为 DSH 模型提供者或 OpenAI 兼容代理 | 不做；若另有需求，单独使用 Google 官方 Gemini API |
| DSH 侧边提问及转正、共享记忆、Hook、MCP、后台批量任务、跨设备会话 | 不做 |
| 图片、附件、表单询问、斜杠命令、运行中插话、导入其他客户端会话 | 延后；不显示未实现的入口，不默默丢掉输入 |

## 2. 账号和分发边界（发布阻断项）

1. 只启动用户从 Google 官方渠道安装、面向本机用户的未修改 CLI，参数仅为文档中已核验的 ACP 参数。首版不随应用打包、自动下发或自动升级 CLI。只执行经用户确认的绝对路径，不接受项目配置、项目目录或前端消息指定可执行程序和任意参数。版本号不能证明来源；来源由官方安装渠道和安装路径确认，有签名或官方摘要则校验并记录。不可确认时不启动。
2. 登录由官方交互式 `agy` 完成，XLink 在设置页提供官方引导和「重新连接」。不接管浏览器 OAuth 回调，不读取、复制、导入、保存或转送 Google OAuth 凭据，也不读私有会话库；错误提示和诊断不显示令牌、设备码、授权 URL 查询参数、对话正文或工具原始输出。首版不添加 API Key 输入。
3. 不发布推理端口或代理 API，不共享／轮切账号、不代管他人额度、不绕过配额限制或区域限制。访问受限、限流、登录失效时停发并给出区别明确的提示；不因为同一连接报错就换账号、换模型或自动重放请求。
4. 不使用旧的第三方桥接器作为降级：不抓 PTY 输出，不读取私有 SQLite/Protobuf 来重建对话，不改官方运行时，不仿冒其他编辑器身份。GitHub 项目只参考客户端流程；[Google 条款](https://antigravity.google/terms)及[官方 FAQ](https://antigravity.google/docs/faq)优先。官方允许通过受支持接口包装未修改的运行时，但不保证账号永远不会被限制。发布前重核条款和 CLI 文档；如支持路径消失或无法核验，保持关闭，不寻找非官方替代。
5. 只在用户主动开启后运行，默认关、不随开机启动。首次选择目录时明确提示「Antigravity 可能读取项目内容并交给 Google 服务处理」。XLink 只主动传入用户提交的内容与所选工作目录；不附带其他会话、剪贴板、日志、环境变量或工作区索引作为额外上下文。企业受管设备须遵守组织的数据与访问政策。

## 3. UI 交互

在设置页启用 ACP，或打开设置时发现已启用的 CLI 尚待检测，壳会发起一次检查。已确认的路径需在本次进程握手成功后才显示「可用」。新发现的路径可直接在该行核对并确认。普通启动读取开关和路径时只取状态。

```text
插件 / Gemini · Antigravity（实验）
  [启用]   CLI：未检测到 / 已找到，待确认 / 需登录 / 不兼容 / 可用
  [官方安装与登录]  [选择 CLI 路径]  [重新检测或连接]

会话 / 新建
  DeepSeek │ MiniMax（如启用）│ Gemini · Antigravity
  Gemini 新建 → [选择项目目录] → [打开会话]

Gemini 会话
  ‹ 会话列表       项目：demo-repo      [Gemini 模型 ▾] [思考强度 ▾]
  对话 / 流式回复 / 工具进度
  权限卡：操作 + 命令或路径 + 范围      [拒绝] [允许一次]
  [输入问题]                             [发送 / 停止]
```

- 「重新检测」优先复用已确认且仍有效的 CLI 路径。首次使用或原路径失效时，依次查官方默认安装目录（Windows 的 `%LOCALAPPDATA%\agy\bin\agy.exe` 或 macOS 的 `~/.local/bin/agy`）、壳合并后的 PATH，以及常见安装目录（用户目录下的 `bin`，Windows 另查用户目录下的 `.local/bin`，macOS 另查 `/usr/local/bin` 和 `/opt/homebrew/bin`）。扫描仅检查绝对路径。找到后显示完整路径，用户点「确认并检测」才运行版本探测和 ACP 握手并保存路径。自定义安装可手动选择。
- 初次只做壳的「会话」内嵌视图，标识 Gemini 来源。首页、独立 DSH/MiniMax 窗口、官网对话及默认模型不变。隐藏或切页不会偷偷开新会话；已有流仍按壳的后台约定继续，停止或关闭插件另有明确动作。
- 建立会话才启动进程。使用原生目录选择器，显示规范化项目根；重开默认沿用原目录，不自动回退到用户主目录。ACL／目录不存在时先让用户恢复原目录；改项目应新建会话。首次成功后可记住上次选择的项目，用户仍能切换。
- 模型和思考强度由当前会话返回的 `configOptions` 决定，显示实际生效值；选项不可用时隐藏或提示，不能写死套餐模型表。模型或思考强度只改当前会话，发送中暂不可切换。选项变更须等服务端确认，拒绝时恢复显示并保留草稿。模型从列表消失时不静默换模型后发送。
- 单会话只允许一轮在途，输入可保留为草稿，不作为后台队列。停止按钮立即进入「正在停止」，完成后显示「已停止」；停止前已经发生的写入不自动撤销。会话恢复失败仍可读已有缓存，发送应禁用，可显式重试或新建。

## 4. 壳内分层及数据

```text
Vue 会话视图 / Store
  ↓ ui/src/shell/bridge.js（限定 invoke + 按会话的 Channel）
Tauri ACP Broker（拟议 src-tauri/src/acp/）
  ↓ 固定参数、受管子进程、UTF-8 JSON-RPC / stdio
官方 agy acp
  ↓
Antigravity / Gemini
```

- 开关复用壳的内置插件入口，但不伪装为 DSH Cordis 插件，也不注入 DSH/MiniMax 的 WebView。先不扩展 npm 安装器或 `KernelAdapter`。UI 不得直连子进程；调用限定可信壳页面和已登记会话，工作台第三方页面无此能力。测试桩启动能力只在测试构建出现。
- 首版每个打开的会话按需持有一个受管连接；限制并发（建议初始为每壳 2 个），达到上限请用户先关闭其他 Gemini 会话，不后台创建额外任务。闲置连接可在无活动轮次、无待答权限时释放。Windows 以可验证的进程树归属方案回收，Intel macOS 用负责同一组子进程的生命周期机制；不得按进程名杀用户自己启动的 `agy`。只有确认回收才报告成功，失败可重试。关闭插件不删除历史、不注销 Google。
- XLink 存储：按 dev/release、壳实例、插件命名空间隔离，经 `paths::*` 解析。保存 `schemaVersion`、本地会话 ID、ACP session ID、项目根、已确认的模型/强度显示值、标题、更新时间及必要的可见历史缓存。服务端是原始会话的事实来源。默认不存原始日志帧、工具完整输出或隐藏推理；不将缓存写入项目仓、共享记忆或同步目录。停用后缓存保留；若提供「清除本地记录」，清楚说明不删官方会话。设置和缓存原子写入，dev 与 release 不共用私有状态。
- IPC 建议按职责拆为状态检测、创建/恢复、配置变更、发送、停止、权限答复及关闭。前端只传本地会话 ID、用户输入和选择结果；后端决定命令、cwd、当前连接和允许选项。通知带本地会话 ID 与连接代次，旧进程迟到的数据不可写进新连接。Markdown、diff、路径、标题和工具内容一律按非可信输入渲染，不运行 HTML、脚本或命令。

## 5. ACP v1 协议合同

| 操作 | 协议与处理 |
| --- | --- |
| 连接 | 用已核验来源的官方执行文件启动 `agy acp`；标准输出只接受按行分隔的 UTF-8 JSON-RPC，stderr 独立收集脱敏诊断。握手 `initialize`，协商 v1 和能力；不兼容、超时、非法帧或连接断开均显式失败。仅声明实际支持的客户端能力。 |
| 新建 | `session/new`，绝对 `cwd`，`mcpServers: []`（不桥接客户端 MCP，不代表官方 CLI 已有配置都禁用）。握手响应不能当作登录成功；新建若报需要认证，引导官方登录后手动重连。 |
| 配置 | 从 ACP `configOptions` 显示模型和思考强度，以服务端返回的 ID 与值调用 `session/set_config_option`；配置响应和 `config_option_update` 同步 UI。无法识别的字段不猜值、不补造能力。 |
| 发／收 | 发送 `session/prompt`，同一连接按 JSON-RPC ID 关联响应、按 session ID 路由 `session/update`。流按接收顺序展示；若回放/实时有明确 ID 则按规范关联，不按文本相同去重。原请求结果中的 stop reason 决定本轮是否完成或中断，不能用最后一段文本推断。 |
| 审批 | 处理 `session/request_permission`。只按用户点击答复服务端提供的相应一次性允许或拒绝选项。若缺少可安全表达的选项、会话已失效或界面未就绪，用 `cancelled` 打断该请求；不伪造批准。按连接代次和请求 ID 只应答一次。 |
| 停止 | 将状态改为 Stopping，发送 `session/cancel`，用 `cancelled` 完成该轮所有待审批请求，包括停止期间到达的请求；继续消费本轮更新，直到原 `session/prompt` 返回终态。先收到正常完成则如实显示完成；对持续不响应的连接走受管清理并显示「中断」，不冒充正常取消。 |
| 重开 | 只有能力协商支持时调用 `session/resume` 或 `session/load`。本地缓存完整时用 resume（不回放）；需权威刷新时 load，将回放暂存到独立缓冲，成功后整体替换展示，失败保留旧缓存。无 message ID 时也保留两条文本相同的真实消息。两者皆不可用就只读显示，不自动新建或重发。 |
| 关闭 | 若宣告支持 `session/close`，空闲时优先调用；退出仍应收割 XLink 拥有的进程。关闭不等于删除历史。对未实现的客户端请求按协议报不支持，不静默执行。 |

状态机：`Disabled → Checking → Ready / NeedsLogin / Incompatible`；会话 `Opening → Idle → Prompting ↔ AwaitingPermission → Stopping → Idle`。在途退出转 `Interrupted`；先完成恢复，再允许新的手动发送。初版在权限等待时不做自动重试或自动批准。传输应使用 ACP Rust SDK 的 v1 类型及连接，依赖锁定；核对与本仓 Rust 工具链的兼容性。若不匹配，先记录决定，不能改用私有 RPC。连接层需要异步读取与有界缓冲，禁止 UI 等待进程或一个输出管道阻塞另一个。

## 6. 工作区与工具权限

- 限定官方 CLI 的已验证安全配置；启用文档化的 `--sandbox` 并验证实际效果，不提供 `auto`、`accept-edits` 或 `--dangerously-skip-permissions` 开关。若 CLI 沙箱能力不可用或不能验证，保持实验入口关闭，不降级到普通启动。
- 不声明 ACP 文件系统和终端能力、不安装 XLink MCP、不注入跨项目权限。**这些约束只限制 XLink 提供的能力，不自动约束官方 CLI 内建工具**。官方权限规则可能免提示；必须用与实际安装配置等价的验证环境检查。不得声称点击了「拒绝」就隔离了其余能力。
- 用受控配置和临时项目验证：用户未许可的写入不发生；项目外文件、相邻仓库与凭据路径不被误授权；Windows 连接点、macOS 符号链接不能把工作目录校验当成工具隔离。验不出有效边界的版本不得进入正式项目试用。正向用例仅对临时仓库中的指定文件/安全本地命令测试允许一次；下一次不得继承 XLink 的批准。
- 停用或发生异常时清待审批 UI 并停止自有进程；只留脱敏连接状态和错误编号。不得将调试日志打包到对话或发布物。

## 7. 开发顺序和验收

| 阶段 | 交付 | 通过标准 |
| --- | --- | --- |
| P0：兼容性探针 | 测试构建的 Rust ACP 客户端，记录 CLI 版本、来源、协议与能力 | 测试桩可稳定建会话、流式输出、停止和关闭。经授权，用官方 CLI 在 Windows 临时项目核对握手；能力不足先缩范围或停，不换接口。 |
| P1：壳内体验 | opt-in 开关、状态、会话页、权限卡、恢复 | 自动测试覆盖 A1–A7；DSH/MiniMax 不受影响，禁用不启动 `agy`。 |
| P2：实机和发布门槛 | 针对明确版本的兼容表、脱敏证据、回退说明 | Windows x64 WebView2 与 Intel macOS 分别记录真实 CLI 验收；缺证据的平台保持不支持。测试通过才可开放实验入口，仍默认关。 |

| ID | 复测动作及预期 | 证据 |
| --- | --- | --- |
| A1 | 错版本、坏帧、CLI 缺失、认证失败、限流、进程退出，分别显示可理解状态；无非官方进程、账号切换或自动重发 | 纯模拟 CI |
| A2 | 双会话交错、重复或旧连接事件、分块 UTF-8、Windows CRLF；只更新所属会话，不重复渲染同一通知、不串流；无协议 ID 的同文片段不得擅自丢弃 | 纯模拟 CI |
| A3 | 回复中停止；权限卡待答时停止；停止期间再来权限请求；记录原 prompt 终态，下一问可用；迟到确认不得放行 | 测试桩 + Windows 实机 |
| A4 | load 回放含两条无 ID 的相同提问；失败保留缓存；重开成功恢复同会话、选模和思考强度，未触发新一轮 | 测试桩 + 实机 |
| A5 | 官方登录后发两轮不同文本；中文和带空格目录可用；不留登录凭据到设置或日志 | 经授权的真实 CLI、模型与原生 UI |
| A6 | 临时 Git 仓库做允许/拒绝、项目外边界、已有宽松规则和沙箱不可用场景；以磁盘与进程观察为准，不只看 UI 提示 | Windows 与 Intel macOS 独立证据 |
| A7 | 插件关闭／托盘退出回收自有子进程，保留用户独立 CLI 与 DSH/MiniMax；关闭、重开不改原数据及默认入口 | 原生 UI + 进程观察 |

开发前以 [AGENTS.md](../../../AGENTS.md) 为准。自动化仅用测试桩和临时 home，不访问用户真实数据或登录项。实机使用独立 `DSH_XLINK_HOME`、Tauri app 目录和通道后缀，测试目录用临时 Git 仓库。人工登录和真实模型只在明确授权的测试运行中使用，不放入常规 CI。每条结果记 Git SHA、构建类型、平台、CLI 版本及协议、范围和未验证项；把协议、构建、实机 UI、真实账号分别标注。上线前如有版本失配、无法验证的访问授权或权限逃逸，停止开放；用户可关闭插件回退，不改 CLI 安装、账号或原有工作台。

## 8. 依据

- Google：[Antigravity ACP CLI](https://antigravity.google/docs/cli/acp/)、[编辑器集成与认证](https://antigravity.google/docs/ide/extensions/acp)、[权限](https://antigravity.google/docs/permissions)、[使用条款](https://antigravity.google/terms)、[FAQ](https://antigravity.google/docs/faq)。
- ACP v1：[传输](https://agentclientprotocol.com/protocol/v1/transports)、[会话建立与恢复](https://agentclientprotocol.com/protocol/v1/session-setup)、[模型与会话配置](https://agentclientprotocol.com/protocol/v1/session-config-options)、[轮次与取消](https://agentclientprotocol.com/protocol/v1/prompt-turn)。
- GitHub 参考：[ACP Rust SDK](https://github.com/agentclientprotocol/rust-sdk)、[Zed ACP 客户端](https://github.com/zed-industries/zed/tree/main/crates/acp_thread)；只参考公开客户端流程，不照搬运行时和私有接口。

## 9. 实施状态与偏差（2026-12）

**已落地**：`src-tauri/src/acp/`（`rpc` 行分隔 JSON-RPC 与进程组回收、`verify` 绝对路径与 `initialize` 握手、`store` 配置/会话缓存、`broker` 会话状态机与事件路由、`cmd` 命令面）、15 条 `acp_*` 命令与主面板 ACL、测试桩 `src-tauri/tests/fixtures/acp_stub_agent.mjs`、会话页 Gemini 视图与设置页「实验」开关。入口只在实验开关打开时出现在侧栏「会话」，空态给出新建 Gemini 会话；失败 / 中断后的「重新连接」按同一份本地记录重建连接并换新代次（判据 `broken_sessions_reconnect_instead_of_returning_the_stale_view`）。

**CLI 发现的自动验收**：`discovery_uses_the_first_executable_in_absolute_directories` 断言查找顺序，并覆盖同名目录和 Unix 上无执行权限的文件；`rescan_requires_confirmation_before_using_a_discovered_cli` 覆盖确认前的配置、失效候选和确认后的路径保存。

**自动验收（测试桩，无网络、无真实账号）**：握手与能力协商、新建会话、流式分块（含跨块 UTF-8 与 CRLF）、工具进度、`session/request_permission` 一次性允许、`session/cancel`、`session/load` 重放两条同文提问、配置变更、坏帧显式失败、关闭后进程组回收。判据在 `src-tauri/src/acp/stub_tests.rs` 与同模块单元测试；本轮不引入真实 CLI 与账号。

**Windows x64 已实测 CLI 发现与握手。** 2026-12-02 在隔离壳启用实验开关后，从会话页点「重新检测」找到了本机的 `agy.exe`。确认前已保存路径和版本均为空。点「确认并检测」后显示「可用」，真实 CLI 报告版本 1.5.21，握手返回 ACP v1，复扫复用了同一路径。另在隔离的默认安装目录放入仅供发现的同名文件，验证其优先于 PATH 且扫描不会执行它。本轮没有创建模型会话。

同日在隔离壳预置已启用、已确认路径的配置。冷启动后打开设置，状态从「未检测」经「检测中…」变为「可用」。重新启用开关也完成了握手。清除路径后，设置页显示待确认的候选文件，取消保留空路径，确认后恢复「可用」。

**实机验收（2026-12-01，macOS，agy 1.5.21，`agy acp --sandbox`）**：本仓客户端完成真实握手（ACP v1，agent「Antigravity ACP Server」1.5.21，`loadSession`/`resume`/`close` 全支持）；在「中文 + 空格」的临时目录跑通 `session/new`、两轮不同文本的 `session/prompt`（均 `end_turn`）、流式分块、工具进度、`session/request_permission` 的「拒绝」与「允许一次」、在途 `session/cancel`（界面显示「已停止」），以及关闭和进程异常退出后的进程组回收（`pgrep` 无残留 `agy acp`）。壳内实跑用独立 `DSH_XLINK_HOME` + `CFFIXED_USER_HOME`，模型与命令只在临时项目上跑。只读探针：`DSH_ACP_CLI=<agy 绝对路径> cargo test --lib acp::live_tests -- --ignored --nocapture`。

**实机发现的边界（A6 未达成）**：该 CLI 在工作区内创建文件时**没有**发 `session/request_permission`，直接写盘成功；`echo hi` 这类命令才会发。本机 CLI 的 `settings.json` 里有 `trustedWorkspaces`（用户主目录），与 §6「官方权限规则可能免提示」一致——这是 CLI 自己的策略，不是壳的授权。结论：首版**不能**宣称文件写入受壳内授权保护；A6 要在干净 CLI 配置（无 `trustedWorkspaces`）下用临时 Git 仓库重跑，或按官方文档收紧 CLI 权限配置，否则把限制写进界面提示，只把命令审批当补充。

**按 A1–A7 对照**：

| ID | 当前状态 | 说明 |
| --- | --- | --- |
| A1 | 部分自动 | 坏帧、CLI 缺失、进程退出已由测试桩覆盖；认证失败走 `-32000` 映射（`needs_login`）；限流只有通用错误展示，真实 CLI 错误码待实机 |
| A2 | 部分自动 | 跨块 UTF-8、CRLF、旧代次事件丢弃、按条目 ID 覆盖去重已测；两条连接真正的交错流未做自动化（按连接分线程、按（会话, 代次）路由，结构上不会串流） |
| A3 | 自动通过 | 在途停止、待答权限时停止、停止后再发下一轮、迟到确认不放行均由测试桩与状态机覆盖 |
| A4 | 自动通过 | `session/load` 回放两条无 ID 的同文提问保留；加载失败保留旧缓存；`resume` 不回放 |
| A5 | 部分通过（macOS） | 真实登录 + 两轮不同文本 + 中文/带空格目录 + 停止均已实机跑通；缓存只写配置、可见记录与 ACP 会话 ID，无凭据。未验证：账号配额与限流的真实错误码 |
| A6 | **未通过** | 命令执行走一次性授权（拒绝 / 允许一次均验证），但工作区内的文件写入**未弹授权、直接落盘**；项目外写入、已有宽松规则与 Windows 边界仍待验证。发布前须收紧 CLI 权限配置复验，或按上文边界如实限制 |
| A7 | 部分 | 关闭与进程异常退出后无残留 `agy acp`（macOS 已验证）；壳退出路径的 `shutdown` 只经代码与单测；Windows Job Object 只经编译，未实机 |

**实现偏差（按 §5「若不匹配，先记录决定」的路径记录）**：

1. **未引入 ACP Rust SDK（5.6.0）**：它是「builder + 连接期回调」框架，与本仓「一条连接绑一个会话、命令面随时读写、进程组回收归壳」的形状不合；按 §5 公开的 v1 JSON-RPC 子集实现，未使用私有 RPC。替换点集中在 `acp/rpc.rs`。
2. **开关落在设置页「实验」卡，不在插件页内置列表**：内置插件列表绑定 `plugins/builtin/builtins.rs` 的 DSH Cordis 物化/接线通道，而 Gemini 不是 DSH 插件（§4 要求不伪装）。会话入口仍在「会话」页。
3. **原生目录/文件选择器**用 `tauri-plugin-dialog` 的 Rust 侧 API，不把 dialog 命令暴露给前端；前端只拿到后端校验后的绝对路径。
4. **CLI stderr 只收集不展示**：可能含令牌或授权 URL 查询串，前端与日志都不出现原文，只给「连接已断开」这类可理解状态。
5. **首版未做**：图片/附件、斜杠命令、运行中插话、导入其他客户端会话、独立「清除本地记录」入口；并发上限（每壳 2 个）达到时直接提示先关闭，不排队。
6. **CLI 来源确认**：用户可在文件选择器选择绝对路径，也可确认壳找到的具体文件。扫描仅读取文件元数据。用户确认后才执行，版本用于显示和排障。§2.1 的签名或官方摘要自动校验仍待实现。

## 10. 原生工作台原型

仅开发构建、DSH `0.2.3-alpha.3`，默认关闭。沿用「设置 → 实验」的 ACP 开关与已确认的官方 CLI 路径。启动独立开发壳时设置 `DSH_XLINK_ACP_NATIVE=1`、`DSH_XLINK_ACP_NATIVE_PROJECT=<专用临时项目绝对路径>`，并按[开发验证](../../operations/development.md#数据与浏览器档案隔离)隔离。重启工作台后，在原生新建会话里选择同一个项目及「Gemini · Antigravity（原生实验）」预设；不用在模型菜单里手动切模型。撤去变量并重启可停用，不删旧面板或任一方历史。

在专属预设中，只转发一条新用户文本，不把 DSH 的历史、后台模型请求或工具发给 `agy acp --sandbox`。DSH 显示回复并保留本地历史；Broker 的 `native-bindings.json` 与旧面板会话文件分开，按实例和 DSH 会话 ID 找回原 ACP 会话，重连只用 `session/resume`。原型每轮结束即回收子进程，单轮限时 120 秒。绑定缺失的已有会话不会回放历史或另开会话。

只验证纯文本，不桥接附件、ACP 选模、工具轨迹或互动审批；CLI 实际发出的权限请求一律取消，这不等于禁止 CLI 按自身规则读写。只用不含敏感文件的临时目录，不在真实项目开启。用于测试的机上额度与 Windows / Intel macOS 写入隔离仍待实机确认。

可复验：`node scripts/antigravity-native.probe.mjs <已安装内核目录>` 用隔离的真实 DSH 内核和假回环桥验证两轮答复落入原生会话、重启后继续同一 DSH 会话、停止关闭在途请求，并断言不外发历史。Rust 侧另有 ACP 测试桩；两项不代替新原型从桌面壳到真实 `agy` 的端到端验收。
