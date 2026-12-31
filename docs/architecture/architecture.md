# dsh-xlink 架构

桌面壳的模块布局、数据流与数据目录约定。约定性约束（必须照做）见 [AGENTS.md](../../AGENTS.md)。

多内核数据目录与扩展管理的设计稿见 [dsh-xlink 多内核数据目录与扩展管理设计](multi-kernel/dsh-xlink-multi-kernel-design.md)，对应的实施顺序见 [开发计划](multi-kernel/dsh-xlink-multi-kernel-development-plan.md)。这两份是**设计稿**（P0–P8 已落地），当前代码的实际布局以本文「多内核改造后的实际数据布局」一节为准。

## 模块

Rust 模块按职责归组，实际模块入口见 [lib.rs](../../src-tauri/src/lib.rs)。下文有时仅用文件名指代模块，**但不能照着去 `src-tauri/src/<名>.rs` 找**：顶层真实文件只有 `commands.rs` / `diskusage.rs` / `cold_profile.rs` / `lib.rs` / `main.rs`；`acp` / `diagnostics` / `harness` / `hooks` / `kernel` / `lan_transfer` / `memory` / `node` / `notify` / `official_chat` / `openai` / `pkg` / `plugins` / `shell` / `skills` / `usage` 都已是**目录**（入口 `mod.rs`）；而下文写的多数「文件名」其实是子模块——`settings.rs` / `process.rs` / `state.rs` 在 `shell/` 下，`releases.rs` / `updater.rs` / `net_proxy.rs` 在 `pkg/` 下，`node_install.rs` 在 `node/` 下，`subscription*.rs` / `credentials.rs` 在 `usage/` 下。<!-- 修正 D1 -->

```
ui/src（Vue 3 SPA）──invoke(Channel)──▶ commands.rs ──▶ kernel/ / plugins/ ──▶ pnpm/git 子进程
                                   │              │
                        shell/settings.rs    pkg/releases.rs（npm registry → GitHub 回退）
                                   │
              ~/.dsh-xlink/{shell/<mode>/, kernels/<family>/, plugins/<family>/, skills/}
              + ~/.dsh-xlink/<family>/desktop[-dev]/{kernels/, active.txt, patches/, quarantine.json}
```

- **壳自有窗口**：Vue 只绘制内容区；原生窗口行为和权限以[窗口架构](window-architecture.md)为准。
- `commands.rs`：Tauri 命令层。长任务用 `spawn_blocking` + `tauri::ipc::Channel` 向 UI 推进度事件；`install_node`（「帮我安装」）下载官方 Node.js 到数据目录并与内核安装共用 lifecycle 锁，成功后清空 `node_cache` 让下一次 `get_status` 立刻报告新运行时；设置和日志目录读写也经 `spawn_blocking`，不占用主线程；窗口类命令（`open_harness`、`open_log_window`）在新 OS 线程上构建 webview（Windows 主线程创建会死锁）。日志「全屏」由 `open_log_window` 弹独立可缩放窗口（同一 SPA 加 `?log=<name>` 查询串，`ui/src/main.js` 分流到 `LogViewerWindow.vue`），ACL 走 `capabilities/log-viewer.json`（`allow-log-viewer` = `list_log_files` / `read_log_file` / `get_mcode_experience`，另加 `core:default` 与 `allow-window-appearance`）。<!-- 修正 A3 -->
- `ui/`：管理面板前端（Vue 3 + Element Plus，Vite 构建）。源码在 `ui/src/`（状态与动作集中在 `store.js` / `plugins.js` / `skills.js` / `progress.js` / `logs.js`，异步样板集中在 `async.js`：`singleFlight` 负责在途去重、`createStatusSource` 负责静默刷新、`createUpdateChecker` 负责 TTL + 逐包失败退避 + 互斥 + 提示这套更新检查策略，插件页与技能页只剩参数差异；与 Rust 只经 `bridge.js` 的 invoke/Channel 通信）；`vite build` 产物 `ui/dist/` 是 `tauri.conf.json` 的 `frontendDist`，`tauri dev` 走 `devUrl`（vite dev server，5174；端口由 `scripts/dev.mjs` 统一，三处数字由 `scripts/dev-port.test.mjs` 钉死）热更新。面板分工：设置页的「设置」卡只保留 Web UI 端口输入 + 「保存设置」（插件接线 profile 名是固定值，仍随端口一起提交）；概览页「当前内核」卡的标题旁用 ℹ️ tooltip 悬浮自动检测的 Node 环境结论（读 `StatusView.node`），并承接原设置页的「检测 Node.js」——按钮改名「重新检测」挂在同卡的 Node.js 行，探测结果就地覆盖该行显示与 tooltip 结论（Rust 侧的 `node_cache` 不因 `detect_node` 失效，离开概览页再回来即回到状态值），概览页因此不再有**设置类**写操作（端口 / profile 的保存入口随原「桌面端设置」卡一起并进了 tooltip），但内核生命周期动作仍挂在这张卡上：启动 / 停止工作台、选择并安装内核、联网自动安装 Node.js；也不再有套餐 / 模型用量入口<!-- 修正 C1 -->：「套餐额度」卡与工作台模型用量详情分别在侧栏「工作台 → 用量分析」页的「套餐额度」与「工作台用量」页签里（`ui/src/usage/UsageAnalysisPanel.vue`：「套餐额度」页签为 `ui/src/subscription/SubscriptionUsageCard.vue`，「工作台用量」页签内嵌 `UsageWindow.vue` 的 `inline` 模式），外部工具在「三方工具」页签；见下文 `usage.rs` / `subscription.rs` 条目）。`open_official_chat` 在独立线程里 `WebviewWindowBuilder::new(...).label("official-chat").title("DeepSeek 官方对话")`，固定 `OFFICIAL_CHAT_URL`（`https://chat.deepseek.com`），内容子 webview **开窗时全部挂载**：首个立即可见，其余在后台线程预热加载（加载完成前保持隐藏），页签在窗口生命周期内保留状态；可见性由 `official_chat::OfficialChatRuntime` 状态机决定——目标页签未就绪时**不切**（旧页面继续显示），等它的 `on_page_load(Finished)` 到了才切过去；构造时不再覆盖 user-agent——WebView2 引擎本身就是真实的桌面版 Edge，原生 UA、`Sec-CH-UA` 客户端提示与 `navigator.userAgentData` 天然一致；此前把 UA 改写成 Chrome 反而制造了「HTTP 层报 Edge、JS 层报 Chrome」的矛盾，正是环境检测的特征。不启用无痕模式——Windows 使用专属目录、macOS 使用稳定的数据存储标识，均为持久化配置档案；DeepSeek 登录态跨外壳重启保留，与面板/工作台窗口隔离；再调 `.additional_browser_args(OFFICIAL_CHAT_BROWSER_ARGS)` 抑制 Chromium 自报的 `navigator.webdriver = true`，同时重述 wry 默认禁用的 `msWebOOUI` / `msPdfOOUI` / `msSmartScreenProtection`——传入 browser args 会整体替换 wry 默认值，漏掉这三项 WebView2 就会重新弹出 SmartScreen 安全提醒与 Edge 专属 UI；该参数仅 WebView2 后端消费，macOS / Linux 构建忽略——且 WebView2 要求同一 user-data 目录上的环境参数完全一致，面板与工作台已在默认目录用默认参数建好环境，所以 Windows 下此窗口经 `.data_directory` 固定到专属目录 `<data_dir>/webview-official-chat`，避免环境参数冲突；macOS 下不使用该目录字段，改用稳定的 `.data_store_identifier` 保存 WebKit 登录数据；之后按 `titlebar-pulse.js` → `chat-fingerprint.js` 的顺序注入内容子 webview 各自的两个 `initialization_script`、给本地 `official-chat-strip` 页签栏 webview 注入 `pullstring-launcher.js`——拉绳属于整个官方对话窗口的 chrome，由页签栏 webview 承载，内容子 webview 不再下沉；`pullstring-launcher.js` 因此不需要 `chat-fingerprint.js` 抢跑 `window.__TAURI__` 的闭包引用，初始化顺序出错也不会影响拉绳挂件。复用既有窗口（`get_webview_window` + `set_focus`），不设 `closable(false)`——第三方 origin 的窗口不持有内核会话，OS 关闭按钮应保持有效。`open_official_chat` 是 `async` 命令，builder 结果通过 `std::sync::mpsc::channel` 回传、由 `tauri::async_runtime::spawn_blocking` 接收，命令只在线程里 `Result<WebviewWindow, _>` 真正落地之后才 `Ok(())`。配套的 `close_official_chat` 在窗口未注册时返回错误，存在的窗口走 `destroy()`；面板按钮在 `StatusView.official_chat_open` 的下一次 2.5s 轮询里把按钮文案从「打开官方对话」翻为「关闭官方对话」。
- `kernel.rs`：内核安装、active 指针、启动 / 停止、端口探测；`get_status` 启动及状态刷新时扫描 `kernels/<版本>/` 并返回本地已安装版本，供版本面板的切换列表使用；详见下文「内核生命周期」。对外的 Tauri 命令名是 `install_kernel`（安装并自动启用）、`activate_version`（切换）、`remove_version`（删除）与 `fetch_releases`（发行列表）；`kernel::install_version` / `set_active` / `list_installed` / `pkg::releases::list_releases` 是它们背后的模块内函数。<!-- 修正 B6 -->
- `notify.rs`：任务完成通知。以**内核的另一个客户端**身份订阅内核自己的 WebSocket 事件流（`ws://127.0.0.1:<port>/api/remote.mux` 上的 `$events` 逻辑流）：先用当天日志里的 launch token 走一次 `GET /?token=…` 换 `dsh-auth-*` cookie，再开流，判据是 `api-session/status` 的第二个参数由真变假（内核把 `agent/status` 直接映射成该事件）。**刻意不轮询 `session/list`**：实测一次约 2.1 MB / 0.5 s 内核 CPU（该接口要为全部会话重建投影），秒级轮询等于常驻吃掉一个核。未读语义：任务完成时工作台窗口不在前台（或没开）才计数并弹气泡，窗口重新获得焦点即清零；子代理会话（`api-session/added` 摘要里带 `parentSessionId` 或 `origin == "subagent"`）只记账不打扰。标题优先取 `api-session/added`，连接前就存在的会话由**每个内核进程最多一次**的 `session/list` 快照补齐。角标：macOS 走 `Window::set_badge_label`（`NSDockTile.setBadgeLabel`，系统原生绘制），Windows 走 `Window::set_overlay_icon`（`ITaskbarList3::SetOverlayIcon`，Win32 没有数字角标 API），数字由 `render_badge` 用 3×5 点阵 + 4×4 超采样画进 32×32 透明画布的右上角，无图像/字体依赖，可单测。订阅线程随内核启停（`start_kernel` 幂等启动、`stop_kernel` / `RunEvent::Exit` 停止），断线 1→20 s 退避重连并在每次重连时重新认证（内核重启会换 token）。**2026-11-08 起是多内核的**：MiniMax WebUI 有另一条订阅（`notify/mcode_watch.rs`，本机回环 WS 上的 `watchEvents` 应用事件流，`session.finish` 为完成判据，上游私有协议、只承诺 WebUI 0.1.7）；完成记录带 `kernel`（`dsh` / `mcode`），系统通知首行与设置页列表都标来源；角标数字是两内核合计，但切回哪个工作台只清哪个来源的未读。点击 DSH 通知仍深链到会话，MiniMax 没有会话路由、只把工作台窗口抬到前台。设计、协议与实测数据见 [notification-design.md](../features/notifications/notification-design.md)。
- `plugins.rs`：社区插件的中央库、内核物化、profile 接线、更新检查；实现规则见 [plugin-internals.md](../features/extensions/plugin-internals.md)，设计层见 [plugin-management.md](../features/extensions/plugin-management.md)。
- `openai/`：内嵌 OpenAI OAuth 插件的桌面壳侧——授权链（浏览器引导注册与回调取得客户端标识 / PKCE / 回调监听 / RS256 验签 / 刷新串行 / reauth 标记）、加密凭据库（AES-256-GCM + 系统凭据库）、模型目录（账号目录 × 能力表合并 + 新鲜窗口）、常用模型选择（`selection.rs`：用户勾选的偏好 ∩ 当前目录，只过滤交给会话选择器的 `listModels`）、本地桥接（per-connection 线程 + 每次启动高熵令牌）与命令面（状态/启停/刷新/退出/常用模型）。设计、验收与实施状态见 [docs/features/extensions/openai-oauth-design.md](../features/extensions/openai-oauth-design.md) 与 [开发计划](../features/extensions/openai-oauth-development-plan.md)。**令牌与系统凭据库只在桌面壳侧**——内核 Host 插件持本次启动的桥接令牌调用壳侧服务，由壳携 OpenAI 访问令牌请求上游，授权页由系统浏览器完成（不在工作台 webview 内），浏览器侧只看脱敏状态。
- `plugins/patches.rs`：仅保留 `applied_patch_ids`，只读历史补丁状态供环境指纹使用。补丁应用、撤销命令及随包资源已删除，不再提供内核写入能力。见[运行时边界](runtime-boundaries.md#已移除的补丁机制)；[旧补丁设计](../features/extensions/patch-management.md)只作历史记录。
- `releases.rs`：npm registry 全量版本 + dist-tags。取源走 `registry::npm_registry_candidates()`（官方优先、传输层不可达时镜像兜底，见 `runtime-boundaries.md`），registry 不可达时回退 GitHub Releases API 与 Atom feed。
- `pkg.rs`：插件与技能共用的**包取源层**——npm registry 文档与 dist-tag 解析、tarball 下载 / 解包 / 摘要校验（`releases::verify_download_integrity`：优先 SRI 的 sha512/sha256，回退老 packument 的 `shasum` sha1，两条都缺则拒绝安装）、`git ls-remote --tags` 的 semver tag 判定、版本形态与新旧比较、安装 spec 拆分、中央库暂存目录（`.tmp-`/`.new-`/`.backup-` 三段式换名）与 `.dsh-source.json` 来源标记。**只返回纯文本原因**，错误分类由调用方决定（插件侧 `AppError::Plugin`、技能侧 `AppError::Skill`），因此同一份取源行为只有一处实现：`plugins.rs` 与 `skills.rs` 里各留一行包装。历史教训是这层重复会漂移——`is_newer_than` 与 `split_npm_spec` 都曾各自偏离，只在注释里互指「与插件中央库一致」。
- `state.rs`：外壳 JSON 状态文档的读写骨架（`load_lossy` / `load_checked` / `integrity_warning` / `save` / `save_best_effort`），服务插件与技能清单、补丁记录、隔离记录。核心约定是「文件不存在」与「损坏」必须分开：损坏退化成空文档会在下一次写入时覆盖用户真实记录（插件清单变空 → 内核物化目录被当孤儿清掉；技能清单变空 → 已装技能的链接被逐个删除；补丁记录变空 → 打过补丁的内核变成「没打过」，既撤不掉也重装不了）。文案与错误分类由调用方通过 `StateCtx` 提供，所以共享层不替模块编用户文案。
- `usage.rs`：模型用量统计。数据源是实例 DSH home 里的内核会话文件 `sessions/<工作区>/session-*/session[.vN].jsonl.zstd`——zstd **多帧**流，内核按帧追加；`assistant/message` 记录自带 `source`（真实模型调用含 `provider` / `model`）与 `usage`（input / output / cacheRead / cacheWrite）。扫描是**按文件增量**的：账目按「已消费压缩字节 offset」推进（ruzstd 逐帧解码，精确记帧边界），坏帧 / 半帧处停在该帧起点下一轮续扫；同一会话目录多代格式（v1/v2/v3 并存于内核迁移后）只认最高版本一份，避免同一段用量数成几倍；mtime 早于窗口的文件不解码直接把 offset 记到末尾。每个文件一份**「本地日历日 × 模型」增量账**（`<instance_dir>/usage/state.json`，`state.rs` 容错读 + 原子写），汇总视图读取时求和派生——会话删除 / 旧格式被取代时对应账目整条移除，汇总自动回落，无需反扣逻辑；每次保存剪掉 90 天窗口外的日账，体积有硬上界（约百 KB）。扫描跑在 `spawn_blocking` 内、`SCAN_LOCK` 串行化，规划 → 并行解码（`thread::scope`，至多 8 线程）→ 合账三段式：首次全量秒级、常规增量毫秒级。`get_model_usage` 带 90s 新鲜度窗口（`usage::local::FRESH_SCAN_INTERVAL_MS`，`force` 越过，窗口刷新用；2026-10-15 由 45s 抬到 90s——45s 小于概览卡片 60s 的轮询间隔，等于每次轮询都必然穿透去全量扫描）<!-- 修正 B1 -->；**「今日」只有一套口径**：后端按本地日历日精确匹配出 `today_tokens` / `today_requests` / `today_models`（同一次匹配，三个字段无从分叉），前端 `usage.js::todayUsage` 与 `todayTopModels` 是唯一入口，概览卡片、「用量分析」页内嵌区域与窗口模式都走它——日序列末尾可能是晚于今天的异常日期（时钟漂移 / 手改 session），所以「取最后一天」不是今日（`612ecde` 在后端换掉了这个算法，窗口侧当时漏改，2026-09-30 补齐）；概览卡片挂载期间 60s 对一次账、卸载即停，窗口重新可见 / 切回概览或用量分析页时经 `App.vue` 的 `refreshActivePanelData` 立即对账——它此前只在 `onMounted` 拉一次就再也不更新，与「每次打开都 force 重扫」的窗口必然显示两个数（实测卡片 0 tokens、窗口 12.09M）。UI 是概览页中间那张整宽「今日模型用量」卡（今日总量 + Top 3，2026-10-31 从「当前内核」卡移出），完整详情在侧栏「工作台 → 用量分析 → 工作台用量」页签内内嵌展示（与「套餐额度」页签分开；摘要卡 / 热力图 / 堆叠趋势 / 环形图 + 列表，纯 CSS 与内联 SVG，不引图表库，B / M / K 标准单位，90 天保留策略经 tooltip 告知）。**内嵌复用** `ui/src/usage/UsageWindow.vue` 的 `inline` 模式：`ViewerShell` 去掉自绘标题栏 / 定高 / 圆角 / 窗口底色，滚动交回面板 `main`；窗口模式（`?usage=1`，经 `open_usage_window` 弹出**独立可缩放窗口**，建窗与吸附细节见上文「窗口」章节的 `usage-viewer` 条目）行为不变。2026-10-28 起概览页的「模型用量」按钮移除、独立窗口不再有界面入口，但窗口组件、Rust 命令与 capability 保留（入口隐藏 ≠ 能力删除）。账目按实例存储；面板 v1 读取默认实例的账目，与 `get_status` 的单实例兼容口径一致。
- `usage/external/`：**外部 agent 工具**留在本机的对话 token 用量（ChatGPT 页签的 Codex CLI / Codex Desktop、MiniMax 页签的本机 MiniMax 运行时库、Orca 页签的 OpenCode 账 + Orca 启动的 Codex 会话），与上面那份内核账目**不混进同一份日序列**——provider 命名空间不同、总量口径也不同，详情页里是两块独立展示。**三个页签单选、默认 ChatGPT**：未选中来源的完整账不扫描（ChatGPT 与 Orca 共用 Codex 会话扫描；Orca 的 Codex 聚合账不再读取）；旧版三布尔文件按「第一个为 true 的来源」迁移，全 false 默认 ChatGPT，迁移结果按壳模式持久化在 `shell/<mode>/usage-external-sources.json`（与「Codex 额度」那条显式许可同一形状），扫描缓存落在 `shell/<mode>/usage-external-state.json`——缓存**不按实例分家**（外部工具的数据是**本机用户级**的，与跑的是哪个实例无关），且它是**派生数据**：损坏就整体丢弃重扫。**按启动入口统计，每条会话只计一次**：按 Codex 会话 `session_meta.payload.originator` 拆分，`orca_desktop` 整条归 Orca、其余归 ChatGPT；不按 Orca 全局 Codex 聚合账的 sessionId 排除。每个外部页签底部有来源覆盖条（精确 / 仅额度 / 无数据 / 未安装），状态由本机数据存在性得出并写出检测依据；Gemini 仅额度、Copilot 无数据、Claude 未安装或未接入都必须显式写出。
  - **Codex**（`codex.rs`）：读 `$CODEX_HOME`（默认 `~/.codex`）的 `sessions/<YYYY>/<MM>/<DD>/rollout-*.jsonl.zst` 与 `archived_sessions/*.jsonl.zst`（zstd 压的 JSONL，每行一个 JSON；归档那棵是**平铺**的，与 `sessions/` 零重叠）。总量取来源**自己报的** `total_tokens`，**不拿分量重算**（`crs` provider 的 `total_tokens` 既不等于 `input + output` 也不等于任何分量组合）；`cached_input_tokens` 是 `input_tokens` 的**子集**、`reasoning_output_tokens` 是 `output_tokens` 的子集，**不能重复相加**。**去重**：实测 38.4% 的 `token_count` 行是「重发」（同一个状态被再 emit 一遍：compaction / 恢复 / 事件重放），直接累加会虚高 53.8%，判据是「本行的累计与上一行完全相同」。**但 compaction 残行不是重发**：`token_count` 的 `last_token_usage` 除 `total_tokens` 外全为 0 时该请求会被去重丢掉，同请求的 `token_usage_record.payload.usage` 仍有完整用量（2026-12-16 当天 4 个文件少 9 次 / 2.24M，ChatGPT 须等于 cc-switch 口径）；逐文件扫完比较两份账的请求数，record 覆盖更多时用 record 账并保留 `response_id` 跨文件去重，老文件 record 不全时保留 `token_count` 账。**增量**：Codex 每次保存都整体重写 `.zst`（单帧 zstd，压缩层做不了增量），所以缓存记**文件大小 + mtime**，两者都对得上就复用，不一致就重扫该文件并**整条替换**它的账（不做加法，重扫不会把同一段用量数两遍）；**mtime 早于 90 天窗口起点的文件整个跳过**（实测 201/201 个文件满足「行内 timestamp ≤ mtime」）。行内 timestamp 是 **UTC** 的 ISO 8601，归属日历日要换算到本地时区（会话目录名是**开始**那天，跨午夜的会话会横跨多个日历日）。
  - **MiniMax**（`minimax.rs`，页签名不写 Desktop）：读 `~/.minimax/v2/sqlite/runtime-state.sqlite` 的 `local_runtime_token_usage` 表（当前版本）与 `~/.minimax/sqlite.db` 的 `token_usage` 表（老版本，只覆盖 2026-06 一段）——**两个都读**，两张表列结构相同、时间段不重叠，只读老库会得到三个月前的数据。这份库由 **MiniMax Desktop 与 mcode CLI 共用**（2026-12-06 本机核对：`.mavis` 指向 `.minimax`，`~/.minimax-code` 只有安装树；表内 `agent_name` 覆盖 `mavis` / `bunny` / `worker` / `explore` / `verifier`，共 11.4 万行，没有客户端列，只能整表统计）。**同名文件不等于同一份库**：`~/.minimax/sqlite.db` 被 MiniMax 新版本复用成了别的库（2026-10-26 实测本机只剩一张 `agents` 表），所以按 `sqlite_master` 先确认用量表存在，**缺表就整库跳过、不报读错误**（把版本差异报成「读取失败」会让用户每轮都看到一条英文 SQL 错误）。总量 = `input + output + cache_read + cache_write`（`reasoning_tokens` 恒为 0），且这里的 **`input` 不含 `cache_read`**（与 Codex 那套相反）。`model` 列 85% 是 NULL（2026-08-11 起 MiniMax 不再写这一列），那些行标成 `minimax/未标注`——**如实标注，不编模型名**。用 `rusqlite`（bundled）**只读**打开，**不能用 `immutable=1`**（那个模式忽略 WAL，会丢掉最近几分钟的数据）；MiniMax 没在运行时可能只能降级读，这时界面要如实说明「数据可能不是最新的」。**不读** `v2/sqlite/backups/`（当前库的子集副本，读它就是重复计数），**不加** `local_runtime_v2_goals` / `local_runtime_thread_goals` / `local_runtime_v2_memory_execution_calls`（派生账 / 独立子账）。`ts` 是 epoch 毫秒。本壳另外启动的 MiniMax 工作台实例把 `MINIMAX_DATA_DIR` 指向自己的实例 `home`，不在这一份库里。
  - **窗口口径与内核那份一致**：最近 90 天，超过的自动丢弃，日历日按本地时区归属。命令面只有一条写入口 `set_usage_external_sources`（权限在 `allow-usage-viewer`），它**只切那份偏好**，从不往那些工具自己的库里写——壳对它们一律只读。`get_model_usage` 多一个可选参数 `external: Option<ExternalSources>`：省略 / `null` = 按**已保存的单选页签**扫（窗口首次打开走这条，一次调用既拿到选中来源又拿到数据），显式给出 = 只扫给定的那些（概览卡片传全 `false`，它不显示外部来源，也不该为它付扫描成本）；返回的 `UsageView` 多两个字段：`external_sources`（**已保存的**选中来源，前端靠它回填页签）与 `external`（本次扫描结果 `Vec<ExternalToolUsage>`）。
  - **实测性能**（本机 release 构建）：Codex 首次全量扫 47 个会话文件（解压后 679 MB）约 2.5 秒，之后只重扫变化的文件（157 毫秒）；MiniMax 的 90 天窗口查询约 0.54 秒。
  - **已知缺口（如实记）**：Codex 的 fork 文件会把父线程的累计快照带过来，那一次增量在父文件里已经数过——实测 6 个 fork 文件合计约 37 万 token，占总量 0.007%，低于噪声，因此没有引入「按文件名猜 fork」的脆弱判据；MiniMax 的 `model` 列缺失时只能标「未标注」，完整的 provider / 模型名只在被 compaction 裁剪过的 `messages.jsonl` 里（本轮不读）。
- `subscription.rs` + `credentials.rs` + `subscription_openai.rs` + `subscription_codex.rs` + `subscription_opencode.rs` + `subscription_api2store.rs`：云端套餐用量（DeepSeek 按量余额 + MiniMax Token Plan 双窗口进度 + 智谱 GLM 编程套餐双窗口进度 + OpenAI ChatGPT 5h/7d 窗口 + opencode（厂商）Go 套餐滚动 5h / 周 / 月三窗口 + 2api.store 自定义 provider 的剩余额度），设计稿见 [subscription-usage-design.md](../features/subscription/subscription-usage-design.md)。**除 OpenAI 外的六家凭据复用当前内核模型设置**：外壳不收集、不存储 Key，`credentials.rs` 按 DSH 的同一语义只读解析当前实例 / profile 的凭据——profile（`<DSH_HOME>/profiles/<name>/cordis.patch.yml`）里 provider 的 `apiKeyEnv` 引用优先，没有显式声明才按内核默认规则派生引用名（route `minimax-cn` → `MINIMAX_CN_API_KEY`，`zai-coding-cn` → `ZAI_CODING_CN_API_KEY`，`opencode-go` → `OPENCODE_GO_API_KEY`）；引用值按「环境变量 → `.credentials.yaml` refs → `.env`」优先级解析。**未配置对应厂商凭据的 provider 在视图里 `configured = false`，前端自动隐藏其分区**。智谱额度接口（`bigmodel.cn/api/monitor/usage/quota/limit`，未文档化 Web 端点）除 raw API key 鉴权（不带 Bearer）外还要求组织 / 项目上下文头：`ZAI_CODING_CN_ORGANIZATION` / `ZAI_CODING_CN_PROJECT`（可选 `ZAI_CODING_CN_PLAN_TYPE`，个人 = 1 / 团队 = 2）与 Key 走同一条凭据链解析，未配置时按确定性失败（不标 expired，照常 TTL 刷新）透出带获取方法（DevTools Network 面板）的错误文案；其 `percentage` 是已用口径，解析时统一换算为剩余百分比后复用 MiniMax 的 tier 展示路径。原始凭据只存在于凭据读取与 HTTPS 请求头两处，不进 UI、日志、缓存或事件。数据源是各第一方但未文档化 / 轻文档化的 HTTPS 接口（ureq 3 阻塞式 + `spawn_blocking`，15s 超时，出网走 `net_proxy::routes()`：先系统代理、传输层失败再直连，HTTP 状态不换路，回环端点只走直连——2026-11-21 起与其余出网点同一条路），解析逐字段防御式——字段缺失或类型不合就跳过该字段，不做整体失败。缓存文档 `<实例目录>/subscription-cache.json`（`state.rs` 容错读 + 原子写，`CACHE_SCHEMA = 2`）绑定实例 / profile / 凭据指纹（SHA-256 前 16 hex，不可逆）：切实例 / 换 profile / 换凭据后旧条目作废，绝不把上一个账号的数据当当前账号展示。错误通道二分：瞬时失败（网络 / 超时）缓存不写不删，前端 keep-last-good 继续展示旧值 + 错误横幅；确定性失败（HTTP 401/403 → `credential_status: expired`、业务错误码、结构不认识）保留旧数据只更新状态与错误，且 **expired 条目不参与自动刷新**，仅 force（点刷新 / 测试连接）重试；结构不认识时把截断响应摘要写入现有 Shell 日志（`<kind>-subscription-<日期>.log`，不含凭据）。每个 provider 在视图里自带状态（多 provider 查询允许部分成功）；查询串行在 `FETCH_LOCK` 内；视图携带当前实例 / profile 供窗口展示。UI 是「用量分析」页上方的套餐用量卡（`SubscriptionUsageCard.vue`：直接展示进度条 + 重置倒计时 + 余额行，进度条按剩余百分比三档配色；分区标题旁那枚年龄胶囊点一下就只重查这一个 provider），卡内「查看详情」入口已移除；独立窗口（见下文「窗口」章节的 `subscription-viewer` 条目）的组件、Rust 命令与 capability 保留，但不再有界面入口（2026-10-28）。**设置页不设套餐用量卡**：凭据编辑入口只有工作台的模型设置，壳这边不复制一份「测试连接」表单。**OpenAI 的模型登录不能直接用于额度查询**（`usage/subscription_openai.rs`）：内嵌 SIWC（通过 ChatGPT 登录）授权的推理令牌面向 `api.openai.com/v1`，不支持内部端点 `chatgpt.com/backend-api/wham/usage`。2026-10-10 同账号对照已确认：即使带正确 `ChatGPT-Account-Id` 头，SIWC 返回 401 / `no_matching_rule`，Codex 令牌返回 200。默认只读本壳加密 vault 的模型登录状态并明确说明 SIWC 不兼容。用户可显式开启本机 Codex 额度来源（`usage/subscription_codex.rs`）：许可按壳模式保存、默认关闭；开启后只读 `CODEX_HOME/auth.json`（默认 `~/.codex/auth.json`），校验邮箱、subject、账号上下文与有效期，不刷新、不修改、不复制令牌。缓存与请求使用同一凭据快照，指纹绑定来源、账号 ID 与访问令牌；校验失败作废旧数字。前端的共享许可控件接收 `codex-usage-consent-changed` 事件，界面明确标为「Codex 额度」，不冒充 SIWC 应用用量。5h / 7d 窗口仍按持续秒数分类；缺失窗口只显示「暂无数据」，只有明确 unlimited 的窗口才显示无限额度。**opencode（厂商）Go 套餐的容量**（`usage/subscription_opencode.rs`，滚动 5h / 周 / 月三窗口）与其余六家的接口形态差别是两处：窗口按字段名认（响应里没有自描述的时长字段）、`resetsAt` 是 ISO 8601 字符串而不是 epoch 毫秒（`percent` 的**已用**口径与智谱 / OpenAI 同向，进缓存前统一换算成剩余）；凭据同样走内核凭据链：厂商 opencode 在内核目录里有**两行取源**（`opencode` = Zen 目录、`opencode-go` = Go 目录），两行的 `apiKeyEnv` 都认（同一个 workspace 一把 Key，2026-10-13 实测两行都能查这个容量端点），**刻意不读 opencode 自己的 `auth.json`**——那是另一个应用的凭据库，跨应用凭据要用户显式许可（与 Codex 额度同一条纪律），密钥在模型设置里配一次即可；自建名（`opencode-ox` 这类）不认，按前缀猜等于替用户认厂商。**2api.store（TokenShop）中转**（`usage/subscription_api2store.rs`）是唯一**端点不写死**的 provider：内核模型设置里用户自定义那一行（本机实测 route `z-2api`、`apiKeyEnv: Z_2API_API_KEY`、`baseURL: https://2api.store/v1`）按 route 名含 `2api` 或 baseURL 主机是 `2api.store`（含子域）识别——该判据排在厂商 route 名之前，避免 `deepseek-2api` 这类「中转 + 厂商」命名被误认成官方 provider、拿中转 Key 去请求官方域名；凭据取那一行自己写的 `apiKeyEnv`（无默认派生名可回落），端点由那一行 `baseURL` 推导为 `<origin>/v1/usage`（Base URL 以 `/v1` 结尾时补 `/usage`；只接受 HTTPS，推不出来就确定性失败且**不发请求**），按余额类展示一个剩余额度读数（`remaining → quota.remaining → balance`，单位 `unit → quota.unit → USD`，`is_active` / `isValid = false` 时标「密钥已停用或已过期」，与 DeepSeek 的「余额不足」分开）；`rate_limits` 周期窗口与 `usage` / `daily_usage` / `model_stats` 消费明细本版本不透出（真机只有钱包模式样张，文档已如实记）。`subscription.rs` 只多一条 dispatch 与一份 baseURL 上下文。详见 [套餐用量设计](../features/subscription/subscription-usage-design.md)。
- `node.rs`：Node 检测（解析顺序为 显式配置 → 托管运行时 → PATH → nvm 管理的 Node：macOS/Linux `$NVM_DIR/versions/node/<v>/bin/node` 跟随 `alias/default` 链，Windows `%NVM_SYMLINK%` 与 `%NVM_HOME%/v*/node.exe` → 常见系统位置）、engines 校验（`^22.19 || >=24`）、pnpm/npm 解析（显式配置 → node 同目录 → PATH）；空结果文案按「完全没有 Node」与「Node 版本太老」分别给出可操作的多路径（nvm/fnm/volta、brew/winget/apt、官方安装包），并优先推荐「帮我安装」。
- `node_install.rs`：托管 Node.js 运行时（`<data_dir>/tools/node/v<version>/`）——用户确认后从官方 nodejs.org/dist 下载固定版本（v24 LTS）产物与 SHASUMS256.txt，SHA-256 校验后按 archive.rs 同款路径约束最小解包（只保留 node 可执行文件、LICENSE 与 npm 树，跳过符号链接并以 shim 重建 npm 入口），发布前写入临时目录、成功后清理旧版本目录；进度落盘 `<logs_dir>/<kind>-node-install-<date>.log`。因为安装在数据目录而非 app 资源目录，`npm install -g pnpm` 之类写入无需重定向。
- `settings.rs`：`settings.json` 平铺结构，共 14 个字段——`node_path` / `pnpm_path` / `npm_path` / `port` / `profile`、通知三开关（`notify_enabled` / `notify_away_only` / `notify_sound`）、`plugin_precheck`、`current_instance_id`、`autostart_kernel`、`mcode_experience`、`grayscale_antialiasing`、`update_channel`；serde default 兼容缺字段，**不含任何模型凭据**——订阅查询凭据由 `credentials.rs` 从实例 DSH home 只读解析。通知开关这类 `Option<bool>` 字段的语义是「请求里没提到就继承现值」：面板的「保存设置」只提交端口与 profile，`bool` 会让每次保存都把它们静默重置（与 `node_path` 同类问题，见 `commands::merge_settings`，它逐字段 `incoming.or(previous)`；`current_instance_id` 更严，直接取 `previous`、忽略请求）。<!-- 修正 C6 -->
- `process.rs`：所有 GUI 子进程的 `quiet()`（CREATE_NO_WINDOW）+ `command_with_path()`（一次性 sibling，盖上 `env::merged_path()`）出口；一次性命令并行 drain stdout/stderr，4 MiB 输出上限、30 秒 deadline，Unix 进程组超时回收；长期 pnpm/npm 任务使用日级轮转日志（详见「日志规范」）、64 KiB 行上限和 30 分钟总 deadline，静默时发 heartbeat，超时回收整个进程组；每行写完立即 flush（实时落盘），避免 SIGKILL 丢失最近 64 KiB 缓冲。

### 并发与持久化

- `AppState.lifecycle` 是内核安装、启动、停止、切换和删除共用的生命周期锁。锁主要在 `spawn_blocking` worker 内获取，保证长操作不会跨 `await` 持有标准 MutexGuard；**但这不是唯一路径**——登录自启在 `setup` 里起的普通 OS 线程（`dsh-autostart-kernel`）上经 `commands::start_kernel_blocking` 取同一把锁，窗口重建路径也刻意在后台线程取锁。<!-- 修正 C4 -->安装流程在同一个 worker 内完成工具链解析、内核安装和活动版本切换（新装版本自动启用），安装完成后保持内核停止状态，启动由单独的 `start_kernel` 命令负责。
- `open_harness` 在独立窗口构建线程中通过 `mpsc` 回传真实的 `WebviewWindowBuilder::build()` 结果，命令只有收到成功结果才向 UI 返回成功；构建失败会保留可操作的错误信息。
- 插件与技能都维护商店写锁，但**两侧不对称**：插件侧（`plugins::center::lock_store`）只有进程内 `Mutex`；技能侧（`skills::manage::lock_store_write` → `store_lock::lock_both`）是进程内 `Mutex` + 跨进程文件锁成对，拿不出「半把」。不对称有理由——插件中央库按壳模式分家（`plugins/dsh/` 与 `plugins/dsh-dev/`），两个壳不共享同一份 `store.json`，跨进程冲突不存在；技能中央库与活动视图**两个壳共享**，只有进程内锁时两个壳会各读各改各写同一份清单、后写的整条覆盖。安装、更新、卸载、模式/启停变更、全量同步和启动修复在写清单时串行化；更新检查只在读取快照和最终提交时加锁，网络请求在锁外执行，并以 `installed_version` 防止旧结果覆盖新安装。<!-- 修正 C5 -->
- `process::atomic_write` 把 `store.json`、设置文件和商店 `.npmrc` 先写入同目录临时文件并 `sync_all`，再替换正式文件。这样进程中断时读者只会看到旧的完整文件或新的完整文件，不会读到截断 JSON。

## 日志规范

Shell 日志目录 `~/.dsh-xlink/shell/<release|dev>/logs/`（`paths::shell_logs_dir(mode)`）下每个 `.log` 文件都按统一的命名规范落盘，便于 `list_log_files` 列表稳定、用户/支持方一眼区分 build 类型与日期。注意这个目录**不在 data_dir 里**——`kernel::logs_dir()` 刻意忽略形参直接返回 `shell_logs_dir()`，因为日志要跨内核族共享；旧版 kernel data dir 下的 `logs/` 仅作只读兼容路径保留，不再有界面扫描入口。

- **文件名格式**：`<kind>-<name>-<YYYY-MM-DD>.log`，其中：
  - `kind` = `release`（release build）或 `dev`（`tauri dev`），与 Shell 日志目录 `shell/<release|dev>/` 及 data_dir 的 `desktop/` / `desktop-dev/` 分槽保持一致。
  - `name` = 逻辑名（`kernel` / `install-<version>` / `plugin-<id>` / `plugin-wiring` / `pnpm-install-<epoch>`）。
  - `YYYY-MM-DD` = 本地日期（用户时区，非 UTC），按 `time` crate 的 `local-offset` 计算。
- **轮转策略**：日级为主、尺寸为辅。`RotatingLog` 在每次 `write_line` 前检查本地日期与当前打开文件日期是否一致，不一致就关闭旧文件、打开新一天的文件。同一日内单文件跨 `KERNEL_LOG_MAX_BYTES`（8 MiB）则触发尺寸轮转：旧文件改名为 `<...>.1`，保留至多 `KERNEL_LOG_BACKUPS`（2）个备份。
- **实时落盘**：`write_line` 每写一行立刻 `flush()`，不再使用 64 KiB `BufWriter` 批量冲刷——SIGKILL / 内核 panic 后用户仍能在 `read_log_file` 面板里读到崩溃前最后一行。
- **install 日志清理**：`rotate_install_logs` 仍以「保留最近 9 份」为上限，新旧两种命名（`install-<version>.log` 旧名 + `<kind>-install-<version>-<date>.log` 新名）都纳入统计；`pnpm-install-*` 自动安装日志不在清理范围（每次 `npm install -g pnpm` 自带唯一 epoch 戳）。
- **启动时的保留窗口**：`process::prune_old_logs(logs_dir)` 在启动时按「先看天数、再看总量」裁剪整个 Shell 日志目录——超过 `LOG_RETENTION_DAYS = 30` 天、或总量超过 `LOG_RETENTION_BYTES = 200 MiB` 的文件从最旧的开始删；今天写过、mtime 在 `LOG_RETENTION_GRACE = 600s` 内的文件一律不动（很可能是当前会话正在追加的日志，删掉只会让对方继续写一个已不可见的 inode、内容静默丢失）。<!-- 修正 C8 -->
- **例外（fixed-path 模式）**：插件构建日志位于 `<plugin_dir>/.dsh-build.log`（插件卸载时一并清理），不属于上述规范——`run_pnpm_at` / `RotatingLog::new_at_path` 仍保证实时落盘与尺寸上限，但不应用 build kind / 日期前缀。

`list_log_files` 仅按 `.log` 后缀扫描目录、按文件名字典序倒序排；最新的 `<kind>-kernel-<today>.log` 自动落到第一个 tab，符合用户「最近一次启动最相关」的预期。`read_log_file` 接受任意裸文件名（不含路径分隔符），所以新旧命名都通过同一组 Tauri 命令入口暴露给 UI。

## 桌面端自身更新

以下两条不属于日志规范，单列一节：

- `updater.rs`：`tauri-plugin-updater` 包装，启动 3 秒后后台检查并 emit `shell-update-available`。安装前先下载并校验签名，再写入 `pending-shell-update.json`，随后拉起安装器并重启。Windows 新版本管理面板完成首次状态刷新后，通过 `confirm_shell_ready` 清理 `/UPDATE` 路径跳过的旧安装和 updater 临时目录；同一安装目录不调用旧卸载器，而是直接移除历史 exe 和默认快捷方式，清理失败则保留标记等待下次启动重试。
- **更新通道**（2026-12-08）：`settings.update_channel`（`stable` / `test`）在每次检查与安装时读取，未保存时默认测试版（沿用既有的 `releases/latest` 更新流）；稳定版需要用户显式选择，且要等第一次正式版发布生成 `desktop-stable/latest.json` 之后才有清单。测试版沿用 `tauri.conf.json` 的 `releases/latest/download/latest.json`（始终是最新一次发布）；稳定版改用发布流水线维护的 `desktop-stable/latest.json` 固定 URL，不调用未认证 GitHub API（每个出口 IP 每小时只有 60 次，共享出口会失败）。`desktop-stable` 是 prerelease release，不会顶掉 `releases/latest`；updater 仍只在新版本号更高时提示，所以从测试版切回稳定版不会降级。稳定通道在第一次正式版发布后才有清单，之前的 404 按“没有更新”处理。
- **出网路由：先系统代理，失败再直连**（`net_proxy.rs`，2026-09-30）。壳访问 GitHub 只有这一条路径（检查更新 + 下载更新），而它此前**完全不看系统代理**：tauri-plugin-updater 用的 reqwest 只认 `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY` 环境变量，读 Windows 注册表 / macOS 系统网络设置的那条路（hyper-util 的 `client-proxy-system`）没开——它会带进 `windows-registry` 与 `system-configuration` 两个 crate。壳是 GUI 程序、从资源管理器启动，继承不到用户为命令行设的变量，于是「系统里明明开着代理，更新检查却直连 GitHub 然后超时」（用户实测：`error sending request for url (https://github.com/July-X/dsh-xlink/releases/latest/download/latest.json)`）。`net_proxy::routes()` 按「环境变量 → 平台系统设置」探测，返回**有序**的路由表：探测到代理是 `[代理, 直连]`，没有是 `[直连]`，末位恒为直连；`updater::run_routes` 按序试，第一条走通就返回。
  - 只回退**传输层**失败（`Reqwest` / `Network`）：签名校验、清单解析、版本号解析、URL 无效换一条路只会同样地失败，重试一遍还会让「第二次也这样」盖住第一次的真正原因。`ReleaseNotFound` 也算可回退——企业网关对任何地址回 404 是常见行为，把它当成「没有更新」就会静默漏掉一次更新。
  - 直连路由用 `no_proxy()` **显式**关掉代理（含环境变量里的那个）：回退到直连却仍被 `HTTPS_PROXY` 拉回代理，等于把同一条路试两遍。
  - 每次回退与最终失败都落 `shell-update-route` 事件日志（自动出现在「查看日志」面板）；失败文案点名试过的每一条路——用户看到的是「检查更新失败」一个现象，而下一步（起代理软件 / 关系统代理）取决于走的到底是哪条路。
  - 平台读法：Windows 读 `HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings` 的 `ProxyEnable` + `ProxyServer`（两者必须**同一个 hive 成对读**，拿 HKCU 的开关配 HKLM 的地址会得到用户从没配过的组合），`ProxyServer` 的两种写法（`host:port` 与 `http=…;https=…;socks=…`）都认，`socks=` 跳过（reqwest 没开 socks 特性）；macOS 解析 `scutil --proxy` 的字典转储。两份解析都是纯函数，在任何平台直接测。
  - **不归这一层管**：WebView2 / WKWebView 本身就跟随系统代理，pnpm / npm 读的是 npm 自己的 proxy 配置。再来第二条 Rust 出网路径时应当复用 `net_proxy::routes()`，不要复制一份探测逻辑。
- `lib.rs`：装配 + `setup()` 取目录（必须走 `kernel::data_dir`）+ `RunEvent::Exit` 兜底回收内核进程组。`harness` 与 `official-chat` 两个 webview 窗口通过 `capabilities/harness-remote.json` / `capabilities/official-chat-remote.json` 分别绑定 ACL；拉绳挂件只需要 `allow-focus-main-shell` 这条 IPC 命令，URL 都精确钉死（`http://127.0.0.1:*` / `https://chat.deepseek.com/*` 等四个官方对话 origin——DeepSeek、千问、MiniMax Agent，外加只在 Codex 登录校验通过时才出现的 `https://chatgpt.com/*`，不开通 wildcard 域名）<!-- 修正 C3 -->。`harness-remote.json` 直接授 `allow-focus-main-shell`，`official-chat-remote.json` 不授任何命令（拉绳属于窗口 chrome，由 `official-chat-strip` 页签栏 webview 承载、走 `allow-official-chat-tabs` 这条本地权限）。

## 内核生命周期

- **DSH 0.3 的存量配置迁移**：0.2.x 的 Agent Loop 会在配置中留下默认 `agents: []`；0.3.0 的两个预发布版本连空数组也拒绝，导致必需插件启动失败。壳在准备 0.3+ 实例时，仅从 profile / 实例的 `cordis.patch.yml` 中删除旧版写出的 Agent Loop 空数组，保留并发数、其他配置和注释。非空声明不是旧默认值，不自动删除，需按内核迁移指南通过 `ctx.agents` 创建或恢复。旧内核省略该字段仍默认空数组，可以回退。

- 安装：在 `<data_dir>/kernels/<version>/` 写最小 stub `package.json` 与 `pnpm-workspace.yaml`（`packages: ["."]` 把内核目录锚定为 workspace 根，防上层 workspace 泄漏）后执行 `pnpm add --prefix … --config.node-linker=hoisted --reporter=append-only @deepseek-ai/dsh@<version>`。安装完成后扫描官方子包版本错位：内核 monorepo 锁步发布（所有 `@deepseek-ai/dsh*` 子包同版本），主包却用 `^` 范围声明依赖，pnpm 会浮动到范围内最新——装 alpha.1 时 alpha.2 已存在就会装出「主包 alpha.1 + 依赖 alpha.2」的混装树，启动即报 `does not provide an export named '…'`。壳的对策是把扫描出的错位子包（含传递依赖）以 `pnpm.overrides` 钉到内核精确版本（pnpm ≥10 只认 `pnpm-workspace.yaml`，旧版只认 stub 的 `pnpm` 字段，两处都写）再重装一遍并复扫，仍错位则判安装失败。npm tarball 先写 `.part` 临时文件，完整下载后才 rename。安装成功后把该版本写进 `active.txt`（新装版本自动启用），不会自动启动内核；启动由用户在概览页明确触发 `start_kernel`。
- **上游漏发精确钉版时的降级兜底**（`kernel_deps.rs`，2026-09-29）：锁步发布的前提是每个子包都发了，现实里会漏。实测内核 `0.2.0-rc.2` 的传递依赖 `dsh-web-app@0.2.0-rc.2` 精确钉住 `@deepseek-ai/dsh-client-ui-settings-account@0.2.0-rc.2`，而后者在官方 registry 与 npmmirror 上**都不存在**（两边最新都停在 `0.2.0-rc.1`），pnpm 在解析阶段就以 `ERR_PNPM_NO_MATCHING_VERSION` 拒绝整棵依赖树，整个内核装不上。**换 registry 救不了**——这是发布事故而不是镜像延迟。壳的处理是：安装失败后从 pnpm 输出里解析出断边，查当前 registry 的已发布版本（即本轮 pnpm 实际使用的源：默认官方，探测到官方不可达时才落到镜像——降级目标必须在那个源上确实存在，否则重试还是同样的失败），给每条断边选一个**同一 `major.minor` 版本线内、语义化更低**的版本钉进 `overrides` 再重跑（最多 3 轮，覆盖「上游漏发多个子包」）。预检放在失败之后而不是安装之前，正常安装不多付一次网络往返。降级只对 `@deepseek-ai/` 命名空间生效；跨版本线一律不降级，宁可失败并明确告诉用户「上游发布不完整，换个内核版本」——壳无权替用户决定跨 minor 的兼容性。**稳定性层级同样不跨**：语义化里 `0.2.0-rc.2 < 0.2.0` 成立，只判「严格更低」会把正式版的需求悄悄换成 RC，而提示文案不会说这是 RC，用户拿到的内核就不是他以为的那个（`is_pre_release`）。降级是**明说**的：每条都进进度面板，并汇总进安装成功提示。
- 依赖钉版的三件事（写 stub / workspace yaml 的 overrides、装完扫锁步错位、漏发钉版的降级兜底）都在 `kernel_deps.rs`：`kernel.rs` 只负责起 pnpm 进程并按「退出码 × 产物是否就位」判成败。降级钉版必须**合并**进后续轮次的 overrides——锁步重装那一轮若覆盖写，包会被重新钉回那个不存在的版本，pnpm 立刻二次失败。
- npm 包解包由 `archive.rs` 在 Rust 内执行：只接受 `package/` 根、拒绝绝对/父级路径、符号链接/硬链接/特殊文件，最多 100,000 个条目、512 MiB 声明展开内容，并在临时目录校验后发布到目标目录。
- `node-linker=hoisted` 保证 `node_modules` 扁平，内核入口固定为 `node_modules/@deepseek-ai/dsh/lib/bin.js`（`kernel::KERNEL_BIN_REL`）；改布局必须同步该常量与 `start()`。
- `run_pnpm` 把 stdout/stderr 各用一个 drain 线程读入有界 mpsc channel，安装线程逐行回调 `on_progress` 并落盘日志——不要把两个管道放在同一线程顺序读取（会因管道缓冲区满而死锁）。
- **装包任务降优先级**（`child_priority.rs`，2026-09-29）：`run_with_progress` spawn 出子进程后，若可执行文件名是 `pnpm` / `npm` / `npx` 就设成 `BELOW_NORMAL`。起因是一次实测：dev 壳安装内核的 8 秒（19:09:08→19:09:16）里，**release 壳的工作台 webview 被重载**并撞上内核的启动顺序竞态（`renderSlot('root') before any 'root' registration`，记在 `dsh/desktop/last-incident.json` 的 `at=19:09:11`）。**不是两棵安装树互相污染**——同一时刻 release 内核一行输出都没有（最后一条停在 18:46:42，当天它启动过 12 次，每次都打一行 `dsh web: http://…`），而且 `dsh/desktop/` 与 `dsh/desktop-dev/` 物理不相交、壳代码里没有写另一个壳目录的路径。被打中的是工作台页面（真正的机制 2026-09-30 定案为 pnpm store 的 inode 侧信道，见下一条；当时归因为资源争用）。降优先级让 pnpm 在与内核 / webview 争 CPU 时让路，这一半仍是对的。**只降装包工具**：Node 探针（`smoke_load_native_modules`）保持正常优先级，它降了会误报「原生模块加载失败」，那是更糟的假阴性。
- **旧版共享 inode 兼容已删除（2026-12-15）**：`install_isolation`、`shared_storage` 状态字段、旧版「共享存储」标记与跨壳提示（`warn_other_shell_workbench` / `other_shell_workbench_notice`）一起移除了。新装仍固定 `--config.package-import-method=copy` 隔离 inode；三条内核树动作仍必须过 `ensure_own_shell_stopped`。事故机制与分层兜底见下文与事故档案。
- **「对面装包惊动本壳工作台」分四层处理**（2026-09-30 下午定稿；完整证据链、三个被证伪的理论与排查工具箱见 [case-2026-09-30-inode-side-channel-blackscreen.md](../incidents/case-2026-09-30-inode-side-channel-blackscreen.md)）。原始事故里用户丢的不只是页面，是**正在输入的那段话**（用户原话：「会导致 release 版的会话被中断，用户正在输入的东西丢失」）。四层各管一段，**只有第⓪层能让事故不发生**，后三层是兜底：
  - **⓪ 根治：内核安装用 `--config.package-import-method=copy`**。树持有全新 inode，装 / 删从此物理上碰不到对面的任何文件——连用户自己的 pnpm 项目也不再能惊动正在服务的工作台。代价：每个版本真实占盘约 450 MB（不再与 store 硬链接共享）、安装慢几秒；这是「已安装的内核是一棵独立的、不可变的树」这一语义的正确实现。**旧版硬链接树不再做检测和提示**：这套兼容已随共享 inode 检测一起删除。机械检查钉住这个参数不得被删。
  - **① 恢复动作等风停**（`package_activity.rs` + `recovery_backoff()`）。装 / 删的两端打一个跨壳信标（`~/.dsh-xlink/package-activity.json`，自过期 + 带写入方 pid + 原子写，是 AGENTS.md 那张表之外唯一一处有意的跨壳可变数据）。页面自愈刷新前经 `harness_reload_backoff` 命令问它（≤5s 一轮、上限 30 轮、IPC 失败按老行为 3s 照刷）；壳自动重建走 `recreate_when_quiet`（后台线程等风停、上限 240s、落地前重核内核在服务、单等待者）——2026-09-30 实测：落在风暴中的自愈刷新与自动重建都在几秒内又死一次，**落点比次数重要**。看门狗阈值放宽（`clamp(15s, 120s)`，只放宽不收紧、有硬顶）保留为防御。
  - **② 输入不丢**（`harness_draft.rs` + `harness_media.rs` + 注入脚本 `harness-draft.js`）。重载 / 重建前把输入框里**还没发出去的东西**交给壳落盘，页面起来后写回。四个非显然点：① 必须**经壳**——`recreate` 会换掉整个 webview，sessionStorage 直接没了；② 输入框是 **Lexical 富文本编辑器**不是 textarea，读用 `innerText`、写用 `execCommand('insertText')` + 读回来核对；③ 恢复必须**先在页面上找到能写的地方，再去壳里取**，因为 `take` 是读走即删的（否则草稿会在下次正常打开时凭空冒出来）；④ **存与作废是同一件事的两面**——发出去的那一刻盘上那一份就必须消失，否则下次打开工作台时那句已送达的话会自己坐回输入框。记草稿的时机是**停止输入 600ms 之后**而不是页面卸载时。
    - **作废怎么判**：发送时 Lexical 是**程序化**清空编辑器的，**不派发 `input`**，所以「空了」光靠监听收不到——页面每秒看一眼（只在内容真的变了时才动作，用户还在打字时让位给 600ms 停顿判据），本页存过且现在空了就走 `clear_harness_draft`；数据侧另一道：`stash` 收到「既没字也没图」即删除。**判据刻意用「可编辑元素里的字没了」而不是「点发送 / 按 Enter」**——内核换一版就可能换掉 class 名与文案。清盘有两个刻意的不作为：页面上一个可见的可编辑元素都没有时**不清**（黑屏那一刻很可能正是 composer 消失的时候，这时的「空」不是「发出去了」），本页没存过东西时**不清**（恢复失败放回盘上的那一份是用户唯一的一份）。
    - **图也一起保管**（字节与上限在 `harness_media.rs`）。图在核心里不是编辑器的一部分，而是 composer 卡片上那排 `blob:` 缩略图，**字节只活在那一个页面里**（`URL.createObjectURL`），页面上没有任何服务端副本，所以只能趁页面还活着时读出来交给壳。采集认 `[data-composer-card]` + `img[src^="blob:"]`（内核自渲染的语义钩子；会话里的图走 http(s) 媒体地址），**恢复走 paste**——2026-09-30 实测：往文件选择框塞 `DataTransfer.files` 再派发 `change`，`input.files` 确实被填上了但内核一张不收（React 的 value tracker 吃掉合成 change），往编辑器派发带 `clipboardData` 的 `paste` 则一次就中，且走的正是用户自己粘贴截图的同一条路（Lexical `PASTE_COMMAND` → `intakeFiles` → `createDrafts`）。注入后要**数一遍轨道上的图有没有变多**：没变多就是假恢复，按「文字成没成」分别处置——都没成就放回整份（输入框还空着，是干净的重试），**文字已回填就清盘**（再放回只会让下一次空的输入框收到重复文字）。上限 8 张 / 单张 4MB / 合计 12MB（比内核紧，因为它还要以 base64 过一次 IPC），存不下的**如实报出张数**并落进「查看日志」。**非图片附件不保管**：内核对它们走立即上传，页面上只剩一张文件卡片、拿不到字节，拿不到就不假装。
  - **③ 黑屏自己好，且别把额度一把梭**（`harness_window::recreate_after_fault` → `recreate_when_quiet` → `recreate`）。`report_harness_fault` 接上 `should_recreate_after_fault`；重建预算是**3 次 + 20s 冷却**（`MAX_REBUILDS` / `REBUILD_COOLDOWN`）——曾经是「每进程一次」，真机数据证伪了它：自动重建落在卸载风暴中间，新窗口 4 秒后又死、额度已尽，用户被晾在黑屏上 25 秒。手动「刷新工作台」先 `reset_budget` 清账，手动出路永远有额度。
  - **这一类改造最容易被单测骗过去**：③ 的判据是纯函数，把调用摘掉照样全绿。`check-invariants.mjs` 因此钉的是**接线形状**（命令层必须调 `recreate_after_fault`，而那个动作里必须问 `should_recreate_after_fault` 且走 `recreate_when_quiet`；安装参数必须含 copy），每个方向都反向验过。
  - **内核侧的两个缺陷仍归内核仓库**（见 AGENTS.md「范围」）：`client-hmr` 把 stat 噪声当重建推给活页面；换模块窗口里的槽位装配不变量会崩。四层是把用户看得见的损害压到接近零并消灭触发源，不是替内核修 bug。
- **壳侧事件落盘**（`shell_events.rs`，2026-09-29）：壳是 GUI 应用，`eprintln!` 在 Windows 上没有任何去处，而**只有后果、没有原因**的动作恰恰只走它（工作台窗口自动重载、给 pnpm 降优先级）。`shell_events::record(<逻辑名>, <行>)` 追加到 `<shell_logs_dir>/<kind>-<name>-<date>.log`，因此**自动出现在「查看日志」面板**（`list_log_files` 按 `.log` 收整个目录）。写失败只落 stderr，绝不阻断调用方。`harness_window` 的加载看门狗现在把「开始加载 / 加载完成 / 超时自动重载」都记进 `harness-window.log`——此前这类现象只能靠时间戳对猜。
- 切换活动内核只允许在**本壳**工作台已停止时执行：版本页在启动或运行期间禁用“切换”，`kernel::set_active` 经 `ensure_own_shell_stopped` 检查本壳的配置端口并拒绝运行中的服务，用户必须先调用 `stop_kernel`。**这条不管另一个壳**，理由见上面「跨壳判据只提示，不阻断」。
- **启动时默认做一次内核发布检查**（2026-10-03）：`App.vue` 的 `onMounted` 发一次 `checkUpdates(false)`，用户进内核版本页时列表已经就位，不必先点「检查更新」。**静默路径失败时不弹提示、也不清空 `store.releases`**——启动时网络抖一下就把上一份好数据抹掉，页面会从「有列表」跳回「点击获取」，比没检查更像故障。用户拍板不加 TTL，每次启动都真的打一次（后端仍有 60 秒进程缓存，所以刚开就手点不会打第二遍）。
  - **「可升级到哪一版」在 Rust 算**（`kernel::lifecycle::release_overview` → `pkg::releases::newest_upgrade`），前端因此不需要第二份 semver 实现。比较函数复用既有的 `shell::version::cmp_versions`——`releases.rs` 本来就 import 着它给三个 `fetch_*` 排序。这条判错代价是静默但持续的：`0.2.0` 与 `0.2.0-rc.1` 的先后一旦判反，每次启动都会误报「有新版本」。6 条单测钉住预发布段、空安装集、空列表。
  - **基线取「已装最新」而不是「活动版本」**：用户可能有意把活动内核停在某个旧版本上（某个插件只在那一版验证过）。只要那版已经装好，就不该每次启动都催他升到自己明确不选的那一版。
  - **`upgrade` 刻意不并进 `ReleaseList`**，而是新结构 `ReleaseOverview`：`list_releases` 的结果会进 60 秒进程缓存，而「可升级到哪一版」取决于本机装了些什么——放进会被缓存的结构，缓存就会把上一次的答案端给下一个调用者。拆成两个类型，缓存里只剩与本机无关的纯网络结果。
  - 组装逻辑放 `lifecycle.rs` 而不是 `commands.rs`：已装版本本就归前者管（`kernel → pkg` 已有先例，`kernel_deps.rs` 就这么调 `pkg::registry` / `pkg::releases`），命令层只负责转发，避免混入版本组装职责。
  - **一条已知边界**：`--autostart` 启动时窗口是收起的，此时发出来的 toast 用户看不见、到点自消。数据本身不受影响——他打开应用进内核版本页就能看到那一版与「安装」按钮，提示只是顺手指个路，不是唯一入口。
  - 对照：桌面端自身的更新检查**本来就已经自动**，且不走前端——`lib.rs` 的 `setup()` 里起 `updater::spawn_background_check`，3 秒后查、命中就发 `shell-update-available` 事件。插件 / 技能的更新检查则由 `activePanel` watcher 按需触发，开局停在概览页时不发。
- **启动失败的结构化定位**（`kernel/start_failure.rs`，DSH 与 MiniMax 共用）：失败带稳定的 `StartFailureCode`、发生阶段 `StartStage`、宿主族与实例上下文。`lifecycle::start_instance_detailed` 直接产出 `(stage, code)`（`AdapterError` 按类型映射：Pnpm/原生模块 → `prepare-dependencies`、端口占用 → `health-check`、版本/入口/profile → `prepare-instance` 等），守卫为每次失败尝试记录一次结构化失败（`boot_once` 记 `kernel-start-failure`，终态不再重复写同一原因）并直接写进事故，不再靠字符串二次分类；分类对英文标记大小写不敏感，「原生依赖」缺失归 `dependency_missing`。MiniMax、实例 API 的 Node 探测失败与 DSH 启动失败同样写 `Incident`；但 `StartupAborted`（壳退出 / 启动取消 / 代次改变）只写结构化日志，**不写或覆盖 `last-incident.json`、不消费 `pending-crash.json`**。日志行与事故的 message/attempts/log_path 经 `diagnostics::run::sanitize` 折叠 home 为 `~`、剥离令牌形状并截断 480 字符；`log_tail` 与前端健康字段（`health.message/stack/page_url`）改用同源脱敏的 `sanitize_preserving_length`，只脱敏不截断以免切掉堆栈尾部证据。已知原因码包括 `node_missing`、`node_unsupported`、`permission_denied`、`disk_unwritable`、`path_unavailable`、`kernel_version_unset`、`kernel_not_installed`、`entry_missing`、`profile_invalid`、`instance_prepare_failed`、`workspace_unwritable`、`dependency_missing`（原生模块/必需包缺失，建议重装该版本）、`dependency_failed`（依赖准备/安装步骤失败）、`preparation_failed`（技能同步、记忆/官网对话接线等启动前准备失败，不误导重装内核）、`log_unavailable`、`port_busy`、`orphan_process_running`、`global_agents_failed`、`adapter_unavailable`、`unsupported`、`spawn_failed`、`child_exited_early`、`ready_timeout`、`startup_aborted`、`other`。
- **慢启动保留 vs 挂死**（`lifecycle_state::ActivityWait`）：就绪等待的静默窗口仍是 120 秒，但只有连续静默满窗口（日志不增长等没有有效进度）才判挂死；同时有**总等待上限 15 分钟 / 最大延长 12 次**，持续有进度的错误循环最终也映射为 `ready_timeout` 并终止。DSH 看门狗观察同一实例的内核日志（含跨午夜的新日期文件与 `.1/.2` 轮转备份）的写入时刻变化，超过初始窗口仍有新增时记 `SlowStart` 阶段并顺延；MiniMax 启动循环观察日志增长，端口首次监听只计一次进度（之后不会仅因端口占用无限重置计时），同样带总上限。启动前对账先于 Node 探测，Node 缺失也会清理旧 ledger 并把上一轮崩溃摘要附到失败事故。显式 `restart_instance` 命令在同一把生命周期锁内完成复探 + 决策 + 停止 + 可选启动：`Gone`/`NotOurs` 按新鲜启动处理并交给对账；`Unknown`（进程仍在但身份无法确认）拒绝强制替换；`SameInstance` 按 `pid + 端口 + launch nonce + 账本记录的进程创建时刻（process_start_id）+ 响应时监听者 pid` 确认（防止 pid 被另一个同端口 dsh 内核复用后冒充同一实例；旧账本没有 process_start_id 时记日志后按 pid+端口+pid 文件+nonce 旧证据降级放行，有记录但当前查不到/不匹配仍判 Unknown），有应答正常重启；无应答但仍在完整 120 秒就绪窗口或日志（含 `.1/.2` 轮转备份与跨日同实例日志）近期有写入则保留慢启动（`KeepSlowStart`），且与就绪等待同样受 15 分钟总上限 / 最多 12 次延长约束（持续写日志的挂死实例不能无限保留），再次复探重新计算活性、仍无应答且无进度才判 hung 替换。`restart_instance` 是实例命令层的显式重启入口（UI 已删除无生产调用方的 `enablePlugin` 重启死分支，`startWorkbench` 只走 `start_kernel`）。
- **预期退出 vs 真正的意外崩溃**（`kernel/lifecycle_state.rs` + `runtime/lifecycle.json`）：每次成功派生写一份 `LaunchRecord`（pid、端口、launch nonce、进程创建时刻 `process_start_id`、启动时刻、`boot_id` / 单调 `boot_uptime_ms` 及持续更新的 `last_seen_uptime_ms` 心跳）。主动停止、退出应用、重启、启动失败收尾、孤儿回收只在确认进程仍是本实例存活内核（`PidIdentity::Ours` / `Liveness::Alive`，或自有 Child 句柄 `try_wait` 明确仍在跑；有自有 Child 时先看 `try_wait`：`Ok(Some)` 即视为已退出、`Ok(None)` 即视为存活，仅查询失败才回退外部探测）时写对应 `ExpectedExitReason`（`user_stop` / `app_exit` / `restart` / `system_shutdown` / `startup_failure` / `orphan_recovery`）；停止失败（StillAlive / Unknown）与孤儿回收失败统一经 `stop_with_expected_exit` / `clear_expected_exit` 回滚，DSH 看门狗 Hung/Aborted 也只在确认 `StopOutcome::Stopped` 后写 `startup_failure` 预期标记、失败时不写且不做无界 `child.wait()`（有界身份复查 2 秒并如实报清理失败），因此仍在跑的进程随后真实崩溃仍能上报；watcher 看到预期标记但进程仍 Alive/Unknown 时继续盯守，只有 Gone 才停。成功启动后挂后台看护线程（1.5 秒轮询）并在存活期间约每 30 秒推进 `last_seen_uptime_ms` 心跳（避免 1.5 秒轮询写放大），意外退出复用 `Incident` 写出 `cause: "crash"`、`reason_code: "unexpected_kernel_exit"`、`failure_stage: "running"` 并发 `harness-fault`；生产事故检测同时落 `pending-crash.json`：失败事故只 `peek` 并在 `Incident.prior_crash` 携带摘要（pending 独立保留，连续多次失败每次都能在事故面板与概览横幅看到同一崩溃摘要，摘要含时间与日志路径），recovered 成功事故展示 `prior_crash` 后静默消费 pending（保留 recovered `last-incident`，下一次干净成功不再重复弹），干净成功则由 `consume_crash_on_success` 消费一次、清掉 `last-incident.json` 并弹出该崩溃；损坏的 `pending-crash.json` 在消费时删除并记日志，DSH、MiniMax 与 `start_instance` 成功入口统一清理，不会每次启动重复弹。账本对账与看护用同一把 claim 锁去重；预期标记且 Gone → 清理不报崩溃；无标记且进程 Gone → 一次意外崩溃；只有不依赖墙上时钟的启动变更证据（Linux/macOS `boot_id`，进程内缓存一次，首次读取失败缓存 None 并记一次日志；或 Windows 单调 uptime 比较 `current < max(boot_uptime_ms, last_seen_uptime_ms)`）才归为 `system_shutdown`，墙上时钟校正不再触发误判/漏报。**已知缺口与残余风险方向**：没有挂 Windows `WM_QUERYENDSESSION` 等系统关机钩子；Windows 若 Fast Startup 使 uptime 不回退、新 boot 的 uptime 已超过上次最后观测值（含旧账本缺少心跳字段）或无法取得单调证据，无法证明重启时**不猜关机**，保守报为意外退出（假阳性方向是干净关机后多报一次崩溃；不会把真实崩溃错当关机吞掉）。`boot_id` 缓存意味着运行期间系统时间/快照不会变化（单次进程生命周期内 boot 不会变化）；macOS/Linux 的 `boot_id` 取自系统启动会话标识，不派生重复查询。

## 数据目录

外壳全部状态位于 `<dsh_xlink_home>/<family>/desktop/`（release build）或 `<dsh_xlink_home>/<family>/desktop-dev/`（debug build `tauri dev`），按**内核族命名空间**隔离（dsh 与将来的 mcode 各持一份，互不可见），由 `kernel::data_dir` 解析并在启动时创建。子结构：`kernels/<版本>/`、`active.txt`、`kernel.pid`、`quarantine.json`、`patches/`（补丁应用记录 `state.json` 与 `backups/` 原文件备份）、`tools/node/v<version>/`（托管 Node.js 运行时，见 `node_install.rs`）与 `tools/downloads/`（下载缓存）。**`logs/` 与 `settings.json` 已不在这里**：Shell 日志在 `<xlink_home>/shell/<mode>/logs/`（见下文「日志规范」），Shell 设置在 `<xlink_home>/shell/<mode>/settings.json`（`settings::settings_file(data_dir)` 只剩测试在用的 legacy 入口）。<!-- 修正 B4 -->

启动时 `setup()` 在 stderr 打印 `dsh-xlink: data_dir = <path> (family: <family>, build: dev|release)`，让用户一眼确认当前进程用的是哪个目录、哪个内核族。

### 平铺布局的一次性搬迁

v0.2.x 的平铺目录 `<dsh_xlink_home>/desktop[-dev]/` 会在启动解析 data_dir 时**整体 rename** 进 `<family>/`（同卷原子操作，active.txt / 内核安装 / quarantine 一起过去）。rename 失败时继续使用旧目录（宁可留在平铺位置也不让用户面对空的新目录）；新旧并存（上次搬迁中断）时以族目录为准、旧目录保留待手动清理。

### 优先级（`kernel::data_dir`）

1. `DSH_DESKTOP_DATA_DIR` 环境变量——完全覆盖目录路径（用于在外部盘上测试等场景）
2. `<DSH_XLINK_HOME 或 ~/.dsh-xlink>/<family>/<SHELL_SUBDIR>/`——family 来自实例注册表默认实例（`instance::default_family()`，回退 `dsh`）；`SHELL_SUBDIR` 在 release 是 `desktop`、debug 是 `desktop-dev`

**只有这两级，没有第三级**（2026-10-08 撤掉 `app_data_dir()` 兜底）。那条兜底原本的理由是「xlink home 不可写时宁愿在某个地方启动也不启动失败」，但它的代价是让同一个产品在两个平台上数据落在完全不同的地方：macOS 是 `~/Library/Application Support/<id>`、Windows 是 `%APPDATA%\<id>`，既不在 `~` 下面也不随 `DSH_XLINK_HOME` 走——「数据目录恒在 `~/.dsh-xlink`」这个承诺在 Windows 上并不成立，UI 显示的那条路径也会与实际写入处分家。

现在的行为：族目录建不出来时明确打印失败原因，**仍按 `<xlink_home>` 下的族目录继续**。此后每一次写入都会各自失败并报错，且错误信息指着同一条路径——比静默换到一个用户没预期的目录、事后在别处排查要好定位。`check-invariants.mjs` 的 `data-dir-platform-branch` 扫生产 Rust 钉住这条。

因此 `data_dir` 不再需要 `AppHandle`，签名是 `data_dir(family)`；`lib.rs` 的 `setup()` 是唯一生产调用方。

### 为什么 dev 和 release 用不同目录

`settings.json`（端口配置）、`active.txt`（当前激活版本）、`kernel.pid`（运行中内核的 PID）、`kernels/`（安装的内核）、loopback 端口都是**共享资源**。一个开发者同时跑 `tauri dev` 和已装的 release shell 时，两个实例会互相争端口（`port_open` 拒绝启动）、互相 kill（任意一方点"关闭工作台"就把对方的内核杀了）、互相覆盖 `active.txt` 和 `settings.json`。分目录 + 错位端口（debug 3091 / release 3090）让两边完全互不读对方的 state——dev 可以放心改端口、切内核、看 log，不会污染 release shell 的视图。

### 端口（`kernel::DEFAULT_PORT`）

- debug build：3091（release 默认 3090 + 1）
- release build：3090

`Settings::default()` 的 port 在 `settings.json` 缺失时用 `kernel::DEFAULT_PORT`；用户保存过的 port 优先。

## 窗口

窗口能力的复用接口、接入流程和当前代码审查见 [窗口核心能力设计与代码审查](window-architecture.md)。

- `main`（管理面板）：在 `tauri.conf.json` 中声明原生装饰、默认尺寸 1366×768 和不透明首帧底色；加载 `ui/` 静态资源，`capabilities/default.json` 拥有主面板的本地命令权限。系统负责边框、标题栏、窗口按钮和阴影；前端只在 loading 时于内容区顶部绘制脉冲扫光（常驻构建标识线已移除）。

### 历史：480px 窄版管理面板的 chrome 栏（2026-10）

**旧版顶部版本带铺满整窗**（2026-10-06）。`body.rel-build`（Gitea 绿 `#609926`）与 `body.dev-build`（鲸眼红 `#ff2d30`）是 body 的一层 `background-image`，两者的渐变终点都从半屏 / 四分之三屏（50% / 75%）拉到 **100%（窗底）**。**起点 α=0.25 与「0.25 → 0」这个降幅都没动**，只有覆盖范围变了——顶端浓度与色相保持原样，中段因拉长而更缓。画在 body 而不是 `.sidebar` 是必须的：内核 tab 上移为全局顶栏后，渐变若仍从 sidebar 起笔，顶部会被切成两段底色。以上是历史做法；后来的 `.app-shell::before` 2px 细线也已移除，`--build-color` 仅留给 Dev 调试浮钮的 release 预览配色，loading 时仍显示顶部脉冲扫光。

**当时主窗口固定 480 CSS px，所以 `theme.css` 里 `@media (max-width: 760px)` 那一整块是恒命中的常态布局，不是「窄屏兜底」**。这一块里 `.sidebar` 塌成顶部横向 chrome 栏：品牌区在上（logo + DeepSeek / Harness / 版本 + 更新），主菜单沉底成一排图标文字，下面才是 `main` 的面板内容。当时的宽布局（侧栏 208px 竖排在左）不会被看到。现行面板使用可缩放的原生窗口与左侧导航；下列尺寸只供追溯。

两处 2026-10-03 的调整：

- **「桌面管理台」与 `Harness` 同行**。它是副标不是第二行标题，摆成两行会让品牌区读起来像两个并列的名字。实现上把它塞进 `<p class="brand-tagline">` 里当第二个 flex item——外层这个 `<p>` 继续吃全局 `.brand div > p:not(.subtitle)` 的 14px/700，所以 `Harness` 的字号字重一个字没动；`.brand-tagline .subtitle { font-weight: 400 }` 负责把副标的字重压回常规（它继承的是给 `Harness` 的 700）。**限定在 `.brand-tagline` 之内，不去动全局 `.subtitle`**——那个类名还被 MigrationPanel 的副标复用。`flex-wrap: wrap` 留着：宽布局侧栏只有 208px 放不下时会退回两行，与改动前一致，降级而不是把 logo 顶走。⚠️ 这一改**没有省下高度**：品牌行高由 64px 的 logo 决定，文本块本来就没到 64px。
- **主菜单上下两侧的间距**。这是同一个视觉缝隙的两半：`.sidebar` 的 `gap`（品牌↔菜单）+ `.sidebar` 的下内边距 + 边框 + `main` 的上内边距，再加 `.menu-item` 自己的上下各 6px 内边距。侧栏是菜单的容器，它下面不需要留白，留白是内容区自己的事——所以三处各让一部分。2026-10-03 两轮累计（35px → 23px → **17px** 收在卡片顶上；34px → **26px** 收在菜单上）：

  | 位置 | 原始 | 当时调整后 | 由哪条决定 |
  | --- | --- | --- | --- |
  | 品牌文字底 → 菜单文字顶 | 34px | 26px | `.sidebar` 的 `gap: 10 → 2` |
  | 菜单文字底 → 卡片顶 | 35px | 17px | `.sidebar` 下内边距 `12 → 4` + `main` 上内边距 `16 → 6` |
  | 侧栏上内边距 | 12px | 8px | 顶栏贴着窗口上缘，本来就不需要 12px 呼吸 |

  上下两侧剩下的差（26 vs 17）**不是没调干净，是 64px 的 logo 行比两行文字（约 34px）高出的那截居中留白**——文字上下各空 15px，下面那 15px 直接并进「品牌↔菜单」的观感缝隙里。`.menu-item` 的上下 6px 不动：那是点击高度，动了会变小目标。

  左右与 `main` 的下内边距不动：内容区左右的留白是和面板卡片内边距叠出来的一层，下内边距关系到「内容到窗口底」，收紧它会让长列表末尾贴边。

  ⚠️ 上面这些数是 480px 视口下**逐像素量**出来的（扫描每行的亮像素数取文字带边界），不是估的。当时可调的是：这三段里只有 `gap` 与内边距是可调的，那 15px 留白不在 CSS 里，在 logo 尺寸上。

### 面板内的纵向密度（`.panel` gap 与设置页的开关行）

`theme.css` 里有两处管纵向密度，**都不在 `VersionsPanel.vue` 的私有样式里**，改设置页排布先看这两条：

- **`.panel { gap }` 当前是 16px**（Kami 合同 §3，`ui/test/panelSpacing.test.js` 钉死），落点是「页头 ↔ 正文」那段缝。它**作用于全部 9 个面板**（概览 / 用量分析 / 内核版本 / 插件 / 技能 / 记忆 / Hook / 局域网传输 / 设置），不是设置页专有。此前是 12px（按旧稿的密集排版调的），更早的两轮收敛（12 → 8 → 6）已被 Kami 合同覆盖。**同列的段间距不再靠这个 gap 分块**：2026-11-02 两套主题统一到夜航日志账页后，`.page-layout` 行缝归零、列缝 24px，段间距由卡片自带的上下 14px 内边距 + 1px 账页线提供——所以「把 gap 收到 4 及以下会不会糊成一块」这类推演已经没有对应物了。<!-- 修正 A5 -->

- **开关行的间距不在 `margin-bottom` 上，在行盒本身**。这是本条最反直觉的地方，也是连续三轮都在收却收不动的那一段：Element Plus 给 `.el-form-item__label` / `__content` 写死 **32px**（为单行输入框准备），给 `.el-switch` 的**外框**也写死 32px——而设置页这几行里没有输入框，最高的就是那个开关。于是行距 = 32（行盒）+ 6（margin）= 38px，**margin 只是零头**，前两轮光收 margin（22 → 12 → 6）注定收不动。三处必须一起改，少改任何一处那一行都还是 32px：

  | 改什么 | 从 | 到 | 为什么 |
  | --- | --- | --- | --- |
  | `.notify-form .el-switch` | 32px | **24px** | 真正可点的 `.el-switch__core` 只有 20px（EP 写死），外框那 12px 是纯空气。**把空白收掉，可点区域一颗像素没动**。不压到 20 及以下：20px 的 core 再贴边，两行会读成叠在一起。 |
  | `.notify-form .el-form-item__label` / `__content` | 32px | **24px** | **label 必须一起改**：EP 同样给它写了 `height: 32px`，只改 content 的话高的还是 label 那一侧，行高一点不落。 |
  | `.notify-form .el-form-item` 的 `margin-bottom` | 6px | **4px** | 收完行距 **38 → 28px**（24 行盒 + 4 margin）。 |

  同一行里的说明文字（11.5px）与「试听」文字按钮在 24px 行盒里放得下。`.settings-form` 是另一条（只 1 项，`margin-bottom: 0`），没动；`:last-child` 归零那条留着，最后一行后面不留空。

实测（480px 视口，扫描每行平均色的跳变找卡片描边与文字带，不是估的）：两张卡的描边之间是 **6 行空气 = 6px**；「后台常驻」三行开关的文字带在 **308 / 336 / 364**，相距 **28px**（原始 44px）。

### theme.css 的死规则排查

新增共享样式前先复用现有规则，并清理失去调用方的样式。2026-10-03 用「把 theme.css 里的 class 抠出来去 `ui/src` 全文搜」的方法找出 4 条**只在 theme.css 里被自己引用**的规则并删除：`card-head-with-logo`、`list-head-with-tip`、`notify-section-hint`、`origin-chip-local`（14 行），避免样式持续堆积。

⚠️ 这类扫描**有假阳性，不能照单全收**：`.panel-enter-*` / `.subrow-*` 这类 Vue `<Transition>` 按组件名自动生成、根本不出现在源码里的类名会被一并报出来。判据是「类名由框架按约定生成」而不是「文本搜不到」。





### 后台常驻（2026-10-02 起两平台统一）

关闭管理面板才通过 `shell::resident` 收进后台；原生最小化由系统处理，从任务栏 / Dock 恢复。两种操作都不停止内核、工作台与事件流；真正退出只由常驻入口图标的右键菜单「退出 Dsh-Xlink」发起，退出前若内核在跑会先经 `request-quit-confirm` 问一句。行为这一层在 `shell::resident`（跨平台唯一一份），两端只提供图标与菜单：

- **Windows**：`shell::tray`，通知区域托盘。十二档 `icons/tray-{dark,light}-{16,20,24,32,40,48}.png` 由 `include_image!` 编译期解码：按 `Personalize\SystemUsesLightTheme` 选浅色 / 深色两套，按 `GetSystemMetricsForDpi(SM_CXSMICON, …)` 选档，`watch_theme` 的后台线程等注册表变化换帧、`WindowEvent::ScaleFactorChanged` 重取（见 [icon-design.md](../ui/icon-design.md)）；收起时额外 `set_skip_taskbar(true)`（`ITaskbarList::DeleteTab`），恢复时补回。
- **macOS**：`shell::menu_bar`，菜单栏状态项。图标是**模板图**（`icons/menubar-{22,44}.png`，纯黑 + alpha），系统按菜单栏明暗自动反色——macOS 既不广播主题变化，我们也无法预知当前值，模板图是唯一正确形态。收起时顺带 `set_activation_policy(Accessory)` 把面板移出 Dock，恢复时改回 `Regular`。

菜单接线（「显示 / 退出」两项 + 左键叫回窗口）两端共用 `resident::build_background_menu`，只传各自的图标与文案。两端各写一份时曾有 14 行逐字重复（重复代码检测发现），而真正危险的是「退出」只改一端：用户会点到一个不响应的菜单项，界面上没有任何症状。

`lib.rs` 将 `CloseRequested` 交给 `resident::intercept_close`，后者仅拦截 `main`（`prevent_close()` 后调用 `hide_to_shell`）。收起那一刻窗口已隐藏，页内提示谁也看不见，因此**收起时不广播任何事件**；改由 Rust 在**从后台恢复**时补发 `shell-restored-from-background`，但只在本进程**发生过一次用户收起**（关闭主面板令 `HIDDEN_BY_USER` 置位；原生最小化不走这里）之后的第一次恢复才发（`RESTORE_HINT_SHOWN` + `HIDDEN_BY_USER` 双旗消费制，`consume_restore_hint`）——登录自启藏起壳后的第一次唤回是**静默**的：用户本进程里没收起过任何东西，「刚刚把窗口收进了后台」对不上他的动作（2026-10-05 用户反馈「提示经常触发」后收紧），前端弹 8 秒提示（可勾选「不再提示」）是唯一能讲清「程序还在后台、怎么找回来」的可见时刻；勾选写 localStorage（跨启动保留，dev 与 release 两个 webview 各存各的），此后该壳永远静默。恢复与收起各只有一份实现（`resident::show_main_shell` / `resident::hide_to_shell`），`lib::show_main_shell` 与工作台拉绳的 `focus_main_shell` 都调前者；**不要把动作抄回调用方**：Windows 上两边互调过一次，直接 `thread 'main' has overflowed its stack`。收起裸调 `window.hide()` 绕开 `hide_to_shell` 的代价是 2026-10-05 实测过的：macOS 激活等级没降到 Accessory，进程带着「在运行」小点的 Dock 图标、零可见窗口地挂在后台；且 macOS 的激活不会替我们显示 `hide()` 掉的窗口，所以 `RunEvent::Reopen` 抬不到工作台时必须兜底调 `show_main_shell`，否则那枚 Dock 图标点了没反应——接线由 `check:invariants` 第 17 项钉住。

### 登录自启（`shell::autostart`）

两个登录项开关**默认都关**：

- **登录时自动启动**：注册系统登录项。macOS 写 `~/Library/LaunchAgents/com.july-x.dsh-xlink[.dev].plist`（`RunAtLoad`，不用 `SMAppService`——它要求应用已签名且装在 `/Applications`，而 `npm run dev` 直接跑 `target/debug/` 时注册会静默失败，恰是最需要验证的场景）；Windows 写 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`（`windows-sys` 已在依赖里，`tray.rs` 也在用它读主题键）。dev 与 release 各注册自己那一份，标签不同。
- **登录时启动工作台**（`Settings::autostart_kernel`）：登录项拉起后连内核一起起。默认关——开机就占端口、起 node 进程、订阅事件流，多数用户不需要。

登录项里存的命令是 `"<current_exe>" --autostart`。**标记只认独立的那个 token**（`detect_autostart_arg` 逐参数比 `== "--autostart"`）：内核进程的命令行里也可能出现这个词（`dsh web` 的参数由用户自由填写），用 `contains` 扫整串会把那些情况误判成登录项拉起，于是面板凭空消失而用户没点过任何按钮。

自启拉起时**不显示面板**（`setup` 里在建窗可见前就经 `resident::hide_to_shell` 收进后台——必须走它而不是裸 `hide()`，否则 macOS 上激活等级留在 Regular，Dock 会挂一枚点了没反应的「在运行」图标，见「后台常驻」一节），菜单栏 / 托盘图标是全部可见痕迹；是否顺带起内核由 `should_launch_kernel_on_autostart` 三重判定：开关已开 ∧ 本次确为登录项拉起 ∧ 已安装版本存在。启动在**后台线程**发起（要派生 pnpm / node / 内核并等端口就绪，最坏几分钟，而 `setup` 跑在 Tauri 主线程上）。`start_kernel_blocking` 是 `start_kernel` 拆出的无 Channel 主体——自启那一刻没有任何前端在场，进度只能落 stderr（进日志文件），伪造一个 `Channel` 没有意义。

**内核仍随壳一起停**（用户 2026-10-02 拍板）：常驻指「关窗不退出」，不是「壳退出后内核继续服务」。`RunEvent::Exit` 回收内核的逻辑一行没改，因此不需要跨进程认领协议，也就不会出现「壳退出了端口还被谁占着」「下次启动认不认得这个孤儿」那类问题。

## 磁盘用量（`src-tauri/src/diskusage.rs`）

**只读报表，刻意没有任何删除入口**（用户 2026-10-02 拍板）。四个分类：内核版本（DSH 的 `<data_dir>/kernels/<version>/` 与 MiniMax 的 `<xlink_home>/mcode/<同一壳模式>/kernels/<version>/`）、实例数据（`<xlink_home>/kernels/<family>/instances/<id>/`）、插件 / 技能 / 备份、壳日志（两个壳分开列，因为它们本就是分开写的）。UI 在内核版本面板底部，按需加载——一次全量 walk 本机实测 290ms / 25828 个文件，放进 `onMounted` 会让「点进版本页」变慢，而用户未必想看占用。

**「内核版本」一栏合并两个内核的已装版本**（2026-11-08 用户要求「磁盘用量也要加上新内核的占用」）：MiniMax 的受管安装树与 DSH 同壳模式并列，所以模式从 `data_dir` 的目录名读回（拿不到已知模式、或 `data_dir` 本身就是 mcode 树时不扫，避免同一棵树数两遍）。MiniMax 的行名带内核前缀（「MiniMax 0.1.7」）、id 带 `mcode-` 前缀避免与 DSH 版本撞 v-for key；没有 MiniMax 安装树时不显示该行，也不记进「读不到」——那是没装，不是读失败。

四个分类**左右各一个，恒两列**（`repeat(2, minmax(0, 1fr))`）。每格是**瓦片卡片**（浅底 + 细边框 + 圆角 10），参照「套餐用量」窗口 `.usage-overview-stats` 的做法——瓦片的「标题 / 主数字」自成一块，比裸文字列表更容易扫读。**条形只画在分类级**（回答「这块占全部的多少」），条目里不再重复画：四张瓦片各画一次、每张下面 N 个条目也画一次，图会碎成一片蓝，而人只会先看分类级那个。条目单行两段（名称 / 字节数），顶部一道细线把「分类自己的数」与「下面这些条目」分开。

**分类的顺序固定，不按占用大小排**（2026-10-16 用户要求：「固定显示位置，不要因为空间占用改动位置。『内核版本』放到第一个位置」）。`measure` 依次 push：内核版本 → 实例数据 → 插件 / 技能 / 备份 → 壳日志，**没有**收尾的 `groups.sort_by(bytes)`（改之前有，于是清理一次、升一次内核，四张瓦片就重新洗牌一次，用户下次找「实例数据」得重扫全表）。条目**仍按字节降序**——用户问「哪个最占地方」时是从上往下扫的，而那几行本来就是同一类里可比的项：分类位置与条目排序是两件事。判据 `diskusage::tests::groups_keep_a_fixed_order_regardless_of_size`（两次测量的占用刻意不同，只测一次的话大小不变、按大小排也不变，判据会绿在一个它没验的形状上）。

**列数写死成两列，不用 `auto-fit`**。这一条历史上用 `repeat(auto-fit, minmax(320px, 1fr))`，更早还用过 186px 的下限：2026-10-03 在 480px 宽的窗口里 `280 × 2 + 8 > 424`，auto-fit 判定放不下两列而回落单列，于是**代码里已经是两列、界面上却仍是一列**。主窗现在可缩放；写死是为了让两列成为**结构**而不是默认窗口宽度的巧合（`auto-fit` 会在任何一次宽度变化下重排成 1 列或 3 列，而这张表是「位置即记忆」的那类界面）。`minmax(0, 1fr)` 的 0 下限不能省：`1fr` 的下限默认是 auto，内容宽于列宽时会把列撑开。网格用 `align-items: stretch` 而非 `start`：四格条目数不同，`start` 会让同一行两格的底边错开——那不叫「左右对称」。

瓦片内**标题与主数字同行**（标题吃剩余空间 + ellipsis，数字 `flex-shrink: 0` 靠右）。中间试过上下两行，但那让每张瓦片多占一行高度，而两列并排省纵向正是这里的目的。取舍明确：长标题（`插件 / 技能 / 备份`）截断时可悬停看全，悬停挂的是 `el-tooltip` 而不是原生 `title`（原生 title 要悬停约 1s 才出、样式也与界面不一致），`350.1 MB` 必须完整可读——**宁可少看几个字，不可看不清主数字**。标题过长这件事后来被「缩写 + 悬停」从根上解决了：186px 里现在放的是「实例数据」而不是「实例数据（会话与附件）」，不靠 ellipsis 救。

**四个类型各配一色，且按 `group.id` 取表而不是按 label**（2026-10-06）。`USAGE_TYPES`（`VersionsPanel.vue`）以 `kernels` / `instances` / `stores` / `logs` 为键，各给一组 `{color, tip}`；同一个 `--usage-color` 驱动标题前的小圆点、占比条与容量胶囊三处（分三处各写一次颜色就会出现「圆点一种色、条另一种色」的分裂）。按 id 而非 label 是因为 **label 是文案**：改一次「实例数据」不该让配色与说明一起失配。未知 id 回落 `--accent`，新加一类忘了配色时仍然看得见，而不是渲染成空白。色值与 `usage/usage.js` 的 `MODEL_COLORS` 指向**同一份源头**——`theme.css` 的 `--chart-1..8`（Kami 合同 §4.1：图表分类色只认这八个自定义属性，两套主题各一份）：`MODEL_COLORS` 是 `usage.js` 的模块私有常量（只导出 `modelColor()`），`USAGE_TYPES` 四个键写的是 `var(--chart-1..4)`，两边各自增删条目时互不牵动。<!-- 修正 C2 -->

标题气泡的内容优先级是**「这是什么、能不能删」> 缩写全名**：内核能删、实例数据是用户会话、插件技能可重下、日志随时可清——这四件事的差别光看标题（「内核版本 / 实例数据 / 插件… / 壳日志」这类中性词）根本看不出来，而这正是用户点进这块区域要答的问题。`detail`（后端给的缩写全名）只在上面那句没提到它时才补一行。

主数字 15 → 12.5 → **11.5px**、标题 11.5 → **11px**（两轮都出自 2026-10-03 的「再缩小一点，让 UI 更紧凑」）。11.5 不是随手取的档位：186px 宽的瓦片里，数字占 15px 时「内核版本」与「878.2 MB」之间只剩 6px，`justify-content: space-between` 会逼着截标题才能放下两头——**同行两段的最坏情况就是这里**。标题比数字低半档，是让两者不抢同一档视觉重量（`700` vs `600` 的字重差在小字号上已经不够用）。

**主数字是右缘的胶囊 badge，标题是裸文本**（用户「容量文字和标题要有风格区分，容量文字再缩小一点，带上边缘 badge 效果」）。区分靠两件事，**都不是再调一次字号**：① 颜色——标题是 `--text`（说这是什么），容量是 `--accent`（这是一个量出来的值）；② 形状——裸文本 vs 胶囊。两个 11px 上下的文本并排，不换底色就还是「标题 + 标题」，而这一行恰恰不该被读成一句标题。胶囊写法沿用本仓已有的 chip 词汇（`.status-pill` / `.brand-update`），不另造一套。

⚠️ **badge 不许把瓦片头撑高**：正文 `line-height` 是 1.5，12.5px 裸文本的行盒 18.75px；badge 用 `11.5 × 1.45 + 上下各 1px 描边 ≈ 18.7px`，正好持平。实测四张瓦片整块高度改前改后都是 **248px**（480px 视口下逐像素量出来的，不是估的）——所以「加一层 badge」和「让 UI 更紧凑」这两条要求没有互相打架。

占位条轨道用 `rgba(255,255,255,.08)` 而不是 `--bg-soft`：瓦片底色**就是** `--bg-soft`，用同一个值画轨道等于什么都没画，占据的百分比条看不出「还剩多少」。

### 缓存、新鲜度与「刷新」（用户 2026-10-07 修）

扫描结果按 `FRESH_MS = 24h` 判新鲜度并落在 `<data_dir>/disk-usage-cache.json`（按壳模式分家，dev 与 release 各存一份）。缓存文件自带 `CACHE_SCHEMA`（当前 4）：<!-- 修正 B2 -->**扫描口径变了就抬一版**（2026-11-08 加入 MiniMax 受管安装树即是如此），版本不匹配或旧格式（裸 `DiskUsage`）按「没有缓存」处理、老实重扫一次。少了这一步，新口径的数字要等满 24 小时才会出现，用户会以为这一版根本没生效。`disk_usage` 的分支由纯函数 [`plan`] 决定，好处是判据能脱离 Tauri 测：

| 缓存 | `force` | 走哪条 | 返回 |
| --- | --- | --- | --- |
| 新鲜 | 否 | `Answer` | 缓存，`backgroundRefresh: false` |
| 陈旧 | 否 | `Answer` | 缓存，`backgroundRefresh: true`，同时后台线程重扫 → `disk-usage-refreshed` 事件回填 |
| 任意 | **是** | `Scan` | 阻塞线程真扫一遍，返回的一定是此刻的数 |
| 没有 | 否 | `Scan` | 首次运行只能同步扫一次 |

**`force` 排在新鲜度判定之前，这是修掉的那个 bug**。原先命令没有这个参数，缓存新鲜时直接 `return Ok(cached)`、连后台线程都不起；而缓存一天才刷一次，于是「点刷新」几乎永远落在这条分支上——按钮是个空动作，界面上完全看不出它没生效（用户报的是「刷新按钮，没有正确扫描磁盘占用」，本机当时缓存只有 15.16 小时）。单测 `force_scans_even_when_the_cache_is_fresh` 特意用**新鲜**缓存当夹具：陈旧缓存本来就会触发后台重扫，拿它当夹具会让这条用例在 bug 存在时照样通过。

自动加载与「刷新」按钮走同一个命令但语义相反，所以前端刻意分成两次调用：前者不传参（每次进面板都重扫 2.5 万个文件没道理），后者传 `true`（用户明说现在就要新数字，此时回缓存等于没听见）。

**返回体从 `DiskUsage` 变成 `{ report, backgroundRefresh }`**，是为了让前端那个「后台正在重新扫描…」的转圈真的能亮。它此前是个**死标志**：只有收到事件时被置 `false`，没有任何地方置 `true`。而判据没法由前端自己推——「缓存新鲜、没重扫」与「后台重扫刚结束」这两条路径在前端长得一模一样，都是 `invoke` 立即返回。补这个信号时还多带了一条约束：`backgroundRefresh` 只在后台线程**真的起来了**时为真（`spawn_refresh` 改为返回 `bool`），否则线程起不来而转圈永远停不下来，比没有转圈更糟。

> **同一份 scoped style 里出现重复选择器会静默覆盖**。2026-10-03 一次脚本替换漏了尾巴，`VersionsPanel.vue` 末尾残留了上一版的 `.usage-bar` / `.usage-entry`，把轨道底色压回 `--bg-soft`、把条目重排成三段 grid。症状是「改了样式却有一半不生效」，而门禁与构建都不会报。改这类大段样式后值得核一遍：编译产物里每个选择器应只有一份定义。

版本列表的行距也一并收紧（theme.css 里 `gap: 6 → 2`、行内边距 `8/10 → 5/8`、分组 `gap: 8 → 4`）。收紧后 npm 列表的限高从 123px 改到 **91px**：行高按新值 ≈ 30px 算，`30 × 3 + 2 × 2 = 94`，留 3px 余量。**宁可少露半行也不裁半行**——被裁掉半截的那一条会被读成「这一条被压扁了」。

**两段式加载 + 一天新鲜度**（用户 2026-10-03 拍板）。`disk_usage` **立刻返回**：有缓存就返回缓存（哪怕一天前的），没有才同步扫一次；缓存陈旧时另起线程重扫，扫完经 `disk-usage-refreshed` 事件回填。于是进面板时数字马上在（不用等那 290ms 的全盘 walk），随后自己更新到最新值——形状参照 `ui/src/usage/usage.js` 的 `loadUsageSummary`（先给上次结果、静默跟上）。**缓存新鲜时不重扫**，那正是「一天一次」的意义；更短会让每次进面板都重扫 2.5 万个文件，更长则让刚装完内核的用户看到一天前的数字。缓存文件在 `<data_dir>/disk-usage-cache.json`——**放 data_dir 而不是 xlink_home 根上**，它按壳模式分家，dev 与 release 的数字不会互相覆盖。

两处判据有测试钉住：① `measured_at == 0`（时钟落在 1970 之前）判成陈旧去重扫；② `now < measured_at`（系统时钟被往回调）**不能**把新鲜缓存判成永远过期——无符号减法下 `wrapping_sub` 会绕成巨大值，于是每次调用都重扫而缓存形同虚设，必须用 `saturating_sub`。反向验时把 `saturating_sub` 换成 `wrapping_sub`，时钟回拨用例立刻变红。缓存文件损坏（半截 JSON）读作 `None`，退回同步扫描——用户看到「重新算的数字」，而不是一张永远空白的报表卡在界面上。

报表要标出扫描时刻（「今天 14:20」/「3 天前」）：一张不标注时间的占用表，用户无从判断该信几分。超过一天的直接写「N 天前」——具体日期需要被看见，模糊的相对时间不够。**但这行字现在不在界面上，而在标题旁 ⓘ 的 tooltip 里**（2026-10-03 用户要求「说明文字移动到 tooltip 中」）。判据跟着挪的是**可见性，不是保留**：扫描时刻一句仍然完整可问，只是与「不跟随软链、硬链接无法识别」那段算法注脚住进了同一个弹层。原因是它是「该信几分」的注脚而不是主信息——每屏常驻一行只为说「一天刷一次」不值。⚠️ 搬进 tooltip 意味着 `usage-stamp` 这个类名在模板里已无使用者，CSS 必须跟着删干净：留着一条没有宿主的选择器，下一个人改样式时会以为它还在生效。

**给用户看的名称不是目录名**。壳模式的技术标识 `dev` / `release` 在报表里显示成「开发版 / 正式版」；默认实例 id 同理（`default` → 正式版、`default-dev` → 开发版）。**只映射这两个已知值**，不按「含 dev 就改写」的规则去动其它 id——用户自建的实例可能叫 `dev-work`，那是他们自己起的名字，报表没有资格改写（`id` 字段本身保持目录原名，它是缓存键也是路径标识）。仓库其余地方的 `dev` / `release` 都在代码注释与文档里，是给开发者看的，不动。

**名称分「行内缩写 + 悬停全文」两截**（2026-10-03 用户「标记要精简缩短，详细信息用 hover 文本显示」）。瓦片只有 186px 宽，`实例数据（会话与附件）` 会被截成「实例数据（会话与附…」，而**「装的是用户会话」这句恰恰最不能被截掉**——它告诉用户那 352M 不是可回收的缓存。所以 `UsageEntry` / `UsageGroup` 各多一个 `detail` 字段：`label` 放缩写，`detail` 放全文，空串表示与 `label` 相同（前端 `detail || label` 回落）。砍掉的是**同一张瓦片里已经说过一遍的限定词**：壳日志瓦片里的「壳日志（正式版）」→「正式版」，实例瓦片里的「正式版（dsh）」→「正式版」，分类的「实例数据（会话与附件）」→「实例数据」。

三条纪律：

- **缩写规则只有一份实现，在 Rust 侧**。前端**不许**按「含括号就砍掉」「含 `（dsh）` 就去掉」这类正则反推——那正是 `dev-work` 被改写成「开发版-work」那类事故的形状。哪些部分是冗余的，只有拼得出这个名字的地方知道（`friendly_id` 就在那儿），前端拿到的是**已经算好的两种形态**。
- **缩写不许带走信息**。凡是行内被砍掉的限定词，必须原样出现在 `detail` 里。这条由 `short_labels_keep_the_full_text_for_hover` 钉住：把 `detail` 填成 `label`（等于回到「只有缩写」）用例变红；把 instances 分类的 `detail` 清空也变红。风险是它**静默**的——数字照常显示，只是用户再也没法判断那 352M 是不是自己的会话。
- **`detail` 不给 `#[serde(default)]`**。旧缓存文件缺这个字段会反序列化失败 → `read_cache` 读作 `None` → 重扫一次（290ms）。这是**故意的**：给 `default` 能省掉一次重扫，代价是升级后最长一天内所有人的悬停全文是空的，而那正是「别把会话当缓存」这句话唯一在的地方。



**不给删除入口的理由不是怕担责，而是这里没有安全边界可守**：本机实测最大的两块是内核 `node_modules`（507M）与**实例 DSH home**（352M，装的是用户会话与附件）。壳无法替用户判断那 352M 里哪些他还记得要——按分类给删除按钮，等于把不可逆操作交给一个做不了这个判断的一方。给只读数字，用户自己用 Finder 处理。

三条实现上的硬性约定：

- **不跟随符号链接**。用 `entry.file_type()`（lstat 语义）而不是 `path.is_dir()`（stat 语义）：内核树里 pnpm 的软链指向 store，跟随会把同一份字节数数两遍。`du` 不加 `-l` 也是这个口径。反向验时改成跟随，1000 字节的用例直接变成 3000（目录软链被走进去两轮）。
- **`measure(data_dir, home)` 把两个根目录做成参数**。不是图省事：它一旦内部调 `xlink_home()`，测试就会扫到用户真实的 `~/.dsh-xlink` 并往里写临时文件。参数化让测试能指向临时目录。
- **读不到的目录如实上报**（`unreadable` 字段），不静默吞掉。少算了一块却报「合计 1.4G」比不报更糟——用户会以为那就是全部。

`DiskUsage.total` 字段叫 `total` 而不是 `total_bytes`：`check-invariants` 的 ipc-fields 那条按**字段名全局**匹配（扫到任何 camelCase 结构体字段就把其 snake 形式记为「前端读到就是错的」，不区分同名字段属于哪个结构体）。此前已移除的迁移面板里有一个未套 `rename_all` 的 `total_bytes` 结构体，两者撞名会被误判成 9 处前端 bug；结构体已随向导删除，字段名保持不变以免再触雷。改名比削弱门禁便宜——那条判据本身是对的，前端读 snake_case 拿到 undefined 这类 bug 真的存在，它只是分不清归属。

### 下钻（`disk_usage_children`，2026-10-11）

报表只统计到「版本 / 实例」这一层；用户问「666.5 MB 里到底是什么」时，点瓦片里的条目行就地展开它**下一层**子项的占用，展开过的行可继续往下点。三条设计决定：

- **同一份 `UsageEntry`，只多一个 `is_dir`**。子项列表由 `child_entries` 产出，排序、占比口径与 `build_group` 一致——展开后的列表与瓦片读起来是同一张表，不是另一套界面。只有目录能继续下钻，文件是叶子（`pnpm-lock.yaml` 常常就是「这层为什么这么大」的答案，但它没有「里面」）。**`is_dir` 带 `#[serde(default = "default_true")]`**：报表条目本来就全是目录，旧缓存缺字段时按目录读回，升级后不用先刷新一次才有展开箭头。方向与 `detail` 故意不给 default（见上）相反，因为缺 `is_dir` 的代价是整棵树点不开，缺 `detail` 只是悬停空一句。
- **路径按不可信输入对待（`scope_to_home`）**。`path` 由前端传来，它唯一合法的来源是报表里后端自己填的 `path` 字段，但命令仍先 `canonicalize`（顺带验证存在），再要求落在 `xlink_home` 里，越界一律拒绝——下钻只该能在壳自己的数据目录里走，否则这条命令就成了一个通用的「随便哪个目录有多大」探测器。两边都 canonicalize 再比前缀：macOS 的 `/var → /private/var` 这类前缀软链，字面上比会误拒。
- **按需统计、前端缓存、随报表失效**。每层展开才调一次命令（走 `commands::blocking`——`node_modules` 一层就是几万个文件，和全量报表同量级）；`ui/src/kernel/DiskUsageTree.vue`（递归组件，自引用渲染下层）按路径缓存结果，收起再展开不重扫。报表一换（`stamp` = `measuredAt` 变化）缓存作废重取、展开状态保留——旧数字配新报表会让「展开后的加总」与瓦片对不上。根层限高 220px 内部滚动：下钻可以很深，页面高度不该跟着树一起长（与发布列表同一条纪律）。字节格式化 `formatBytes` 从 VersionsPanel 搬进 `shell/labels.js` 与树共用——单位口径只有一处定义，两张表才不会各说各话。


- dev 调试面板（仅 dev 构建，`ui/src/shell/DebugPanel.vue`）<!-- 修正 A1 -->：右下角 🪛 浮按钮打开，唯一动作是「模拟正式版外观」。打开后把 `rel-build` 类挂上 body（复用 release 的绿渐变背景），**并收起 dev 专属内容**——设置页的「模拟一次任务完成」、概览页版本号的「（dev）」后缀，以及面板里那份钩子速查。它们只读 `store.devUi`（= `dev_build && !releasePreview`，由 `store.applyBuildClass()` 唯一写入，首帧从 body 类兜底以免 HMR 后 dev 入口先隐藏再闪回）：新增 dev 专属内容时必须走同一字段，否则 release 预览只演出了半个正式版。**浮按钮不走这个字段**：它在两种模式下都留在右下角（预览中换成 Gitea 绿以示区分），否则切进 release 预览就没有回头的入口了——刻意不做键盘快捷键，切换靠这个按钮。预览标志只在内存里，重启应用即复位；预览只改界面，不改外壳行为（`dev_build` 仍是 true，Rust 侧一概不动）。**面板不会在切换预览时自动收起**：Element Plus 的 switch 在 `handleChange` 里先发 `change`、再用 `nextTick` 写模板 ref `input.value.checked`，同步卸载开关会让那个回调拿到 `null`，在控制台留下一条 `Unhandled Promise Rejection: Cannot set properties of null (setting 'checked')`（实测于 element-plus 2.14.5）。要收起面板请另找时机，不要挂在 `@change` 触发的 watch 上。

- `harness`（工作台）：`open_harness` 在新 OS 线程里 `WebviewWindowBuilder::new(...).label("harness")`，先对日志中的 launch-token URL（旧版内核则对裸地址）做 loopback HTTP 探针，确认可用后加载；不设 `closable(false)`——macOS 交通灯红灯与 Windows × 关闭按钮保持可用，用户可随时自己收起工作台窗口，内核与任务继续在后台运行、随时可经「打开工作台窗口」重新打开，收起窗口不会丢内核会话；由 `stop_kernel` 用 `destroy()` 主动回收窗口并停止内核。`capabilities/harness-remote.json` 授权壳自己的命令（`allow-focus-main-shell`、`allow-report-harness-fault`、`allow-harness-reload-backoff`、草稿三条、`allow-acp-workbench-confirmation`、`allow-acp-preset`（工作台「设置 → 模型」页尾的 Gemini · Antigravity 卡片只读写角色 / 记忆 / 三个只读工具开关）、`allow-openai-account`、`allow-memory-injection-notes`、`allow-memory-pending-count`、`allow-window-appearance`、`allow-get-shell-theme`、`allow-show-workbench-edit-menu`、`allow-notification-navigation`、`allow-hook-analysis`）**外加 `opener:allow-open-url` + `opener:allow-default-urls`**<!-- 修正 A4 -->——后者不是壳写的调用方：`tauri-plugin-opener` 会把自己的点击拦截脚本（`init-iife.js`，`open_js_links_on_click` 默认 true）注入**每一个** webview，点 `target="_blank"` 外链或 Ctrl+点击时调 `plugin:opener|open_url` 且不接 `.catch`，2026-10-15 由此产生一条未处理异常，被 `harness-health.js` 当成工作台故障上报、再被 `guard.rs` 误归因到内核（那条 ACL 拒绝与内核无关，是当天日志里的版本不兼容告警把它带偏的）。两条 opener 权限缺一不可：只授命令会被该命令自己的 URL scope 校验（tauri-plugin-opener `src/commands.rs`）改成 `ForbiddenUrl`，仍是同一种拒绝；也不用 `opener:default`，那会顺带授 `allow-reveal-item-in-dir`，工作台页面用不上。URL 锁 `http://127.0.0.1:*`；`allow-report-harness-fault` 还会在 Rust 命令层校验 webview label 必须是 `harness`。窗口的 `on_new_window` 由 `harness_window::new_window_response` 统一接管：内核自己发起的 `window.open`（登录预开 `about:blank` 授权页、终端里的链接）建一扇**壳托管**的临时窗口（`NewWindowResponse::Create` + `window_features`，继承 opener 的尺寸 / macOS webview 配置 / Windows 环境；label 前缀 `workbench-popup-`，只注入 `no-context-menu.js`），普通 `http(s)` 外链仍交系统浏览器，其它 scheme 拒绝——既恢复内核原本的流程，也不在壳外长出无主窗口。窗口标题经 `on_document_title_changed` 跟随内核的 `document.title`（会话名），窗口 `Resized` 事件与页加载完成时把 `data-fullscreen` 同步给内核布局（这两个能力官方 Electron 壳分别由窗口标题同步与 desktop preload 提供）。
- `official-chat`（官方对话，多页签）：`open_official_chat` 在新 OS 线程里建一个裸 `WindowBuilder`（label `official-chat`，需 tauri `unstable` feature），再 `Window::add_child` 挂两类子 webview——顶部 `official-chat-strip`（加载本地 SPA `index.html?chatstrip=1` 渲染页签栏，保留 `window.__TAURI__` 故能调 `official_chat_tabs` 读页签列表 / `switch_official_chat_tab` 切换活动页签；该 webview 同时直接承载拉绳挂件——详见下面 `pullstring-launcher.js` 那条）与 `OFFICIAL_CHAT_TABS` 的内容 webview（`official-chat-tab-{i}`，开窗时全部挂载：首个立即可见，其余在后台线程预热加载）。**可见性时序由状态机 `official_chat::OfficialChatRuntime` 决定**（2026-10-24 用户反馈「点击 tab 切换后网页延迟很久才加载出来」后的修法）：新建的 webview 默认可见（wry 的 `WebViewBuilder` 默认 `visible: true`），会在自己加载完成前盖住旧页面，因此创建后立刻隐藏；目标页签未就绪时**不切**，旧页面继续显示，等 `on_page_load(Finished)` 到了才切——切换点是「新页面已经好了」而不是「用户点了」；用户点中后 1.5s（`OFFICIAL_CHAT_REVEAL_GRACE`）仍未就绪的页签会被**先显示出来**（页面继续加载、转圈不收——隐藏 webview 里风控挑战页无法完成，`Finished` 永远等不到，2026-10-30 用户要求）。已创建页签隐藏而不销毁，以保留状态。判据在 `check-invariants` 第 35 项，状态机行为由 `harness::official_chat` 的单测钉住。**页签表在开窗那一刻求值一次并快照进 `AppState::official_chat_tabs`**：固定页签恒在，`OFFICIAL_CHAT_OPTIONAL_TABS` 里的 ChatGPT 在「本机 Codex 登录可用」（`usage/subscription_codex::chatgpt_web_available`，判据与额度查询同源）时**追加在末尾**。之所以快照而不每次现算：页签下标就是内容 webview 的 label 后缀，而 Codex 令牌会自行轮换（`active_usage` 认 `exp`），现算会让条带渲染、建址与 relayout 各自读到不同的一份名单，同一个下标解析出另一个站点；快照让整轮复用同一份，下次开窗再按当时的登录态重新求值；`refresh_official_chat_surface`（`harness::session_surface::refresh` 在 `OfficialChat` 分支上的转调）在窗口显示后的下一条主线程消息以及 `Resized` / `ScaleFactorChanged` / `Focused(true)` 事件中把页签栏钉顶、内容铺满下方<!-- 修正 B5 -->；父窗口在创建子 WebView 前即为可见；若 AppKit 仍返回 provisional client size，初始布局使用请求的 1366×768 logical size；重排路径同样拒绝小于 38pt 的临时小尺寸，并在窗口落定后补一次延迟重排以应用真实尺寸。窗口显式启用 `TitleBarStyle::Transparent`（macOS 上 `Visible` 默认会启用 `NSWindowStyleMask::FullSizeContentView`，把内容视图延展到标题栏之下；位于 (0,0) 的页签栏 strip 会被约 28pt 的标题栏遮挡，三个页签只露出几像素；`Transparent` 保留可见标题栏但禁用 `fullsize_content_view`，让内容视图落在标题栏之下，strip 完整可见）。内容 webview 共用 `webview-official-chat` 目录（Windows）/ `OFFICIAL_CHAT_DATA_STORE_IDENTIFIER`（macOS）持久化登录态，origin 隔离使各页签互不串数据；不覆盖 user-agent（诚实桌面版 Edge，UA / 客户端提示 / `userAgentData` 一致）、各内容 webview 统一 `OFFICIAL_CHAT_BROWSER_ARGS`（满足 WebView2 同目录同参数约束）、strip 固定为 38px 并由本地 SPA 绘制背景，不设 `closable(false)`，OS 关闭按钮正常工作，重复点击复用既有窗口并 `set_focus`，`close_official_chat` 销毁窗口即连带销毁子 webview、登录态落盘保留。`capabilities/official-chat-strip.json` 授权 `allow-official-chat-tabs`（仅本地页签栏 webview，页签命令 + 拉绳 `focus_main_shell` 一条），`capabilities/official-chat-remote.json` 锁 `https://chat.deepseek.com/*`、`https://www.qianwen.com/*`、`https://agent.minimaxi.com/*` 与 `https://chatgpt.com/*`、不授任何 shell 命令（拉绳属于整个官方对话窗口的 chrome，由页签栏 webview 承载，不下沉到各远程内容页）。`StatusView.official_chat_open` 由 `get_status` 在 `spawn_blocking` 内经 `get_window` 同步读取，作为面板按钮切换「打开官方对话」/「关闭官方对话」标签的信号。内容页签还有两处与浏览器窗口的差距，2026-10-20 补齐：一是 **`window.open`**——内容 webview 此前没装 `on_new_window`，wry 在 WebView2 上把每条 `NewWindowRequested` 直接 `SetHandled(true)` 吞掉（`window.open()` 返回 null），页面侧只看到「点了没反应」；而 ChatGPT 的文件下载正是 `window.open(download_url, '_blank')`（站点 bundle 实证），于是「下载设计规范文档」这类按钮永远不落盘、靠新窗口打开的查看器流程也静默失败。现在内容 webview 的 `on_new_window` 复用工作台弹窗的同一套路由（`harness_window::new_window_response`：`about:blank` / 本机页面建壳托管弹窗，外部 `http(s)` 交系统浏览器，其它 scheme 拒绝），每条请求落一行 `official-chat` 日志。二是**下载落点**——`on_download` 把目标显式钉到系统「下载」目录（解析不到时用壳数据目录下的 `downloads`），重名不覆盖（`名字 (1).ext`），开始 / 结束各落一行日志；下载是用户看得见后果的动作，此前 WebView2 用自己的默认路径，发生没发生、落到哪里都无从查起。
- `usage-viewer`（模型用量，**界面入口已于 2026-10-28 移除**——内容内嵌进「用量分析」页，窗口组件 / 命令 / capability 保留）：`open_usage_window` 在新 OS 线程里建 `WebviewWindowBuilder`（与 `open_log_window` 同一条路：主线程同步建 webview 在 Windows 上会死锁、结果经 mpsc 回传、20s 超时兜底），已有窗口先 `destroy()` 再重建——窗口只读，重建即顺手拿到一次 force 重扫。默认尺寸 **760×800**，最小 720×520，支持系统最小化、最大化与调整大小；`?usage=1` 挂载 `UsageWindow.vue`，`capabilities/usage-viewer.json` 授予 `get_model_usage`（只读）与 `set_usage_external_sources`（**唯一**的写入口：只切「要不要扫外部来源」那份偏好，从不写进那些工具自己的库）。**吸附与跟随**：初始位置与拖动跟随共用 [`dock_x` / `dock_y` / `compute_dock_position` / `dock_position_logical`]（window.rs，物理像素纯函数、`dock_*` 有单测）——默认把窗口贴在主窗右侧、顶边与主窗对齐；主窗贴近屏幕右缘、右侧放不下 760px 时翻到主窗**左侧**；垂直方向与主窗顶对齐、底部超出行程就上移夹在屏内。所有取值用主窗的 `outer_position` / `outer_size` / `current_monitor`（物理像素）计算，再除以 `scale_factor` 换算成 builder 需要的逻辑坐标。**拖动跟随**由 `window::attach_dock_listener`（lib.rs `setup` 注册，与日志查看器共用同一份实现）实现：挂主窗自己的 `on_window_event`，只认 `Moved` 事件，每次重算吸附位置后 `set_position`；**15ms 合帧**把 `set_position` 压到 ~60fps——拖动时 `Moved` 触发频率远超刷新率，逐事件下发会让指令在主线程队列积压出迟滞感，中间位置直接丢弃、松手后终点精确。每轮拖动开始的第一次 `Moved`（距上次 tick 超 400ms）先 `set_focus` 把副窗提到最前——两窗连动穿过其他应用窗口时不会被压在人家后面（tao 没有"提到最前但不抢焦点"的 API，每个拖动回合只做一次，焦点落在副窗上，点任意窗口即可收回）。只认 `main` 的 Moved，用量窗口自身移动不回环；主窗不在或取不到显示器信息时短路回退默认居中。`get_model_usage` 非 force 调用带 90s 新鲜度窗口（内核账 `usage::local::FRESH_SCAN_INTERVAL_MS` 与外部来源 `usage::external::FRESH_SCAN_INTERVAL_MS` 同档），`force`（打开 / 刷新）越过。<!-- 修正 B1 -->**建出后的吸附校正**（`window::snap_to_main`，三类查看器窗口共用）：builder 阶段只有逻辑目标尺寸，两窗的真实可见帧要等窗口建出来才能量到——`snap_to_main` 以 DWM 实测为准做两件事：把**可见内容高度对齐主壳可见内容**（`inner_size(…, 800)` 建出的窗口可见高度与主壳差出一截标题栏，Windows 上视觉尤其明显；装不下最小内框时不动尺寸）；按 `visible_frame`（Windows 走 `DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)`，即 DWM 实际绘制窗口边缘的位置）量出**两窗各自的可见帧**并按可见缘贴齐落位——Windows 上不止带装饰副窗，主壳外框 里同样左右各含约 7 逻辑像素、Win11 顶部再含 1 像素的不可见缩放边框，客户区/外框坐标都推不出可见缘（只补副窗一侧会留下主窗边框宽度的缝，真机两轮反馈「没有紧贴主窗」即此因叠加），DWM 可见帧是该口径的唯一权威。拖动跟随每个 tick 也重新量两窗可见帧做同样的贴齐（跨屏拖动会换 DPI、边框宽度随之变化），避免缝隙在第一次拖动后重现。仅调整主窗大小而不触发移动事件时，不会主动重新吸附。
- `subscription-viewer`（套餐用量，**界面入口已于 2026-10-28 移除**——卡片迁入「用量分析」页上方，窗口组件 / 命令 / capability 保留）：`subscription::open_subscription_window` 与 `open_usage_window` 完全同一条建窗路（新 OS 线程 + mpsc 回传 + 20s 超时、已有窗口先 `destroy()` 再重建——重建即顺手拿到一次 force 全量查询），尺寸直接复用 `USAGE_VIEWER_SIZE`（760×800，min 720×520），吸附 / 拖动跟随经 `window::SUBSCRIPTION_VIEWER_LABEL` 白拿同一份 `attach_dock_listener`。`?subscription=1` 挂载 `SubscriptionWindow.vue`，`capabilities/subscription-viewer.json` 授予 `get_subscription_usage`（只读查询）、`open_usage_window`（窗口底部「本地 token 用量见模型用量窗口」互跳入口）与 `open_harness`（「前往模型设置」——凭据的唯一编辑入口在工作台模型设置）、`set_codex_usage_enabled`（**唯一**的写命令：只存一个布尔许可位，供只读查询本机 Codex 用量，不写任何凭据）与 `builtin_status`（只读：窗口按 id 从返回的全部内置插件状态里取 openai-oauth 那一条，决定 Codex 许可条目渲不渲染）；`allow-subscription-viewer` 授权集合就这五条，不含任何生命周期命令。<!-- 修正 A2 -->概览卡的隐藏语义同样生效于本窗口的数据源：configured 但一直查不到数据的 provider 会在概览卡被提示隐藏（localStorage 持久），`collectErrors` 跳过已隐藏项，任何一次查询成功（含会话首查 force，见 `loadSubscriptionSummary`）自动恢复；本窗口作为「详情」视图仍列出全部 configured 分区。查询行为见上文 `subscription.rs` 条目。 原生窗口控件与吸附规则见[窗口架构](window-architecture.md#壳自有的独立查看器)。

`titlebar-pulse.js` / `pullstring-launcher.js` / `chat-fingerprint.js` / `harness-health.js` / `no-context-menu.js` / `context-menu-fallback.js` 由外壳通过 `WebviewWindowBuilder::initialization_script`（harness）/ `WebviewBuilder::initialization_script`（official-chat 本地 webviews 与内容子 webview）按各自需要的集合注入：`official-chat` 内容 webview 注入 `chat-fingerprint.js` + `no-context-menu.js`（**不再注入 `titlebar-pulse.js`**——2026-10-24 用户拍板移除那条 3px 彩色条；拉绳属于窗口 chrome，不下沉），`official-chat-strip` 页签栏 WebView 注入 `pullstring-launcher.js`（拉绳挂在 strip 右上角，24×38 logical SVG 完整位于 38px HWND 内），`harness` 工作台注入七段：`titlebar-pulse.js` + `pullstring-launcher.js` + `harness-health.js` + `harness-draft.js` + `workbench-history-guard.js` + `context-menu-fallback.js` + `workbench-appearance.js`，`mcode-workbench`（MiniMax 工作台）注入六段：`titlebar-pulse.js` + `mcode-appearance.js` + `workbench-appearance.js` + `context-menu-fallback.js` + `mcode-login.js` + `pullstring-launcher.js`，并在**所有注入脚本之前**写 `window.__DSH_SHELL_SURFACE__ = "mcode"`（2026-11-09 用户要求 MiniMax webui 也有 dsh 工作台那盏拉绳灯、2026-11-20 追加粉色顶部光带；它与 dsh 工作台同为 loopback origin，URL 上分不出来，只能靠这个标记）；内核 `window.open` 弹窗只注入 `no-context-menu.js`（别人的站点，右键一律取消）。**壳自己的**五个窗口（`main`、日志查看器、模型用量、套餐用量、官方对话页签栏）加载的是同一个本地 SPA，右键策略因此不走注入脚本，而是由 `ui/src/noContextMenu.js` 在 `ui/src/main.js` 里挂载组件之前装一次：

- `pullstring-launcher.js`（注入到 `official-chat-strip` 页签栏 webview、`harness` 工作台 webview 与 `mcode-workbench` MiniMax 工作台 webview，不注入到 `official-chat` 内容子 webview）：挂一盏「小台灯」形状的拉绳挂件，pull 一下点亮灯泡、调起 `focus_main_shell`（授权在 `harness-remote.json` / `mcode-remote.json` 的 `allow-focus-main-shell`）。两种 variant：strip 用 24×38 logical 的紧凑台灯（短拉链 + 梯形灯罩 + 灯泡 + 细杆 + 圆角底座），两个工作台用 24×66 的整串拉绳灯（长绳 + 螺丝底座 + 大灯泡 + 灯丝）。strip 时贴 `right:12px`（strip 右内沿）、cord 为 `#4D6BFE`（官方对话品牌蓝）；dsh workbench 贴 `left:200px`（侧栏折叠按钮旁）、cord 取顶部光带在接触点上的渐变色（光带脚本暴露的取色函数；取不到时退回 `#4D6BFE`；2026-11-20 用户要求，此前是黑 / Gitea 绿），点亮后的灯泡 / 灯丝 / 光晕走 DeepSeek 主题蓝（`#4D6BFE` 灯泡 + 同色光晕，浅色档描边 `#2B4BD8`、灯丝 `#F2F5FF`；2026-11-15 用户要求，此前是暖黄）；MiniMax workbench 挂在 `[data-webui-shell]` 容器里、锚点 `left: calc(var(--webui-rail-width, 240px) - 26px)`（紧挨「收起导航栏」按钮，用页面自己的 rail 宽度变量，rail 收起时自动跟着左移）、cord 同样取顶部光带在接触点上的渐变色（退路是 `#ed94bd`；light 档的 `#ad3b73` 覆盖仍留在样式表里但会被行内取色盖过——MiniMax 用 html class 表达主题，而 dsh 工作台用 body 的 `data-ds-dark-theme`），点亮后的灯泡 / 灯丝 / 光晕也走同一档粉色（2026-11-10 用户要求灯光偏粉色系，此前沿用了 DSH 的暖黄）。surface 检测：`window.location.search` 含 `chatstrip=1` / `chatlauncher=1`（后者已无对应路由，作为兼容保留）→ 官方配色 + 右侧锚定；否则 `window.__DSH_SHELL_SURFACE__ === "mcode"` → MiniMax 配色 + rail 锚点；都不命中 → dsh 工作台（蓝绳）+ 左侧锚定。strip webview 自己就是天然 38px Tab Bar 高度，`.chat-strip` 整片 `background: var(--el-bg-color)` 覆盖住默认 WebView2 白色 HWND bg，lamp 整 36px 几何落在 strip HWND 内不溢出：cord y=2–5 / 灯罩梯形 y=5–13 / 灯泡 cy=14 r=2（部分压在灯罩下）/ 杆 y=16–30 / 圆角底座 y=30–36。`top: 0` 自然挂 strip 顶 = 窗口顶。拉绳属于整个官方对话窗口的 chrome，由 strip WebView 承载，不下沉到远程内容 WebView。`focus_main_shell` 由 `allow-official-chat-tabs`（strip 路径）授权。`official-chat` 内容 webview 不授任何 shell 命令，对应 `official-chat-remote.json` 的 `permissions` 为空。
- `titlebar-pulse.js`（注入 `harness` 与 `mcode-workbench` 两扇工作台 webview，不再注入 `official-chat` 内容子 webview）：给工作台接管 chrome-row 顶部条带，按 surface 标记分色——dsh 画 3px DeepSeek 主题蓝（`#4D6BFE`，rgb 77,107,254），MiniMax 画同尺寸品牌粉（`#ed94bd`，rgb 237,148,189，与拉绳灯绳色同源；2026-11-20 用户要求），**两端渐变淡出**。同一份渐变（色标 `STOPS`）通过 `window.__DSH_TITLEBAR_PULSE_COLOR__(cssX)` 暴露给拉绳脚本：两个工作台的绳色按接触点横坐标取色（已乘光带整条的 0.92 透明度），绳从光带下沿 3px 处起画，交界处连续。脚本只注入静态品牌线，不创建 `@keyframes`、transform、filter、box-shadow 或常驻定时器，避免流式会话更新触发持续 WebKit 布局与合成。**官方对话那条线已于 2026-10-24 整体退役**（用户拍板「移除下方的彩色条」）：内容页是**别人的页面**，那条线本来就盖在人家的页头上；品牌色此后改由**官方对话页签栏的文字**承担（Rust 侧 `official_chat::OFFICIAL_CHAT_BRAND_COLORS` → `official_chat_tabs` 命令 → 页签栏），台灯绳色仍锚在 DeepSeek 站蓝上。光带**只在工作台弹出为独立窗口时生效**：选择器挂在壳同步的 `data-dsh-xlink-popped-out` 上（与拉绳灯共用），嵌在管理面板里的会话视图不画（2026-12-03 用户要求）。形状由 `scripts/titlebar-pulse.test.mjs` 钉住（它把脚本在 VM 里跑一遍读生成的 CSS），「官方内容页**不许**再注入本脚本」与「DeepSeek 站色 == 拉绳小台灯绳色」由 `check-invariants` 第 34 项机械比对；品牌色表与 Rust 页签表、前端兜底表的三处对应由第 20 项比对。
- `chat-fingerprint.js`（仅注入到 `official-chat` 内容子 webview）：只清除嵌入式痕迹，不再伪造浏览器指纹——把 `navigator.webdriver` 钉在 `false`（正常浏览器的值），并删除 `__TAURI__` / `__TAURI_INTERNALS__` / `__TAURI_METADATA__` / `__TAURI_IPC__` 全局（正常浏览器里它们根本不存在；暴露任何形式的 Proxy 都等于自报嵌入式身份）。其余表面保持真实：引擎是货真价实的桌面版 Edge，用普通 JS 对象冒充 `userAgentData` / plugins 等反而会被原生类检查识破。拉绳挂件由 strip WebView 承载，`chat-fingerprint.js` 仅作用于远程内容 WebView；两者不共享页面，因此不影响 Tauri bridge。
- `no-context-menu.js`（只注入 `official-chat` 三个内容子 webview；工作台走下面那份，壳自己的窗口由 `ui/src/noContextMenu.js` 负责）：**一律取消**鼠标右键菜单，含页面自绘的。监听挂在 `window` 的**捕获**阶段并 `preventDefault` + `stopImmediatePropagation`——捕获是事件传播的第一站（页面自己在 document / 目标元素上挂的监听器抢不到前面），而 `stopImmediatePropagation` 连同一节点上后注册的监听器一起拦掉（只写 `stopPropagation` 的话，官方对话那三个重框架 SPA 的自绘菜单照弹）。**刻意不写 `user-select: none`、不拦 `select` / `copy` / `mousedown`**：左键拖选与 Ctrl/⌘+C 复制必须照旧可用，把「禁右键」写成「禁选中」是这条需求最常见的写错方式，而它坏掉时不报任何错——菜单确实没了，用户只是再也复制不出东西。
- `context-menu-fallback.js`（只注入 harness 工作台 webview）：工作台的右键分**三层**（2026-10-17 起）。① **页面自绘的菜单放行**——内核 UI 自己有右键功能：`ui-primitives` 的 JSON 树复制按钮用右键打开「选择复制方式」菜单（`copy.optionsHint` = 「右键点击可选择复制方式」），`ui-dockkit` 的右侧栏标签页用右键打开标签菜单；脚本挂在 `window` 的**冒泡**阶段（传播最后一站），页面处理过（`defaultPrevented`）就收手——页面自己 `stopPropagation` 的（JSON 树复制按钮就是 `preventDefault` + `stopPropagation`）根本到不了这里，它已经自己关掉了默认行为。② **引擎原生的菜单压掉**——页面没处理时 `preventDefault()`，系统菜单不出现。③ **页面没处理且现场有可编辑区域（输入框 / textarea / contenteditable）或选区时，弹壳自己的原生编辑菜单**：脚本 invoke `show_workbench_edit_menu`（`harness_cmd.rs`，`PredefinedMenuItem` 组成：撤销 / 重做 / 剪切 / 复制 / 粘贴 / 全选；只读选区只给「复制」），动作由原生侧执行（macOS 标准 selector、Windows 由 muda 合成 Ctrl+<键>）。这套项照内核官方桌面壳（`apps/desktop/src/main.ts` 的 `context-menu` 监听）——工作台把系统菜单压掉了，只压不给的话用户在输入框里就只剩键盘。Tauri 2.12 的预定义项没有 `set_enabled`，所以项一律可点（无选区时点「复制」是无操作）。三份实现共同的红线不变：**只碰 `contextmenu`**，左键拖选与 Ctrl/⌘+C 复制照旧。**实测记录（2026-10-17）**：headless Chromium 以第二个客户端连正在运行的内核（0.2.1-alpha.5，3090）——不注入时右键右侧栏标签页弹出 `[data-dockkit-tab-menu]`；注入本脚本后**菜单照弹、事件到达页面处理器**（工作台此前用的捕获版则是两样都没有），第一层就此验过。第③层走不到：无头页面里没有 `__TAURI__`，invoke 那一步会短路（判据在 `ui/test/noContextMenu.test.js` 的假桥上）。WKWebView / WebView2 的**原生菜单外观与动作**仍没有真机核对过，这与下面那条验证边界是同一件事。
- 引擎层的菜单（Wry 的 `with_default_context_menus` / WebView2 的 `AreDefaultContextMenusEnabled`）在 Tauri 上没有对外接口（wry 0.58.2 只在 WebView2 侧有那个开关），所以这一层只能靠 DOM 事件取消。**验证边界如实记着**：落地时有单测（`ui/test/noContextMenu.test.js`，对着假事件流断言三份实现的行为）与机械检查（第 16 项按建窗链逐条查**接的是不是本族那一份**），但**没有起壳在真机上逐个引擎核对**——尤其 `<input>` / `contenteditable` 这类可编辑元素上的原生菜单由引擎提供，Chromium 系上取消 `contextmenu` 应当一并压掉，仍需有人在 Windows 与 macOS 上各点一次确认。安装新版本后已存在的 WebView 不会自动替换注入脚本，需重新打开工作台 / 官方对话窗口。
- 四个脚本顶部都有 `if (window.top !== window.self) return` 顶帧守卫，避免 Tauri 在每个 iframe 都执行初始化脚本时挂出多份拉绳 / 条带 / 指纹 stub / 右键策略（Tauri 的 `initialization_script` 是主框架级的，Windows 上 wry 会把脚本注进每个 frame，所以守卫在那一侧是必要的）；harness 工作台在嵌套预览里也可能挂多个 iframe，守卫能让顶层唯一实例化。**代价是 iframe 内容不归这两份右键脚本管**：工作台的 Browser 页签（`ui-sidebar-browser` 把目标站放进 `<iframe>`）与 HTML 预览里的右键由它们自己的页面与引擎决定，既不弹内核菜单也不一定被压住——「工作台里都没有右键菜单」这句话只在主文档成立。
- `harness-health.js` 只在顶层工作台文档运行，监听 `error` / `unhandledrejection`（只忽略浏览器派发的 `ResizeObserver loop completed with undelivered notifications.` 非致命告警），并在页面挂载后两次延迟检查可见内容以识别白屏；上报 `{ kind, message, stack, pageUrl }`，IPC 失败时最多重试 4 次。**壳侧授权没配对的那一类拒绝不上报**（只落控制台）：2026-10-15 用户在会话里点一下外链，opener 插件的点击拦截脚本调 `plugin:opener|open_url` 被 ACL 拒绝，顶成一个未处理的 Promise 异常，于是多出一桩查无此事的「工作台故障」并被误归因到内核。认的是 Tauri 自己的措辞（**release** 只有 `Command <名字> not allowed by ACL`；**debug 构建**走 `resolve_access_message`，换成 `<名字> not allowed on window …` / `… not allowed. Command not found`，没有 `Command` 前缀——2026-11-02 的 `event.listen` 误报就栽在后一种上，见 `tauri/src/ipc/authority.rs` 与 `tauri/src/webview/mod.rs`），**不认裸的 `not allowed`**——浏览器自己的 `NotAllowedError` 是真实页面故障，照报：上报额度只有一次，漏报一条真黑屏比多报一条假事故更糟，而白屏另有 `blank` 探针在报。`error` 分两类：**可执行错误**照旧报 `runtime-error`；**内核客户端模块 bundle 的 `<script>` 加载失败**单列为 `bundle-load-failure`，把元素的 `src`（唯一带完整 `/plugins/??<包名>/client.js,…&rev=…` 组合路由的地方）同时填进 `message` 与 `stack`。这条不能省：内核对加载失败的模块行是**静默丢弃**的（`dsh-client-modules` 逐行 catch 后只写进「Web 启动审计」，页面照常起来），工作台随后只会抛 `renderSlot('root') before any 'root' registration (boot order)` 这类启动顺序错误——而那类堆栈落在多成员组合上、按下面的规则拒绝归因，于是证据里一个包名都没有。因果先于症状：一次事故只报第一条 bundle 失败（内核按启动顺序分批请求组合路由，先失败的那批才是因，后面那些改用单资源 URL 的重试失败只是连带），后续的 `runtime-error` 不覆盖它；`/plugins/` 以外的资源失败（图片、字体、第三方脚本）仍然忽略，那条路由只服务客户端模块 bundle。`message` 取异常的「类型: 消息」以及 `cause` 链，与 `stack` 分开：WebKit 的 `Error.stack` 只有帧（`fn@url:行:列`），没有 V8 那样的消息首行，只上报堆栈会让事故证据里没有任何可读原因。`report_harness_fault` 只接受 `harness` webview、限定类型和有界字符串，在 `spawn_blocking` 中把前端证据与今天的内核日志（`<kind>-kernel-<YYYY-MM-DD>.log`，见「日志规范」）合并分析：路径/模块证据指向插件时临时隔离插件，内核内置组件（`@deepseek-ai/dsh-*` 命名空间，或内核 loader / 渲染器输出的固定文案：`build-time externals drift` / `missed the module table` / `no registered package factory` / `rendered without an installed adapter`）归因到当前内核版本（不自动改插件）；这些内核自述的文案由内核写出、插件伪造不出来，因此**不受**多成员组合路由那条拒绝规则约束——内核侧与插件侧两套相反的边界判据都收在 `kernel_evidence.rs`（必须并排可读；隔着一个 900 行的文件正是当初它们被写成同一种宽进出的来源）。其中**槽位装配不变量**（`rendered without an installed adapter`、`renderSlot('root') before any …`）单独成 `cause: kernel-boot`：归因仍是内核，但第一动作是**关闭并重新打开工作台窗口**——这类启动顺序竞态刷新一次多半就好，切版本与停用第三方插件都是更重、且更可能冤枉插件的动作，仅 `blank` 探针命中且日志无明确证据时把全部已安装插件列为「软信号」嫌疑但**不自动隔离**（避免误停用），证据完全不足时回退到「unknown」分支提示用户查看日志或切换内核版本。前端堆栈里的包名只出现在内核 client-modules 的组合路由（`/plugins/??<包名>/client.js,…&rev=…`）查询串里，因此归因对 bundle 成员另有一条锚定规则：只有**单成员**组合路由（以及 map 来源名里的 `/plugins/<包名>/client.js`）才锁定到该包；多成员组合是若干插件拼成的同一个脚本，按成员逐个匹配会把同批的旁观者写进隔离清单，按内核命名空间匹配则会把插件的错记到内核头上——两类都必须拒绝。本机 WebKit 的堆栈文本还会把查询串整个丢掉（只剩 `http://127.0.0.1:3090/plugins/`），此时判为「前端 bundle 异常（未定位到包名）」：文案明确页面仍在运行，不隔离、不改插件、不弹事故面板——这类报告没有可处置的对象，打断用户没有收益，因此只记录到 `last-incident.json` 并由概览横幅提示，横幅的「查看详情」带 `force` 打开面板（`store.js` 的 `showIncident` 只对 `cause === 'frontend'` 且 `kind` 为 `unhandled-rejection` / `runtime-error` / `bundle-load-failure` 的未恢复报告降级；有强证据的插件/内核报告、启动失败与 `blank` 白屏照旧弹面板）。事故持久化到 `last-incident.json`，`load_incident` 会在读路径上把这类判据已被修复的旧记录改判为「前端 bundle」（只改判断与文案，`suspects` / `attempts` / `log_tail` 原样保留、不回写文件），管理面板展示证据并提供插件处理、日志和内核版本入口。

## 多内核改造后的实际数据布局

> 本节描述当前代码已经落地的多实例数据布局。完整设计与开发计划见
> [dsh-xlink-multi-kernel-design.md](multi-kernel/dsh-xlink-multi-kernel-design.md) 与
> [dsh-xlink-multi-kernel-development-plan.md](multi-kernel/dsh-xlink-multi-kernel-development-plan.md)。
> 阶段性 commit 快照见 [multi-kernel-migration-status-2026-09-19.md](multi-kernel/multi-kernel-migration-status-2026-09-19.md)。
> 逐路径清单、实例目录逐项说明与「一次启动的生效链路」见 [kernel-data-layout.md](kernel-data-layout.md)。

### 路径解析分工（`src-tauri/src/shell/paths.rs`）

`paths.rs` 是路径解析的单一入口。**两套正交环境变量**：
- `DSH_XLINK_HOME`：Xlink 自身的数据目录（`<xlink_home>/`）。中央库 / 活动视图 / 备份 / cache / state 都在这里。
- `DSH_HOME`：dsh 内核进程的用户数据根（profile / sessions / credentials）。启动实例时由 `DshAdapter` 注入为**实例 home**（`<xlink_home>/kernels/<family>/instances/<id>/home/`）；它不再指向 `~/.dsh`——那里的历史用户数据由 [`instance::migrate_legacy_dsh_home_if_needed`] 在壳启动时一次性并入实例 home。

### Xlink home（`<xlink_home>/`，由 `DSH_XLINK_HOME` 解析）

```
<DSH_XLINK_HOME>/
├── shell/<mode>/                  # release / dev Shell 自己的设置 / UI 状态 / 日志
│   ├── settings.json              # Shell 设置（不含任何模型凭据）
│   ├── kernel-selection.json      # 实验管理页选择的内核族，按壳模式保存
│   ├── mcode.json                 # MiniMax 实例、运行环境和端口（实验）
│   ├── memory-sharing/grants.json # 跨内核逐条授权，记录坐标而非正文（实验）
│   ├── usage-external-sources.json # 外部来源的选中页签（usage/external，按壳模式分家）
│   ├── usage-external-state.json  # 外部用量的扫描缓存（派生数据，丢了可重算）
│   └── logs/                      # Shell 日志（含 subscription 查询错误日志）
├── kernels/<family>/              # 实例目录（family = dsh / mcode）
│   └── instances/<id>/            # 每个实例独立的 home、workspace 与 runtime
│       ├── home/                  # DSH_HOME 或 MiniMax 的 MINIMAX_DATA_DIR
│       ├── browser/               # MiniMax 工作台及授权弹窗的隔离档案（实验）
│       ├── memory/<profile>/     # 此实例的权威记忆记录
│       ├── extensions/plugins/<id>/ # 插件物化目录（**多实例隔离**）
│       ├── extensions/wiring.json  # 该实例的 profile 接线记录
│       ├── usage/state.json       # 模型用量增量账目（usage.rs，按实例隔离）
│       ├── subscription-cache.json # 云端套餐用量缓存（subscription.rs，按实例隔离）
│       └── workspace/              # 内核进程 cwd
├── <family>/desktop[-dev]/        # Shell 运行时目录（**当前内核安装落在这里**）
│   ├── active.txt                 # DSH 活动内核版本
│   ├── kernel.pid                 # DSH 旧工作台进程锁
│   └── kernels/<version>/         # 内核安装产物：node_modules/ + package.json + pnpm-lock.yaml
├── plugins/                          # 插件中央库的命名空间（内层按内核族 + 壳模式分家）
│   ├── dsh/                          #   release 壳的中央库（存量由 dsh-plugins/ 搬入）
│   └── dsh-dev/                      #   dev 壳的中央库（首次从 release 那份复制种子）
├── skills/
│   ├── packages/<id>/             # 技能中央库（**两个壳共享**——见下「有意共享」）
│   └── active/                    # 技能活动视图（**两个壳共享**——DSH 经 customSkillDirs 接入）
├── state/                         # 端口锁 + 实例注册表
│   ├── instances.json             #   release 壳的实例注册表（沿用已发布版本的路径）
│   └── instances-dev.json         #   dev 壳的实例注册表（2026-09-29 起按壳模式分文件）
├── cache/                         # nodejs / 内核下载缓存
├── backups/                       # 历史迁移 backup（向导已移除；只读保留，不再提供回滚入口）
└── xlink.json                     # Xlink 自身的元数据
```

MiniMax 的实验性包安装树按内核族和壳模式分开，现阶段使用 `mcode/desktop[-dev]/kernels/0.1.7/`；已有 npm 安装只读检测。MiniMax 的进程及两个端口独立于 DSH，概览 / 内核版本 / 记忆各自保存本轮内核选择，切换仅改变当前页的数据源；后端保存的单值只用于下次启动播种，成功切换后重读不会重置其他页。选择读取去重，写盘期间不发起重读，失败保留当前选择并提供重试。内核版本页通过选择变化监听加载 MiniMax 状态与已安装版本，读取期间不展示「尚未安装」空态；用量分析、插件、技能、设置是公共页，不读内核状态。技能、Ponytail 和记忆的实验接线从各自的来源和授权读取，具体目录与未验收限制见[磁盘布局](kernel-data-layout.md)和[接入计划](multi-kernel/minimax-webui-integration-plan.md)。

### 两个壳之间共享什么（2026-09-29 逐条核对）

判据只有一条：**可变的、两个进程会同时碰的状态一律分家**。逐条结果：

| 数据 | 位置 | 谁在写 |
| --- | --- | --- |
| Shell 设置 / 日志 | `shell/<mode>/` | 各写各的 |
| 内核安装树 / `active.txt` | `<family>/desktop[-dev]/` | 各写各的 |
| **实例注册表** | `state/instances.json` / `state/instances-dev.json` | **各写各的**（`registry_split`） |
| 实例目录 / DSH home / 插件物化 | `kernels/<family>/instances/<id>/` | 按实例 id 天然分开 |
| **插件中央库** | `plugins/dsh/` / `plugins/dsh-dev/` | **各写各的**（`store_relocate`） |
| 技能中央库 / 活动视图 | `skills/packages/` + `skills/active/` | **两个壳共享——有意为之** |

**注册表为什么必须分文件**（2026-09-29 改）：此前两个壳共用一个 `state/instances.json`，而它的互斥只到进程级（`instance::lifecycle_mutex` 是进程级 Mutex）——两个进程对同一个文件做读-改-写没有任何序列化，后写的那份会把前一份的记录整条盖掉；此外 dev 壳删一个实例会改到 release 壳顶部页签的列表。`registry_split::ensure_scoped` 在 setup 期一次性拆分：自己的文件不存在就从共享的旧文件**拷**一份（拷不是搬——对方还没认领时它也得能读到同样的记录），对方认领之后把自己这份里的对方默认实例记录删掉。规则顺序无关、可重复跑，细节见该模块文档。分完之后「只有 release 能写共享指针」那条防御性限制随之撤销——谁写都只写自己那份文件。**代价与目的同源**：顶部页签不再列出另一个壳的实例。

**技能为什么继续共享**（2026-09-29 维护者决定）：它是「可读的源码 + 启用清单」，dev 侧装一个新技能只会让 release 的技能列表多一项可见内容，**不影响工作台（webui）的会话 / 模型 / 插件**。这与插件中央库共享造成的后果是**两类不同的问题**，别混谈：插件中央库是 dev 改**源码** → 被 `link` 物化进 release 正在跑的实例 → 内核当场抛 `scope '…' rendered without an installed adapter` 白屏；技能这边只是清单里多一行。

**族解析一级都不读注册表指针**：`instance::default_family` → `kernel::data_dir` 只走本壳自己的状态（本壳当前实例 → 本壳默认实例 → `dsh`）。`data_dir` 装的是内核安装树（`active.txt` + `kernels/<version>/` 几百 MB），让它取决于「另一个壳上次写了什么」就是跨壳竞态——`scripts/check-invariants.mjs` 的 `shared-registry-read` 判据禁止任何生产代码读 `default_instance_id` 做决策（它落在「10/11. 实例归属的两条硬纪律」小节内；该脚本的小节编号有重号与跳号——9 与 16 各出现两次，12 / 13 / 21 / 22 / 23 不存在，按「第 N 项」检索会找错）。<!-- 修正 C7 -->

### 内核安装路径：P1 布局已备好，但安装链路仍走旧位

**这一节描述的是 v0.3.3-rc.3 的真实状态，不是设计意图。**

`paths.rs` 同时提供两套内核安装路径，**当前只有旧的那套在用**：

| | 路径 | 谁在用 | 实机 |
| --- | --- | --- | --- |
| 旧（实际生效） | `<xlink_home>/<family>/desktop[-dev]/kernels/<version>/` | `kernel::install_version` → `kernel_dir(data_dir, version)`；`list_installed` / `set_active` / `active.txt` / 前端"已安装版本"列表全走这里 | `~/.dsh-xlink/dsh/desktop/kernels/0.1.7-rc.1`、`0.1.7-rc.2` |
| 新（已备好未迁） | `<xlink_home>/kernels/<family>/versions/<version>/` | 只有 `DshAdapter::resolve_install_dir` 读它 | `~/.dsh-xlink/kernels/dsh/` 下**只有 `instances/`，`versions/` 根本不存在** |

`paths::kernels_root()` / `kernel_versions_dir()` / `kernel_version_dir()` 的注释已经写明这个状态：「P1 阶段内核安装目录**仍位于旧版 data_dir**，本函数仅用于规划新位置与将来的实例注册。调用方在 P2 之前不应往这里写。」`DshAdapter::resolve_install_dir` 内部的 legacy 兜底是**打桩**（直接返回 `None`），真正的旧位兜底在调用方 `resolve_install_root` 那一层做。

**因此排查内核安装问题时看旧位，不要去 `kernels/<family>/versions/` 找。** 把安装链路迁到新位是代码改动，不在文档对齐范围内；迁移完成前两套路径会继续并存，届时本文需要同步更新。

另一条容易被忽略的事实：**release 与 dev 壳各装一份独立内核，互不共享。** `tauri dev` 用 `desktop-dev/`，安装包用 `desktop/`，两边的 `kernels/<version>/` 与 `active.txt` 都是分开的——在 dev 壳里"安装新版本"不会影响 release 壳，反之亦然。这也是同一台机器上 `desktop/kernels/` 与 `desktop-dev/kernels/` 各有两份相同版本目录的原因。

### DSH home（`~/.dsh/`：旧版默认 home，已并入实例 home）

旧版外壳不注入 `DSH_HOME`，内核一直以默认 `~/.dsh/` 运行，这里因此积累了内核的用户数据（`profiles/`、`sessions/`、`storages/`、`synapse/`、`attachments/`、`logs/`、`.credentials.yaml`、`settings.yaml*`、`cordis.patch.yml`、`dsh-taskboard*.json`、`.anonymous-user-id`、`llm-deepseek/`、`cache/`）。壳启动时 `instance::migrate_legacy_dsh_home_if_needed` 会把这些条目**递归并入**默认实例的 `instances/<id>/home/`：目标已有的条目以目标为准（接线产物更新）、缺失的移入，`node_modules` 不动（由 `ensure_wiring` 按 package.json 重建）。迁移标记记录 schema 版本，升级后会补跑新增的数据项；活动 `settings.yaml` 缺失时，从 `settings.yaml.imported` 复制恢复，原归档保留。清单外的旧目录（`desktop[-dev]/`、`plugins/`、`skills*`）原样保留；下列路径作为兼容参考，不再由界面搬迁：

- `<xlink_home>/<family>/desktop[-dev]/kernels/<version>/` — **当前**内核安装位置（`install_version` 写入；`resolve_install_root` 的 legacy 兜底也指向这里）
- `<xlink_home>/<family>/desktop[-dev]/{active.txt, kernel.pid, quarantine.json}` — Shell 状态 / 内核进程锁 / 隔离记录（`logs/` **不**在这里，见「日志规范」）
- `<DSH_HOME>/desktop[-dev]/plugins.json` — **旧** 插件中央库（已迁到 `<DSH_XLINK_HOME>/plugins/dsh/`）
- `<xlink_home>/dsh-plugins/` — **已发布版本**的插件中央库，两个壳曾共用（2026-09-29 由 `store_relocate` 整体搬进 `plugins/dsh/`，dev 壳复制一份到 `plugins/dsh-dev/`）
- `<DSH_HOME>/desktop[-dev]/store.json` — **旧** 技能中央库（已迁到 `skills/packages/`）
- `<xlink_home>/<family>/desktop[-dev]/skills/` — **旧** 技能活动视图（已迁到 `skills/active/`）

**旧 → 新** 的路径映射曾由迁移向导（`migration::LegacySource` / `run_migration`）执行；向导已在 v0.6.0 之后整体移除，旧源和当时的 backup 都保留在磁盘上，不再提供界面入口。当前仍自动执行的只有 `~/.dsh` → release 实例 home 的合并搬迁。插件中央库搬迁由 `store_relocate` 在读取中央库时按条目合并（目标优先、只补缺失）；技能活动视图里历史遗留的符号链接内容拷贝，启用时按「内容与中央库源逐字节一致即收编」自动补记账（`skills::ensure_entry` 的 `identical_unowned_copy`），内容不一致的同名条目仍按冲突拒绝。

### 「搬错实例」的历史会话回收（界面入口已移除）

`legacy_migration_target()` 把 `~/.dsh` 的历史锁定只搬进 release 实例，**防的是再犯**。它防不了已经犯的：2026-09-28 11:51 dev 壳跑过旧逻辑，把用户的历史会话并进了 `default-dev`，而这道闸门 12:09 才落地（commit `713bb40`）——release 侧工作台从此是空列表，`~/.dsh` 已空、搬不动第二次，数据没丢，只是不在本实例的 `DSH_HOME` 里。

当时为这条事故补过「找回历史会话」面板（只读扫描别的实例 home、用户确认后只复制缺失项、不删源、不覆盖目标已有条目，且要求目标实例内核未运行）。它依附数据迁移向导，已在 v0.6.0 之后随向导整体移除：`home_recovery` 模块、两条 Tauri 命令、capability 条目与前端卡片都不在了；磁盘上的旧会话、工作区清单与历史备份没有被清理，也不再有自动扫描或回收动作。

### 多实例隔离

- 插件物化按 `(family, instance_id)` 隔离：`extensions/plugins/<id>/` 在每个实例独立维护；其他实例由用户创建。
- **dev 壳与 release 壳各有各的默认实例**：release 用 `default`，dev 用 `default-dev`（`instance::default_instance_id_for`）。壳自己的数据目录早就分家了（`desktop/` 与 `desktop-dev/`），实例此前没有，于是两边共用同一棵 DSH home——`profiles/web/`（profile 接线）、`extensions/plugins/`（插件物化）、会话、凭据全是同一份。实测后果：dev 装完新内核重跑一次接线就把 release 正在跑的内核的 profile 换掉（`dev-plugin-wiring` 日志 11:19:02），dev 更新中央库里的插件源码（link 物化）release 内核立刻改用新代码——工作台当场抛 `scope '…' rendered without an installed adapter`，页面白屏。分家后两边的实例端口也分开（3090 / 3091），可以同时跑。
- **注册表的 `default_instance_id` 是共享的一份，只有 release 能把它指向某个实例**——它是 `data_dir` 族解析的输入（`instance::default_family`），被改会让另一个壳下次启动指向不相干的实例，且**不可自愈**：`ensure_default_registered` 的认领条件是「无人认领」，指针一旦被抢就再也轮不到它纠正。这条曾经真的坏过两处——一个前端从不调用的死命令 `ensure_default_instance_migrated`（把 id 写死成 `DEFAULT_INSTANCE_ID`，dev 壳走到它就往共享注册表里塞一条名为 `default`、端口取 dev 的 3091、`kernel_version` 为空的幽灵记录），和 UI 可达的 `set_default_instance`（直接 `registry.default_instance_id = Some(id)`，dev 壳在顶部点一下页签就把指针永久改成 `default-dev`）。两者都已改掉，前者连命令与权限条目一并删除。两条纪律写进了 `scripts/check-invariants.mjs` 第 10 / 11 项。
- **壳内「切到哪个实例」是壳自己的状态**：存在 `settings.current_instance_id`（`shell/<mode>/settings.json`，两个壳两份文件），读写走 `instance::current_instance_id` / `set_current_instance_id`，完全不经过注册表。`list_instances` 的 `is_default` 也按它判定。读取时会对本壳注册表做**成员校验**：指向已让位（对方默认实例）或已删实例的陈旧值回退到按壳分家的默认值——注册表分家前两边共用一份文件，release 壳可能选中过 `default-dev` 并存进自己的 settings，分家收敛后那个 id 已从本壳注册表消失，照走会把「找回历史会话」回收到另一个壳的实例里；注册表读不出来（损坏等瞬态）时保留选择——读失败不等于实例不存在。删除实例时若删掉的正是壳内选中的那个，回退到按壳分家的默认值，不让壳停在一个已不存在的实例上。
- **把旧状态吸收成默认实例只有一个入口**：`instance::ensure_default_registered`，由 `setup()` 同步调用。它按当前壳决定 id（`default` / `default-dev`），且只在「无人认领」时由 release 认领共享指针。
- **历史数据只进 release 实例**（`instance::legacy_migration_target`）：`~/.dsh` 的会话/凭据若跟着当前壳走，dev 先跑就会把 release 的历史搬进 `default-dev`。
- 实例正被**另一个壳**的内核占用时，装/卸/更新插件、切物化模式、切内核版本会被拒绝（`instance::ensure_instance_mutable`）。pid 文件里记了启动方的壳模式（第三段 `release` / `dev`，旧格式读不出时按"认不出"放行），活体判定复用 `kernel::pid_is_kernel` 而不是裸的进程存在性——pid 会被系统复用。
- 技能活动视图 v1 **全局共享**（`skills/active/`），但**接线是按实例写的**：`kernel_adapter::ensure_skill_wiring` 在每次 `prepare_instance`（即每次启动工作台）时向该实例的 `$DSH_HOME/cordis.patch.yml` 追加一条 `xlink-skill-filesystem` loader 行，把活动视图作为 `customSkillDirs` 交给内核。`KernelAdapter::custom_skill_dirs` 仍返回 `vec![skills_active_root()]`，`start` 也仍写 `DSH_CUSTOM_SKILL_DIRS`——但已装内核 0.2.0-rc.2 不读那个 env（`customSkillDirs` 只从插件配置读），env 只是留给未来内核版本的兜底。共享的是「活动视图」这一份数据，接线文件本身天然属于实例目录。接线文本的追加簿记（顶层是不是列表、单文档、怎么补空行）统一在 `kernel/patch_file.rs`：技能接线与内置插件接线两处共用同一套规则，别各抄一份。**实例 patch 够不到 preset 里的行**（`config.plugins` 不在 patch 的索引范围里），所以别指望用它去改会话实际使用的压缩参数——2026-10-17 试过并回滚，证据见 [cache-impact.md](../features/memory/cache-impact.md)。取舍与验证见 [skill-management.md §「技能接线」](../features/extensions/skill-management.md#技能接线壳怎么让内核看见活动视图)。
- 实例端口 / PID / 锁由 `crate::instance::InstanceRegistry` 集中管理；`DSH_XLINK_HOME` 与 `DSH_HOME` 不在同一进程级 mutex 下，但 `start_instance` / `stop_instance` 都通过 `lifecycle_mutex()` 串行化。

### 第二内核可扩展性（`KernelAdapter` trait）

`src-tauri/src/kernel/kernel_adapter.rs` 的 `KernelAdapter` trait + `adapters()` 注册表容纳多内核族：
- `DshAdapter`（active）—— DSH 的具体实现
- `McodeAdapter`（实验接入）检查 MiniMax `0.1.7` 安装、Node 与原生依赖；`mcode_service` 走独立启停路径和实例配置。通用 DSH 启动入口保持拒绝 MiniMax，扩展能力位在真实接线前保持关闭。进度与限制见 [MiniMax 接入计划](multi-kernel/minimax-webui-integration-plan.md)。
- 真实接入新内核只需替换对应 adapter 的方法实现，**不**需要改 `KernelAdapter` trait 或 `adapters()` 注册表

`KERNEL_FAMILY_DSH = "dsh"` / `KERNEL_FAMILY_MCODE = "mcode"` —— 路径解析、端口分配、锁、日志归属都已按 family 分流。

### 实例列表与插件面板的 per-instance 视图（P8）

P8 的后端实例模型与默认实例解析仍在，当前界面只管理本壳默认实例：

- **顶部内核标签已移除**：`KernelTabs.vue` 与界面切换动作已删除。`ui/src/kernel/instance.js` 保留 `loadInstances` / `setDefaultInstance`，后端保留 `set_default_instance`，供后续真实内核接入使用；保留接口不表示已有用户入口。启动及状态查询按默认实例解析，不通过改写全局设置冒充切换。
- **插件面板单视图**（commit `9df8ed8` + `83186d2`；2026-10-31 两次收敛：先移除远端「插件中心」，再移除「插件库」页签）：
  - 内置插件单独一块（`builtin_status` 一次返回全部，文案与能力由后端下发）；
  - 安装面板紧接内置插件下方：npm 包名 / Git 地址输入 + 预检并安装；「同步内核 / 检查更新」在面板标题行右侧（只作用于手动安装的插件），说明性文字收进 ⓘ tooltip；
  - 已安装插件清单沿用旧 entity-row 单行渲染（状态走 `PluginRow` legacy 字段），只对当前内核做管理（同步 / 接线 / 模式切换 / 更新 / 仓库 / 卸载）；
  - 后端 `status_for_instance` 内部枚举 `instance::load_registry()` 供默认实例状态使用；per-instance map 仍在 `PluginRow.instances`，但页面不再展开 per-instance chip
- **默认实例解析器**（commit `1053040` 等）：`instance::resolve_default()` 返回 `(&'static str, &'static str)` 元组（family + id），28 处 production caller（横跨 16 个文件）+ test fixture 全接入；后续 `InstanceRegistry::default_instance_id` 接管时 caller 自动跟进，无需再扫<!-- 修正 B3 -->

写动作（enable / disable / 模式切换 / 卸载）只对当前内核暴露；后端 enable_plugin / disable_plugin / set_plugin_mode 命令签名仍是单实例，per-instance 重构属于后续 PR。
