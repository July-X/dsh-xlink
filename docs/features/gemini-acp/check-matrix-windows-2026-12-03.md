# Gemini 会话全流程 · Windows 实机检查矩阵

状态：**已按 Codex 的 Windows 实机报告与 Antigravity 独立复核（均为 2026-12-03）回填 §6**：30 行全部有结论——pass 13、fail 10、not_run 7。工作台结论为**证据不足**（发稿绕过 UI），侧聊与历史会话失败，源码风险点 R1–R4、R6–R8 失败，R5 改判 `not_run`。修正明细见 §6.5。编写日期 2026-12-03，基线提交 `c8058d0b`（分支 `July-X/feat-x-batch`，编写时与 `origin/main` 一致）。

**修复后增量**：第一批修复已在本地链路 `a1a2983a → af809f67 → dedc1ece → 7cedb30b` 完成，原 fail 项多数转 `pass`，仍未覆盖项见 §6.6。§6.2 保留为修复前基线快照，不作为当前结论。**R5 修复（`5d586cfe`，合入 main `de9d041c`）后最终复验 A4/A5/B1–B5/C1–C3 全部通过，item #2 放行，见 §6.8；§6.7 保留修复前快照。**

本矩阵只覆盖「用户看得见的行为」，不替代[设计与验收合同](design.md)的 A1–A7，也不替代[易用性优化方案](usability-optimization.md)的三阶段验收表。契约写「应该是什么」，本矩阵写「在 Windows 桌面上怎么点、看到什么、留下什么证据」。

## 1. 前置条件

本矩阵中的精确版本限制描述的是当时的候选。现行版本下限及能力探测见[原生工作台](design.md#10-原生工作台)。

### 1.1 被测版本

| 项 | 值 | 依据 |
| --- | --- | --- |
| DSH 内核 | `0.2.3-alpha.3` | 工作台接线限定该版本 |
| 官方 CLI | `agy 1.5.21`（ACP v1） | 2026-12-03 Windows 实测记录 |
| 平台 | Windows 11 x64（build 26300） | 同上 |
| 候选提交 | `c8058d0b` | 本矩阵编写时的 HEAD |
| 账号 | 需用户自行在官方 `agy` 完成登录 | 壳不保存、不代管凭据 |

### 1.2 隔离配置（四项，缺一不可）

按[开发验证](../../operations/development.md#数据与浏览器档案隔离)执行：

| 配置 | 作用 | Windows 注意 |
| --- | --- | --- |
| 临时 `DSH_XLINK_HOME` | 隔离设置、实例、内核树、插件物化 | 不得指向真实家目录 |
| 编译期 `TAURI_CONFIG` 的 `app.appDirectoriesOverride` | 隔离壳的浏览器档案 | Windows 走 `SHGetKnownFolderPath`，改 `LOCALAPPDATA` 无效，必须在 `cargo build` 时注入 |
| 独立 `DSH_XLINK_CHANNEL_SUFFIX` | 隔离单实例通道 | 防止把控制权交给已运行的安装版 |
| 本轮独占内核端口 | 避免 `get_status` 误判宿主内核 | 预写 `home/shell/dev/settings.json` 的 `port`，从 35000 起选空闲 |

### 1.3 本轮不做

- 不启动第二个 app 实例；一轮只开一个壳
- 不跑全量测试；只跑 §3 提到的定向判据
- 不改生产代码、不加依赖
- 真实登录与真实模型只在用户明确授权的这一轮里用

## 2. 证据采集口径

每轮证据落在**本轮临时 home 之外**，独立命名（如 `gemini-matrix-<日期>-<序号>/`），不随 home 清理丢失。每条结果记录：Git SHA、构建类型（debug/release）、平台、CLI 版本与协议、覆盖范围、未验证项。

统一取证点：

| 编号 | 取证位置 | 用途 |
| --- | --- | --- |
| E1 | 设置页「工作台 → Gemini · Antigravity」状态行 | CLI 连接状态、账号登录状态、已记住的项目授权数 |
| E2 | 壳运行时 ACP 目录（`paths::acp_dir(ShellMode::current())`） | `config.json`（已确认 CLI 路径与项目授权）、`sessions.json`（会话与 ACP 绑定）、`native-usage.json`、`model-catalogs/<scope 摘要>.json`（模型目录缓存） |
| E3 | 进程树 | `agy acp` 子进程数量与归属，确认没有按进程名误杀用户自己起的 CLI |
| E4 | 壳日志（面板日志入口） | 连接失败阶段、权限请求、轮次终态 |
| E5 | 工作台页面截图 | 选模菜单、确认对话框、审批卡、权限菜单的呈现 |

自动化只作辅助，不替代实机：

- `cargo test --locked --lib acp` —— 测试桩侧的状态机与协议判据
- `node scripts/antigravity-native.probe.mjs <已安装内核目录>` —— 模拟桥，核对每次请求的目标会话与次数、审批次数
- `DSH_ACP_CLI=<agy 绝对路径> cargo test --lib acp::live_tests -- --ignored --nocapture` —— 只读探针，真实 CLI 握手与能力

## 3. 检查矩阵

### 3.1 工作台（W）

| 步骤 | 操作 | 预期结果 | 证据 | 常见失败 |
| --- | --- | --- | --- | --- |
| W1 选模 | 在工作台新建或打开已有对话 → 点模型菜单 → 选「Gemini · Antigravity」分组 | 模型目录为空时菜单仍显示分组与「加载 Gemini 模型」；点「加载 Gemini 模型」后列出具体模型；输入框全程可编辑 | E5 菜单截图、E2 `model-catalogs/` | 菜单里没有 Gemini 分组：内核版本不是 `0.2.3-alpha.3`；点加载后目录仍为空：CLI 未确认、未登录或握手失败 |
| W2 首次确认 | W1 后出现 CLI 来源 / 项目授权确认框 | 确认框**在 DeepSeek 工作台内**（不是系统对话框），展示完整 CLI 路径与项目路径；可选「仅本次允许」「允许并记住」「取消」；取消后对话、草稿、附件仍在 | E5 确认框截图、E2 `config.json` | 确认框退化成 Rust 系统对话框：说明仍是改造前的旧路径；取消后 CLI 被启动：违反「未确认不启动」；项目确认超时后无法重选 |
| W3 发消息 | 在 W2 通过后发送第 1 条中文提问，等回复；再发第 2 条**不同**文本 | 两轮都收到流式回复并正常结束；回复落在同一会话；工作区外的上下文没有混入 | E5 两轮回复截图、E4 日志、E2 `sessions.json` | 第 2 轮无响应：会话未按当前会话目录核对模型；回复里出现别的会话内容：上下文串流 |
| W4 工具审批 | 发一条会触发命令执行的提问（如读取临时项目内一个文件） | 审批卡显示在**发起会话**输入框上方，展示工作目录与完整命令；可选「拒绝」「允许一次」 | E5 审批卡截图、E4 日志 | 审批卡出现在别的会话：违反「只在发起会话」；点「允许一次」后命令未执行或未返回退出码 |
| W5 拒绝后收尾 | 在 W4 的审批卡点「拒绝」，等本轮结束 | CLI 正常结束且无后续回复时，会话显示「已拒绝工具操作，Antigravity 未返回后续回复。」；命令**未执行**；本轮进入终态，下一问可发送 | E5 终态提示截图、E4 日志、命令未落盘的证据 | 显示「本轮运行失败」而非拒绝提示：这是 `c8058d0b` 修掉的回归，需复验；拒绝后本轮挂住不结束：终态判定没走到 `cancelled` |
| W6 停止 / 继续 | 发出长任务后点工作台原生停止 | 界面显示「已停止」；停止期间到达的权限请求一并作废；本轮结束后输入框可继续发送下一条 | E5 停止提示、E4 日志、E2 `sessions.json` | 停止后仍可点「允许一次」放行旧请求；停止后输入框不可用，下一问发不出去 |
| W7 切回其他模型 | W6 之后把模型切回 DSH 本地模型，再发一条 | 恢复该会话原先的 DSH 权限；DSH 回复正常；再切回 Gemini 时恢复同一 ACP 会话绑定 | E2 `sessions.json`、E5 | 切走再切回后 Gemini 变成新会话（绑定丢失），且没有给出原因提示 |

### 3.2 侧聊（S）

| 步骤 | 操作 | 预期结果 | 证据 | 常见失败 |
| --- | --- | --- | --- | --- |
| S1 侧聊选 Gemini | 工作台内 `/side` 或 `Ctrl+Alt+S` 打开侧聊 → 在侧聊输入区右下角模型菜单选 Gemini | 侧聊出现独立的模型菜单，选 Gemini 后同样走 CLI / 项目确认；侧聊未继承主会话的模型选择 | E5 侧聊模型菜单截图、E2 `config.json` | 侧聊没有 Gemini 入口：侧聊 preset 未接线；侧聊直接沿用主会话模型：应为各自独立 |
| S2 独立状态 | 侧聊写一段草稿但不发送；同时让主会话继续生成 | 侧聊草稿不被主会话发送带走；主会话的运行状态在侧聊里可见；每条侧聊各自保留问答、草稿、引用与模型 | E5 草稿与状态栏截图、E2 `sessions.json` | 侧聊草稿被主会话抢发；侧聊看不到主会话运行状态 |
| S3 权限 / 模型显示 | 在侧聊输入栏左下角打开权限入口 | 权限入口与普通会话**在同一个位置**，用 DSH 原生菜单显示 agy 实际提供的模式（当前沙箱实测只提供 CLI 模式，不要按旧文档的「仅可查看 / 请求批准 / 接受编辑 / 自动审查」四项判）；模型菜单能进入思考强度列表 | E5 权限菜单截图、E4 日志 | 侧聊权限入口位置与普通会话不一致（`91b39d1d` 修的就是这个）；侧聊仍显示旧的自定义菜单；切模型后权限显示不随之变化 |
| S4 侧聊审批与拒绝 | 侧聊里触发一次工具审批 → 点「拒绝」 | 审批卡只在侧聊出现；拒绝后显示拒绝提示（不是「本轮运行失败」）；侧聊可继续发送下一条 | E5 拒绝提示截图、E4 日志 | 显示「本轮运行失败」：`c8058d0b` 的回归点；拒绝后侧聊无法再发送 |
| S5 侧聊转正 | 侧聊「⋯」→ 转为正式会话 | 恰好一条正式记录；新会话含两轮历史、引用与各轮模型；源侧聊归档；零额外模型请求 | E5 正式会话截图、E2 `sessions.json`、E4 日志（确认无额外请求） | 转正后历史丢失或模型错乱；转正触发了新的模型请求 |

### 3.3 历史会话（H）

| 步骤 | 操作 | 预期结果 | 证据 | 常见失败 |
| --- | --- | --- | --- | --- |
| H1 切回 Gemini 续聊 | 打开一条**已存在**的 DSH 对话（含历史消息）→ 选 Gemini → 发一条新消息 | 保留完整 DSH 聊天记录、草稿和已选图片；首次切到 Gemini 时提示「本轮发送当前消息，可引用前文」；恢复同一项目绑定的 ACP 会话 | E5 历史与新消息截图、E2 `sessions.json` | 历史被清空；ACP 会话变成新建的（绑定丢失）且没提示原因；历史里出现别的项目的内容 |
| H2 上下文 | H1 之后发一条依赖前文的提问（「上面那个文件名是什么」） | 回复能引用前文；用户显式引用某段时才带该段 | E5 回复截图、E4 日志 | 前文丢失，模型只看到当轮；未显式引用的内容被整段带过去（越界传输） |
| H3 消息顺序 | 让模型输出一段长回复，同时观察流式与结束后的历史 | 流式按接收顺序展示；生成结束后历史顺序与显示一致 | E5 截图、E4 日志 | 流式片段顺序错乱；结束后历史里顺序与屏幕不同（回放覆盖问题） |
| H4 丢失 / 重复发送 | 在发送后立刻点停止；断网或关闭工作台后重开同一会话 | 一条提问只对应一次请求、一条回复；停止后不留下半条重复消息；重开恢复缓存（失败时保留旧缓存），**不自动重放**未确认的提问 | E2 `sessions.json`、E4 日志（数请求次数）、E5 重开截图 | 同一提问产生两条回复（重复发送）；重开后提问被自动重放；加载失败时旧缓存被清空 |

## 4. 与既有验收编号的对照

| 既有编号 | 来源 | 本矩阵对应步骤 |
| --- | --- | --- |
| A3 停止与待答权限 | design.md §7 | W6、W5 |
| A4 重开与恢复 | design.md §7 | H4、H1 |
| A5 真实登录与两轮对话 | design.md §7 | W3、H2 |
| A6 权限边界 | design.md §7 | W4、W5（已知**未通过**，见下） |
| A7 关闭与进程回收 | design.md §7 | E3 进程观察（退出回收另列，不在本矩阵） |
| 第二阶段验收项 | usability-optimization.md | W2、W4、W5、S3、S4 |
| A02–A08 侧聊契约 | side-chat/design.md §5 | S1–S5 |
| A10–A12 真机 | side-chat/acceptance-2026-12-01.md | S2–S5；**A10–A12 至今无页面级证据** |

### 已知的契约缺口（不要在实机里当 bug 记）

- **A6 未通过**：CLI 在工作区内直接写文件时**可能不请求批准**（本机 CLI 配置里有 `trustedWorkspaces`），只有命令执行才走一次性授权。首版不能宣称文件写入受壳内授权保护。实机若测出这一行为，记为**已知边界**而非新缺陷。
- 若 CLI 以 `--dangerously-skip-permissions` 启动，审批卡完全不出现。这是 CLI 侧配置，不要用来自证壳的审批逻辑失效。
- 侧聊与转正会话的命令菜单不开放，只有普通会话有。

## 5. Antigravity 源码复核风险点

2026-12-03 Antigravity 完成只读源码复核，列出 8 个高风险点与 6 项待实机验证项。本节逐条给出实机动作与判据，编号 R1–R8 供 §6.2 汇总表引用，P1–P6 为待实机项。

**执行约定**

- 本节风险点**优先于** §3 的常规步骤执行。
- 源码层已明确无法通过的项不必强刷 UI，直接记 `fail` 并在备注写明源码原因。
- 没有取得证据的一律记 `not_run`，不得凭推测记 `pass`。

### 5.1 高风险点

| 编号 | 风险点 | 实机动作 | 预期结果 | 证据 | 失败判定 |
| --- | --- | --- | --- | --- | --- |
| R1 | 转正（侧聊 → 正式会话）或 fork 后 Gemini 会话可能永久 `cannot_open`：派生会话保留了 `source.provider === "xlink-antigravity-native"`，但新 `session.id` 查不到 native binding | 侧聊用 Gemini 完成一轮 → 转正 → 打开新正式会话继续发消息 | 新正式会话可打开、可继续发消息 | E2 `sessions.json`（转正前后的 session.id 与 binding）、E5、E4 | 新会话打不开或报 `cannot_open`；E2 里新 `session.id` 无 native binding |
| R2 | 侧聊缺少「加载 Gemini 模型」入口，模型目录不随主工作台刷新 | 冷启动直接开侧聊；再试先开侧聊、后在主工作台点「加载 Gemini 模型」，回侧聊看菜单 | 侧聊菜单能看到 Gemini 并列出具体模型 | E5 菜单截图、E2 `model-catalogs/` | 侧聊菜单没有 Gemini；或主工作台加载后侧聊菜单仍为空 |
| R3 | 侧聊未先点「Gemini 权限」直接首发时，遇到首次确认或登录失效，草稿可能在失败前被清空 | 侧聊写草稿 → 直接发送 → 在首次确认里点取消（或触发登录失效） | 草稿仍在输入框，可继续编辑或重发 | E5 草稿截图、E4 | 草稿被清空 |
| R4 | 侧聊多轮每轮重复拼入父会话快照，可能撞 64 KiB 上限 | 侧聊用 Gemini 连发多轮，父会话保持长历史 | 每轮都发出并得到回复；接近上限时给出可理解提示而非静默截断 | E4 日志（请求长度或截断迹象）、E5 | 某一轮静默截断、丢上下文，或发送失败且无提示 |
| R5 | 停止后立即续发或切模式可能 busy 约 21 秒，并显示误导文案「另一个 Antigravity 请求正在等待确认」 | 生成中停止 → 立即发下一条；停止 → 立即切模式 | 不出现误导文案，不出现约 21 秒假等待；下一轮可发 | E4 日志（时间戳与阶段）、E5 | 出现「另一个 Antigravity 请求正在等待确认」，或等待明显超出正常 |
| R6 | 工具审批单槽位 + 超长入参：`title`+`detail` 超 4096 字节会被静默取消；同轮并发多个审批只保留一个 | 触发一条超长命令或大 JSON 的审批；再制造同轮两个并发审批 | 超长审批不被静默取消（给可理解提示）；两个审批都在 | E5、E4 | 超长审批无提示消失；或只保留一个审批卡 |
| R7 | `cannot_open` 把 MAX_LIVE=2 满槽、项目目录变更、绑定丢失、回收中折叠成同一文案 | 同时开主工作台与侧聊并切历史会话，制造满槽与目录变更 | 错误文案能区分具体原因 | E5、E4 | 四种原因显示同一句文案 |
| R8 | 历史会话首次切 Gemini 缺少「本轮发送当前消息，可引用前文」提示 | 打开一条历史 DSH 多轮会话 → 切 Gemini → 观察输入栏 | 输入栏出现该提示 | E5 | 无提示 |

### 5.2 待实机验证项

| 编号 | 项 | 实机动作 | 预期结果 | 证据 | 失败判定 |
| --- | --- | --- | --- | --- | --- |
| P1 | 只读权限前后端一致性 | 侧聊首问前设「仅可查看」→ 发给 Gemini | 前后端权限一致，界面显示与实际下发相同 | E5、E4 | 界面显示与实际下发不一致 |
| P2 | 每轮 close/resume 后前轮记忆 | 同一会话连续多轮，每轮后检查上下文是否保留 | 前轮内容仍在 | E5、E2 `sessions.json` | 某轮后前轮内容丢失 |
| P3 | 原生审批卡按钮范围 | 检查 DSH 原生审批卡实际提供的按钮 | 与合同一致（拒绝 / 允许一次），无多余或缺失 | E5 | 按钮集合与合同不符 |
| P4 | 排队多消息 | 连续快速发多条 | 排队顺序与归属正确，不重复发送 | E4、E5 | 顺序错乱或重复发送 |
| P5 | 拒绝审批时已有半句正文 | 审批弹出前模型已输出部分正文，此时点拒绝 | 半句正文保留，本轮按拒绝终态结束 | E5、E4 | 半句正文被丢弃，或本轮不结束 |
| P6 | CLI 内置文件写是否绕过审批 | 让 CLI 用内置工具写工作区内文件 | 是否请求审批与源码复核结论一致 | E5、E4、落盘证据 | 若不请求审批，按 §4 的 A6 已知边界记 `fail`，不按新缺陷记 |

## 6. 失败与未验证项汇总

本表在拿到 Codex 的实跑日志后填写。「结果」只填 `pass` / `fail` / `not_run`；`not_run` 不计入完成。

行序说明：W1–W7、S1–S5、H1–H4 是 §3 的常规步骤；R1–R8 是 §5.1 的源码风险点，**优先执行**；P1–P6 是 §5.2 的待实机项。源码层已明确无法通过的项记 `fail` 并在备注写明源码原因，不必强刷 UI；没有取得证据的一律记 `not_run`，不得凭推测记 `pass`。

### 6.1 本轮回填口径

- 实跑来源：Codex 的 Windows 实机报告 `2026-12-03-windows-gemini-report.txt`，证据目录 `C:/Users/zxx/orca/workspaces/dsh-xlink/validation-evidence/2026-12-03-gemini-item2-124526/`。下表「证据路径」列只写该目录下的文件名。
- 复核来源：Antigravity 的独立复核 `2026-12-03-antigravity-review.md`（同目录）。**「结果」列取复核后的最终判定**；与 Codex 原始判定不同时，备注同时写明两者，修正依据见 §6.5。
- 环境：Windows 11 x64 build 26300、WebView2 158.0.4370.45、DSH `0.2.3-alpha.3`、agy `1.5.21`、ACP v1。候选提交 `c8058d0b`，工作区 `feat-x-codex`，隔离 `DSH_XLINK_HOME`、编译期 `appDirectoriesOverride`、独立通道后缀，内核端口 57032 只绑回环。
- **取证方式限制**：工作台主输入框在后台不接受 Orca 的 `SetValue`，主工作台与历史用例的**测试消息经该隔离 DSH 内核的正常 `session/prompt` 路由送入**，不是完整 UI 输入实测。选模、审批、停止、侧聊首发与转正有实际桌面交互或 UI 复核。凡涉及发消息的行，备注都写明了这一区分。
- 历史场景的两轮旧消息由隔离本地 fixture 生成，Gemini 侧用实际 agy。
- 本轮只覆盖 Windows x64 debug 构建；Intel macOS、正式安装包、重新登录、不同 Windows 用户配置或信任项目设置均未覆盖。

### 6.2 汇总表

| 步骤 | 结果 | 现象 | 证据路径 | 备注 |
| --- | --- | --- | --- | --- |
| W1 | pass | 实际界面完成 CLI 来源确认与模型目录加载，选中 Gemini 4 Hydrogen | 2026-12-03-workbench-gemini-setup.png、2026-12-03-workbench-gemini-after-cli.png、2026-12-03-workbench-model-menu.png | Codex 原始判定「场景 1 工作台 · pass」 |
| W2 | pass | CLI 来源确认与项目确认都在工作台界面完成 | 2026-12-03-workbench-gemini-confirm-cli.png、2026-12-03-workbench-gemini-after-cli.png、2026-12-03-workbench-gemini-project-confirm.json | 同上；桌面交互实测 |
| W3 | not_run | 两轮回复内容已取得（第一轮 ITEM2_WORKBENCH_ONE，第二轮得到 VIOLET-4825），但发稿完全绕过 UI | 2026-12-03-workbench-reply-one.png、2026-12-03-workbench-reply-one.json | 复核改判：主输入框键入／IME／回车／发送按钮、草稿保留与清空、DraftLimits 均未实测，仅协议注入不算 UI 输入实测；Codex 原始判定为 pass，跨轮记忆另记 P2 |
| W4 | pass | 命令审批卡只在发起会话出现，显示项目路径和命令，按钮为「拒绝」「允许一次」；另一条命令点允许一次后收到真实 stdout | 2026-12-03-workbench-approval-and-side.png、2026-12-03-workbench-allow-card.png、2026-12-03-workbench-allow-card-evidence.png、2026-12-03-workbench-allow-result.png | 审批卡呈现与按钮为实际桌面交互实测；触发的提问由协议注入，见 W3 |
| W5 | pass | 拒绝后保留 ITEM2_APPROVAL_PREFIX 与拒绝结果 | 2026-12-03-workbench-deny.json | 拒绝为实际桌面交互实测；复核补充：拒绝前已有正文时不会追加「已拒绝工具操作，Antigravity 未返回后续回复。」兜底提示（符合源码分支），该分支未单独实测 |
| W6 | pass | 两个长任务均记录 aborted/user；第一次停止后立即提交下一条并收到 ITEM2_AFTER_STOP | 2026-12-03-workbench-stop-turn.json、2026-12-03-workbench-after-stop.png、2026-12-03-queue-and-stop-proof.json | turn 4 与 turn 10 为 aborted 且 detail=user，其余 completed；复核补充：停止按钮点击与停后下一轮有实机证据，但「审批挂起中停止」未实测，且 R5 竞态本身已改判 not_run，见 R5 与 §6.5 |
| W7 | not_run | — | — | 本轮未做「切回 DSH 模型再切回」场景 |
| S1 | fail | 干净工作台先开侧聊时菜单只有本地测试模型；主工作台加载 Gemini 后原侧聊仍不刷新；新建侧聊后才可选 Gemini 4 Carbon | 2026-12-03-side-cold-model-menu.png、2026-12-03-side-menu-after-main-loaded.png、2026-12-03-side-warm-model-menu.png | Codex 原始判定「场景 2 侧聊 · 失败，正常已加载路径有通过结果」；同 R2 |
| S2 | pass | 主会话保持 Gemini 4 Hydrogen，侧聊用 Gemini 4 Carbon，两者有各自的运行状态与权限显示；侧聊输入区直接提交并收到 ITEM2_SIDE_CARBON | 2026-12-03-side-warm-model-carbon.json、2026-12-03-progress-both.png | 侧聊首发为实际桌面交互；草稿保留未单独验证，见 R3 fail |
| S3 | pass | 主会话与侧聊各自显示权限；权限菜单用 DSH 原生菜单显示 CLI 实际「请求批准」，可点「沿用 CLI 当前模式」 | 2026-12-03-workbench-mode-options.png、2026-12-03-mode-race-menu.json、2026-12-03-mode-race-inherit.png | Codex 原始判定「菜单保持显示 CLI 的实际『请求批准』」；未单验切到另一显式模式后的持久化 |
| S4 | not_run | — | — | 本轮未在侧聊内做工具审批拒绝；侧聊首发失败后的可访问性树折叠见 §6.3 与 §6.5 |
| S5 | fail | 转正后正式会话保留原回复与 Carbon，但续发显示「无法打开 Antigravity 会话」 | 2026-12-03-side-promoted-formal-error.png、2026-12-03-side-promoted-formal-error.json、2026-12-03-runtime-logs/dev-acp-native-2026-12-03.log | 壳日志 13:10:19 与 13:10:33 记「原 Antigravity 会话绑定不可用；不会另开会话或重放历史」；同 R1 |
| H1 | fail | 侧栏搜索重新打开保留两轮及顺序；切到 Gemini 4 Hydrogen 后仍保有旧消息，但首条续聊失败在 DSH 切模型的上下文压缩阶段，错误码 MODEL_SWITCH_COMPACTION_FAILED，报错 "no context capacity for xlink-antigravity-native/gemini-4-hydrogen; configure contextWindow on that adapter model"，新消息回到待处理区 | 2026-12-03-history-open-via-search.png、2026-12-03-history-project-allow.png、2026-12-03-history-unquoted-status.png、2026-12-03-live-protocol.jsonl | 历史两轮由隔离本地 fixture 生成；续聊消息经 session/prompt 送入；展开 project 工作区树时两次 STATUS_ACCESS_VIOLATION，DSH 内核仍在监听，见 §6.3 |
| H2 | not_run | — | — | Codex 原始判定「同一会话的 Gemini 成功回复、引用、工具审批、成功续聊后的去重均未验证」 |
| H3 | not_run | — | — | 同上；仅 fixture 两轮历史重新打开后顺序保持（2026-12-03-history-open-via-search.png），Gemini 流式与结束后的历史顺序未验证 |
| H4 | not_run | — | — | 同上；工作台队列两条各一条用户消息与一条回复、顺序一致（2026-12-03-queue-and-stop-proof.json），但续聊后的去重未验证 |
| **源码风险点（§5.1）** |  |  |  |  |
| R1 | fail | 转正的正式会话保留历史，但续发为 cannot_open | 2026-12-03-side-promoted-formal-error.png、2026-12-03-runtime-logs/dev-acp-native-2026-12-03.log | Codex 原始判定「R1 fail（实机）」；独立普通会话 fork 未单独验证；源码条件见 2026-12-03-source-risk-evidence.txt（plugins/side-chat/host/index.js:1307–1323、plugins/antigravity-native/host/index.js:370–377、src-tauri/src/acp/broker.rs:935–950、src-tauri/src/acp/native.rs:411–420） |
| R2 | fail | 冷侧聊无 Gemini，已开侧聊未随主工作台刷新；新开侧聊可选 | 2026-12-03-side-cold-model-menu.png、2026-12-03-side-menu-after-main-loaded.png、2026-12-03-side-warm-model-menu.png | Codex 原始判定「R2 fail（实机）」；源码见 plugins/side-chat/client/client.js:1107–1120、1163、1340–1355、1468 与 plugins/antigravity-native/client/client.js:495–503 |
| R3 | fail | 未授权临时项目首发后该轮要求确认（INVALID_REQUEST／「请在当前会话完成 Antigravity 确认。」），持久化草稿已空，pendingRequest 为 null、draft 为空串 | 2026-12-03-side-first-send-draft-proof.json、2026-12-03-side-unapproved-draft.json | Codex 原始判定「R3 fail（实机）」；源码阶段判为 not_run（待实机验证失败发生在 admission 前还是后），实机确认在准入后清草稿；主动取消与登录失效分支未单独验证 |
| R4 | fail | 每轮桥接仍拼入保存的父快照；边界实算 65683 字节超过 65536 上限 | 2026-12-03-side-context-boundary.log、2026-12-03-source-risk-evidence.txt | Codex 原始判定「R4 fail（源码与边界计算）」；draftBytes=32768、snapshotBytes=32913、payloadBytes=65683、bridgeMaxBytes=65536；未发超长云端请求 |
| R5 | not_run | 停止结果时间戳到下一条协议提交相隔约 1 秒，新一轮完成；第二次停止后可立即打开权限菜单并点「沿用 CLI 当前模式」，没有等待确认错误 | 2026-12-03-workbench-stop-turn.json、2026-12-03-workbench-after-stop.png、2026-12-03-mode-race-menu.json、2026-12-03-mode-race-inherit.png、2026-12-03-live-protocol.jsonl | 复核改判 not_run：停止发生在 opening 阶段，绕过 16s STOP_GRACE；改模式点击是「沿用 CLI」空操作，未发 set，未真正撞上竞态。Codex 原始判定为「R5 pass（本次立即续发）」，源码阶段原判 not_run |
| R6 | fail | 标题与详情串超过 4096 字节直接取消，已有待审请求时第二个请求直接取消 | 2026-12-03-source-risk-evidence.txt | Codex 原始判定「R6 fail（源码）」；源码 src-tauri/src/acp/broker.rs:1758–1759、1788–1817；真实 UI 只验证常规单请求的按钮与行为，超长与并发输入未单独复现 |
| R7 | fail | 回收中、连接上限、项目变更和绑定丢失进入同一 cannot_open 映射 | 2026-12-03-side-promoted-formal-error.png、2026-12-03-source-risk-evidence.txt、2026-12-03-runtime-logs/dev-acp-native-2026-12-03.log | Codex 原始判定「R7 fail（源码，绑定丢失实机）」；源码 src-tauri/src/acp/broker.rs:791–806、935–950 与 native.rs:411–420，具体原因只进壳日志；其他原因未在实机逐项制造 |
| R8 | fail | 历史会话切 Gemini 后无「本轮发送当前消息，可引用前文」提示 | 2026-12-03-history-project-allow.png、2026-12-03-history-unquoted-status.png、2026-12-03-source-risk-evidence.txt | Codex 原始判定「R8 fail（实机页面与源码）」；首条续聊另受 contextWindow 阻塞；源码见 plugins/antigravity-native/client/client.js:461–505 与 host/index.js:381–416 |
| **待实机项（§5.2）** |  |  |  |  |
| P1 | pass | 原生工作台模式选「仅可查看」，切 Gemini 后界面仍显示只读；绕过输入限制提交协议请求后后端同样拒绝，没有 assistant/message | 2026-12-03-read-only-gemini-selected.png、2026-12-03-read-only-gemini-blocked.png、2026-12-03-live-protocol.jsonl | Codex 原始判定「pass｜只读一致性」；实测在原生工作台，侧聊路径未单独验证 |
| P2 | pass | 工作台跨轮记忆通过 | 2026-12-03-workbench-reply-one.png、2026-12-03-workbench-queue-final.png | Codex 原始判定「pass｜工作台跨轮记忆……证据见场景 1」；历史续聊中的同一行为未验证 |
| P3 | pass | 原生审批卡按钮为「拒绝」「允许一次」，只在发起会话出现 | 2026-12-03-workbench-allow-card.png、2026-12-03-workbench-approval-and-side.png | Codex 原始判定「pass｜原生审批卡按钮及范围……证据见场景 1」 |
| P4 | pass | 队列两条请求各有一条已提交用户消息和一条回复，顺序一致 | 2026-12-03-workbench-queue-final.png、2026-12-03-queue-and-stop-proof.json | Codex 原始判定「pass｜队列……证据见场景 1」；oneUserCount=1、oneReplyCount=1、twoUserCount=1、twoReplyCount=1 |
| P5 | pass | 拒绝后保留 ITEM2_APPROVAL_PREFIX（已有半句正文保留）与拒绝结果 | 2026-12-03-workbench-deny.json | Codex 原始判定「pass｜拒绝时保留已有正文……证据见场景 1」 |
| P6 | pass | 本轮测试的内置写文件触发了独立审批，拒绝前后测试文件都不存在 | 2026-12-03-workbench-write-actual.png、2026-12-03-workbench-write-deny.json、2026-12-03-write-test-before.json、2026-12-03-write-test-after.json、2026-12-03-write-test-after-deny.json | Codex 原始判定「pass｜测试过的内置写入需审批」；beforePresent=false、present=false、afterDenyPresent=false；报告明确未把该观察推广到所有 AGY 工具、版本和信任配置，§4 的 A6 已知边界仍然成立 |

### 6.3 关键失败项

| 失败项 | 现象 | 证据 |
| --- | --- | --- |
| R1 转正后续聊 `cannot_open` | 正式会话保留历史但续发打不开，壳日志记「原 Antigravity 会话绑定不可用；不会另开会话或重放历史」 | 2026-12-03-side-promoted-formal-error.png、2026-12-03-runtime-logs/dev-acp-native-2026-12-03.log |
| R2 侧聊模型目录不刷新 | 冷侧聊无 Gemini；主工作台加载后原侧聊仍不刷新；新开侧聊才可选 | 2026-12-03-side-cold-model-menu.png、2026-12-03-side-menu-after-main-loaded.png、2026-12-03-side-warm-model-menu.png |
| R3 侧聊首发丢草稿 | 未授权首发后 INVALID_REQUEST「请在当前会话完成 Antigravity 确认。」，持久化 draft 为空、pendingRequest 为 null | 2026-12-03-side-first-send-draft-proof.json、2026-12-03-side-unapproved-draft.json |
| R4 父快照撞 64 KiB | 每轮拼入父快照，边界实算 65683 > 65536 | 2026-12-03-side-context-boundary.log、2026-12-03-source-risk-evidence.txt |
| R8 历史首轮无发送范围提示 | 切 Gemini 后界面无「本轮发送当前消息，可引用前文」提示 | 2026-12-03-history-project-allow.png、2026-12-03-history-unquoted-status.png |
| 历史 `contextWindow` | 首条续聊报 MODEL_SWITCH_COMPACTION_FAILED：「no context capacity for xlink-antigravity-native/gemini-4-hydrogen; configure contextWindow on that adapter model」，新消息回到待处理区 | 2026-12-03-history-project-allow.png、2026-12-03-history-unquoted-status.json、2026-12-03-live-protocol.jsonl |
| WebView2 `STATUS_ACCESS_VIOLATION` | 展开 project 工作区树时两次可见，DSH 内核仍在监听，Windows 事件无匹配 Application Error；两次都紧跟 UIA `perform-secondary-action Expand` 展开工作区树，复核未过度归因 | 2026-12-03-history-repro-status.png、2026-12-03-history-crash-kernel-listener.json、2026-12-03-history-crash-windows-events.json |
| 侧聊 UIA 可访问性树折叠 | 侧聊触发 `<dialog>.showModal()` 后 Windows UIA 树整体折叠，连 dialog 自身也未暴露；原始 PNG 正常渲染工作台、`允许 Antigravity 访问此项目?` 模态框与右侧侧聊失败状态，`history-blank-restart` 的 pid 未变，只是内核重连，不是客户端白屏 | 2026-12-03-side-unapproved-status.png、2026-12-03-history-blank-restart.png、2026-12-03-profile-recovery.json、2026-12-03-antigravity-review.md |

### 6.4 本轮未覆盖

- Intel macOS、正式安装包、重新登录、不同 Windows 用户配置或信任项目设置（Codex 原始判定 `not_run`）。
- **工作台主输入框整条路径**（复核据此判定工作台结论为证据不足）：输入框键入／IME／回车／发送按钮、草稿保留与清空、DraftLimits、设置页 Gemini 状态行、显式权限模式切换与持久化、命令菜单、取消确认弹窗后的草稿、LoginRecovery、审批挂起中停止、双窗审批去重。
- **侧聊专项**：窄栏审批、建线程前点 Gemini 权限、多轮侧聊（用于验证 R4 桥接载荷）、失败后停止按钮滞留、模型名暗底对比度、底栏权限位空白。
- 独立普通会话 fork（R1 的旁支）、切到另一显式模式后的权限持久化（R5）、超长与并发审批输入（R6）、满槽与项目变更下的 `cannot_open` 文案区分（R7）。
- 历史续聊中的引用、工具审批、去重与顺序（H2–H4）。
- 侧聊内的工具审批拒绝（S4）与「切回 DSH 模型再切回」（W7）。
- WebView2 崩溃对照：需纯手工鼠标展开工作区树，确认 `STATUS_ACCESS_VIOLATION` 是否复现，并收集 minidump 与渲染器日志。

### 6.5 Antigravity 复核修正

Antigravity 对 Codex 的报告做了独立复核，核验了引用文件、插件哈希（源码到构建 12/12、物化 8/8）、协议日志、运行时日志、原始 UIA JSON 与 35 张关键 PNG。复核与 Codex 有三处分歧；§6.2 的「结果」列已按复核后的判定写入，与 Codex 原始判定不同时备注同时保留两者。

| 编号 | 修正项 | Codex 原始判定 | 复核判定 | 依据 |
| --- | --- | --- | --- | --- |
| M1 | 工作台整体结论 | 场景 1 · pass | **证据不足（insufficient）** | 主输入框发稿完全绕过 UI，工作台与历史测试消息由 `session/prompt` 注入；输入框键入／IME／回车／发送按钮、草稿保留与清空、DraftLimits、设置页 Gemini 状态行、显式权限模式切换与持久化、命令菜单、取消确认后的草稿、LoginRecovery、审批挂起中停止、双窗审批去重均未实测 |
| M2 | W3 发消息 | pass | **not_run** | 同 M1 的取证限制；两轮回复由协议注入取得，跨轮记忆另记 P2 |
| M3 | R5 停止竞态 | pass（本次立即续发） | **not_run** | 停止发生在 opening 阶段，绕过 16s STOP_GRACE；改模式点击是「沿用 CLI」空操作，未发 set，未真正撞上竞态 |
| M4 | 侧聊「客户端空白」 | 工作台客户端出现空白，需更换 WebView2 档案恢复 | **误判**；实为 UIA 可访问性树折叠 | 原始 PNG 正常渲染工作台、`允许 Antigravity 访问此项目?` 模态框与右侧侧聊失败状态；真实问题是侧聊触发 `<dialog>.showModal()` 后 Windows UIA 树整体折叠，连 dialog 自身也未暴露；`history-blank-restart` 的 pid 未变，只是内核重连，不是客户端白屏 |

**复核认可的实机结论**：CLI 与项目确认弹窗、模型加载与选中 Gemini 4 Hydrogen、两轮跨轮记忆、审批拒绝与允许一次、内置写文件审批、停止按钮点击、停后下一轮、队列顺序、只读模式一致性；侧聊冷启动无 Gemini、已开侧聊不随主工作台刷新、新开侧聊可选 Carbon 并真实回复、主侧聊状态隔离、转正后续发 `cannot_open`、未授权首发失败且持久化草稿为空；历史两轮保留与顺序、首条续聊被 `MODEL_SWITCH_COMPACTION_FAILED` 拒绝（源码 `plugins/antigravity-native/host/index.js:345-348` 实锤）。

**复核记录的额外问题**

- 工作台：运行中长期显示「正在读取 Gemini 权限…」；允许执行后的 Windows 沙盒 stdout 中文乱码；CLI 路径出现 `agy/bin\agy.exe` 斜杠混用；拒绝前已有正文时不会追加兜底提示（符合源码分支）。
- 侧聊：失败后停止按钮滞留至少 6 秒；侧聊模型名在暗底对比度极低；后两张图底栏权限位空白。
- 历史：两次 `STATUS_ACCESS_VIOLATION` 都紧跟 UIA `perform-secondary-action Expand` 展开工作区树，复核未过度归因。

**优先补测（复核给出）**

1. 修复 `contextWindow` 后重跑历史切 Gemini 全流程：回复、引用／不引用、DSH↔Gemini↔DSH、审批、重启恢复、去重。
2. 工作台纯前台 UI：输入／Enter／发送、草稿、DraftLimits、设置页状态、显式权限模式持久化、命令菜单、取消确认、LoginRecovery、审批挂起中停止、双窗审批去重。
3. R5 真实竞态：流式中或审批卡挂起时停止，200ms 内续发；停后立即切到不同显式模式。
4. 侧聊专项：窄栏审批、多轮侧聊验证 R4 桥接载荷、UIA 树折叠、失败后停止按钮滞留。
5. 崩溃对照：纯手工鼠标展开工作区树，确认 `STATUS_ACCESS_VIOLATION` 是否复现并收 minidump／渲染器日志。

### 6.6 修复后增量复验（7cedb30b，2026-12-03）

修复链路在 **`feat-x-codex` 分支/worktree**：`a1a2983a`（第一批）→ `af809f67`（快照预算/失败重发）→ `dedc1ece`（F3 恢复/发送禁用/父快照/转正）→ `7cedb30b`（摘要前缀/转正目标缺失/两条边界测试）。本矩阵位于 `feat-x-batch`，只承载文档与证据索引，不包含这些提交。最终本地提交 `7cedb30b`，工作树干净，未推送。

- Windows 实机证据分两批，§6.6.1 每行按实际来源标注：
  - `validation-evidence/2026-12-03-gemini-af809f67-143832/`：R1/S5/R8/历史 `contextWindow` 等上一轮 `af809f67` 实机。
  - `validation-evidence/2026-12-03-gemini-recovery-150035/`：F3、发送禁用、R3、冷侧聊等本轮 `dedc1ece` 实机。
- 定向测试：`validation-evidence/2026-12-03-gemini-summary-promotion/`（Node 60 pass / 0 fail；Rust ACP 57 pass / 3 ignored）。报告 `validation-evidence/2026-12-03-gemini-item4-diff-followup/2026-12-03-followup-report.md`。
- 复核：Antigravity 对 `7cedb30b` 6 项全部 agree；DeepSeek 对 `7cedb30b` delta 全部 agree，F3 清稿由 `2026-12-03-f3-draft-settlement.json` 闭合。Codex 另跑 `npm run test:plugin`、fmt、clippy、`check:invariants`、`check:duplicates`、`check:cfg-gates`、`prep:builtin` 均通过。

#### 6.6.1 原失败项现状

| 原编号 | 原结论 | 修复后 | 证据/口径 |
| --- | --- | --- | --- |
| R1 转正后续聊 `cannot_open` | fail | **pass** | 转正继承原 ACP 绑定；上一轮 Windows 正式会话续发真实回复 `AF809_MEMORY_TAG`（[formal-memory](../../../../validation-evidence/2026-12-03-gemini-af809f67-143832/2026-12-03-formal-memory.json)、[acp-observation](../../../../validation-evidence/2026-12-03-gemini-af809f67-143832/2026-12-03-acp-observation.jsonl)）；`dedc1ece` Node/Rust 覆盖绑定继承。 |
| R2 冷侧聊/目录刷新 | fail | **pass（部分）** | 本轮冷侧聊通过“加载 Gemini 模型”获得 8 个模型并选中（[cold-once](../../../../validation-evidence/2026-12-03-gemini-recovery-150035/2026-12-03-cold-once.json)）；工作台 discover 后已开侧聊跟随刷新（上一轮 [main-refresh-pointer](../../../../validation-evidence/2026-12-03-gemini-af809f67-143832/2026-12-03-main-refresh-pointer.json)）。未单独捕获“已开空侧聊仅由工作台从无到有”。 |
| R3 首发丢草稿 | fail | **pass** | 本轮取消首次确认保留草稿；重新授权、模拟登录过期重检均在原页签解锁，`sameDom:true`、`disabled:false`，重发用新请求 ID 并收到真实回复（[r3-post-rollback-flow](../../../../validation-evidence/2026-12-03-gemini-recovery-150035/2026-12-03-r3-post-rollback-flow.log)）；turn/end 后 registry draft 空、pending null（[f3-draft-settlement](../../../../validation-evidence/2026-12-03-gemini-recovery-150035/2026-12-03-f3-draft-settlement.json)）。 |
| R4 父快照撞 64 KiB | fail | **pass（仅 Node，Windows 未跑）** | 50,007 B 冻结父快照 + 20,000 B 本轮，Node 测试断言总长 ≤65536、保留摘要与最近轮、无 `OLDER_`/U+FFFD（[node-tests](../../../../validation-evidence/2026-12-03-gemini-summary-promotion/node-tests.log)）；Windows 未跑同尺寸极限请求。 |
| R5 停止竞态 | not_run | **not_run** | 本批未修；需真实流式/审批挂起中停止后 200 ms 内续发。 |
| R6 审批单槽/4096 B | fail | **fail（未修）** | 本批未修；超长/并发审批留后续。 |
| R7 `cannot_open` 原因折叠 | fail | **pass（部分）** | `binding_missing`/`resume_failed` 在本轮 UI 有独立文案和“以新 Gemini 会话继续（仅发送本轮）”动作（[f3-final-offer](../../../../validation-evidence/2026-12-03-gemini-recovery-150035/2026-12-03-f3-final-offer.json)）；`max_live`/`project_changed`/`session_in_use` 代码与单测分开，Windows 未逐项制造。 |
| R8 历史首轮提示 | fail | **pass** | 上一轮 Windows 切 Gemini 后出现“本轮发送当前消息，可引用前文”，回复后消失；再次切回会重新显示（[pick-history](../../../../validation-evidence/2026-12-03-gemini-af809f67-143832/2026-12-03-pick-history.png)、[hint-after-reply](../../../../validation-evidence/2026-12-03-gemini-af809f67-143832/2026-12-03-hint-after-reply.png)）。 |
| 历史 `contextWindow` | fail | **pass** | 上一轮 `131072`；历史 DSH → Gemini → DSH → Gemini 三次切换均成功，Gemini 请求只带本轮（[acp-observation](../../../../validation-evidence/2026-12-03-gemini-af809f67-143832/2026-12-03-acp-observation.jsonl)、[切回 DSH](../../../../validation-evidence/2026-12-03-gemini-af809f67-143832/2026-12-03-pick-back-dsh-pointer.png)、[再切 Gemini](../../../../validation-evidence/2026-12-03-gemini-af809f67-143832/2026-12-03-pick-back-gemini-pointer.png)）。 |
| S1 侧聊选 Gemini | fail | **pass（部分）** | 同 R2；本轮冷/热侧聊均可选 Gemini，遗留无 `threadId` 旧标签仅显示降级引导。 |
| S5 侧聊转正 | fail | **pass** | 同 R1；上一轮 Windows 转正后正式会话续聊正常（[promote](../../../../validation-evidence/2026-12-03-gemini-af809f67-143832/2026-12-03-promote.png)、[formal-memory](../../../../validation-evidence/2026-12-03-gemini-af809f67-143832/2026-12-03-formal-memory.png)）。 |
| W3 工作台发消息 | not_run | **not_run** | 主输入框键入/IME/回车/发送按钮整条 UI 路径仍未实测，测试消息仍经协议注入。 |
| W7 切回其他模型再切回 | not_run | **not_run** | 未补。 |
| S4 侧聊审批拒绝 | not_run | **not_run** | 未补。 |
| H2/H3/H4 历史上下文/顺序/去重 | not_run | **not_run** | 未补；历史切模只验证了续聊与绑定。 |
| P1–P6 待实机项 | pass | **沿用** | 本批未回归；审批按钮、只读一致性等沿用 §6.2。 |

#### 6.6.2 本批新增修复

| 项 | 状态 | 证据/口径 |
| --- | --- | --- |
| 侧聊授权/登录重检后发送仍禁用 | **pass** | 根因是同一 `sideSessionId` 的可见/隐藏两份 `ModeSelect` 各持 `holdSendBlock`。修复为隐藏侧聊槽不挂载检查 + 同会话成功事件广播释放。Windows：取消确认、重新授权、模拟登录过期重检均在原页签 `sameDom:true` 解锁，真实回复 `AF809_RETRY_SUCCEEDED`。 |
| F3 远端 `session/resume` 失败无恢复 | **pass** | 真实 `agy` 对不存在 ACP ID 返回 `-32603` + 精确文案（[remote-missing-cli](../../../../validation-evidence/2026-12-03-gemini-recovery-150035/2026-12-03-remote-missing-cli.json)），映射 `resume_failed` 并写 `shell_events`；用户确认后 `new_binding`/`resume:false` 建新会话，仅发本轮 46 B，真实回复 `AF809_F3_REBOUND_AFTER_ROLLBACK`（[acp-observation](../../../../validation-evidence/2026-12-03-gemini-recovery-150035/2026-12-03-acp-observation.jsonl)、[flow](../../../../validation-evidence/2026-12-03-gemini-recovery-150035/2026-12-03-f3-post-rollback-flow.log)）。回合结束后 registry `draft=""`、`pendingRequest=null`、`updatedAt=15:32:09.149`（[f3-draft-settlement](../../../../validation-evidence/2026-12-03-gemini-recovery-150035/2026-12-03-f3-draft-settlement.json)）。缺失 ID 为脚本人工写入 `native-bindings.json` 的受控复现，不是自然远端数据丢失。 |
| F5 引用 + 旧父快照同时发送 | **pass（仅 Node，Windows 未跑）** | Gemini 消费侧检测到 `[引用材料 1]` 时跳过 `parentContext`；DSH 侧完整 `parentContextText`/`pinnedContexts` 保留。Windows 未单跑引用场景。 |
| F6 转正目标已有 ACP ID | **pass（仅 Rust/Node，Windows 未跑）** | 同远端 ID 幂等并补源 tombstone；目标绑定不同远端返回 `promotion_conflict` 并保留源；双 live 拒绝迁移；`native-` 前缀持久化测试覆盖 `native-bindings.json`。Windows 未单跑冲突场景。 |
| 失败回合误清草稿 | **pass（Node 定向）** | 完成判据改为 `turn/end.reason.kind`；`completed` 但无 assistant 消息时有意保留草稿、允许改稿重发，成功后才清。Node 覆盖未标 `interrupted` 的 assistant + error/aborted。 |
| `agent/disposed` 后 `canRebind` 丢失 | **pass（Node/Rust 定向）** | 两处 `agents.delete` 保留 `canRebind`；409 带 `rebind_not_needed`，客户端回退 `modes` 不循环。 |
| 摘要前缀笔误 | **pass（Node 定向）** | `summaryPrefix` 统一为“主会话已有摘要”；含摘要的 50K 快照重裁保留摘要 + 最近轮；补测试。 |
| F7 `snapshotEvents` 技术债 | **未修（技术债）** | 侧聊 `turn/end` 仍用同步 `snapshotEvents()`；异步迁移需按侧聊串行、`await readPromptState`、二次状态重检、捕获查询错误，并在真实内核验证 `observeSession` 可见性。 |

#### 6.6.3 仍未验证/不在本批

- 工作台主输入框整条 UI 路径（键入/IME/回车/发送/草稿/DraftLimits）与设置页状态行。
- R5 停止竞态、R6 超长/并发审批、WebView2 `STATUS_ACCESS_VIOLATION`。
- R7 的 `max_live`/`project_changed`/`session_in_use` 仍未在 Windows 逐项制造；本轮只实机验证 `binding_missing`/`resume_failed`。
- H2–H4 历史引用、审批、去重、流式顺序。
- Windows 上的 50K+20K 父快照极限、F5 引用互斥、F6 冲突场景；这三项目前由 Node/Rust 定向测试覆盖（`2026-12-03-gemini-summary-promotion/`）。
- 真实登录过期仍用替身；真实账号重新登录未跑。
- F3 依赖 `agy 1.5.21` 的精确错误文案；CLI 改文案会安全回退 `cannot_open` 并落日志。
- 已开空侧聊“仅由工作台目录从无到有”的因果序列；R2/S1 仍为部分验证。
- F7 `snapshotEvents` 异步迁移仍为技术债，见 §6.6.2；不影响本批功能。
- 本证据目录未记录 `agy` 版本；1.5.21 来自上一轮环境/报告，属外部声明。
- R1/S5/R8/历史 `contextWindow` 的实机证据来自上一轮 `2026-12-03-gemini-af809f67-143832/`，不是 recovery 目录；本轮只补了代码/定向测试。

#### 6.7 最终全流程复验（7cedb30b，2026-12-03）

Codex 在隔离 Windows 实机按 item #2 场景复验，A1/A2/A3 通过，A4 阻塞，A5/B/C 未验证。证据 `validation-evidence/2026-12-03-gemini-item2-final-160141/`，报告 `2026-12-03-item2-final-windows-report.md`。

| 步骤 | 结果 | 观察 |
| --- | --- | --- |
| A1 冷加载与选模 | **pass** | 初始目录无 Gemini；原生菜单加载并确认 CLI/项目，得到 8 个模型；选 Gemini 4 Neon，ACP 模型一致。 |
| A2/W3 主输入框中文 + emoji | **pass** | 用 CDP 原生 Unicode 输入中文和 🌌，可信 Enter 提交，草稿清空，真实流式回复完成。 |
| A3 审批拒绝/允许一次 | **pass** | 拒绝后隔离文件未创建、回合正常完成；允许一次后 exit 0、stdout 回传、文件内容正确。 |
| A4 停止后立即续发 | **fail（阻塞）** | 正文流出后停止，241 ms 后续发，387 ms 后进入 ACP；长轮 `aborted`，新轮 `error`，审批卡为 0，界面显示「另一个 Antigravity 请求正在等待确认」。这是 R5 停止竞态的实机复现。 |
| A5 切回 DSH 再切 Gemini | **not_run** | A4 阻塞后停止。 |
| B1–B5 侧聊 | **not_run** | A4 阻塞后停止。 |
| C1–C3 历史会话 | **not_run** | A4 阻塞后停止。 |

结论：item #2 不能放行；A4 是 R5 的实机复现，R5 不在第一批修复范围。是否先修 R5 由 owner 在 item #2 决策。

> 后续：R5 已在 `5d586cfe` 修复并合入 main `de9d041c`，复验结论见 §6.8。

#### 6.8 R5 修复后最终复验（5d586cfe，2026-12-03）

R5 由 Codex 在 `5d586cfe` 修复（`native.rs` 的 `ActivePhase`/`Condvar`/RAII、`broker.rs` 停止收尾、插件错误码分离），已合入 main `de9d041c`，Desktop CI 全绿（Windows 编译+测试、macOS Rust+Clippy）。Antigravity 只读复核与 DeepSeek 独立复核均通过，无阻塞项。证据 `validation-evidence/2026-12-03-gemini-item6-r5-164103/`，报告 `2026-12-03-item6-r5-windows-report.md`，断言 `2026-12-03-verified-matrix.json`。

| 步骤 | 结果 | 观察 |
| --- | --- | --- |
| A4 停止后立即续发 | **pass** | 停止后 9 ms 编辑框恢复、212 ms 发送、328 ms 到达桥、418 ms 桥接等待；长轮 `aborted`、新轮 `completed`（回 `AF809_R5_AFTER_STOP`），`nextNativePrompts=1`、审批卡 0，无「等待确认」文案。 |
| A4b 审批中停止后切权限 | **pass** | 停止后 258 ms 权限菜单可用，「接受编辑」`save_mode ok`，未批准命令未创建 canary 文件，后续切回 Gemini 保持 `accept-edits`。 |
| A4c CLI 不回取消 | **pass** | 停止后 307 ms 提交续发，15,616 ms 后旧 PID 已回收、新轮响应；新进程只收到一条 `session/resume` 与一条续发，另一等待者未送达 CLI。 |
| A5 切回 DSH 再切 Gemini | **pass** | 5 轮终态 `aborted/completed/aborted/completed/completed`。 |
| B1–B5 侧聊 | **pass** | 两轮原生调用、草稿保留且原地重试、转正经会话记忆、错误后引用保留、冻结上下文保留。 |
| C1–C3 历史会话 | **pass** | 首轮 hint、回复后 hint 消失、文件记忆、5 轮 `completed`、草稿保留且不自动重放。 |

剩余未实测（不影响本轮结论）：真实 Google 登录过期（B3 用一次性替身）、真实 `agy` 忽略 `session/cancel`（用本机 C# 替身经真实回环桥）、物理 IME 候选窗、Intel macOS。非阻塞收尾缺口（`close_session` 前统一标 `Stopping`、`promotion_source` 等待 `Stopping`、HTTP 级 abort→resend 用例）已转入 item #8。

## 7. 执行时的现实约束

- **工作台页面无法用 WebDriver 自动化**：`open_harness` 创建 `harness` 子 webview 后，内嵌驱动的窗口表会变空（`No window could be found`），详见[侧聊实机验收尝试](../side-chat/acceptance-2026-12-01.md)。本矩阵按人工执行 + §2 的探针辅助取证设计，不依赖 E2E 驱动工作台页面。
- **全新隔离环境可能装不上内核**：Node 26 上 `install_kernel` 的依赖冒烟探针在 `rrule` 默认导入处失败（`PROBE-FAIL @deepseek-ai/dsh-session-persistence-jsonl`）。需要时按侧聊验收的做法，把本机已安装的 `0.2.3-alpha.3` 内核树以**只读 junction** 种入隔离 home，再写 `active.txt` 与实例记录。
- **不要用第二个 app 抢端口**：本轮只开一个壳实例，端口独占，通道后缀独立。
