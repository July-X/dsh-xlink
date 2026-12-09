# 架构与功能文档：主张清单

范围：基线 `450496fb`，`git ls-files -- "docs/architecture/*.md" "docs/features/*.md"` 返回的 70 份已跟踪 Markdown（含直接子文件），26,478 个编号行，工作树原始大小合计 3,624,360 B。

- **R**：重述实现、类型或其他事实源。所列 oracle 是当前应查的实现/测试入口，不声称已逐条核对等价。**E**：可用类型、夹具、扫描或测试机械判定；未列 gate 表示**未核实**，不推定已覆盖或全仓缺失。**J**：依赖产品、风险或外部条件判断。多标记表示范围内有不同主张，不是整段的处置建议。
- **H**：历史证据、废弃方案、已知缺口或当时未验；不是当前指令。**P**：产品合同、用户部署/排错或人工验收；即使部分是 R/E 也不作为删除对象。H/P 保留原用途，可与默认注入的 agent 指令分开。
- 是否接进质量链可查 [package.json](../../package.json#L25) 与 [desktop-ci.yml](../../.github/workflows/desktop-ci.yml#L48)；源形状扫描、合成夹具和原生安装版实测不能互替。本轮没有执行 gate。
- 每段以源文件起止行定位，含其中的表、例、空白和结构。现代合同优先拆语义，历史台账按事件/小节。没有未分区的编号行；没有逐句独立标注、复证每个历史读数、外部协议、截图、逐格验收矩阵或每个代码样例。末尾列出读取受限的确切行，只见前缀，尾部主张未覆盖。

## 优先收口（不改原文）

- **先核矛盾，不拔文档**：基线根规则（`450496fb:AGENTS.md`）与 [窗口主题](../architecture/window-architecture.md#L90-L102) 对 DSH 固定档优先级措辞不一致；同轮改写根规则后不要把此偏差当成还存在。基线 [appearance.rs:196–234](../../src-tauri/src/shell/appearance.rs#L196-L234) 可见 DSH 两层配置回到 system；MiniMax 是不同策略。[架构树](../architecture/architecture.md#L328-L438) 含日期快照，磁盘布局[列出偏差](../architecture/kernel-data-layout.md#L188-L195)并单列现行合同。[P4 的旧可行性](../features/official-chat/official-chat-p4-protocol.md#L58-L88)不覆盖[MiniMax 暂停](../features/official-chat/official-chat-current-status.md#L14-L21)。
- **E，已找到行为判据**：[Hook HTTP 幂等与上传提交](../../src-tauri/src/hooks/server.rs#L2725-L2762)、[上传租约过期与旧请求不能抢写](../../src-tauri/src/hooks/store.rs#L1816-L1862)、[Orca 排除索引的失效保留](../../src-tauri/src/usage/external/mod.rs#L1710)、[旧三布尔偏好迁移](../../src-tauri/src/usage/external/mod.rs#L1818)、[内核日桶重算](../../src-tauri/src/usage/local.rs#L1411)。这些只证明有对应测试，不代表本轮已通过。
- **E，明确验证空缺或边界**：[侧聊 A10–A12](../features/side-chat/acceptance-2026-12-01.md#L46-L69) 的原生验收不完整，P0 探针不是替代；[官网 T1](../features/official-chat/official-chat-agent-guide.md#L133-L151) 的原生句柄释放未被脚本守卫覆盖；[窗口 DPI](../architecture/window-architecture.md#L120-L129) 不能用退出/恢复接线门禁当实际显示结果。其余查漏优先隔离/失败不覆盖、鉴权前不访问数据及不持久化凭据；只用合成数据补反例，真账号/网络/OS 表现需另行授权。

## 覆盖与分类

### architecture

**[docs/architecture/architecture.md](../../docs/architecture/architecture.md)** · 150,600 B · 472 行

- [1–6](../../docs/architecture/architecture.md#L1-L6) **R/J** 总览定位和阅读入口；保留导航，不视为自动注入纪律。
- [7–43](../../docs/architecture/architecture.md#L7-L43) **R** 模块和前后端调用图：Tauri/Vue、启动与更新、诊断、插件与技能、站点与额度等是实现地图；入口 [lib.rs](../../src-tauri/src/lib.rs)、[main.js](../../ui/src/main.js)。
- [44–50](../../docs/architecture/architecture.md#L44-L50) **R/E** 启动并发护栏、持久化和临时文件替换；并发写/失败保留旧记录宜由故障注入钉，不从模块图推断已覆盖。
- [51–65](../../docs/architecture/architecture.md#L51-L65) **R/J** 日志类别、命名、路径与挽救线索；R 路径常量，J 面向用户的排障指引。
- [66–79](../../docs/architecture/architecture.md#L66-L79) **R/E/P** 更新触发、版本链与平台制品路径；[updater.rs](../../src-tauri/src/pkg/updater.rs)；版本三处一致 [invariants §4](../../scripts/check-invariants.mjs#L240)；网络/安装成功仍需实测。
- [80–112](../../docs/architecture/architecture.md#L80-L112) **R/E** 配置→运行依赖→启动→端口探测→停止/进程标识；[process.rs](../../src-tauri/src/shell/process.rs)；退出取消接线 [invariants §36](../../scripts/check-invariants.mjs#L4425)，不是端到端验收。
- [113–144](../../docs/architecture/architecture.md#L113-L144) **R/H** 平铺搬迁、data_dir 优先级与失败保留原位、dev/release 分离及默认端口；现行约束以磁盘布局 §8 为准，历史迁移背景保留；[invariants §24](../../scripts/check-invariants.mjs#L2951)。
- [145–201](../../docs/architecture/architecture.md#L145-L201) **R/J/H** 窗口尺寸/外观、480px 方案史、纵向密度 token 及死样式排查；尺寸和 CSS 常量可复读，视觉取舍、旧截图/排查背景保留；当前行为以窗口专题为准。
- [202–225](../../docs/architecture/architecture.md#L202-L225) **R/E/P** 收起/恢复、系统自启与内核自动运行分离，平台登录项与验证边界；[resident.rs](../../src-tauri/src/shell/resident.rs)、[autostart.rs](../../src-tauri/src/shell/autostart.rs)；恢复接线 [invariants §17](../../scripts/check-invariants.mjs#L2352)，不运行真登录项。
- [226–251](../../docs/architecture/architecture.md#L226-L251) **R/P** 磁盘用量按来源、图表与条目、符号链接/实际占用语义；[diskusage.rs](../../src-tauri/src/diskusage.rs)。
- [252–300](../../docs/architecture/architecture.md#L252-L300) **R/E/P** 缓存、刷新、新鲜度与并发语义；失败/刷新与积累缓存交叉路径可测，具体门禁未逐条核。
- [301–327](../../docs/architecture/architecture.md#L301-L327) **R/H/P** 下钻约束与窗口构造/弹窗行为、工作台自愈历史；不要用旧独窗接线覆盖新窗口专题；健康探针的排除条件和重试语义以源为准。
- [328–419](../../docs/architecture/architecture.md#L328-L419) **R/H** 文件树、路径归属、共享/隔离矩阵与 P1 迁移快照；已知旧表可能不同于当前解析器（尤其 wiring/注册表）；[paths.rs](../../src-tauri/src/shell/paths.rs)。
- [420–438](../../docs/architecture/architecture.md#L420-L438) **H/E** 历史默认 home、迁移与已移除的找回入口；数据保留是可测不变量，不能从无 UI 推断要清磁盘。
- [439–472](../../docs/architecture/architecture.md#L439-L472) **R/J/P** 多实例隔离、适配器职责、实例与插件列表的 per-instance 视图；分解策略与用户模型保留。

**[docs/architecture/embedded-node-runtime.md](../../docs/architecture/embedded-node-runtime.md)** · 10,296 B · 154 行

- [1–33](../../docs/architecture/embedded-node-runtime.md#L1-L33) **H/J** 预研结论与目标，明确捆绑方案被否决。
- [34–96](../../docs/architecture/embedded-node-runtime.md#L34-L96) **H/J** 数据、许可/成熟度/能力/工具链四轴与建议；外部许可结论有时点。
- [97–154](../../docs/architecture/embedded-node-runtime.md#L97-L154) **H/E** 已否决实施面、PoC 步骤与限制留档，不列现行要求。

**[docs/architecture/kernel-binary-sidecar-seam.md](../../docs/architecture/kernel-binary-sidecar-seam.md)** · 40,692 B · 768 行

- [1–67](../../docs/architecture/kernel-binary-sidecar-seam.md#L1-L67) **H/J** 方案与历史现状/stub，不当成已上线接口。
- [68–82](../../docs/architecture/kernel-binary-sidecar-seam.md#L68-L82) **J** 目标/排除项。
- [83–139](../../docs/architecture/kernel-binary-sidecar-seam.md#L83-L139) **E/J** 三档检测、搜索范围、错误变体、DSH 差异；规则可测，文中 M0 状态不是当前 gate。
- [140–233](../../docs/architecture/kernel-binary-sidecar-seam.md#L140-L233) **E/J** 参数模板、环境与子进程协作；验证拆分参数、失败和回收，不运行草图。
- [234–349](../../docs/architecture/kernel-binary-sidecar-seam.md#L234-L349) **E/J** IPC 对比/正规化事件覆盖、UI 消费、未知降级与 stdio；未确认古早 NormalizedEvent 与现实现同形。
- [350–386](../../docs/architecture/kernel-binary-sidecar-seam.md#L350-L386) **E/J** 端口与健康检查分工/握手/超时。
- [387–507](../../docs/architecture/kernel-binary-sidecar-seam.md#L387-L507) **E/J** 设置字段/覆盖、界面、tools-host/build helper 设想及风险；实现草案不是用户运行指令。
- [508–608](../../docs/architecture/kernel-binary-sidecar-seam.md#L508-L608) **E/J** 能力位、交付阶段、单元/集成/端到端验收门槛。
- [609–655](../../docs/architecture/kernel-binary-sidecar-seam.md#L609-L655) **H/J** 上游阻塞、切换触发器、官方 Web UI 策略和风险。
- [656–733](../../docs/architecture/kernel-binary-sidecar-seam.md#L656-L733) **J/H/P** 三档承接、UI 契约路线图和文档角色；历史方案保留，不复活废弃路线。
- [734–768](../../docs/architecture/kernel-binary-sidecar-seam.md#L734-L768) **J** 术语与引用索引。

**[docs/architecture/kernel-data-layout.md](../../docs/architecture/kernel-data-layout.md)** · 27,925 B · 238 行

- [1–5](../../docs/architecture/kernel-data-layout.md#L1-L5) **R/J** 说明用途与口径。
- [6–116](../../docs/architecture/kernel-data-layout.md#L6-L116) **R/H** 三个根、完整目录树、实例逐项归属；磨平路径/文件名之前以 [paths.rs](../../src-tauri/src/shell/paths.rs) 为准，实例盘面是曾见快照。
- [117–187](../../docs/architecture/kernel-data-layout.md#L117-L187) **R/H** 启动时准备→选路径→生效的时序，三代布局及搬迁、磁盘大小归属与跨模式分离理由。
- [188–192](../../docs/architecture/kernel-data-layout.md#L188-L192) **H** 两个现场差异：wiring 文件不存在、两代 PID 并存；与架构目录表对读，不当新规则。
- [193–202](../../docs/architecture/kernel-data-layout.md#L193-L202) **R/E** 数据根/family 优先级、平铺搬迁失败原地、端口/实例默认值；禁止平台 app-data 兜底和硬编码默认实例已有 [invariants §10](../../scripts/check-invariants.mjs#L971) 与 [invariants §24](../../scripts/check-invariants.mjs#L2951)（并非每条迁移语义）。
- [203–219](../../docs/architecture/kernel-data-layout.md#L203-L219) **R/E/J** 注册表拆分、认领/让位幂等、选择以本壳为准、插件库搬迁不覆盖、共享只限技能、活实例拒绝变更；[registry_split.rs](../../src-tauri/src/shell/registry_split.rs)、[store_relocate.rs](../../src-tauri/src/shell/store_relocate.rs)；隔离与共享是产品决策。
- [220–225](../../docs/architecture/kernel-data-layout.md#L220-L225) **R/E** 技能接线追加、不改非列表、失败留日志；需同时验 patch 与 skills/list，接线不是加载证据。
- [226–231](../../docs/architecture/kernel-data-layout.md#L226-L231) **H/E** 历史向导移除但磁盘保留；跨盘私有暂存、排他发布、目标优先、不动 node_modules、沙盒只清死亡且有有效归属的实例；缺口未逐项验证。
- [232–238](../../docs/architecture/kernel-data-layout.md#L232-L238) **R/E** 预检缓存 schema/键/权限/保留限额、物料复用与链接信任、应用不跑 pnpm、恢复事务和备份；[prepared.rs](../../src-tauri/src/plugins/prepared.rs)；换物料/崩溃/越界链接做合成反例。

### architecture/multi-kernel

**[docs/architecture/multi-kernel/dsh-xlink-multi-kernel-design.md](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-design.md)** · 22,740 B · 376 行

- [1–105](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-design.md#L1-L105) **J/H** 冻结背景、目标/非目标、现状与官方目录、术语。
- [106–225](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-design.md#L106-L225) **J/R/E** 目标树、壳隔离、端口/默认实例，DSH 实例启动/适配器；现行路径以磁盘布局 §8 为准。
- [226–298](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-design.md#L226-L298) **J/R/E** 插件中央库与技能共享/活动视图、DSH 接线与差异；确认当前隔离后才能判重复。
- [299–376](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-design.md#L299-L376) **J/E/H** 多实例状态/进程和日志，旧源分步搬迁、安全兼容及验收目标；不要照旧计划操作真实家目录。

**[docs/architecture/multi-kernel/dsh-xlink-multi-kernel-development-plan.md](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-development-plan.md)** · 19,809 B · 354 行

- [1–12](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-development-plan.md#L1-L12) **H/J/E** 历史 P0–P8 分期、退出标准、接口与回滚；现行 gate 从工作流或对应实现查。
- [13–32](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-development-plan.md#L13-L32) **H/J/E** 1. 开发原则
- [33–34](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-development-plan.md#L33-L34) **H/J/E** 2. 阶段计划
- [35–64](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-development-plan.md#L35-L64) **H/J/E** P0：冻结路径与数据模型
- [65–95](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-development-plan.md#L65-L95) **H/J/E** P1：Shell 状态与内核数据解耦
- [96–128](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-development-plan.md#L96-L128) **H/J/E** P2：实例注册表与生命周期
- [129–160](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-development-plan.md#L129-L160) **H/J/E** P3：DSH 适配器与独立 `DSH_HOME`
- [161–194](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-development-plan.md#L161-L194) **H/J/E** P4：插件中央库迁移与实例接线
- [195–225](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-development-plan.md#L195-L225) **H/J/E** P5：共享技能接入
- [226–257](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-development-plan.md#L226-L257) **H/J/E** P6：迁移向导与恢复流程
- [258–288](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-development-plan.md#L258-L288) **H/J/E** P7：mcode 适配器骨架
- [289–322](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-development-plan.md#L289-L322) **H/J/E** P8：UI、集成测试与发布准备
- [323–338](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-development-plan.md#L323-L338) **H/J/E** 3. 跨阶段的模块接口
- [339–354](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-development-plan.md#L339-L354) **H/J/E** 4. 发布门槛与回滚

**[docs/architecture/multi-kernel/minimax-webui-handoff-2026-11-07.md](../../docs/architecture/multi-kernel/minimax-webui-handoff-2026-11-07.md)** · 19,279 B · 113 行

- [1–4](../../docs/architecture/multi-kernel/minimax-webui-handoff-2026-11-07.md#L1-L4) **H/J** 保留每轮定向测试/实机/安装包区别；接手建议是当时判断。
- [5–11](../../docs/architecture/multi-kernel/minimax-webui-handoff-2026-11-07.md#L5-L11) **H/J** 目标与现状
- [12–19](../../docs/architecture/multi-kernel/minimax-webui-handoff-2026-11-07.md#L12-L19) **H/J** 已实现及已验证
- [20–25](../../docs/architecture/multi-kernel/minimax-webui-handoff-2026-11-07.md#L20-L25) **H/J** 主干合并候选验证
- [26–33](../../docs/architecture/multi-kernel/minimax-webui-handoff-2026-11-07.md#L26-L33) **H/J** 本轮新增改动（2026-11-07 续，全部未做实机验收）
- [34–45](../../docs/architecture/multi-kernel/minimax-webui-handoff-2026-11-07.md#L34-L45) **H/J** 2026-11-07 续做：Unix 生命周期与共用页面（全部只有定向测试与一次 macOS 冒烟）
- [46–51](../../docs/architecture/multi-kernel/minimax-webui-handoff-2026-11-07.md#L46-L51) **H/J** 2026-11-07 续做：记忆请求验证
- [52–59](../../docs/architecture/multi-kernel/minimax-webui-handoff-2026-11-07.md#L52-L59) **H/J** 2026-11-07 续做：登录弹窗收尾（只有定向测试）
- [60–66](../../docs/architecture/multi-kernel/minimax-webui-handoff-2026-11-07.md#L60-L66) **H/J** 2026-11-07 续做：工作台窗口边界（只有定向测试）
- [67–75](../../docs/architecture/multi-kernel/minimax-webui-handoff-2026-11-07.md#L67-L75) **H/J** 2026-11-07 续做：旧运行记录的人工清理（只有定向测试）
- [76–86](../../docs/architecture/multi-kernel/minimax-webui-handoff-2026-11-07.md#L76-L86) **H/J** 2026-11-07 续做：Windows 安装包本机构建（不是安装版验收）
- [87–97](../../docs/architecture/multi-kernel/minimax-webui-handoff-2026-11-07.md#L87-L97) **H/J** 2026-11-10 实机确认（11-09 收尾项）
- [98–104](../../docs/architecture/multi-kernel/minimax-webui-handoff-2026-11-07.md#L98-L104) **H/J** 接手后优先处理
- [105–113](../../docs/architecture/multi-kernel/minimax-webui-handoff-2026-11-07.md#L105-L113) **H/J** 开发入口和操作约束

**[docs/architecture/multi-kernel/minimax-webui-integration-plan.md](../../docs/architecture/multi-kernel/minimax-webui-integration-plan.md)** · 47,950 B · 228 行

- [1–68](../../docs/architecture/multi-kernel/minimax-webui-integration-plan.md#L1-L68) **J/P** 统一工作台的目标、既有缺口、切换导航与页面交互。
- [69–103](../../docs/architecture/multi-kernel/minimax-webui-integration-plan.md#L69-L103) **R/E/J** 当前目标与并发、安装运行、插件/技能/记忆与窗口；受管安装才参与，检查 [kernel_selection.rs](../../src-tauri/src/shell/kernel_selection.rs) 与运行时专题。
- [104–140](../../docs/architecture/multi-kernel/minimax-webui-integration-plan.md#L104-L140) **H/J** 历史工作取舍、实施顺序和 11-07 状态。
- [141–228](../../docs/architecture/multi-kernel/minimax-webui-integration-plan.md#L141-L228) **E/H/P** 验收标准、平台和实际安装证据与未完成项；源码存在≠实机通过。

**[docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md](../../docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md)** · 12,334 B · 173 行

- [1–7](../../docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md#L1-L7) **H/J/E** P4/P5/P6/P7 取舍、旧门禁预算和未做项。
- [8–17](../../docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md#L8-L17) **H/J/E** Review 跳读指引
- [18–46](../../docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md#L18-L46) **H/J/E** 整体进度
- [47–48](../../docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md#L47-L48) **H/J/E** 设计决策摘要
- [49–58](../../docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md#L49-L58) **H/J/E** 1. 物化路径切到实例维度（P4）
- [59–66](../../docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md#L59-L66) **H/J/E** 2. P5 中央库 / 活动视图重布局
- [67–75](../../docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md#L67-L75) **H/J/E** 3. 迁移向导（P6）保守默认
- [76–82](../../docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md#L76-L82) **H/J/E** 4. 跨内核可扩展性（P7）
- [83–89](../../docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md#L83-L89) **H/J/E** 5. DSH 端自定义技能目录（P5 step 3 框架）
- [90–108](../../docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md#L90-L108) **H/J/E** 门禁与代码预算
- [109–110](../../docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md#L109-L110) **H/J/E** 未完成项 + 触发条件
- [111–119](../../docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md#L111-L119) **H/J/E** P6 step 5 — 迁移向导 UI 向导页面
- [120–128](../../docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md#L120-L128) **H/J/E** P8 — UI / 集成测试 / 发布准备
- [129–130](../../docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md#L129-L130) **H/J/E** 已知遗留
- [131–135](../../docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md#L131-L135) **H/J/E** 跨模块重复（已部分清理）
- [136–144](../../docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md#L136-L144) **H/J/E** 旧 API 暂保留（`cfg_attr(not(test), allow(dead_code))`）
- [145–153](../../docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md#L145-L153) **H/J/E** dev plan §4 release threshold 验证
- [154–173](../../docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md#L154-L173) **H/J/E** Review 建议

**[docs/architecture/multi-kernel/p8-ui-release-proposal.md](../../docs/architecture/multi-kernel/p8-ui-release-proposal.md)** · 8,586 B · 186 行

- [1–7](../../docs/architecture/multi-kernel/p8-ui-release-proposal.md#L1-L7) **H/J/P** 建议、待拍板、工时与落地分离；保留用户决议背景。
- [8–15](../../docs/architecture/multi-kernel/p8-ui-release-proposal.md#L8-L15) **H/J/P** 范围
- [16–42](../../docs/architecture/multi-kernel/p8-ui-release-proposal.md#L16-L42) **H/J/P** 建议 1：实例列表 UI 形态
- [43–62](../../docs/architecture/multi-kernel/p8-ui-release-proposal.md#L43-L62) **H/J/P** 建议 2：插件面板视图切换
- [63–98](../../docs/architecture/multi-kernel/p8-ui-release-proposal.md#L63-L98) **H/J/P** 建议 3：PR / release 边界
- [99–124](../../docs/architecture/multi-kernel/p8-ui-release-proposal.md#L99-L124) **H/J/P** 建议 4：默认实例解析器
- [125–126](../../docs/architecture/multi-kernel/p8-ui-release-proposal.md#L125-L126) **H/J/P** 关键决策点（待你拍板）
- [127–132](../../docs/architecture/multi-kernel/p8-ui-release-proposal.md#L127-L132) **H/J/P** 1. 实例列表 UI 形态
- [133–138](../../docs/architecture/multi-kernel/p8-ui-release-proposal.md#L133-L138) **H/J/P** 2. 插件面板视图
- [139–144](../../docs/architecture/multi-kernel/p8-ui-release-proposal.md#L139-L144) **H/J/P** 3. PR / release 边界
- [145–150](../../docs/architecture/multi-kernel/p8-ui-release-proposal.md#L145-L150) **H/J/P** 4. 默认实例解析器接入方式
- [151–160](../../docs/architecture/multi-kernel/p8-ui-release-proposal.md#L151-L160) **H/J/P** 工作量估算
- [161–174](../../docs/architecture/multi-kernel/p8-ui-release-proposal.md#L161-L174) **H/J/P** 待确认
- [175–186](../../docs/architecture/multi-kernel/p8-ui-release-proposal.md#L175-L186) **H/J/P** 落地记录（2026-09-20）

### architecture

**[docs/architecture/runtime-boundaries.md](../../docs/architecture/runtime-boundaries.md)** · 8,096 B · 56 行

- [1–4](../../docs/architecture/runtime-boundaries.md#L1-L4) **J** 导航与主题范围。
- [5–12](../../docs/architecture/runtime-boundaries.md#L5-L12) **R/E/J** 内核只读、安装 stub/pnpm/显式卸载例外；不改上游、不把未来修复当条件是所有权决策；每内核独立忙锁、exact fetch route、模块成功解析缓存（非插件内容）；不以单一源码扫描代替落盘差分。
- [13–18](../../docs/architecture/runtime-boundaries.md#L13-L18) **H/E** 补丁机制移除，兼容指纹源仍只读；升级不可撤旧补丁的发布提醒须保留，oracle [patches.rs](../../src-tauri/src/plugins/patches.rs)。
- [19–30](../../docs/architecture/runtime-boundaries.md#L19-L30) **R/E** 源身份、受管 Node 校验、npm/Git 分流，无命名空间限制；官方→传输层失败才切镜像，显式源独占；HTTPS/主机/重定向、同源按作用域 10 分钟、完整性与缺摘要拒装；oracle [registry.rs](../../src-tauri/src/pkg/registry.rs)、[fetch.rs](../../src-tauri/src/pkg/fetch.rs)、[releases.rs](../../src-tauri/src/pkg/releases.rs)；检查源码不等于覆全失败矩阵。
- [31–38](../../docs/architecture/runtime-boundaries.md#L31-L38) **R/E** 启动现存依赖走本地，背景检查不阻塞；MiniMax 只认壳内受管安装、发布前后验证及白名单脚本；同步共享技能失败保留冲突文件且阻止启动。
- [39–42](../../docs/architecture/runtime-boundaries.md#L39-L42) **H/J** 旧取源缺口与 Git 无内容摘要、仓库脚本信任取舍；告知用户，不把 npm 校验推及 Git。
- [43–56](../../docs/architecture/runtime-boundaries.md#L43-L56) **R/E/J** 共享取源/状态/异步/沙盒/准备/事务/摘要入口；同语义应复用是判断，sha2 写法已有 [invariants §24](../../scripts/check-invariants.mjs#L3739)。

**[docs/architecture/window-architecture.md](../../docs/architecture/window-architecture.md)** · 33,725 B · 228 行

- [1–13](../../docs/architecture/window-architecture.md#L1-L13) **J** 范围与单窗 ownership 原则。
- [14–54](../../docs/architecture/window-architecture.md#L14-L54) **R/P** 主窗、独立查看器、MiniMax 实验窗及 Windows 文本渲染：窗族与入口、可恢复范围；原生装饰 [invariants §6](../../scripts/check-invariants.mjs#L408)，系统渲染仍需人工。
- [55–74](../../docs/architecture/window-architecture.md#L55-L74) **R/E/P** 会话原生子 WebView、隐藏不销毁、reparent 整组与错误清理、弹出按钮/灯及遮挡、macOS 裁剪 workaround；[session_surface.rs](../../src-tauri/src/harness/session_surface.rs)；跨宿主与遮挡需真机，不能只验 invoke。
- [75–85](../../docs/architecture/window-architecture.md#L75-L85) **E/J** ACL 按 WebView label 而非宿主，远程限域、官网空权限；基础注册/授权 [invariants §1–3](../../scripts/check-invariants.mjs#L124)；不把命令存在等同跨宿主无提权。
- [86–109](../../docs/architecture/window-architecture.md#L86-L109) **R/E/J/P** 主题作用域、DSH 壳优先（2026-11-29 订正）、MiniMax 固定档优先、官网随宿主、独立授权弹窗、系统档不写死；视图串行与补发、底色/动效；标题单真值与弹出缓存；[appearance.rs](../../src-tauri/src/shell/appearance.rs)、[invariants §18](../../scripts/check-invariants.mjs#L2453)。与根 AGENTS 的 DSH 主题优先级文字有冲突，先核当前实现和决策。
- [110–113](../../docs/architecture/window-architecture.md#L110-L113) **R/E** DSH 新建/加载/自愈共用 builder、Win 复用，跨平台页面和授权接线不同；[invariants §16](../../scripts/check-invariants.mjs#L2049) 只钉部分脚本接线。
- [114–130](../../docs/architecture/window-architecture.md#L114-L130) **R/E/P** 常驻与退场：托盘配对、仅用户恢复发事件、DPI 三处刷新、退出 request_id 认领与超时兜底、失败禁止退出、激活交接、加载/入口探测、自启与内核偏好分离；[quit.rs](../../src-tauri/src/shell/quit.rs)、[invariants §17](../../scripts/check-invariants.mjs#L2352)、[invariants §36](../../scripts/check-invariants.mjs#L4425)；真实桌面行为不由扫描证明。
- [131–190](../../docs/architecture/window-architecture.md#L131-L190) **R/J** 窗口规格、几何和移动算法；[window.rs](../../src-tauri/src/shell/window.rs)；新弹窗接入流程保留可执行导航。
- [191–228](../../docs/architecture/window-architecture.md#L191-L228) **H/J/E** 审查处置、余项、纯逻辑与 DPI/焦点/跨窗口实机边界。

### features/diagnostics

**[docs/features/diagnostics/runtime-diagnostics-design.md](../../docs/features/diagnostics/runtime-diagnostics-design.md)** · 126,358 B · 2204 行

- [1–39](../../docs/features/diagnostics/runtime-diagnostics-design.md#L1-L39) **J/P** 统一运行记录/诊断入口与非目标。
- [40–221](../../docs/features/diagnostics/runtime-diagnostics-design.md#L40-L221) **H** 产品 UI 基线和截图，留作当时界面证据，不当现行指令。
- [222–342](../../docs/features/diagnostics/runtime-diagnostics-design.md#L222-L342) **R/E** 现有接入、运行记录的类型、ID、阶段状态及持久化/清理。
- [343–421](../../docs/features/diagnostics/runtime-diagnostics-design.md#L343-L421) **E/J/P** 启动诊断、插件安全和内核状态：不同问题/误判/建议分层；需 fixture 覆盖错误与恢复，真实工作台另验。
- [422–532](../../docs/features/diagnostics/runtime-diagnostics-design.md#L422-L532) **E/J** 插件安全诊断：阶段与证据，验证失败不能当安装成功。
- [533–585](../../docs/features/diagnostics/runtime-diagnostics-design.md#L533-L585) **R/E** 内核状态探测与可操作路径。
- [586–764](../../docs/features/diagnostics/runtime-diagnostics-design.md#L586-L764) **R/E** 前后端映射、命令与错误安全；通用 DTO [invariants §IPC](../../scripts/check-invariants.mjs#L763)、预检阶段终态 [invariants §21](../../scripts/check-invariants.mjs#L2912) 只能覆盖各自边界。
- [765–866](../../docs/features/diagnostics/runtime-diagnostics-design.md#L765-L866) **J/E** 开发分拆、判据和验收；不要把步骤当生产行为。
- [867–889](../../docs/features/diagnostics/runtime-diagnostics-design.md#L867-L889) **J/H** 非范围和旧交付给后续 agent 顺序。
- [890–1081](../../docs/features/diagnostics/runtime-diagnostics-design.md#L890-L1081) **H/R** 10-06 实现、四类操作接线、审查意见；要复读当前模块与测试再把单条判 R。
- [1082–1174](../../docs/features/diagnostics/runtime-diagnostics-design.md#L1082-L1174) **H** 四类 kind 接线与验证。
- [1175–1371](../../docs/features/diagnostics/runtime-diagnostics-design.md#L1175-L1371) **H** 审查与未验边界。
- [1372–1458](../../docs/features/diagnostics/runtime-diagnostics-design.md#L1372-L1458) **H/E** 两类预检失败（清单与目标实例），可转成前置/归属失败 fixture；留真实根因。
- [1459–1531](../../docs/features/diagnostics/runtime-diagnostics-design.md#L1459-L1531) **H/E** 预检落沙盒但写错实例，以实际落点断言。
- [1532–1586](../../docs/features/diagnostics/runtime-diagnostics-design.md#L1532-L1586) **H/P** 记录时间与旧结论、401 假判、clone 卡顿、代理、空 tooltip，保留复现证据；独立可测的失败/进度规则不代表今天都门禁。
- [1587–1669](../../docs/features/diagnostics/runtime-diagnostics-design.md#L1587-L1669) **H/E** 先有监听后有服务，勿误判认证。
- [1670–1769](../../docs/features/diagnostics/runtime-diagnostics-design.md#L1670-L1769) **H/E** clone 进度/超时/清理；代理接线。
- [1770–1819](../../docs/features/diagnostics/runtime-diagnostics-design.md#L1770-L1819) **H/P** 空 tooltip。
- [1820–1895](../../docs/features/diagnostics/runtime-diagnostics-design.md#L1820-L1895) **H/E/J** 复审整改 P1/P2 和页面职责，区分问题与修复。
- [1896–1994](../../docs/features/diagnostics/runtime-diagnostics-design.md#L1896-L1994) **H/J** P2 复审与页面职责。
- [1995–2065](../../docs/features/diagnostics/runtime-diagnostics-design.md#L1995-L2065) **H/P** 仍需人工、后续空态与命名、成功回滚和标签页；旧待验不自动变通过。
- [2066–2131](../../docs/features/diagnostics/runtime-diagnostics-design.md#L2066-L2131) **H/P** 空态和命名。
- [2132–2190](../../docs/features/diagnostics/runtime-diagnostics-design.md#L2132-L2190) **H/E** 成功路径漏回滚，验证磁盘差异。
- [2191–2204](../../docs/features/diagnostics/runtime-diagnostics-design.md#L2191-L2204) **H/P** 最近操作改分组。

**[docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md)** · 46,259 B · 639 行

- [1–7](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L1-L7) **H/E/J** 多轮风险、修正和人验边界；旧红/绿本身是证据。
- [8–22](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L8-L22) **H/E/J** 1. 结论
- [23–33](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L23-L33) **H/E/J** 2. 已确认符合设计的部分
- [34–35](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L34-L35) **H/E/J** 3. 必须先处理的修改意见
- [36–65](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L36-L65) **H/E/J** P1-01 诊断层被进度浮层压住，无法完成“查看启动诊断”交互
- [66–96](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L66-L96) **H/E/J** P1-02 “查看证据”保存了路径，但日志窗口没有定位到这份日志
- [97–132](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L97-L132) **H/E/J** P1-03 插件预检完成后自动改变目标实例，与设计中的“确认应用”不一致
- [133–161](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L133-L161) **H/E/J** P1-04 “恢复快照”按钮没有进入差异预览
- [162–197](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L162-L197) **H/E/J** P1-05 控制塔把所有最近操作都当成启动诊断打开
- [198–224](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L198-L224) **H/E/J** P1-06 内核状态页的“刷新状态”菜单当前是无操作
- [225–252](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L225-L252) **H/E/J** P1-07 Windows 环境下运行记录可能暴露用户目录
- [253–254](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L253-L254) **H/E/J** 4. 需要补齐的 P2 项
- [255–278](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L255-L278) **H/E/J** P1-08 “更多”弹层缺整套 Element Plus 样式：没有 padding、没有 hover（已修）
- [279–294](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L279-L294) **H/E/J** P2-01 通道信封中的 runId 没有传到前端事件流
- [295–311](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L295-L311) **H/E/J** P2-02 诊断动作代理没有覆盖设计列出的动作
- [312–323](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L312-L323) **H/E/J** P2-03 启动阶段计数和头部操作没有完全按设计落地
- [324–333](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L324-L333) **H/E/J** P2-04 运行编号的本地时区计算不正确
- [334–346](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L334-L346) **H/E/J** P2-05 崩溃留下的孤儿详情文件仍会累积
- [347–358](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L347-L358) **H/E/J** P2-06 预检页面重复展示两条时间线，可能把主操作推到首屏之外
- [359–376](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L359-L376) **H/E/J** 5. 尚未完成的人工验收
- [377–386](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L377-L386) **H/E/J** 6. 建议的处理顺序
- [387–388](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L387-L388) **H/E/J** 7. 第二轮复审（2026-10-07）
- [389–396](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L389-L396) **H/E/J** 7.1 复审范围与结论
- [397–412](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L397-L412) **H/E/J** 7.2 上一轮意见的当前状态
- [413–471](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L413-L471) **H/E/J** 7.3 必须修改的 P1 项
- [472–515](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L472-L515) **H/E/J** 7.4 P2 项与设计对齐意见
- [516–527](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L516-L527) **H/E/J** 7.5 本轮尚未完成的人工验收
- [528–536](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L528-L536) **H/E/J** 7.6 建议处理顺序
- [537–538](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L537-L538) **H/E/J** 8. 第三轮运行态复核（2026-10-07）
- [539–546](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L539-L546) **H/E/J** 8.1 复核边界
- [547–556](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L547-L556) **H/E/J** 8.2 已实际走通的界面路径
- [557–587](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L557-L587) **H/E/J** 8.3 R3-P1-01：进入“内核版本”页会触发面板级异常
- [588–591](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L588-L591) **H/E/J** 8.4 本轮后的结论
- [592–605](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L592-L605) **H/E/J** 8.5 修复复核（2026-10-07）
- [606–607](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L606-L607) **H/E/J** 9. 第四轮自动化补齐（2026-10-07）
- [608–619](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L608-L619) **H/E/J** 9.1 发现并修复的设计偏差
- [620–630](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L620-L630) **H/E/J** 9.2 新增自动化覆盖
- [631–639](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md#L631-L639) **H/E/J** 9.3 运行态边界

**[docs/features/diagnostics/safety-net-design.md](../../docs/features/diagnostics/safety-net-design.md)** · 27,223 B · 502 行

- [1–66](../../docs/features/diagnostics/safety-net-design.md#L1-L66) **H/J** 现场缺口与需要解决的问题。
- [67–136](../../docs/features/diagnostics/safety-net-design.md#L67-L136) **J/P** 目标、非目标、概念、快照和恢复交互，故障归因与偶发性不得过度承诺。
- [137–286](../../docs/features/diagnostics/safety-net-design.md#L137-L286) **E/R** 快照时机/保留、恢复/writes 与二分状态，需事务和并发故障 fixture。
- [287–371](../../docs/features/diagnostics/safety-net-design.md#L287-L371) **J/E** 不能把偶发关联称因果；数据模型、代际、与已有恢复边界。
- [372–461](../../docs/features/diagnostics/safety-net-design.md#L372-L461) **H/J/E** 落地顺序和明确不做；验证与发布时点不是现状。
- [462–502](../../docs/features/diagnostics/safety-net-design.md#L462-L502) **H/E** 门禁假绿教训：IPC camelCase 与假夹具，[invariants §IPC](../../scripts/check-invariants.mjs#L763)；遗留风险仍留。

### features/extensions

**[docs/features/extensions/builtin-plugins.md](../../docs/features/extensions/builtin-plugins.md)** · 15,598 B · 238 行

- [1–12](../../docs/features/extensions/builtin-plugins.md#L1-L12) **R/P** 内置能力入口与用户可见说明。
- [13–47](../../docs/features/extensions/builtin-plugins.md#L13-L47) **R/E** 登记/资源清单唯一映射、两份清单逐项一致、entries/peers 明列；[builtins.rs](../../src-tauri/src/plugins/builtin/builtins.rs)、[prepare-builtin-plugins.mjs](../../scripts/prepare-builtin-plugins.mjs)。
- [48–105](../../docs/features/extensions/builtin-plugins.md#L48-L105) **E** 运行的静态 import 必须列 required；可选才动态降级；缺 peer npm 补给/校验和失败语义不是 import gate 的全部；[invariants §peer](../../scripts/check-invariants.mjs#L3402)。
- [106–146](../../docs/features/extensions/builtin-plugins.md#L106-L146) **R/E/P** 启停、按插件独立状态、实例接线/回收及启动刷新；[wiring.rs](../../src-tauri/src/plugins/builtin/wiring.rs)、[state.rs](../../src-tauri/src/plugins/builtin/state.rs)。
- [147–156](../../docs/features/extensions/builtin-plugins.md#L147-L156) **J/E** 第三方技能验收质量和分发条件；明确判断与可测试约束。
- [157–202](../../docs/features/extensions/builtin-plugins.md#L157-L202) **R/E/J** 上游内容不 vendor、版本来源/下载、四触发点、壳内请求边界；[upstream.rs](../../src-tauri/src/plugins/builtin/upstream.rs)；离线/首次失败/自动同步需独立案例。
- [203–223](../../docs/features/extensions/builtin-plugins.md#L203-L223) **R/E** MiniMax 接入与 DSH 不同；[mcode_memory.rs](../../src-tauri/src/plugins/builtin/mcode_memory.rs) 仅实例，不推及所有插件。
- [224–238](../../docs/features/extensions/builtin-plugins.md#L224-L238) **J/E** 新插件清单：登记、资源重建、定向验证与产品接线。

**[docs/features/extensions/openai-oauth-acceptance-checklist.md](../../docs/features/extensions/openai-oauth-acceptance-checklist.md)** · 7,499 B · 79 行

- [1–14](../../docs/features/extensions/openai-oauth-acceptance-checklist.md#L1-L14) **J/E/P** 交付合同；合成状态机不能替代真账号、模型和网络。
- [15–24](../../docs/features/extensions/openai-oauth-acceptance-checklist.md#L15-L24) **J/E/P** 1. 免安装与启停（每内核版本）
- [25–36](../../docs/features/extensions/openai-oauth-acceptance-checklist.md#L25-L36) **J/E/P** 2. 登录与账户（每内核版本，需真实账号）
- [37–55](../../docs/features/extensions/openai-oauth-acceptance-checklist.md#L37-L55) **J/E/P** 3. 模型与强度（每内核版本，需真实账号）
- [56–65](../../docs/features/extensions/openai-oauth-acceptance-checklist.md#L56-L65) **J/E/P** 4. 网络与故障（每平台一轮）
- [66–74](../../docs/features/extensions/openai-oauth-acceptance-checklist.md#L66-L74) **J/E/P** 5. 界面与跨平台
- [75–79](../../docs/features/extensions/openai-oauth-acceptance-checklist.md#L75-L79) **J/E/P** 6. 记录

**[docs/features/extensions/openai-oauth-bringup.md](../../docs/features/extensions/openai-oauth-bringup.md)** · 4,667 B · 39 行

- [1–4](../../docs/features/extensions/openai-oauth-bringup.md#L1-L4) **R/P/J** 产品联调指南；步骤及未闭合项保留。
- [5–21](../../docs/features/extensions/openai-oauth-bringup.md#L5-L21) **R/P/J** 当前授权与取数链
- [22–32](../../docs/features/extensions/openai-oauth-bringup.md#L22-L32) **R/P/J** 复验步骤
- [33–39](../../docs/features/extensions/openai-oauth-bringup.md#L33-L39) **R/P/J** 尚未闭合

**[docs/features/extensions/openai-oauth-design.md](../../docs/features/extensions/openai-oauth-design.md)** · 25,172 B · 196 行

- [1–69](../../docs/features/extensions/openai-oauth-design.md#L1-L69) **J/P** 目标/交付边界与登录、模型选择、退出等用户流程。
- [70–115](../../docs/features/extensions/openai-oauth-design.md#L70-L115) **R/E** 插件/壳/内核架构、免安装、peer 兼容；[invariants §peer](../../scripts/check-invariants.mjs#L3402) 只钉 peer 静态关系。
- [116–162](../../docs/features/extensions/openai-oauth-design.md#L116-L162) **R/E/P** 模型目录与强度映射、工具与对话回放语义；fixture 易验证形状，服务端真实可用性独立。
- [163–196](../../docs/features/extensions/openai-oauth-design.md#L163-L196) **E/J/P** 本机 OAuth/凭据安全、网络/故障/资源生命周期；账号和真机验收记录不能删。

**[docs/features/extensions/openai-oauth-development-plan.md](../../docs/features/extensions/openai-oauth-development-plan.md)** · 35,981 B · 295 行

- [1–40](../../docs/features/extensions/openai-oauth-development-plan.md#L1-L40) **H/J** 开发基线、兼容/版本/验证纪律。
- [41–153](../../docs/features/extensions/openai-oauth-development-plan.md#L41-L153) **R/E** 模块、路径所有权、状态与 IPC，Rust↔Host 本地协议；类型为候选 oracle，未确认每个字段。
- [154–212](../../docs/features/extensions/openai-oauth-development-plan.md#L154-L212) **E** 接线事务、模型能力、请求转换回放和失败合约；事务负例比目录文字更适当。
- [213–295](../../docs/features/extensions/openai-oauth-development-plan.md#L213-L295) **H/J/E** 实施分期、验收矩阵、门禁发布证据及来源；真实账户行不等价于合成 gate。

**[docs/features/extensions/openai-oauth-p0-findings.md](../../docs/features/extensions/openai-oauth-p0-findings.md)** · 11,405 B · 99 行

- [1–4](../../docs/features/extensions/openai-oauth-p0-findings.md#L1-L4) **H/E** 发布包实测与草案依据，版本限定；可用隔离 fixtures 重验。
- [5–11](../../docs/features/extensions/openai-oauth-p0-findings.md#L5-L11) **H/E** 1. 调查对象与方法
- [12–26](../../docs/features/extensions/openai-oauth-p0-findings.md#L12-L26) **H/E** 2. 逐版本接口表
- [27–34](../../docs/features/extensions/openai-oauth-p0-findings.md#L27-L34) **H/E** 3. 对设计的关键结论
- [35–45](../../docs/features/extensions/openai-oauth-p0-findings.md#L35-L45) **H/E** 4. 缺口与实现路径（对照 P0 退出准则）
- [46–74](../../docs/features/extensions/openai-oauth-p0-findings.md#L46-L74) **H/E** 5. 离线接线原型实测（2026-10-08，窗口内三版本全过）
- [75–99](../../docs/features/extensions/openai-oauth-p0-findings.md#L75-L99) **H/E** 6. 设置目录声明与客户端发现链实测（2026-10-08，0.2.1-alpha.1）

**[docs/features/extensions/patch-management.md](../../docs/features/extensions/patch-management.md)** · 24,956 B · 322 行

- [1–9](../../docs/features/extensions/patch-management.md#L1-L9) **H/J** 补丁功能已移除；只读兼容见运行时边界。
- [10–25](../../docs/features/extensions/patch-management.md#L10-L25) **H/J** 目标与原则
- [26–45](../../docs/features/extensions/patch-management.md#L26-L45) **H/J** 数据布局
- [46–100](../../docs/features/extensions/patch-management.md#L46-L100) **H/J** 清单格式（manifest.json）
- [101–117](../../docs/features/extensions/patch-management.md#L101-L117) **H/J** 应用流程（patch_apply）
- [118–136](../../docs/features/extensions/patch-management.md#L118-L136) **H/J** 撤销流程（patch_revert）
- [137–149](../../docs/features/extensions/patch-management.md#L137-L149) **H/J** 状态模型（patch_status）
- [150–187](../../docs/features/extensions/patch-management.md#L150-L187) **H/J** 已被官方内核取代的补丁（supersededSinceKernelVersion）
- [188–206](../../docs/features/extensions/patch-management.md#L188-L206) **H/J** 开发流程与计划
- [207–221](../../docs/features/extensions/patch-management.md#L207-L221) **H/J** 计划拆解
- [222–252](../../docs/features/extensions/patch-management.md#L222-L252) **H/J** 首个内置补丁：dsh-file-perf
- [253–287](../../docs/features/extensions/patch-management.md#L253-L287) **H/J** 第二个内置补丁：dsh-session-perf
- [288–316](../../docs/features/extensions/patch-management.md#L288-L316) **H/J** 第三个内置补丁：dsh-escalation-same-mode
- [317–322](../../docs/features/extensions/patch-management.md#L317-L322) **H/J** 已知限制（初版）

**[docs/features/extensions/plugin-internals.md](../../docs/features/extensions/plugin-internals.md)** · 3,830 B · 30 行

- [1–22](../../docs/features/extensions/plugin-internals.md#L1-L22) **R/E** 安装按来源解析、下载/解包/元数据/发布与依赖，现行 oracle [center.rs](../../src-tauri/src/plugins/center.rs)、[fetch.rs](../../src-tauri/src/pkg/fetch.rs)。
- [23–30](../../docs/features/extensions/plugin-internals.md#L23-L30) **H/J** 易错点及外部约束，留排障价值，具体路径应现查。

**[docs/features/extensions/plugin-management.md](../../docs/features/extensions/plugin-management.md)** · 19,815 B · 169 行

- [1–41](../../docs/features/extensions/plugin-management.md#L1-L41) **R/J/P** 来源入口、目标与非目标，用户如何理解库/实例；删中心是产品范围，不当作代码重复。
- [42–70](../../docs/features/extensions/plugin-management.md#L42-L70) **R/E** 中央库、物化、接线状态与路径；[center.rs](../../src-tauri/src/plugins/center.rs)。
- [71–115](../../docs/features/extensions/plugin-management.md#L71-L115) **R/E** 取源、预检复用、切换前完整同步与残留清理；失败保留/不写活实例的 gate 未逐项核。
- [116–156](../../docs/features/extensions/plugin-management.md#L116-L156) **R/E/P** 更新提醒、手动安装、兼容性和失败解释；产品流程保留。
- [157–169](../../docs/features/extensions/plugin-management.md#L157-L169) **E/J** 下载/解包/接线信任和已知取舍；不能因 CLI/安装成功省去警示。

**[docs/features/extensions/plugin-page-simplification-design.md](../../docs/features/extensions/plugin-page-simplification-design.md)** · 56,039 B · 521 行

- [1–245](../../docs/features/extensions/plugin-page-simplification-design.md#L1-L245) **H/J/P** 10-31 修订、用户决议、旧中心问题、目标界面和手动/内置入口；历史方案与现行 UX 区分。
- [246–359](../../docs/features/extensions/plugin-page-simplification-design.md#L246-L359) **R/E** 移除前后端入口、配置、命令与保留的机制；可由调用/ACL 与迁移 fixture 验，不推断已移除历史数据。
- [360–467](../../docs/features/extensions/plugin-page-simplification-design.md#L360-L467) **E/H** 对应测试/判据、文档/分阶段落地；链接和门禁不证明 UI 真机。
- [468–521](../../docs/features/extensions/plugin-page-simplification-design.md#L468-L521) **J/H** 风险、回滚、待裁和改动索引。

**[docs/features/extensions/skill-management.md](../../docs/features/extensions/skill-management.md)** · 35,530 B · 377 行

- [1–41](../../docs/features/extensions/skill-management.md#L1-L41) **J/P** 用户目标、与插件异同及内核只读边界。
- [42–105](../../docs/features/extensions/skill-management.md#L42-L105) **R/E** 只读内核对接、源库与活动视图、目录/安装/注册；[manage.rs](../../src-tauri/src/skills/manage.rs)。
- [106–147](../../docs/features/extensions/skill-management.md#L106-L147) **R/E/P** 开关与冲突覆盖、跨内核、更新及手动入口；冗余副本与用户文件边界要单测。
- [148–166](../../docs/features/extensions/skill-management.md#L148-L166) **E/R** 安全边界/模块落点；取源 gate 见运行时专题，非本页所有 gate。
- [167–369](../../docs/features/extensions/skill-management.md#L167-L369) **E/R/H** 接线配置形态、追加不改原文、启动调用、旧做法与实测：分离配置存在与真实 skills/list；启动恢复接线已有 [invariants §26](../../scripts/check-invariants.mjs#L3051)，不等同所有加载路径已覆盖。
- [370–377](../../docs/features/extensions/skill-management.md#L370-L377) **J/P** 已知共享与平台取舍。

### features/gemini-acp

**[docs/features/gemini-acp/check-matrix-windows-2026-12-03.md](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md)** · 52,061 B · 344 行

- [1–8](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L1-L8) **H/E/P** Windows 实测矩阵、失败/未验及供应商版本限制。
- [9–12](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L9-L12) **H/E/P** 1. 前置条件
- [13–22](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L13-L22) **H/E/P** 1.1 被测版本
- [23–33](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L23-L33) **H/E/P** 1.2 隔离配置（四项，缺一不可）
- [34–40](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L34-L40) **H/E/P** 1.3 本轮不做
- [41–60](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L41-L60) **H/E/P** 2. 证据采集口径
- [61–62](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L61-L62) **H/E/P** 3. 检查矩阵
- [63–74](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L63-L74) **H/E/P** 3.1 工作台（W）
- [75–84](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L75-L84) **H/E/P** 3.2 侧聊（S）
- [85–93](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L85-L93) **H/E/P** 3.3 历史会话（H）
- [94–106](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L94-L106) **H/E/P** 4. 与既有验收编号的对照
- [107–112](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L107-L112) **H/E/P** 已知的契约缺口（不要在实机里当 bug 记）
- [113–122](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L113-L122) **H/E/P** 5. Antigravity 源码复核风险点
- [123–135](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L123-L135) **H/E/P** 5.1 高风险点
- [136–146](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L136-L146) **H/E/P** 5.2 待实机验证项
- [147–152](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L147-L152) **H/E/P** 6. 失败与未验证项汇总
- [153–161](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L153-L161) **H/E/P** 6.1 本轮回填口径
- [162–198](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L162-L198) **H/E/P** 6.2 汇总表
- [199–211](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L199-L211) **H/E/P** 6.3 关键失败项
- [212–221](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L212-L221) **H/E/P** 6.4 本轮未覆盖
- [222–248](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L222-L248) **H/E/P** 6.5 Antigravity 复核修正
- [249–339](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L249-L339) **H/E/P** 6.6 修复后增量复验（7cedb30b，2026-12-03）
- [340–344](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md#L340-L344) **H/E/P** 7. 执行时的现实约束

**[docs/features/gemini-acp/design.md](../../docs/features/gemini-acp/design.md)** · 38,859 B · 223 行

- [1–26](../../docs/features/gemini-acp/design.md#L1-L26) **J/P** 限定 Gemini/Antigravity 范围、账号与不重打包是发布约束。
- [27–50](../../docs/features/gemini-acp/design.md#L27-L50) **J/P** UI 入口、设置与失败提示。
- [51–89](../../docs/features/gemini-acp/design.md#L51-L89) **R/E** ACP 分层、协议初始化/事件、工作区与工具权限；[rpc.rs](../../src-tauri/src/acp/rpc.rs)、[broker.rs](../../src-tauri/src/acp/broker.rs)；[stub_tests.rs](../../src-tauri/src/acp/stub_tests.rs) 不代表已装 CLI 的能力。
- [90–152](../../docs/features/gemini-acp/design.md#L90-L152) **E/J/H** 开发/验收顺序、依据、实施偏差；真实账号、平台与供应商版本要独立验。
- [153–223](../../docs/features/gemini-acp/design.md#L153-L223) **R/E/P** 原生工作台、预设与兼容；[native.rs](../../src-tauri/src/acp/native.rs)；版本矩阵、回退条件保留，不承诺已知版本外的行为。

**[docs/features/gemini-acp/preset-capabilities.md](../../docs/features/gemini-acp/preset-capabilities.md)** · 21,921 B · 203 行

- [1–62](../../docs/features/gemini-acp/preset-capabilities.md#L1-L62) **J/P** 首选能力、已知限制和 P0 需求。
- [63–164](../../docs/features/gemini-acp/preset-capabilities.md#L63-L164) **E/R/P** 配置、数据流、能力发现与输入体验；候选 oracle [antigravity_preset.rs](../../src-tauri/src/plugins/builtin/antigravity_preset.rs)，保留用户信息。
- [165–203](../../docs/features/gemini-acp/preset-capabilities.md#L165-L203) **E/J/H** 验收和分期风险/待决；CLI/真实会话待实机。

**[docs/features/gemini-acp/usability-optimization.md](../../docs/features/gemini-acp/usability-optimization.md)** · 20,211 B · 144 行

- [1–40](../../docs/features/gemini-acp/usability-optimization.md#L1-L40) **E/J/P** 任意工作台切 Gemini：兼容、提示、切换失败等约束。
- [41–107](../../docs/features/gemini-acp/usability-optimization.md#L41-L107) **R/E/P** 模型目录、会话选项、权限合并、确认框与附件/错误：API 与 UI 合同分开。
- [108–144](../../docs/features/gemini-acp/usability-optimization.md#L108-L144) **E/H** 实施和验收、实现位置与已有证据，定向测试不可替代真机。

### features/hooks

**[docs/features/hooks/deepseek-analysis-design.md](../../docs/features/hooks/deepseek-analysis-design.md)** · 24,899 B · 254 行

- [1–130](../../docs/features/hooks/deepseek-analysis-design.md#L1-L130) **J/P** 产品目标、决定/术语、分镜、工作空间和历史归属；附件/历史呈现是业务合同。
- [131–181](../../docs/features/hooks/deepseek-analysis-design.md#L131-L181) **E/R** 跨窗数据、内容和权限边界；[analysis.rs](../../src-tauri/src/hooks/analysis.rs)；消息大小、授权、跨窗错误可夹具；不假定全接线。
- [182–226](../../docs/features/hooks/deepseek-analysis-design.md#L182-L226) **E/J/P** 顺序、完成门槛、验收矩阵、回滚交付；区分合成与 UI 实机。
- [227–254](../../docs/features/hooks/deepseek-analysis-design.md#L227-L254) **H** 阶段 A 与首版状态，保留已验/未验差异。

**[docs/features/hooks/development-plan.md](../../docs/features/hooks/development-plan.md)** · 28,363 B · 195 行

- [1–8](../../docs/features/hooks/development-plan.md#L1-L8) **H/J/E** Hook 工期与交付门槛，现行合同以 LAN 设计与源为准。
- [9–18](../../docs/features/hooks/development-plan.md#L9-L18) **H/J/E** 1. 交付目标与不可越界项
- [19–33](../../docs/features/hooks/development-plan.md#L19-L33) **H/J/E** 2. 执行基线与责任边界
- [34–56](../../docs/features/hooks/development-plan.md#L34-L56) **H/J/E** 3. 里程碑与依赖图
- [57–60](../../docs/features/hooks/development-plan.md#L57-L60) **H/J/E** 4. 可执行任务清单
- [61–69](../../docs/features/hooks/development-plan.md#L61-L69) **H/J/E** P0：先冻结实现会依赖的决策
- [70–80](../../docs/features/hooks/development-plan.md#L70-L80) **H/J/E** P1：独立接收器与文本入箱
- [81–90](../../docs/features/hooks/development-plan.md#L81-L90) **H/J/E** P2：附件、安全预览基础与存储恢复
- [91–109](../../docs/features/hooks/development-plan.md#L91-L109) **H/J/E** P3：管理界面与真实 IPC
- [110–139](../../docs/features/hooks/development-plan.md#L110-L139) **H/J/E** P4：LAN 接入、发送示例及来源兼容
- [140–160](../../docs/features/hooks/development-plan.md#L140-L160) **H/J/E** 5. 测试矩阵与可复验判据
- [161–171](../../docs/features/hooks/development-plan.md#L161-L171) **H/J/E** 6. 验证命令与环境纪律
- [172–186](../../docs/features/hooks/development-plan.md#L172-L186) **H/J/E** 7. PR 拆分、回滚和完成报告
- [187–192](../../docs/features/hooks/development-plan.md#L187-L192) **H/J/E** 8. 后续功能的接入条件
- [193–195](../../docs/features/hooks/development-plan.md#L193-L195) **H/J/E** 9. 近期调整（2026-11-16）

**[docs/features/hooks/jenkins-groovy.md](../../docs/features/hooks/jenkins-groovy.md)** · 11,495 B · 101 行

- [1–4](../../docs/features/hooks/jenkins-groovy.md#L1-L4) **P/R/E** 部署步骤和日志判据；实际 Jenkins 配置与网络要人工。
- [5–36](../../docs/features/hooks/jenkins-groovy.md#L5-L36) **P/R/E** 1. 准备一次，以后只改五项配置
- [37–42](../../docs/features/hooks/jenkins-groovy.md#L37-L42) **P/R/E** 2. 网络与运行位置
- [43–50](../../docs/features/hooks/jenkins-groovy.md#L43-L50) **P/R/E** 3. 结果与日志的准确含义
- [51–66](../../docs/features/hooks/jenkins-groovy.md#L51-L66) **P/R/E** 4. 文件、限制和失败行为
- [67–94](../../docs/features/hooks/jenkins-groovy.md#L67-L94) **P/R/E** 5. 首次验收与排错
- [95–101](../../docs/features/hooks/jenkins-groovy.md#L95-L101) **P/R/E** 依据

**[docs/features/hooks/lan-deployment.md](../../docs/features/hooks/lan-deployment.md)** · 17,498 B · 204 行

- [1–8](../../docs/features/hooks/lan-deployment.md#L1-L8) **P/J/E** 用户部署、网络/证书/停用回滚；样例不是 CI 代码。
- [9–33](../../docs/features/hooks/lan-deployment.md#L9-L33) **P/J/E** 1. 架构与前提
- [34–37](../../docs/features/hooks/lan-deployment.md#L34-L37) **P/J/E** 2. 可选高级配置：反向代理示例
- [38–59](../../docs/features/hooks/lan-deployment.md#L38-L59) **P/J/E** Caddy
- [60–89](../../docs/features/hooks/lan-deployment.md#L60-L89) **P/J/E** nginx
- [90–100](../../docs/features/hooks/lan-deployment.md#L90-L100) **P/J/E** 3. 证书与来源
- [101–123](../../docs/features/hooks/lan-deployment.md#L101-L123) **P/J/E** 4. 发送文本、图片与日志
- [124–141](../../docs/features/hooks/lan-deployment.md#L124-L141) **P/J/E** 远程 AI 客户端通过 MCP 投递
- [142–145](../../docs/features/hooks/lan-deployment.md#L142-L145) **P/J/E** 5. Jenkins 接入
- [146–162](../../docs/features/hooks/lan-deployment.md#L146-L162) **P/J/E** 旧 Notification 兼容适配（不建议新部署）
- [163–178](../../docs/features/hooks/lan-deployment.md#L163-L178) **P/J/E** 6. 验收与排错
- [179–190](../../docs/features/hooks/lan-deployment.md#L179-L190) **P/J/E** 7. 停用、回滚与备份
- [191–196](../../docs/features/hooks/lan-deployment.md#L191-L196) **P/J/E** 网络变化后的重新确认
- [197–204](../../docs/features/hooks/lan-deployment.md#L197-L204) **P/J/E** 8. 已知边界

**[docs/features/hooks/lan-inbox-design.md](../../docs/features/hooks/lan-inbox-design.md)** · 40,555 B · 451 行

- [1–80](../../docs/features/hooks/lan-inbox-design.md#L1-L80) **J/P** 设计范围、壳/内核/生产方职责、对象分类；原文/产物语义保留。
- [81–108](../../docs/features/hooks/lan-inbox-design.md#L81-L108) **J/E** 网络与部署、权限授权/来源边界；[network.rs](../../src-tauri/src/hooks/network.rs)、[config.rs](../../src-tauri/src/hooks/config.rs)；部署验收仍为独立任务。
- [109–278](../../docs/features/hooks/lan-inbox-design.md#L109-L278) **E/R** JSON 三阶段与幂等/回执、媒体/预算、状态一致性、清理与兼容入口；[protocol.rs](../../src-tauri/src/hooks/protocol.rs)、[server.rs](../../src-tauri/src/hooks/server.rs)、[store.rs](../../src-tauri/src/hooks/store.rs)；fixture 只证明各自案例。
- [279–319](../../docs/features/hooks/lan-inbox-design.md#L279-L319) **P/J** 首页/收件箱交互、扩展，不将计划误认为现状。
- [320–451](../../docs/features/hooks/lan-inbox-design.md#L320-L451) **H/E** 分期门禁、已知实现与待验、P0 冻结参数和审查补丁；现用常量优先，风险与历史要保留。

**[docs/features/hooks/lan-simple-plan.md](../../docs/features/hooks/lan-simple-plan.md)** · 3,920 B · 34 行

- [1–4](../../docs/features/hooks/lan-simple-plan.md#L1-L4) **J/P** 可信局域网简易接入。
- [5–22](../../docs/features/hooks/lan-simple-plan.md#L5-L22) **E/J** 网络、地址、权限/校验合约；见 LAN 设计与当前配置。
- [23–34](../../docs/features/hooks/lan-simple-plan.md#L23-L34) **J/E** 历史实施序与验收/限制，不宣称任意网络可达。

**[docs/features/hooks/remote-mcp-design.md](../../docs/features/hooks/remote-mcp-design.md)** · 10,947 B · 80 行

- [1–13](../../docs/features/hooks/remote-mcp-design.md#L1-L13) **P/J** 用户接入与首版职责。
- [14–67](../../docs/features/hooks/remote-mcp-design.md#L14-L67) **R/E** 接入、工具合同、鉴权/部署、预期验收；[mcp.rs](../../src-tauri/src/hooks/server/mcp.rs)；范围与权限保留。
- [68–80](../../docs/features/hooks/remote-mcp-design.md#L68-L80) **H** 2026-12-02 验证证据，不等于每个客户端都验。

### features/memory

**[docs/features/memory/adr-20261023-handoff-experience.md](../../docs/features/memory/adr-20261023-handoff-experience.md)** · 2,530 B · 29 行

- [1–10](../../docs/features/memory/adr-20261023-handoff-experience.md#L1-L10) **J** 为什么把交接和经验明确分开。
- [11–29](../../docs/features/memory/adr-20261023-handoff-experience.md#L11-L29) **J/E** 建议决策、接线与验证、兼容成本；保留设计取舍，不从当前结构推导理由。

**[docs/features/memory/agent-effect-snapshot.md](../../docs/features/memory/agent-effect-snapshot.md)** · 14,626 B · 148 行

- [1–33](../../docs/features/memory/agent-effect-snapshot.md#L1-L33) **J/P** 为什么复核、产物和刷新时机；旧快照不等同现在。
- [34–90](../../docs/features/memory/agent-effect-snapshot.md#L34-L90) **R/E** 工具摘要和 report JSON 契约、报告读法；[report.rs](../../src-tauri/src/memory/effect/report.rs)；聚合不含正文/标题。
- [91–135](../../docs/features/memory/agent-effect-snapshot.md#L91-L135) **J/H** 分析流程、样本门槛与缺口；数据不能自动证明因果。
- [136–148](../../docs/features/memory/agent-effect-snapshot.md#L136-L148) **E/J** 隐私、判据与验证范围。

**[docs/features/memory/cache-impact.md](../../docs/features/memory/cache-impact.md)** · 20,006 B · 287 行

- [1–10](../../docs/features/memory/cache-impact.md#L1-L10) **H/J/E** 历史归因，10-24 前提有变，不能外推当前缓存效果。
- [11–21](../../docs/features/memory/cache-impact.md#L11-L21) **H/J/E** 一、机制：记忆块根本进不了 system prompt
- [22–31](../../docs/features/memory/cache-impact.md#L22-L31) **H/J/E** 二、插件自己的三道闸（只数「内容真的变了」）
- [32–43](../../docs/features/memory/cache-impact.md#L32-L43) **H/J/E** 三、实测（本机 release 实例，两天窗口）
- [44–53](../../docs/features/memory/cache-impact.md#L44-L53) **H/J/E** 3.1 miss token 归因
- [54–62](../../docs/features/memory/cache-impact.md#L54-L62) **H/J/E** 3.2 记忆块自身的体量
- [63–77](../../docs/features/memory/cache-impact.md#L63-L77) **H/J/E** 3.3 控制变量：有记忆 vs 无记忆
- [78–90](../../docs/features/memory/cache-impact.md#L78-L90) **H/J/E** 3.4 最近两天命中率下滑是谁吃掉的
- [91–92](../../docs/features/memory/cache-impact.md#L91-L92) **H/J/E** 四、优化方案（逐项，含 2026-10-17 已落地的两项）
- [93–150](../../docs/features/memory/cache-impact.md#L93-L150) **H/J/E** ① 压缩：阈值被默认值压到窗口的 12%——**壳侧改不到，需要内核侧通路**
- [151–155](../../docs/features/memory/cache-impact.md#L151-L155) **H/J/E** ② 空闲间隔（miss 的 15.9%）
- [156–167](../../docs/features/memory/cache-impact.md#L156-L167) **H/J/E** ③ 记忆侧
- [168–180](../../docs/features/memory/cache-impact.md#L168-L180) **H/J/E** 五、复现方法
- [181–185](../../docs/features/memory/cache-impact.md#L181-L185) **H/J/E** 六、2026-10-18 复核：请求体实测 + 全窗口归因
- [186–204](../../docs/features/memory/cache-impact.md#L186-L204) **H/J/E** 6.1 请求体实测（桩探针，零模型额度）
- [205–212](../../docs/features/memory/cache-impact.md#L205-L212) **H/J/E** 6.2 内核侧频率（已安装 0.2.1-rc.2）
- [213–225](../../docs/features/memory/cache-impact.md#L213-L225) **H/J/E** 6.3 全窗口归因（10-15 起、7 个工作区、8964 次请求、整体命中 96.67%）
- [226–236](../../docs/features/memory/cache-impact.md#L226-L236) **H/J/E** 6.4 明确不做：把 `MAX_INJECTIONS_PER_SESSION` 从 3 改成 1
- [237–254](../../docs/features/memory/cache-impact.md#L237-L254) **H/J/E** 6.5 反向的那一步做了（2026-10-18）：3 → 8
- [255–287](../../docs/features/memory/cache-impact.md#L255-L287) **H/J/E** 七、2026-10-24 口径更新：§③「auto_extract 关着」的前提已失效

**[docs/features/memory/codex-offline-memory-analysis.md](../../docs/features/memory/codex-offline-memory-analysis.md)** · 13,990 B · 180 行

- [1–4](../../docs/features/memory/codex-offline-memory-analysis.md#L1-L4) **H/J** 外部研究，不是公开合同，不重读真实账本。
- [5–14](../../docs/features/memory/codex-offline-memory-analysis.md#L5-L14) **H/J** 1. 结论与范围
- [15–16](../../docs/features/memory/codex-offline-memory-analysis.md#L15-L16) **H/J** 2. 样本与证据口径
- [17–31](../../docs/features/memory/codex-offline-memory-analysis.md#L17-L31) **H/J** 2.1 安装产物
- [32–48](../../docs/features/memory/codex-offline-memory-analysis.md#L32-L48) **H/J** 2.2 证据类型
- [49–73](../../docs/features/memory/codex-offline-memory-analysis.md#L49-L73) **H/J** 3. 本地数据如何组织
- [74–88](../../docs/features/memory/codex-offline-memory-analysis.md#L74-L88) **H/J** 4. 写入：先提取，再整理
- [89–100](../../docs/features/memory/codex-offline-memory-analysis.md#L89-L100) **H/J** 4.1 阶段一：从一个会话得到候选知识
- [101–116](../../docs/features/memory/codex-offline-memory-analysis.md#L101-L116) **H/J** 4.2 SQLite 的控制面
- [117–124](../../docs/features/memory/codex-offline-memory-analysis.md#L117-L124) **H/J** 4.3 阶段二：把候选整理成可读知识
- [125–142](../../docs/features/memory/codex-offline-memory-analysis.md#L125-L142) **H/J** 5. 读取：把小摘要当入口
- [143–161](../../docs/features/memory/codex-offline-memory-analysis.md#L143-L161) **H/J** 6. 哪些是确认的，哪些仍未知
- [162–175](../../docs/features/memory/codex-offline-memory-analysis.md#L162-L175) **H/J** 7. 对 dsh-xlink 的启示
- [176–180](../../docs/features/memory/codex-offline-memory-analysis.md#L176-L180) **H/J** 8. 调查完成度

**[docs/features/memory/dsh-xlink-memory-design.md](../../docs/features/memory/dsh-xlink-memory-design.md)** · 109,844 B · 354 行

- [1–60](../../docs/features/memory/dsh-xlink-memory-design.md#L1-L60) **J/P** 本地与用户控制目标、交付边界、存取/审批流程。
- [61–135](../../docs/features/memory/dsh-xlink-memory-design.md#L61-L135) **R/E** 只读内核接入契约、插件/壳分工与权威边界；[routes.rs](../../src-tauri/src/memory/routes.rs)；不改内核。
- [136–201](../../docs/features/memory/dsh-xlink-memory-design.md#L136-L201) **R/E** 存储与隔离、检索/写删/验证；[store.rs](../../src-tauri/src/memory/store.rs)、[query.rs](../../src-tauri/src/memory/query.rs)。
- [202–233](../../docs/features/memory/dsh-xlink-memory-design.md#L202-L233) **E/J** P2 自动提取、任务/候选而非自动批准、回环桥与运行状态；[jobs.rs](../../src-tauri/src/memory/jobs.rs)。
- [234–354](../../docs/features/memory/dsh-xlink-memory-design.md#L234-L354) **E/J/H** 阶段验收、临时环境与验证边界、本轮进度；策略和日期记录别当恒真行为。

**[docs/features/memory/effectiveness-dashboard-design.md](../../docs/features/memory/effectiveness-dashboard-design.md)** · 74,903 B · 734 行

- [1–210](../../docs/features/memory/effectiveness-dashboard-design.md#L1-L210) **J/P** 目标与现状、指标解释与模型边界。
- [211–356](../../docs/features/memory/effectiveness-dashboard-design.md#L211-L356) **J/E** L1/L2/L3 定义、计算与可归因性；可断言口径，不能机械证明有用。
- [357–494](../../docs/features/memory/effectiveness-dashboard-design.md#L357-L494) **R/E** 数据采集、来源/隐私/版本与刷新；[scan.rs](../../src-tauri/src/memory/effect/scan.rs)、[experiment.rs](../../src-tauri/src/memory/effect/experiment.rs)。
- [495–598](../../docs/features/memory/effectiveness-dashboard-design.md#L495-L598) **J/P** 可视化、用户能解读的空/少样本状态。
- [599–734](../../docs/features/memory/effectiveness-dashboard-design.md#L599-L734) **H/J/E** 分期、验收、附录，不当成真实受控效果结果。

**[docs/features/memory/memory-mainstream-gap-plan.md](../../docs/features/memory/memory-mainstream-gap-plan.md)** · 18,708 B · 207 行

- [1–7](../../docs/features/memory/memory-mainstream-gap-plan.md#L1-L7) **H/J/E** 日期基线、能力差距和未决提案，非发布清单。
- [8–13](../../docs/features/memory/memory-mainstream-gap-plan.md#L8-L13) **H/J/E** 记忆能力追赶主流 Agent：分阶段开发计划
- [14–22](../../docs/features/memory/memory-mainstream-gap-plan.md#L14-L22) **H/J/E** 1. 目标
- [23–31](../../docs/features/memory/memory-mainstream-gap-plan.md#L23-L31) **H/J/E** 不做什么（本计划的范围闸）
- [32–35](../../docs/features/memory/memory-mainstream-gap-plan.md#L32-L35) **H/J/E** 2. 现状与差距（2026-11-03 实测）
- [36–74](../../docs/features/memory/memory-mainstream-gap-plan.md#L36-L74) **H/J/E** 2.0 2026-11-03 复核订正（动工前重数了一遍 `jobs.json`）
- [75–84](../../docs/features/memory/memory-mainstream-gap-plan.md#L75-L84) **H/J/E** 2.1 差距到阶段的映射
- [85–86](../../docs/features/memory/memory-mainstream-gap-plan.md#L85-L86) **H/J/E** 3. 阶段计划
- [87–119](../../docs/features/memory/memory-mainstream-gap-plan.md#L87-L119) **H/J/E** P0：修复自动提取链（阻塞项，预计 5 个工作日）
- [120–143](../../docs/features/memory/memory-mainstream-gap-plan.md#L120-L143) **H/J/E** P1：修正效果读数（2–3 个工作日，与 P0 并行可做）
- [144–164](../../docs/features/memory/memory-mainstream-gap-plan.md#L144-L164) **H/J/E** P2：自动记忆 dogfood（2 周，P0/P1 通过后）
- [165–179](../../docs/features/memory/memory-mainstream-gap-plan.md#L165-L179) **H/J/E** P3：召回升级（按触发条件，不预先排期）
- [180–197](../../docs/features/memory/memory-mainstream-gap-plan.md#L180-L197) **H/J/E** P4：持续测量与退出标准（随 P2 开始）
- [198–204](../../docs/features/memory/memory-mainstream-gap-plan.md#L198-L204) **H/J/E** 4. 验证与提交纪律
- [205–207](../../docs/features/memory/memory-mainstream-gap-plan.md#L205-L207) **H/J/E** 5. 一句话收口

**[docs/features/memory/memory-progress.md](../../docs/features/memory/memory-progress.md)** · 227,694 B · 1901 行

- [1–4](../../docs/features/memory/memory-progress.md#L1-L4) **H/R/E** 按轮状态与验收；[invariants §记忆进度引用](../../scripts/check-invariants.mjs#L3274) 钉引用存在，不证明实测通过。
- [5–14](../../docs/features/memory/memory-progress.md#L5-L14) **H/R/E** 2026-11-20：效果页面向非技术读者精简（本地开发，未发布）
- [15–27](../../docs/features/memory/memory-progress.md#L15-L27) **H/R/E** 2026-11-19：效果页可读性修复（本地开发，未发布）
- [28–31](../../docs/features/memory/memory-progress.md#L28-L31) **H/R/E** 2026-11-15：效果扫描补嵌套工具调用（本地开发，未发布）
- [32–38](../../docs/features/memory/memory-progress.md#L32-L38) **H/R/E** 2026-11-15：效果页口径、实验选项与近义重复提示（本地开发，未发布）
- [39–42](../../docs/features/memory/memory-progress.md#L39-L42) **H/R/E** 2026-11-08：记忆接收方开关（本地开发，未发布）
- [43–46](../../docs/features/memory/memory-progress.md#L43-L46) **H/R/E** 2026-11-08：通用模块安全切片（本地开发，未发布）
- [47–141](../../docs/features/memory/memory-progress.md#L47-L141) **H/R/E** 当前进度（2026-11-04 核对；下列保留分轮证据）
- [142–209](../../docs/features/memory/memory-progress.md#L142-L209) **H/R/E** 原有功能基线（2026-10-19）
- [210–217](../../docs/features/memory/memory-progress.md#L210-L217) **H/R/E** 总览
- [218–277](../../docs/features/memory/memory-progress.md#L218-L277) **H/R/E** A. 存储与数据模型（§4.1、§5、§6.1）
- [278–355](../../docs/features/memory/memory-progress.md#L278-L355) **H/R/E** B. 检索与注入（§3.1、§6.2）
- [356–542](../../docs/features/memory/memory-progress.md#L356-L542) **H/R/E** C. 写入路径（§7）
- [543–672](../../docs/features/memory/memory-progress.md#L543-L672) **H/R/E** D. 管理面板（§2）
- [673–710](../../docs/features/memory/memory-progress.md#L673-L710) **H/R/E** E. 内核接线、桥与诊断（§3、§4、§9）
- [711–763](../../docs/features/memory/memory-progress.md#L711-L763) **H/R/E** F. 交付与门禁（§4、§10）
- [764–924](../../docs/features/memory/memory-progress.md#L764-L924) **H/R/E** G. 行为测试清单（§10）
- [925–1176](../../docs/features/memory/memory-progress.md#L925-L1176) **H/R/E** H. P2：自动提取（§8、§10）—— 状态机与接线已落地
- [1177–1191](../../docs/features/memory/memory-progress.md#L1177-L1191) **H/R/E** I. 实现补充（设计稿之外，已落地）
- [1192–1281](../../docs/features/memory/memory-progress.md#L1192-L1281) **H/R/E** J. 模块地图（哪个文件负责什么）
- [1282–1317](../../docs/features/memory/memory-progress.md#L1282-L1317) **H/R/E** 独立评审（2026-10-15）
- [1318–1368](../../docs/features/memory/memory-progress.md#L1318-L1368) **H/R/E** 第二次独立评审：记忆内核 + 面板（2026-10-15）
- [1369–1407](../../docs/features/memory/memory-progress.md#L1369-L1407) **H/R/E** 第三次独立评审：`/ponytail-review`（2026-10-15）
- [1408–1418](../../docs/features/memory/memory-progress.md#L1408-L1418) **H/R/E** 结构任务（欠着的账）
- [1419–1428](../../docs/features/memory/memory-progress.md#L1419-L1428) **H/R/E** 待办总表（按建议顺序）
- [1429–1901](../../docs/features/memory/memory-progress.md#L1429-L1901) **H/R/E** 怎么验（判据在哪跑）

**[docs/features/memory/minimax-extraction-gap.md](../../docs/features/memory/minimax-extraction-gap.md)** · 5,123 B · 36 行

- [1–21](../../docs/features/memory/minimax-extraction-gap.md#L1-L21) **H/J** 当前已核事实、缺口和安全限界，不以 DSH P2 成功推 MiniMax。
- [22–36](../../docs/features/memory/minimax-extraction-gap.md#L22-L36) **J/E** 后续顺序与验收，人工确认和可验证接线分开。

**[docs/features/memory/powercontext-extraction-plan.md](../../docs/features/memory/powercontext-extraction-plan.md)** · 30,632 B · 362 行

- [1–7](../../docs/features/memory/powercontext-extraction-plan.md#L1-L7) **H/J/E** 不直接装外部插件；取交接与经验，设计理由保留。
- [8–17](../../docs/features/memory/powercontext-extraction-plan.md#L8-L17) **H/J/E** 从 PowerContext 提取可复用能力：开发计划
- [18–23](../../docs/features/memory/powercontext-extraction-plan.md#L18-L23) **H/J/E** 1. 调研结论：不把 PowerContext 装成插件
- [24–34](../../docs/features/memory/powercontext-extraction-plan.md#L24-L34) **H/J/E** 1.1 为什么不能作为插件装进来
- [35–40](../../docs/features/memory/powercontext-extraction-plan.md#L35-L40) **H/J/E** 1.2 版本代差（即便装得上也不该装）
- [41–58](../../docs/features/memory/powercontext-extraction-plan.md#L41-L58) **H/J/E** 1.3 取什么
- [59–70](../../docs/features/memory/powercontext-extraction-plan.md#L59-L70) **H/J/E** 1.4 明确不取的（及理由）
- [71–72](../../docs/features/memory/powercontext-extraction-plan.md#L71-L72) **H/J/E** 2. 取什么：Handoff 与 Experience
- [73–102](../../docs/features/memory/powercontext-extraction-plan.md#L73-L102) **H/J/E** 2.1 Handoff（工作交接）
- [103–128](../../docs/features/memory/powercontext-extraction-plan.md#L103-L128) **H/J/E** 2.2 Experience（经验）
- [129–140](../../docs/features/memory/powercontext-extraction-plan.md#L129-L140) **H/J/E** 2.3 注入：交接不参与每回合检索
- [141–144](../../docs/features/memory/powercontext-extraction-plan.md#L141-L144) **H/J/E** 3. 数据模型
- [145–162](../../docs/features/memory/powercontext-extraction-plan.md#L145-L162) **H/J/E** 3.1 权威记录的新增段
- [163–183](../../docs/features/memory/powercontext-extraction-plan.md#L163-L183) **H/J/E** 3.2 `handoffs` 段
- [184–211](../../docs/features/memory/powercontext-extraction-plan.md#L184-L211) **H/J/E** 3.3 `experiences` 段与候选的 `type`
- [212–213](../../docs/features/memory/powercontext-extraction-plan.md#L212-L213) **H/J/E** 4. 检索与注入
- [214–221](../../docs/features/memory/powercontext-extraction-plan.md#L214-L221) **H/J/E** 4.1 交接：按项目取，不检索
- [222–237](../../docs/features/memory/powercontext-extraction-plan.md#L222-L237) **H/J/E** 4.2 经验：按情境匹配，与记忆分开
- [238–260](../../docs/features/memory/powercontext-extraction-plan.md#L238-L260) **H/J/E** 5. 模型工具面
- [261–286](../../docs/features/memory/powercontext-extraction-plan.md#L261-L286) **H/J/E** 6. 管理面板
- [287–303](../../docs/features/memory/powercontext-extraction-plan.md#L287-L303) **H/J/E** 7. 实施阶段
- [304–318](../../docs/features/memory/powercontext-extraction-plan.md#L304-L318) **H/J/E** 8. 验收判据
- [319–338](../../docs/features/memory/powercontext-extraction-plan.md#L319-L338) **H/J/E** 9. 落点（建议）
- [339–346](../../docs/features/memory/powercontext-extraction-plan.md#L339-L346) **H/J/E** 10. 已确认的决策（2026-10-23）
- [347–362](../../docs/features/memory/powercontext-extraction-plan.md#L347-L362) **H/J/E** 附：调研出处

**[docs/features/memory/shared-module.md](../../docs/features/memory/shared-module.md)** · 6,317 B · 50 行

- [1–13](../../docs/features/memory/shared-module.md#L1-L13) **P/J** 启用公共记忆池、用户操作及独立库作用域。
- [14–40](../../docs/features/memory/shared-module.md#L14-L40) **R/E** 授权兼容、审核与检索、接线未完成；[module.rs](../../src-tauri/src/memory/module.rs)、[share.rs](../../src-tauri/src/memory/share.rs)。
- [41–50](../../docs/features/memory/shared-module.md#L41-L50) **E/H** 验证与 2026-11-11 回归。

### features/migration

**[docs/features/migration/migration-wizard-ui-proposal.md](../../docs/features/migration/migration-wizard-ui-proposal.md)** · 5,906 B · 129 行

- [1–68](../../docs/features/migration/migration-wizard-ui-proposal.md#L1-L68) **H/J/P** 旧向导已移除；目标、UI、四步历史交互不是入口说明。
- [69–129](../../docs/features/migration/migration-wizard-ui-proposal.md#L69-L129) **H/J** 历史裁定、成本、依赖条件和待确认。现行数据保留查磁盘布局，不运行已移除的恢复步骤。

### features/notifications

**[docs/features/notifications/notification-design.md](../../docs/features/notifications/notification-design.md)** · 60,264 B · 790 行

- [1–28](../../docs/features/notifications/notification-design.md#L1-L28) **J/P** 两平台任务提醒范围和非目标。
- [29–125](../../docs/features/notifications/notification-design.md#L29-L125) **R/E** 路由结构、检测面、启动与失败约束。
- [126–284](../../docs/features/notifications/notification-design.md#L126-L284) **R/E/H** DSH 事件协议/重放/过滤/标题与 MiniMax 完成语义（含旧轮询成本证据）；[task.rs](../../src-tauri/src/notify/task.rs)、[mcode_watch.rs](../../src-tauri/src/notify/mcode_watch.rs)。
- [285–510](../../docs/features/notifications/notification-design.md#L285-L510) **R/E/P** 系统通知、角标、激活回到会话与 Windows 托管单实例；[platform.rs](../../src-tauri/src/notify/platform.rs)、[activate.rs](../../src-tauri/src/notify/activate.rs)；原生任务栏/权限不能仅靠单测。
- [511–620](../../docs/features/notifications/notification-design.md#L511-L620) **R/E/P** 状态、用户可见失败/配置及可选增强；[notify_gate.rs](../../src-tauri/src/notify/notify_gate.rs)。
- [621–732](../../docs/features/notifications/notification-design.md#L621-L732) **E/P** 定向合成检查、隐式真内核 tests 与桌面验收区分。
- [733–790](../../docs/features/notifications/notification-design.md#L733-L790) **H** 历史证据与 2026-11 两内核未验边界。

### features/official-chat

**[docs/features/official-chat/adr-20261023-account-identity.md](../../docs/features/official-chat/adr-20261023-account-identity.md)** · 4,217 B · 35 行

- [1–8](../../docs/features/official-chat/adr-20261023-account-identity.md#L1-L8) **J/P** 为什么账号身份不能以展示 crosstalk 代替授权。
- [9–22](../../docs/features/official-chat/adr-20261023-account-identity.md#L9-L22) **J/E** 建议与前提：站内身份、按账号隔离与状态不明时拒绝。
- [23–35](../../docs/features/official-chat/adr-20261023-account-identity.md#L23-L35) **J/R/H** 已接受决定及当前接线；[account_contract.rs](../../src-tauri/src/official_chat/account_contract.rs) 是实现入口，留决策理由。

**[docs/features/official-chat/official-chat-agent-guide.md](../../docs/features/official-chat/official-chat-agent-guide.md)** · 38,196 B · 376 行

- [1–28](../../docs/features/official-chat/official-chat-agent-guide.md#L1-L28) **J** 文件用途、阅读顺序、何者优先。
- [29–54](../../docs/features/official-chat/official-chat-agent-guide.md#L29-L54) **R/H** 当前已做/未验、别把固定夹具冒充实测；以当前状态页和源为准。
- [55–67](../../docs/features/official-chat/official-chat-agent-guide.md#L55-L67) **J/E/P** 分流但不主动切站，主流程只引用且数据只读；不为不足的能力扩大产品范围。
- [68–94](../../docs/features/official-chat/official-chat-agent-guide.md#L68-L94) **E/J/P** 壳内取数权限、站点差异、失效提示；稳定合成条件与真实站点行为分开。
- [95–104](../../docs/features/official-chat/official-chat-agent-guide.md#L95-L104) **E/P** 认证跳转保留壳内、Windows 浏览器参数与 macOS store 继承，不借 Codex 凭据；[invariants §32](../../scripts/check-invariants.mjs#L3904)。
- [105–112](../../docs/features/official-chat/official-chat-agent-guide.md#L105-L112) **R/E/P** 原生子视图、弹出/归位不重载，不授权宿主；见窗口专题 ACL。
- [113–132](../../docs/features/official-chat/official-chat-agent-guide.md#L113-L132) **J/E** 固定开工信息、隔离预检与任务卡优先级；不以目录存在误判实施。
- [133–151](../../docs/features/official-chat/official-chat-agent-guide.md#L133-L151) **E/H** 冷档案生命周期尚需原生资源释放验收；脚本守卫不能证明 OS 句柄释放。
- [152–183](../../docs/features/official-chat/official-chat-agent-guide.md#L152-L183) **E/H** 站点路径/失败说明与账户隔离、三站真机；以本地匿名标识和拒绝态测账号切换，勿读真档。
- [184–231](../../docs/features/official-chat/official-chat-agent-guide.md#L184-L231) **H/J/E** 已修复复验、交付收口与 Windows 矩阵；真实认证与平台验收不可移除。
- [232–285](../../docs/features/official-chat/official-chat-agent-guide.md#L232-L285) **E/J** 定向验证、构建新鲜度和每轮取证；隔离源码守卫 [invariants §30–31](../../scripts/check-invariants.mjs#L3791)、fixture 先构建 [invariants §33](../../scripts/check-invariants.mjs#L4082)；实际独立资源证据仍人工。
- [286–321](../../docs/features/official-chat/official-chat-agent-guide.md#L286-L321) **J/E** 反例、交接回执：区分现象、验收、未跑项与回滚。
- [322–363](../../docs/features/official-chat/official-chat-agent-guide.md#L322-L363) **E/J/P** 401 首次引用处理、维护职责与收尾；错误不猜原因/不借账号。
- [364–376](../../docs/features/official-chat/official-chat-agent-guide.md#L364-L376) **E/P** 文件/图片引用可见性和支持边界，不把聊天内容格式支持默认为附件支持。

**[docs/features/official-chat/official-chat-bridge-research.md](../../docs/features/official-chat/official-chat-bridge-research.md)** · 61,805 B · 641 行

- [1–7](../../docs/features/official-chat/official-chat-bridge-research.md#L1-L7) **H/J** 路线候选与排他依据，非生产认证执行单。
- [8–11](../../docs/features/official-chat/official-chat-bridge-research.md#L8-L11) **H/J** 官方网页版（B）↔ 工作台（A）打通：可行性调研
- [12–36](../../docs/features/official-chat/official-chat-bridge-research.md#L12-L36) **H/J** 结论
- [37–57](../../docs/features/official-chat/official-chat-bridge-research.md#L37-L57) **H/J** 0. 先厘清 A 与 B 是什么
- [58–59](../../docs/features/official-chat/official-chat-bridge-research.md#L58-L59) **H/J** 1. A 侧：已经具备的能力
- [60–149](../../docs/features/official-chat/official-chat-bridge-research.md#L60-L149) **H/J** 1.1 壳 ↔ 内核的 RPC 通道（已跑通）
- [150–161](../../docs/features/official-chat/official-chat-bridge-research.md#L150-L161) **H/J** 1.2 工作台输入框的程序化写入（已跑通）
- [162–192](../../docs/features/official-chat/official-chat-bridge-research.md#L162-L192) **H/J** 1.3 内核原生就有 @ 引用机制（这是本次调研最重要的发现）
- [193–226](../../docs/features/official-chat/official-chat-bridge-research.md#L193-L226) **H/J** 1.4 壳已经能读内核的会话日志
- [227–237](../../docs/features/official-chat/official-chat-bridge-research.md#L227-L237) **H/J** 1.5 官方对话的内容 webview 可被寻址
- [238–239](../../docs/features/official-chat/official-chat-bridge-research.md#L238-L239) **H/J** 2. B 侧：取数是真正的难点
- [240–247](../../docs/features/official-chat/official-chat-bridge-research.md#L240-L247) **H/J** 2.1 B 的形态带来两个约束
- [248–276](../../docs/features/official-chat/official-chat-bridge-research.md#L248-L276) **H/J** 2.2 五条取数途径
- [277–290](../../docs/features/official-chat/official-chat-bridge-research.md#L277-L290) **H/J** 2.3 数据怎么从 B 回到壳
- [291–300](../../docs/features/official-chat/official-chat-bridge-research.md#L291-L300) **H/J** 2.4 B 侧风险清单
- [301–312](../../docs/features/official-chat/official-chat-bridge-research.md#L301-L312) **H/J** 2.5 取数边界与站点风险
- [313–314](../../docs/features/official-chat/official-chat-bridge-research.md#L313-L314) **H/J** 3. 方案矩阵：A 侧形态 × B 侧取数
- [315–318](../../docs/features/official-chat/official-chat-bridge-research.md#L315-L318) **H/J** P0 可选兜底：用户自己复制粘贴
- [319–329](../../docs/features/official-chat/official-chat-bridge-research.md#L319-L329) **H/J** P1 纯文本注入（技术验证与可选兜底）
- [330–335](../../docs/features/official-chat/official-chat-bridge-research.md#L330-L335) **H/J** P1′ 图片与附件注入（P1 的变体，同一条通道）
- [336–348](../../docs/features/official-chat/official-chat-bridge-research.md#L336-L348) **H/J** P1\* 原生 mention + host 侧展开（A 侧 `@` 的主路线）
- [349–357](../../docs/features/official-chat/official-chat-bridge-research.md#L349-L357) **H/J** P2 落文件 + `@file`
- [358–372](../../docs/features/official-chat/official-chat-bridge-research.md#L358-L372) **H/J** P3 伪造成 dsh 会话，走内核原生 `@session`（技术备选）
- [373–386](../../docs/features/official-chat/official-chat-bridge-research.md#L373-L386) **H/J** 对比
- [387–388](../../docs/features/official-chat/official-chat-bridge-research.md#L387-L388) **H/J** 4. 交互形态：在工作台直接选择官网对话
- [389–406](../../docs/features/official-chat/official-chat-bridge-research.md#L389-L406) **H/J** 4.1 主流程
- [407–452](../../docs/features/official-chat/official-chat-bridge-research.md#L407-L452) **H/J** 4.1.1 内核侧机制（代码证据，2026-10-19）
- [453–464](../../docs/features/official-chat/official-chat-bridge-research.md#L453-L464) **H/J** 4.2 选择、读取与固定版本
- [465–472](../../docs/features/official-chat/official-chat-bridge-research.md#L465-L472) **H/J** 4.3 壳与插件之间的数据契约
- [473–490](../../docs/features/official-chat/official-chat-bridge-research.md#L473-L490) **H/J** 4.4 发送与失败处理
- [491–496](../../docs/features/official-chat/official-chat-bridge-research.md#L491-L496) **H/J** 4.5 来源与数据流向
- [497–504](../../docs/features/official-chat/official-chat-bridge-research.md#L497-L504) **H/J** 4.6 自动缓存与数据归属
- [505–515](../../docs/features/official-chat/official-chat-bridge-research.md#L505-L515) **H/J** 4.7 尚需解决的工程缺口
- [516–517](../../docs/features/official-chat/official-chat-bridge-research.md#L516-L517) **H/J** 5. 推荐路线
- [518–523](../../docs/features/official-chat/official-chat-bridge-research.md#L518-L523) **H/J** v0：隔离环境验证完整选择链路
- [524–529](../../docs/features/official-chat/official-chat-bridge-research.md#L524-L529) **H/J** v1：一个站点的真实闭环
- [530–537](../../docs/features/official-chat/official-chat-bridge-research.md#L530-L537) **H/J** v2：其他站点与目录搜索
- [538–549](../../docs/features/official-chat/official-chat-bridge-research.md#L538-L549) **H/J** 6. 明确不做的事
- [550–582](../../docs/features/official-chat/official-chat-bridge-research.md#L550-L582) **H/J** 7. 待验证清单（动手前必须实测）
- [583–641](../../docs/features/official-chat/official-chat-bridge-research.md#L583-L641) **H/J** 8. 资料来源

**[docs/features/official-chat/official-chat-current-status.md](../../docs/features/official-chat/official-chat-current-status.md)** · 6,960 B · 62 行

- [1–13](../../docs/features/official-chat/official-chat-current-status.md#L1-L13) **R/P** 已交付入口、用户可见范围。
- [14–21](../../docs/features/official-chat/official-chat-current-status.md#L14-L21) **H/P** MiniMax 侧暂时停用，不能以旧 P4 成功记录判为可用。
- [22–32](../../docs/features/official-chat/official-chat-current-status.md#L22-L32) **E/J** 剩余冷档案资源及跨站身份等验证。
- [33–47](../../docs/features/official-chat/official-chat-current-status.md#L33-L47) **E/J/P** 只读与认证/数据边界、接手顺序。
- [48–62](../../docs/features/official-chat/official-chat-current-status.md#L48-L62) **H** 曾跑的事实和交付边界。

**[docs/features/official-chat/official-chat-development-plan.md](../../docs/features/official-chat/official-chat-development-plan.md)** · 28,670 B · 270 行

- [1–86](../../docs/features/official-chat/official-chat-development-plan.md#L1-L86) **J/H** 范围、先决可行性与模块接线/沟通边界。
- [87–146](../../docs/features/official-chat/official-chat-development-plan.md#L87-L146) **H/E** P0 三验证、P1 冻结数据/状态机；现行测试 [p1-protocol.test.mjs](../../scripts/p1-protocol.test.mjs)。
- [147–193](../../docs/features/official-chat/official-chat-development-plan.md#L147-L193) **H/E** P2 固定输入、P3 落盘保留回收与 P4 真实站点；[p2-protocol.test.mjs](../../scripts/p2-protocol.test.mjs)、[p3-protocol.test.mjs](../../scripts/p3-protocol.test.mjs)，阶段报告不证当前站点可用。
- [194–232](../../docs/features/official-chat/official-chat-development-plan.md#L194-L232) **J/E/P** P5 桌面/诊断、首站验收与真实账户/平台边界。
- [233–270](../../docs/features/official-chat/official-chat-development-plan.md#L233-L270) **J/E/H** 构建、验证/提交节奏、交接责任；历史流程不自动注入。

**[docs/features/official-chat/official-chat-feasibility.md](../../docs/features/official-chat/official-chat-feasibility.md)** · 93,414 B · 381 行

- [1–7](../../docs/features/official-chat/official-chat-feasibility.md#L1-L7) **H/E/J** P0 证据、版本与未验证；不可冒充当前验收。
- [8–13](../../docs/features/official-chat/official-chat-feasibility.md#L8-L13) **H/E/J** 官网对话直接引用 · P0 可行性结论
- [14–26](../../docs/features/official-chat/official-chat-feasibility.md#L14-L26) **H/E/J** 1. 结论摘要
- [27–45](../../docs/features/official-chat/official-chat-feasibility.md#L27-L45) **H/E/J** 2. 环境与版本
- [46–51](../../docs/features/official-chat/official-chat-feasibility.md#L46-L51) **H/E/J** 3. G1：真实工作台内的选择和发送控制
- [52–59](../../docs/features/official-chat/official-chat-feasibility.md#L52-L59) **H/E/J** Q1 异步插入 — **通过**
- [60–66](../../docs/features/official-chat/official-chat-feasibility.md#L60-L66) **H/E/J** Q2 发送门控 — **通过（等待与拒绝都实测到；漏发只出现在被否形态）**
- [67–73](../../docs/features/official-chat/official-chat-feasibility.md#L67-L73) **H/E/J** Q3 插入时机 — **失败（判定为互斥）**
- [74–84](../../docs/features/official-chat/official-chat-feasibility.md#L74-L84) **H/E/J** Q4 失败可见性 — **通过（三类情况可见性完全不同）**
- [85–91](../../docs/features/official-chat/official-chat-feasibility.md#L85-L91) **H/E/J** Q5 失效恢复 — **通过（安全失败 + 可恢复）**
- [92–107](../../docs/features/official-chat/official-chat-feasibility.md#L92-L107) **H/E/J** G1 实际用到的扩展接口
- [108–119](../../docs/features/official-chat/official-chat-feasibility.md#L108-L119) **H/E/J** G1 接口缺口（我们不改内核，只记录最小上游需求）
- [120–123](../../docs/features/official-chat/official-chat-feasibility.md#L120-L123) **H/E/J** 4. G2：异步 JavaScript 结果与首站可读性
- [124–137](../../docs/features/official-chat/official-chat-feasibility.md#L124-L137) **H/E/J** A：异步回程 — **通过（5/5）**
- [138–153](../../docs/features/official-chat/official-chat-feasibility.md#L138-L153) **H/E/J** B：首站只读探测 — **部分通过（探测执行完毕，取数结论未成立）**
- [154–177](../../docs/features/official-chat/official-chat-feasibility.md#L154-L177) **H/E/J** 5. G3：官网窗口未打开时仍可读取
- [178–187](../../docs/features/official-chat/official-chat-feasibility.md#L178-L187) **H/E/J** 判定口径：G3 验的是「读取上下文机制」，不是「登录态下的取数」
- [188–191](../../docs/features/official-chat/official-chat-feasibility.md#L188-L191) **H/E/J** 顺带印证了一条判据边界
- [192–211](../../docs/features/official-chat/official-chat-feasibility.md#L192-L211) **H/E/J** 6. 裁定与理由
- [212–264](../../docs/features/official-chat/official-chat-feasibility.md#L212-L264) **H/E/J** 7. 文档与实测的出入
- [265–266](../../docs/features/official-chat/official-chat-feasibility.md#L265-L266) **H/E/J** 8. 本轮没有验证的
- [267–279](../../docs/features/official-chat/official-chat-feasibility.md#L267-L279) **H/E/J** G1（10 项）
- [280–289](../../docs/features/official-chat/official-chat-feasibility.md#L280-L289) **H/E/J** G2（5 项）
- [290–299](../../docs/features/official-chat/official-chat-feasibility.md#L290-L299) **H/E/J** G3（4 项）
- [300–316](../../docs/features/official-chat/official-chat-feasibility.md#L300-L316) **H/E/J** 其他（2 项）
- [317–326](../../docs/features/official-chat/official-chat-feasibility.md#L317-L326) **H/E/J** 本轮自身的判定口径说明（不是「未验证」，但必须记下来）
- [327–334](../../docs/features/official-chat/official-chat-feasibility.md#L327-L334) **H/E/J** 9. 是否可以继续
- [335–355](../../docs/features/official-chat/official-chat-feasibility.md#L335-L355) **H/E/J** 继续的先决条件
- [356–381](../../docs/features/official-chat/official-chat-feasibility.md#L356-L381) **H/E/J** 10. 证据与脱敏

**[docs/features/official-chat/official-chat-p1-protocol.md](../../docs/features/official-chat/official-chat-p1-protocol.md)** · 63,041 B · 299 行

- [1–26](../../docs/features/official-chat/official-chat-p1-protocol.md#L1-L26) **H/E** 状态/版本线：声明一致性由 [invariants §协议版本](../../scripts/check-invariants.mjs#L266) 检查；过往变更保留。
- [27–39](../../docs/features/official-chat/official-chat-p1-protocol.md#L27-L39) **J/E** 站点/壳/快照边界。
- [40–69](../../docs/features/official-chat/official-chat-p1-protocol.md#L40-L69) **R/E** 固定快照、目录独立缓存、正规化摘要；[protocol.rs](../../src-tauri/src/official_chat/protocol.rs)，[p1-protocol.test.mjs](../../scripts/p1-protocol.test.mjs)。
- [70–144](../../docs/features/official-chat/official-chat-p1-protocol.md#L70-L144) **E** 单 id、派生状态、状态门控、缺失必拒、保留期、身份≠内容去重；协议夹具只证明已断言项。
- [145–188](../../docs/features/official-chat/official-chat-p1-protocol.md#L145-L188) **R/E** 稳定错误码闭集、预算失败面与备注；[p1-protocol.test.mjs](../../scripts/p1-protocol.test.mjs)。
- [189–228](../../docs/features/official-chat/official-chat-p1-protocol.md#L189-L228) **R/E/J** 工程预算/清理，拒绝把参数当站点限制；主动回收验证时钟/活引用。
- [229–260](../../docs/features/official-chat/official-chat-p1-protocol.md#L229-L260) **R/E** exact route/命名、跨语言 fixture/版本要求；[invariants §33](../../scripts/check-invariants.mjs#L4082)。
- [261–299](../../docs/features/official-chat/official-chat-p1-protocol.md#L261-L299) **J/E/H** 非范围、硬验收、待拍板；不将当前测试存在推为已满足下游。

**[docs/features/official-chat/official-chat-p2-protocol.md](../../docs/features/official-chat/official-chat-p2-protocol.md)** · 31,959 B · 195 行

- [1–17](../../docs/features/official-chat/official-chat-p2-protocol.md#L1-L17) **H/E** 版本前言 [invariants §协议版本](../../scripts/check-invariants.mjs#L266)；目标是识别/提示，不做正文合并。
- [18–41](../../docs/features/official-chat/official-chat-p2-protocol.md#L18-L41) **R/E** 正文重复键、组标识、成员/顺序；[p2-protocol.test.mjs](../../scripts/p2-protocol.test.mjs)。
- [42–87](../../docs/features/official-chat/official-chat-p2-protocol.md#L42-L87) **E/R** 通道、duplicates DTO 与失败面；[p2-protocol.test.mjs](../../scripts/p2-protocol.test.mjs)。
- [88–156](../../docs/features/official-chat/official-chat-p2-protocol.md#L88-L156) **E/J/P** 提示出现条件/约束/禁止行为及预算预检；可机检出现与不泄露，UX 手法非机械。
- [157–195](../../docs/features/official-chat/official-chat-p2-protocol.md#L157-L195) **E/J/H** tester 验收、非范围、P1 兼容、悬项与缺口。

**[docs/features/official-chat/official-chat-p2-research.md](../../docs/features/official-chat/official-chat-p2-research.md)** · 15,205 B · 135 行

- [1–28](../../docs/features/official-chat/official-chat-p2-research.md#L1-L28) **H/J** 调研来源、结论、重复正文与来源语义。
- [29–91](../../docs/features/official-chat/official-chat-p2-research.md#L29-L91) **H** 版本限定的事实和缺失能力，不外推。
- [92–114](../../docs/features/official-chat/official-chat-p2-research.md#L92-L114) **E/J** 候选判据与 PM 裁定，相比现役 [p2-protocol.test.mjs](../../scripts/p2-protocol.test.mjs) 是提案不是验收。
- [115–135](../../docs/features/official-chat/official-chat-p2-research.md#L115-L135) **J/H** 条件、未知和载体归属留档。

**[docs/features/official-chat/official-chat-p3-protocol.md](../../docs/features/official-chat/official-chat-p3-protocol.md)** · 75,851 B · 558 行

- [1–10](../../docs/features/official-chat/official-chat-p3-protocol.md#L1-L10) **H/E** 冻结/修订记录、版本一致性 [invariants §协议版本](../../scripts/check-invariants.mjs#L266)。
- [11–40](../../docs/features/official-chat/official-chat-p3-protocol.md#L11-L40) **J** 适用范围、与 P1/P2 关系。
- [41–114](../../docs/features/official-chat/official-chat-p3-protocol.md#L41-L114) **R/E** 存储族、索引含义、临时文件、refs 与单调 seq 水位。
- [115–168](../../docs/features/official-chat/official-chat-p3-protocol.md#L115-L168) **E** 原子发布、rename 发布点、崩溃残留清理；[p3-protocol.test.mjs](../../scripts/p3-protocol.test.mjs)。
- [169–285](../../docs/features/official-chat/official-chat-p3-protocol.md#L169-L285) **E/J** refs 释放、可判定边界/降级、跨文件提交序（不宣称事务）。
- [286–429](../../docs/features/official-chat/official-chat-p3-protocol.md#L286-L429) **E** 保护权限与降级、账户由服务端推导、缓存预算与淘汰；要有目标账号/失败路径反例，不把占用表当授权。
- [430–474](../../docs/features/official-chat/official-chat-p3-protocol.md#L430-L474) **R/E/H** 常量、验收判据及产物顺序；[p3-protocol.test.mjs](../../scripts/p3-protocol.test.mjs)。
- [475–558](../../docs/features/official-chat/official-chat-p3-protocol.md#L475-L558) **J/H** 非目标、上游缺引用移除信号、已登记/待裁缺口与版本变更留档。

**[docs/features/official-chat/official-chat-p4-protocol.md](../../docs/features/official-chat/official-chat-p4-protocol.md)** · 334,585 B · 859 行

- [1–15](../../docs/features/official-chat/official-chat-p4-protocol.md#L1-L15) **H/E** 版本线和后续订正；[invariants §协议版本](../../scripts/check-invariants.mjs#L266)，不是站点能力证明。
- [16–138](../../docs/features/official-chat/official-chat-p4-protocol.md#L16-L138) **J/E** 登录态归属/范围；三区分形态按平台、页内求值权与排他依据，不把历史可行方案当通用规则。
- [139–229](../../docs/features/official-chat/official-chat-p4-protocol.md#L139-L229) **E/R** CDP 两面、形态对应脚本/回程、结构与目录白名单、凭据不越界；源码判据 [check-official-chat-p4-return.mjs](../../scripts/check-official-chat-p4-return.mjs)、[check-official-chat-p4-shape.mjs](../../scripts/check-official-chat-p4-shape.mjs)。
- [230–261](../../docs/features/official-chat/official-chat-p4-protocol.md#L230-L261) **E/J/H** 站点发起请求、壳不单独向站点发请求、凭据不出档案；[check-official-chat-p4-credential.mjs](../../scripts/check-official-chat-p4-credential.mjs)；外部网络证据不等于代码 gate。
- [262–526](../../docs/features/official-chat/official-chat-p4-protocol.md#L262-L526) **E/R/H** 外部端点/参数/响应/字段面、目录和正文生命周期、冷档案、新鲜度、三站扩面；视为外部契约与版本证据，不复制端点/样本；[session_body.rs](../../src-tauri/src/official_chat/session_body.rs)、[check-official-chat-p4-body-timing.mjs](../../scripts/check-official-chat-p4-body-timing.mjs)。
- [527–572](../../docs/features/official-chat/official-chat-p4-protocol.md#L527-L572) **E/J/R** 现有回环桥、路由硬约束、壳才有求值、账户身份独立；[check-official-chat-p4-route.mjs](../../scripts/check-official-chat-p4-route.mjs)、[account_contract.rs](../../src-tauri/src/official_chat/account_contract.rs)。
- [573–596](../../docs/features/official-chat/official-chat-p4-protocol.md#L573-L596) **E/R/P** 错误闭集、站内原码不翻义/分离通道错误；[check-official-chat-p4-errors.mjs](../../scripts/check-official-chat-p4-errors.mjs)、[check-official-chat-p4-codes.mjs](../../scripts/check-official-chat-p4-codes.mjs)。
- [597–635](../../docs/features/official-chat/official-chat-p4-protocol.md#L597-L635) **E/J** 零残留、零凭据落盘/外传、只读；[check-official-chat-p4-trace.mjs](../../scripts/check-official-chat-p4-trace.mjs) 是局部形状判据，仍需实机证据。
- [636–762](../../docs/features/official-chat/official-chat-p4-protocol.md#L636-L762) **E/H** 生产/探针隔离、证据订正与真实站点条件；[invariants §30–31](../../scripts/check-invariants.mjs#L3791)；不复跑其中需要真实凭据的取证。
- [763–802](../../docs/features/official-chat/official-chat-p4-protocol.md#L763-L802) **H/J** 现有缺口登记；状态可能被后续 current-status 覆盖，不能当未启用功能说明。
- [803–825](../../docs/features/official-chat/official-chat-p4-protocol.md#L803-L825) **E/H** 11 条判据与登记（源面/接线/时序/字段/禁项），[check-official-chat-p4-wiring.mjs](../../scripts/check-official-chat-p4-wiring.mjs) 等；精确覆盖与反向验证未复跑。
- [826–859](../../docs/features/official-chat/official-chat-p4-protocol.md#L826-L859) **H** 逐版裁定和旧口径保留，不作注入指令。

**[docs/features/official-chat/official-chat-progress.md](../../docs/features/official-chat/official-chat-progress.md)** · 998,435 B · 4347 行

- [1–7](../../docs/features/official-chat/official-chat-progress.md#L1-L7) **H** 追加式台账；旧裁决可能被后记推翻，现状看专题，未逐项复证历史表/回执。
- [8–15](../../docs/features/official-chat/official-chat-progress.md#L8-L15) **H** 官网对话直接引用 · 阶段进度记录
- [16–28](../../docs/features/official-chat/official-chat-progress.md#L16-L28) **H** 历史阶段总表
- [29–244](../../docs/features/official-chat/official-chat-progress.md#L29-L244) **H** P0 事实记录
- [245–403](../../docs/features/official-chat/official-chat-progress.md#L245-L403) **H** P1 冻结、exact route、保留与夹具对账。
- [404–629](../../docs/features/official-chat/official-chat-progress.md#L404-L629) **H** P2 调研、上游改动撤回、协议和判据逐轮收敛。
- [630–1145](../../docs/features/official-chat/official-chat-progress.md#L630-L1145) **H** P2 独立复跑、重复提示、预算和事件门禁、压力假红/假绿。
- [1146–1505](../../docs/features/official-chat/official-chat-progress.md#L1146-L1505) **H** P3 保护、隔离、占用、预算、负向验证和 P4 前置。
- [1506–2244](../../docs/features/official-chat/official-chat-progress.md#L1506-L2244) **H** P4 接线、隔离和旧探针裁决，部分结论被后续推翻。
- [2245–2875](../../docs/features/official-chat/official-chat-progress.md#L2245-L2875) **H** P4 字段/错误码取证、版次冻结、形态和回程争议。
- [2876–2981](../../docs/features/official-chat/official-chat-progress.md#L2876-L2981) **H** 正文预算和错误回传。
- [2982–3120](../../docs/features/official-chat/official-chat-progress.md#L2982-L3120) **H** 交接表的历次取证、版本、进度；未逐项复证。
- [3121–3631](../../docs/features/official-chat/official-chat-progress.md#L3121-L3631) **H** 错误提示、三站范围、冷档案、新鲜度、正文分隔与订正。
- [3632–3664](../../docs/features/official-chat/official-chat-progress.md#L3632-L3664) **H** 2026-10-22 · macOS「官网引用」不可用 —— 一手验证小节（本节只追加、不回改历史节）
- [3665–3736](../../docs/features/official-chat/official-chat-progress.md#L3665-L3736) **H** 2026-10-22 20:0x–20:3x · **✅ 实测推翻「macOS 侧无通路」这条裁决**（路线 B 在 macOS 上**完整成立且可落地**：页内求值 ＋ 异步回传 ＋ 同源 fetch ＋ 按站点契约构造的认证头 ⇒ **
- [3737–3797](../../docs/features/official-chat/official-chat-progress.md#L3737-L3797) **H** 2026-10-22 22:0x–22:2x · ✅ 路线 B 在 macOS 上**落地**（生产实现）—— 目录那条链 ＋ 正文那条链**都跑通了**
- [3798–3845](../../docs/features/official-chat/official-chat-progress.md#L3798-L3845) **H** 2026-10-22 22:3x–22:5x · ✅ **生产入口**在 macOS 上跑通 —— 探针新增 S12–S17（插件真正调的那两个函数）
- [3846–3886](../../docs/features/official-chat/official-chat-progress.md#L3846-L3886) **H** 2026-10-23 03:0x–03:2x · ✅ **「来源站」二级菜单在本机恢复生效** —— 根因是**内嵌资源没重新生成**，不是功能没做
- [3887–3934](../../docs/features/official-chat/official-chat-progress.md#L3887-L3934) **H** 2026-10-23 03:3x–03:5x · 🔍 **MiniMax 路线 B 的认证契约实测** —— 结论：**它要签名**，而签名**读不出来**
- [3935–3978](../../docs/features/official-chat/official-chat-progress.md#L3935-L3978) **H** 2026-10-23 03:5x–04:2x · 📝 **「所有站点混列」的落地撞了两条既有约定** —— 实现已撤，等 izzy 拍板
- [3979–4050](../../docs/features/official-chat/official-chat-progress.md#L3979-L4050) **H** 2026-10-23 08:0x–09:0x · ✅ **izzy 拍板落地：「不要切站」** —— `@` 菜单直接选站、`/` 带出**那个站**的会话（客户端侧已改完并全绿）｜ ⚠️ **顺带订正上一节的一个查找错误**：MiniMa
- [4051–4098](../../docs/features/official-chat/official-chat-progress.md#L4051-L4098) **H** 2026-10-23 09:0x–10:0x · 🔬 **MiniMax 与 ChatGPT 的路线 B 契约都测出来了** —— ChatGPT 是「**两步式**」（cookie 取 token ＋ `Bearer` 调数据）；Min
- [4099–4137](../../docs/features/official-chat/official-chat-progress.md#L4099-L4137) **H** 2026-10-23 10:2x–10:4x · ✅ **「隐藏取数窗能不能驱动 MiniMax」—— 能**（推翻上一轮 contract 探针 r5 的旧读数）⇒ MiniMax 路线 B 只剩**一个**口径待裁
- [4138–4198](../../docs/features/official-chat/official-chat-progress.md#L4138-L4198) **H** 2026-10-23 10:5x–11:1x · ⚖️ **izzy 三格裁定**（macOS 形态 ＋ MiniMax 口径 ＋ push 时机）｜ 🔍 **只读核查挖出一条硬事实：协议正文与实现已经不一致，且形态 B 的回程带着 P0
- [4199–4276](../../docs/features/official-chat/official-chat-progress.md#L4199-L4276) **H** 2026-10-23 11:0x–12:0x · ✅ **ChatGPT 路线 B 生产适配落地并真机跑通** ｜ ✅ **MiniMax 生产级页内脚本 ＋ 端到端探针交出（残留归零，实测成立）** ｜ 📝 **协议 P4 升 v0.2
- [4277–4334](../../docs/features/official-chat/official-chat-progress.md#L4277-L4334) **H** 2026-10-23 12:0x–12:2x · ✅ **判据按形态分收口**（归属层落地 ＋ 形态 A 覆盖守卫 ＋ 两道钉子）｜ ✅ **「正在等官网响应」可感知提示** ｜ 🐛 **两处门禁问题自己修**（rustfmt 漏项 ＋
- [4335–4347](../../docs/features/official-chat/official-chat-progress.md#L4335-L4347) **H** 2026-10-23 · 基于 v0.5.9 的剩余开发与文档核对

### features/side-chat

**[docs/features/side-chat/acceptance-2026-12-01.md](../../docs/features/side-chat/acceptance-2026-12-01.md)** · 6,140 B · 80 行

- [1–4](../../docs/features/side-chat/acceptance-2026-12-01.md#L1-L4) **H/E/P** A10–A12 实机尝试，窗口表丢失和未验不可算通过。
- [5–12](../../docs/features/side-chat/acceptance-2026-12-01.md#L5-L12) **H/E/P** 1. 本轮目标
- [13–14](../../docs/features/side-chat/acceptance-2026-12-01.md#L13-L14) **H/E/P** 2. 已跑通的链路
- [15–20](../../docs/features/side-chat/acceptance-2026-12-01.md#L15-L20) **H/E/P** 2.1 隔离壳与真实内核
- [21–32](../../docs/features/side-chat/acceptance-2026-12-01.md#L21-L32) **H/E/P** 2.2 `install_kernel` 在 Node 26 上失败
- [33–45](../../docs/features/side-chat/acceptance-2026-12-01.md#L33-L45) **H/E/P** 2.3 只读种入已安装内核，绕过安装探针
- [46–59](../../docs/features/side-chat/acceptance-2026-12-01.md#L46-L59) **H/E/P** 3. 阻塞点：内嵌 WebDriver 丢失窗口表
- [60–69](../../docs/features/side-chat/acceptance-2026-12-01.md#L60-L69) **H/E/P** 4. 未完成项
- [70–80](../../docs/features/side-chat/acceptance-2026-12-01.md#L70-L80) **H/E/P** 5. 复现与后续路径

**[docs/features/side-chat/design.md](../../docs/features/side-chat/design.md)** · 29,206 B · 146 行

- [1–44](../../docs/features/side-chat/design.md#L1-L44) **J/P** 功能与首版范围；交互分镜、用户预期、关闭行为。
- [45–88](../../docs/features/side-chat/design.md#L45-L88) **R/E/J** 会话与上下文/模型所有权、产物/授权、工具回传；可用假内核断言不写主会话。
- [89–121](../../docs/features/side-chat/design.md#L89-L121) **E/H** 已核接入与闸门；[side-chat-p0-probe.mjs](../../scripts/side-chat-p0-probe.mjs)、[side-chat-p0-probe.test.mjs](../../scripts/side-chat-p0-probe.test.mjs)，探针能力不等于 UI 一整条链。
- [122–146](../../docs/features/side-chat/design.md#L122-L146) **E/P/H** 验收矩阵、复核状态；A10–A12 查独立真实窗口记录。

**[docs/features/side-chat/p0-findings.md](../../docs/features/side-chat/p0-findings.md)** · 10,200 B · 93 行

- [1–5](../../docs/features/side-chat/p0-findings.md#L1-L5) **H/E/J** 首轮阻断与后续源码/P0′ 实跑；不可混写。
- [6–14](../../docs/features/side-chat/p0-findings.md#L6-L14) **H/E/J** 1. 首轮 P0 探针与方法（2026-11-30，历史）
- [15–32](../../docs/features/side-chat/p0-findings.md#L15-L32) **H/E/J** 2. 首轮 P0 历史读数（2026-11-30，仅作背景）
- [33–42](../../docs/features/side-chat/p0-findings.md#L33-L42) **H/E/J** 3. 结论：三个阻断项
- [43–49](../../docs/features/side-chat/p0-findings.md#L43-L49) **H/E/J** 4. 为什么不能绕
- [50–57](../../docs/features/side-chat/p0-findings.md#L50-L57) **H/E/J** 5. 可选方案（需产品决策）
- [58–66](../../docs/features/side-chat/p0-findings.md#L58-L66) **H/E/J** 6. 内核升级后怎么重跑
- [67–78](../../docs/features/side-chat/p0-findings.md#L67-L78) **H/E/J** 7. 复核（2026-12-01，源码核对，未实跑）
- [79–93](../../docs/features/side-chat/p0-findings.md#L79-L93) **H/E/J** 8. P0′ 补充探针实跑（2026-12-01，S2 版全绿通过）

**[docs/features/side-chat/review-2026-12-01-r2.md](../../docs/features/side-chat/review-2026-12-01-r2.md)** · 21,037 B · 232 行

- [1–4](../../docs/features/side-chat/review-2026-12-01-r2.md#L1-L4) **H/E/J** 二轮的已修/剩余/文档/后置修复；不是现时缺陷清单。
- [5–18](../../docs/features/side-chat/review-2026-12-01-r2.md#L5-L18) **H/E/J** 1. 结论
- [19–37](../../docs/features/side-chat/review-2026-12-01-r2.md#L19-L37) **H/E/J** 2. 已确认修复
- [38–39](../../docs/features/side-chat/review-2026-12-01-r2.md#L38-L39) **H/E/J** 3. 剩余问题
- [40–60](../../docs/features/side-chat/review-2026-12-01-r2.md#L40-L60) **H/E/J** 3.1 高危：身份校验没有要求 `origin === 'side'`
- [61–81](../../docs/features/side-chat/review-2026-12-01-r2.md#L61-L81) **H/E/J** 3.2 中高：`promoting` 与 `archived` 的处理顺序会丢失转正恢复
- [82–92](../../docs/features/side-chat/review-2026-12-01-r2.md#L82-L92) **H/E/J** 3.3 中高：孤儿恢复会拾取 seeded 的 side fork
- [93–99](../../docs/features/side-chat/review-2026-12-01-r2.md#L93-L99) **H/E/J** 3.4 中：`discarded` / `promoting` / 正式会话缺失的边界
- [100–105](../../docs/features/side-chat/review-2026-12-01-r2.md#L100-L105) **H/E/J** 3.5 中：侧聊创建使用 profile 默认模型，而不是用户已选模型
- [106–114](../../docs/features/side-chat/review-2026-12-01-r2.md#L106-L114) **H/E/J** 3.6 中：无工作区时回退到 `process.cwd()` 并创建目录
- [115–124](../../docs/features/side-chat/review-2026-12-01-r2.md#L115-L124) **H/E/J** 3.7 中：`send` 没有执行 8/24/32 KiB 上限
- [125–134](../../docs/features/side-chat/review-2026-12-01-r2.md#L125-L134) **H/E/J** 3.8 中：客户端在已知转正失败时停在 `promoting`
- [135–140](../../docs/features/side-chat/review-2026-12-01-r2.md#L135-L140) **H/E/J** 3.9 中：`registry` 的 `clear` 仍暴露在生产路由
- [141–152](../../docs/features/side-chat/review-2026-12-01-r2.md#L141-L152) **H/E/J** 3.10 低/中：「前往模型设置」的直达路径可能不可达
- [153–156](../../docs/features/side-chat/review-2026-12-01-r2.md#L153-L156) **H/E/J** 3.11 低：事件投影的 assistant 替换未过滤
- [157–168](../../docs/features/side-chat/review-2026-12-01-r2.md#L157-L168) **H/E/J** 3.12 探针覆盖仍有缺口
- [169–182](../../docs/features/side-chat/review-2026-12-01-r2.md#L169-L182) **H/E/J** 4. 文档准确性
- [183–193](../../docs/features/side-chat/review-2026-12-01-r2.md#L183-L193) **H/E/J** 5. 验证记录
- [194–206](../../docs/features/side-chat/review-2026-12-01-r2.md#L194-L206) **H/E/J** 6. 建议
- [207–210](../../docs/features/side-chat/review-2026-12-01-r2.md#L207-L210) **H/E/J** 7. 复核边界
- [211–232](../../docs/features/side-chat/review-2026-12-01-r2.md#L211-L232) **H/E/J** 8. 修复记录（复核后）

**[docs/features/side-chat/review-2026-12-01-r3.md](../../docs/features/side-chat/review-2026-12-01-r3.md)** · 7,421 B · 118 行

- [1–4](../../docs/features/side-chat/review-2026-12-01-r3.md#L1-L4) **H/E/J** 三轮发现、证据与后置修复，保留时点。
- [5–17](../../docs/features/side-chat/review-2026-12-01-r3.md#L5-L17) **H/E/J** 1. 结论
- [18–19](../../docs/features/side-chat/review-2026-12-01-r3.md#L18-L19) **H/E/J** 2. 发现
- [20–42](../../docs/features/side-chat/review-2026-12-01-r3.md#L20-L42) **H/E/J** 2.1 中高：无工作区从“未归类”改成“直接报错”，与 design.md 冲突
- [43–58](../../docs/features/side-chat/review-2026-12-01-r3.md#L43-L58) **H/E/J** 2.2 中：2 KiB 引用包装余量不是通用上限
- [59–62](../../docs/features/side-chat/review-2026-12-01-r3.md#L59-L62) **H/E/J** 2.3 文档 56/58 KiB 口径
- [63–68](../../docs/features/side-chat/review-2026-12-01-r3.md#L63-L68) **H/E/J** 2.4 低：`already-formal` 解卡后转正确认框可能仍开着
- [69–80](../../docs/features/side-chat/review-2026-12-01-r3.md#L69-L80) **H/E/J** 2.5 低：`persistParentState` 的错误可能被旧错误遮住
- [81–84](../../docs/features/side-chat/review-2026-12-01-r3.md#L81-L84) **H/E/J** 2.6 低：客户端/host 的 58 KiB 常量各写一份
- [85–96](../../docs/features/side-chat/review-2026-12-01-r3.md#L85-L96) **H/E/J** 3. 验证
- [97–106](../../docs/features/side-chat/review-2026-12-01-r3.md#L97-L106) **H/E/J** 4. 建议
- [107–118](../../docs/features/side-chat/review-2026-12-01-r3.md#L107-L118) **H/E/J** 5. 修复记录（复核后）

**[docs/features/side-chat/review-2026-12-01.md](../../docs/features/side-chat/review-2026-12-01.md)** · 16,148 B · 188 行

- [1–6](../../docs/features/side-chat/review-2026-12-01.md#L1-L6) **H/E/J** 首轮发现、UI 边界、探针与文档偏差，保留时点。
- [7–31](../../docs/features/side-chat/review-2026-12-01.md#L7-L31) **H/E/J** 1. 结论
- [32–33](../../docs/features/side-chat/review-2026-12-01.md#L32-L33) **H/E/J** 2. 高优先级问题
- [34–54](../../docs/features/side-chat/review-2026-12-01.md#L34-L54) **H/E/J** 2.1 `promote` / `bindParent` / `discard` 缺少侧聊身份校验（高）
- [55–70](../../docs/features/side-chat/review-2026-12-01.md#L55-L70) **H/E/J** 2.2 临时侧聊没有从工作台正式列表过滤（高）
- [71–80](../../docs/features/side-chat/review-2026-12-01.md#L71-L80) **H/E/J** 2.3 转正没有限定「最近一次完成的轮次」，也不拒绝运行中会话（高）
- [81–90](../../docs/features/side-chat/review-2026-12-01.md#L81-L90) **H/E/J** 2.4 未知结果禁止盲目重发未实现（中高）
- [91–101](../../docs/features/side-chat/review-2026-12-01.md#L91-L101) **H/E/J** 2.5 草稿与引用没有跨重启恢复（中高）
- [102–111](../../docs/features/side-chat/review-2026-12-01.md#L102-L111) **H/E/J** 2.6 登记表丢失后的回查不是 design.md 写的「原生谱系」（中高）
- [112–121](../../docs/features/side-chat/review-2026-12-01.md#L112-L121) **H/E/J** 2.7 `selectModel` 与发送没有真正串行（中）
- [122–136](../../docs/features/side-chat/review-2026-12-01.md#L122-L136) **H/E/J** 3. UI 与交互缺口
- [137–147](../../docs/features/side-chat/review-2026-12-01.md#L137-L147) **H/E/J** 4. 探针复核
- [148–166](../../docs/features/side-chat/review-2026-12-01.md#L148-L166) **H/E/J** 5. 文档与实现不一致（需同步）
- [167–175](../../docs/features/side-chat/review-2026-12-01.md#L167-L175) **H/E/J** 6. 值得保留的部分
- [176–185](../../docs/features/side-chat/review-2026-12-01.md#L176-L185) **H/E/J** 7. 建议的下一步
- [186–188](../../docs/features/side-chat/review-2026-12-01.md#L186-L188) **H/E/J** 8. 复核边界

### features/subscription

**[docs/features/subscription/local-usage-sources.md](../../docs/features/subscription/local-usage-sources.md)** · 17,112 B · 106 行

- [1–4](../../docs/features/subscription/local-usage-sources.md#L1-L4) **J/P** 用途和范围。
- [5–12](../../docs/features/subscription/local-usage-sources.md#L5-L12) **E/R/P** Codex 显式许可、只读且账号/过期不明拒绝；许可按壳，UI 同步；共享 helper 及条件页签索引快照；网站认证独立，[subscription_codex.rs](../../src-tauri/src/usage/subscription_codex.rs)。
- [13–26](../../docs/features/subscription/local-usage-sources.md#L13-L26) **E/P** 三来源单选/默认/可见、Orca 索引例外、旧布尔迁移、后端偏好唯一真值、失败回退重扫；字体对比、独立时间范围与刷新时间为产品合同。
- [27–32](../../docs/features/subscription/local-usage-sources.md#L27-L32) **R/E/P** 账目三种 token 总量/缓存口径，不能统一套公式；[mod.rs](../../src-tauri/src/usage/external/mod.rs)。
- [33–50](../../docs/features/subscription/local-usage-sources.md#L33-L50) **H/P** 本机核对/外部版本和 agent 分布；产品边界：本壳另起实例不在 MiniMax 统计库。
- [51–60](../../docs/features/subscription/local-usage-sources.md#L51-L60) **E/H/P** Orca 两账、UUID 任一命中整会话归 Orca，无法关联不猜、stale 保留上一值、大小+mtime；本机读数保留历史，不作为 fixture；[orca.rs](../../src-tauri/src/usage/external/orca.rs)。
- [61–73](../../docs/features/subscription/local-usage-sources.md#L61-L73) **E/P** 覆盖四态与芯片只显示有数据、来源目录与相对路径拒绝、精确才计合计；可测试的契约不等于应删用户提示。
- [74–91](../../docs/features/subscription/local-usage-sources.md#L74-L91) **E/R** Codex 压缩与普通去重、失败下轮重扫；90s+同日+上轮完整才命中、外部与概览隔离；各来源增量与强刷；[codex.rs](../../src-tauri/src/usage/external/codex.rs)。
- [92–95](../../docs/features/subscription/local-usage-sources.md#L92-L95) **E/H** 历史时区/Windows 规则限制、没落盘 offset 必须重读、attribution v1–v3 局部日桶回填；[attribution.rs](../../src-tauri/src/usage/attribution.rs)、[localtime.rs](../../src-tauri/src/shell/localtime.rs)；缺系统时区边界全集。
- [96–101](../../docs/features/subscription/local-usage-sources.md#L96-L101) **E/R** MiniMax 按 session/turn 回补显式缺值，不猜、不扫全表；[minimax.rs](../../src-tauri/src/usage/external/minimax.rs)。
- [102–106](../../docs/features/subscription/local-usage-sources.md#L102-L106) **R/E/H** 缓存诊断字段、上游原始响应与 key/请求头关联，[analyze-prompt-cache.test.mjs](../../scripts/analyze-prompt-cache.test.mjs) 是工具测试，不是上游请求保证。

**[docs/features/subscription/subscription-usage-design.md](../../docs/features/subscription/subscription-usage-design.md)** · 61,122 B · 861 行

- [1–92](../../docs/features/subscription/subscription-usage-design.md#L1-L92) **H/J/P** 历史状态、外部接口可用性和产品边界；测得的额度不当生产保证。
- [93–479](../../docs/features/subscription/subscription-usage-design.md#L93-L479) **R/E/H** 术语、各云端接口 DTO、预算和限制；站点契约需版本核验。
- [480–546](../../docs/features/subscription/subscription-usage-design.md#L480-L546) **J/E/P** 分认证与用户许可、凭据最小读取/生命周期；[subscription.rs](../../src-tauri/src/usage/subscription.rs)；假凭据测试不可替代授权边界。
- [547–763](../../docs/features/subscription/subscription-usage-design.md#L547-L763) **R/E/P** Rust/UI 整合、缓存与异常、界面交互/隐私；[subscription.js](../../ui/src/subscription/subscription.js)。
- [764–861](../../docs/features/subscription/subscription-usage-design.md#L764-L861) **H/J/E** 分期与分别可验的步骤、风险、非范围；实机数据读数留待历史。

## 未逐字覆盖的超长行

以下行由读取工具截于 2,000 字符，不推断其尾部。未访问项目目录外日志、浏览器档案、真实凭据或账本。

- [docs/architecture/architecture.md](../../docs/architecture/architecture.md): [22](../../docs/architecture/architecture.md#L22)、[38](../../docs/architecture/architecture.md#L38)、[313](../../docs/architecture/architecture.md#L313)、[326](../../docs/architecture/architecture.md#L326)
- [docs/features/official-chat/official-chat-p1-protocol.md](../../docs/features/official-chat/official-chat-p1-protocol.md): [4](../../docs/features/official-chat/official-chat-p1-protocol.md#L4)、[180](../../docs/features/official-chat/official-chat-p1-protocol.md#L180)
- [docs/features/official-chat/official-chat-p3-protocol.md](../../docs/features/official-chat/official-chat-p3-protocol.md): [3](../../docs/features/official-chat/official-chat-p3-protocol.md#L3)
- [docs/features/official-chat/official-chat-p4-protocol.md](../../docs/features/official-chat/official-chat-p4-protocol.md): [7](../../docs/features/official-chat/official-chat-p4-protocol.md#L7)、[8](../../docs/features/official-chat/official-chat-p4-protocol.md#L8)、[373](../../docs/features/official-chat/official-chat-p4-protocol.md#L373)、[806](../../docs/features/official-chat/official-chat-p4-protocol.md#L806)、[815](../../docs/features/official-chat/official-chat-p4-protocol.md#L815)、[830](../../docs/features/official-chat/official-chat-p4-protocol.md#L830)、[838](../../docs/features/official-chat/official-chat-p4-protocol.md#L838)、[841](../../docs/features/official-chat/official-chat-p4-protocol.md#L841)、[852](../../docs/features/official-chat/official-chat-p4-protocol.md#L852)、[853](../../docs/features/official-chat/official-chat-p4-protocol.md#L853)
- [docs/features/official-chat/official-chat-progress.md](../../docs/features/official-chat/official-chat-progress.md): [23](../../docs/features/official-chat/official-chat-progress.md#L23)、[24](../../docs/features/official-chat/official-chat-progress.md#L24)、[3029](../../docs/features/official-chat/official-chat-progress.md#L3029)、[3042](../../docs/features/official-chat/official-chat-progress.md#L3042)、[3044](../../docs/features/official-chat/official-chat-progress.md#L3044)、[3046](../../docs/features/official-chat/official-chat-progress.md#L3046)、[3062](../../docs/features/official-chat/official-chat-progress.md#L3062)、[3066](../../docs/features/official-chat/official-chat-progress.md#L3066)、[3068](../../docs/features/official-chat/official-chat-progress.md#L3068)、[3094](../../docs/features/official-chat/official-chat-progress.md#L3094)、[3098](../../docs/features/official-chat/official-chat-progress.md#L3098)、[3100](../../docs/features/official-chat/official-chat-progress.md#L3100)、[3102](../../docs/features/official-chat/official-chat-progress.md#L3102)、[3104](../../docs/features/official-chat/official-chat-progress.md#L3104)、[3106](../../docs/features/official-chat/official-chat-progress.md#L3106)、[3108](../../docs/features/official-chat/official-chat-progress.md#L3108)、[3112](../../docs/features/official-chat/official-chat-progress.md#L3112)、[3114](../../docs/features/official-chat/official-chat-progress.md#L3114)、[3116](../../docs/features/official-chat/official-chat-progress.md#L3116)、[3117](../../docs/features/official-chat/official-chat-progress.md#L3117)
