# dsh-xlink 文档索引

文档按功能和使用场景分目录。想了解当前代码结构，先看架构；要实现具体功能，再看对应的设计稿和实现说明；审查与事故材料单独保留，避免和当前契约混在一起。

本轮[开发文档与代码核对](reviews/development-docs-alignment-2026-11-04.md)列出了确认的实现缺口、待验收项和已订正的旧描述；后续开发先读对应专题的当前状态。

## 推荐阅读顺序

1. [当前架构](architecture/architecture.md)：模块边界、数据目录、窗口和运行时约定。
2. [多内核设计](architecture/multi-kernel/dsh-xlink-multi-kernel-design.md)：多内核模型的设计意图。
3. [功能设计](features/)：按功能选择诊断、插件、技能、迁移、通知或用量文档。
4. [发布与排障](operations/)：构建发布流程和常见问题处理。

## 开发专题入口

根 [AGENTS.md](../AGENTS.md) 只维护全仓开发约束；按任务查阅下列专题。专题维护完整契约与操作方法，历史记录不替代当前约束。

| 任务 | 文档 |
| --- | --- |
| 多内核全局 AGENTS.md | [统一编辑与原生加载设计、云端可行性验证](features/global-agents/design.md)（统一设置入口、原生启动投影与冲突处理；真实桌面启动和 ACP 实机仍需验收） |
| Gemini · Antigravity ACP | [接入设计、账号边界与验收合同](features/gemini-acp/design.md)（P0/P1 已实现并通过测试桩自动验收，真实 CLI/账号待实机；只使用官方 Antigravity CLI 的 ACP v1 接口；2026-12-02 移除壳内独立会话面板与旧启用开关，2026-12-05 增加默认关闭的预设启用开关、角色改为运行时跟随 DSH 当前 Agent 预设，Gemini 只在工作台原生模型菜单使用） · [易用性优化方案](features/gemini-acp/usability-optimization.md) · [预设能力设计](features/gemini-acp/preset-capabilities.md) · [Windows 实机检查矩阵](features/gemini-acp/check-matrix-windows-2026-12-03.md)（工作台、侧聊、历史会话三段的操作、预期结果、证据与常见失败；已按 2026-12-03 Codex 实机报告与 Antigravity 复核回填 30 行，首轮统计 pass 13、fail 10、not_run 7；**R5 修复后最终复验（§6.8）A4/A5/B1–B5/C1–C3 全部通过**，剩余未实测为真实登录过期、物理 IME、Intel macOS） |
| 对话建议（输入框幽灵建议） | [内置插件设计与模型选择](features/extensions/prompt-suggestion.md)（每轮回复后在空输入框显示建议，Tab 填入草稿；默认跟随当前对话模型，可在 DSH「插件 → 对话建议」选择已配置模型；探测官方同类能力或未知内核版本自动退避；已接入 xlink 内置插件页按实例/多内核管理，实机验收待跑） |
| 侧边对话 | [交互设计、开发闸门与验收](features/side-chat/design.md)（DeepSeek 工作台优先；第 2 版合同 S2 实现与 P0′ 协议闸门已通过，`0.2.3-alpha.3`）；[P0 能力核对](features/side-chat/p0-findings.md)（2026-12-01 P0′ 6/6 全绿：S2 `origin: 'side'`、无工具 preset、原子 `send` 与幂等防重发、memory 跳过、原生 fork 转正与严格回查、43,279 文件只读快照；`npm run probe:side-chat` 可重跑）；[2026-12-01 第一轮实现复核](features/side-chat/review-2026-12-01.md)（第一轮问题已整改，UI/真机 A10–A12 与真实模型 A11 仍待验收）；[第二轮整改复核](features/side-chat/review-2026-12-01-r2.md)（复核发现的 preset-only 身份、promoting 恢复、seeded 孤儿、发送上限等边界已修复，P0′ 6/6 再次通过；A10–A12 真机与真实模型待验收）；[第三轮复核](features/side-chat/review-2026-12-01-r3.md)（`a4073820` 的 cwd/未归类、2 KiB 包装余量、already-formal 与保存错误边界已修复，见 §5；A10–A12 真机与真实模型待验收）；[2026-12-01 A10–A12 实机验收尝试](features/side-chat/acceptance-2026-12-01.md)（隔离壳、真实内核、插件启用与工作台打开已实跑通过；E2E 内嵌驱动在打开子 webview 后丢失窗口表，A10–A12 仍无页面级证据；另登记 Node 26 上 `install_kernel` 的 `rrule` 冒烟失败） |
| AI 远程调用 Hook | [MCP 工具与权限契约](features/hooks/remote-mcp-design.md)、[接入步骤](features/hooks/lan-deployment.md#远程-ai-客户端通过-mcp-投递)（按来源投递文本、参数和查询回执） |
| Hook 消息交给 DeepSeek 分析 | [开发设计与验收合同](features/hooks/deepseek-analysis-design.md)、[三步交互图](features/hooks/analysis-ui.svg)（首版已实现：材料快照 + 草稿交接 + 交接记录，发送仍只在工作台；仅 DSH，MiniMax 与局域网广播不在本期；实机验收矩阵状态见文内「阶段 A 结论与首版实现状态」） |
| 局域网 Hook、素材入箱与后续处理扩展 | [设计契约](features/hooks/lan-inbox-design.md)、[开发计划](features/hooks/development-plan.md)、[局域网部署与发送指南](features/hooks/lan-deployment.md)、[可信局域网简易接入计划](features/hooks/lan-simple-plan.md)、[Jenkins Freestyle Groovy 接入](features/hooks/jenkins-groovy.md)（P0–P4 已实现：默认关闭、启用时明确选择可信内网地址（内网可按 IP 直接投递）；纯文本 + 图片/日志附件；收件箱 / 接入点 / 设置界面；HTTPS 反代、发送示例、Jenkins Notification 静态适配；两机 TLS 与真实 Jenkins 待验收；P5 待实施） |
| 局域网设备间文件传输 | [XLinkSender 设计](features/xlink-lan-transfer.md)（Windows 与 macOS 发行构建默认开放，待双机验收；无账号、两台设备配对直传，与 Hook 入箱分开） |
| 项目宣传站与界面图维护 | [宣传站说明](../website/README.md) |
| 内核归属、取源信任与共享服务 | [运行时边界与共享实现](architecture/runtime-boundaries.md) |
| 路径、实例、dev / release 隔离与搬迁 | [内核磁盘布局](architecture/kernel-data-layout.md#8-路径解析与隔离契约) |
| 窗口主题、托盘、退出与登录自启 | [窗口架构](architecture/window-architecture.md) |
| 本机 Codex 许可、外部工具用量与缓存诊断 | [本机用量来源契约](features/subscription/local-usage-sources.md) |
| OpenAI API Key 管理 | [DSH 设置页内管理组织、Key 与用量](../plugins/openai-keys/README.md) |
| AI 账号自动切换 | [ChatGPT / OpenCode 账号池与限额后重试设计](features/account-switching/design.md)（参考 Orca 的 provider adapter、冷却与手动 floor；首期只做这两个 provider，已实现，待真实 DSH 内核与实机桌面验收） |
| AI 账号跨厂商接力 | [外齿轮设计](features/subscription/account-relay-design.md)（在账号自动切换之上按厂商顺序接力，默认关闭；中文档位固定，任务结束复位；已实现并通过定向单测，P2 实机验收与真实跨厂商续聊待跑） |
| pstack 技能镜像仓与内置快照 | [镜像仓与商店接入设计](features/extensions/pstack-skill-mirror-design.md)（镜像仓 `July-X/pstack-mirror`；应用随包内置 pstack `0.15.51` / `aa9d1df` 快照，首次启动与应用升级 seed，面板提供更新与「回退到内置版本」；技能正文有 `zh-CN` 中文覆盖层，上游更新后仍保留中文译文并标记陈旧；已实现并通过隔离实例实机验收，回归与证据边界见文内 §5.2/§7） |
| 官网登录、浏览器档案与引用链路 | [官网对话开发指南](features/official-chat/official-chat-agent-guide.md) |
| 定向检查、实跑隔离、证据与反向验证 | [开发验证](operations/development.md) |
| 版本、tag、流水线、资产与发布后核验 | [发布手册](operations/release.md) |
| MiniMax Code 第二工作台 | [统一工作台接入计划](architecture/multi-kernel/minimax-webui-integration-plan.md)、[开发交接](architecture/multi-kernel/minimax-webui-handoff-2026-11-07.md)（实验接入，验收未完成） |
| Kami 风格七页改版与完整双主题 | [具体实施方案](ui/kami-implementation-2026-11/README.md)、[验收步骤](ui/kami-implementation-2026-11/acceptance.md)、[概念图纠错](ui/kami-implementation-2026-11/references.md)、[实施验证](ui/kami-implementation-2026-11/validation.md)（2026-11-10 设计合同；P1–P4 已实施，**实机验收未完成**） |
| 蓝墨夜航：暗色主题与明暗字标 | [开发与验收稿](ui/blue-ink-night-design.md)（桌面端 UI 与官网七图已同步；Windows / macOS 实机待验收） |
| 多内核体验与共享能力界面 | [交互设计稿](ui/multi-kernel-interaction-draft.html)、[开发任务与验收](ui/multi-kernel-ui-development-plan.md)（代码与单测已实现，见该页 §6；**实机验收未完成**） |
| 多内核评审整改与内核维度的 UI 重构 | [2026-11-07 交接](reviews/multi-kernel-review-and-ui-redesign-handoff-2026-11-07.md)（27 条整改 + UI 重构；**实机证据为零**） |
| 附件检查、预检物料复用、退出清理与通知开发 | [后续开发计划](operations/development-followup-2026-11-plan.md)（该轮排除第二内核与全历史搜索） |
| 2026-11 优化任务的执行与状态 | [优化任务状态表](operations/optimization-2026-11-status.md)（任务书[原稿](operations/optimization-2026-11-taskbook.md)） |
| 事故经过与历史证据 | [agent 复盘](reviews/agent-lessons.md)、[事故档案](incidents/) |
| Agent 指令与文档审计 | [字节与主张清单](reviews/agent-text-inventory.md)、[盲测结果](reviews/agent-text-ablation-results.md) |

## 目录说明

### `architecture/`

桌面壳总体架构、运行时边界、数据隔离、窗口能力、Node 运行时和二进制内核接入。`architecture/multi-kernel/` 保存多内核设计、实施计划、阶段快照以及 P8 UI 提案。

### `features/`

- `hooks/`：[局域网 Hook 与素材收件箱设计](features/hooks/lan-inbox-design.md)、[分阶段开发计划与验收](features/hooks/development-plan.md)、[局域网部署与发送指南](features/hooks/lan-deployment.md)、[可信局域网简易接入计划](features/hooks/lan-simple-plan.md)、[Jenkins Freestyle Groovy 接入](features/hooks/jenkins-groovy.md)。P0–P4 已实现（默认关闭、启用时明确选择可信内网地址；纯文本与图片/日志附件入箱；收件箱、接入点与设置界面；HTTPS 反代指南、发送示例与 Jenkins Notification 静态适配；两机 TLS 与真实 Jenkins 待验收）。发送方负责脱敏；首期只接收、分类、暂存和预览，不自动调用模型。
- `diagnostics/`：运行诊断、安全网、快照恢复和二分定位。
- `account-switching/`：[AI 账号自动切换设计](features/account-switching/design.md)（ChatGPT OAuth 与 OpenCode Key 两个账号池，只在真实请求确认 `QUOTA` 后换号并在同一 turn 重试；已实现，待真实 DSH 内核与实机桌面验收）。
- `subscription/account-relay-design.md`：[AI 账号跨厂商接力设计](features/subscription/account-relay-design.md)（外齿轮：厂商内换号卡住时按配置顺序接力到下一厂商，任务结束回环首；已实现，P2 实机验收待跑）。
- `extensions/`：插件、技能与旧补丁机制的历史设计；补丁机制已移除，当前兼容边界见[运行时边界](architecture/runtime-boundaries.md#已移除的补丁机制)。插件页精简（移除远端「插件中心」、保留手动安装与内置插件）见[设计稿](features/extensions/plugin-page-simplification-design.md)（2026-10-31 已实现）。pstack 技能镜像仓、应用内置快照与面板更新/回退入口见[pstack 镜像仓与商店接入设计](features/extensions/pstack-skill-mirror-design.md)（已实现并通过隔离实例实机验收）。
- `memory/`：[公共记忆池与每核启用](features/memory/shared-module.md)（每核单开关、来源审核、普通记忆共享；未完成实机验收）；[MiniMax 自动提取缺口与计划](features/memory/minimax-extraction-gap.md)；[Codex 离线记忆分析](features/memory/codex-offline-memory-analysis.md)与[dsh-xlink 本地记忆设计](features/memory/dsh-xlink-memory-design.md)；本地记忆已落地（人工保存 + 检索注入 + 自动提取），当前进度与判据见[开发清单](features/memory/memory-progress.md)。另有[从 PowerContext 提取可复用能力的开发计划](features/memory/powercontext-extraction-plan.md)——结论是**不把 PowerContext 装成插件**（装不上、版本代差、注入重复、缺常驻服务监管），只取它缺的两样：**工作交接**与**经验**，落在既有记忆模型内。效果观测与「记忆有没有用」的度量方案见[记忆效果可视化设计](features/memory/effectiveness-dashboard-design.md)（2026-10-31 设计稿；P0/P1/P2 已实现，面板原型与指标模型仍可参照）；给 agent 读的效果快照、定位方式与口径纪律见[记忆效果快照](features/memory/agent-effect-snapshot.md)。下一步追赶主流自动记忆、修效果读数与提取可靠性的分阶段计划见[记忆能力追赶主流 Agent：分阶段开发计划](features/memory/memory-mainstream-gap-plan.md)（P0/P1 的归因与读数修复已有实现；真模型稳定性、长期使用与条件触发的召回升级仍待推进）。
- `official-chat/`：官网会话直接 `@` 引用；插件、快照存储及真实站点取数已有实现，Windows 完整链路仍在收口。接手开发先核对[当前状态](features/official-chat/official-chat-current-status.md)，再读[agent 执行指南](features/official-chat/official-chat-agent-guide.md)、[开发计划](features/official-chat/official-chat-development-plan.md)、各阶段协议和[最新进度记录](features/official-chat/official-chat-progress.md)。[早期调研](features/official-chat/official-chat-bridge-research.md)保留作背景，不能替代当前契约与验收结果。
- `notifications/`：[任务完成通知设计](features/notifications/notification-design.md)（DSH 与 MiniMax 两个工作台共用开关，通知与列表标出来源，未读按内核分开）。
- `subscription/`：云端套餐、余额、Token Plan 用量，以及[本机用量来源契约](features/subscription/local-usage-sources.md)。

内嵌 OpenAI OAuth（开放授权）插件的[设计文档](features/extensions/openai-oauth-design.md)、[开发计划](features/extensions/openai-oauth-development-plan.md)、[P0 发布包调查](features/extensions/openai-oauth-p0-findings.md)、[真实服务联调指南](features/extensions/openai-oauth-bringup.md)与[实机验收清单](features/extensions/openai-oauth-acceptance-checklist.md)存放在 `extensions/`。P0–P5 已有实现，后续真实账号请求曾推动授权、工具与用量修复；当次内核窗口、双平台及逐模型完整验收仍待补。P0 调查中的三版本清单是历史快照，不能当作当前最新窗口。

### `ui/`

图标母版、本地第三方标志和面板资源约定；[多内核交互设计稿](ui/multi-kernel-interaction-draft.html)及[开发计划](ui/multi-kernel-ui-development-plan.md)记录体验开关与公共能力的目标界面。

### `operations/`

[开发验证](operations/development.md)、[发布流水线](operations/release.md)和[运行时排障](operations/troubleshooting.md)；[2026-11 优化任务状态表](operations/optimization-2026-11-status.md)与[任务书原稿](operations/optimization-2026-11-taskbook.md)（执行状态只改状态表，任务书保持原样）。

### `reviews/`

[主题跟随修复与 Windows 复验](reviews/theme-following-fix-2026-11-29.md)记录配置优先级、系统档、官网宿主迁移与并发覆盖修复及实机验收边界。

[Hook 跨重启确认与复审修复验收](reviews/hooks-pause-reconfirmation.md)记录持久化暂停、关闭草稿、Jenkins 用例修复及 UI 测试计数更正。

[记忆与 Hook 复审修复记录](reviews/memory-hooks-review-2026-11-18.md)记录问题、验收准则和验证结果。

按日期保存的代码审查与 [agent 复盘](reviews/agent-lessons.md)。这些文档反映当时的代码状态，不能替代当前架构和功能契约。

### `incidents/`

已定案事故的证据链、排查过程和可复用工具箱。

### `images/`

设计稿和真实界面截图使用的共享素材，暂不按 Markdown 文档拆分。

### `website-preview/`

[官网截图更新与前后对比](website-preview/README.md)，记录源码基线、公开示例数据和浏览器验收边界。

## 文档口径

- 设计稿描述目标和约束；实现状态以架构文档和代码为准。
- 历史计划、阶段快照和审查记录保留原日期，不回写成当前状态。
- 当前架构与边界放 `architecture/`，功能协议和设计放 `features/<功能>/`，执行步骤放 `operations/`，审查 / 复盘放 `reviews/`，独立事故证据放 `incidents/`。
- 新增专题在本索引登记，并从相关任务入口链接；同一契约只维护一份正文，其他位置用摘要与链接引用。不要将功能细节、性能样本或事故过程重新堆回 `AGENTS.md`。
- 修改文档位置后，要同步更新仓库内的 Markdown 链接、源码注释和维护说明。

[Jenkins Groovy Postbuild 发送器验证](reviews/jenkins-groovy-postbuild.md)记录合约测试、隔离 Jenkins 集成与现场验收边界。
