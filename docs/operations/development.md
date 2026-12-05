# 开发验证

本文记录测试、探针和门禁的执行方法。开发约束入口见[根 AGENTS.md](../../AGENTS.md)，发布流程见[发布手册](release.md)。

## 按改动选择检查

日常开发和提交只执行命中的检查；同一代码状态通过后不重复运行。UI 改动按 `ui/AGENTS.md` 跑相关测试和 `npm run build:ui`；Rust 改动跑相关用例，按需执行编译检查、格式与 Clippy；规则或共享层变化补对应的 `check:invariants` / `check:duplicates`；Rust 改动还要跑 `check:cfg-gates`——它穷举 OS × 架构 × test × debug_assertions × feature 共 80 个环境，断言「impl 块生效 ⇒ 被实现的类型也存在」，跨平台编译错误在本机就能发现，不必烧一次完整发布。

`npm run check` 只在版本发布前完整跑一次，发布 commit 必须全绿。判据组合以 `package.json` 为准，不手工拼一份替代门禁：

- `check:js` 覆盖静态规则、协议夹具构建、脚本 / UI / smoke / 插件 / 探针测试、UI 构建与产物预算。协议夹具由 `src-tauri/protocol-fixture` 独立 crate 构建，直接引用生产 `protocol.rs` 和 `digest.rs`，不编译 Tauri；产物路径仍是 `src-tauri/target/debug/examples/p1_protocol_fixture`。缺少产物仍报未执行，不算通过。
- `check:rust:ci` 组合 `check:rust:fmt` 与 `check:rust:tests`，覆盖应用与夹具格式、debug 单测和 Clippy 零警告。CI 将格式检查放在恢复大型缓存之前，快速暴露错误。
- `check:rust` 在 CI 共用检查上补 `cargo check --release --all-targets`。

`test:ui` 不使用 `--test-force-exit`：Node 24.22.1 下该选项会在文件末尾用例尚未完整报告时退出，同一文件集出现不同通过数。必须让测试自然结束；若遗留句柄阻止退出，应修复测试生命周期而不是强制退出。CI 的 Node 版本按 workflow 的 `node-version: 24`；本轮完整 TAP 与此前强制退出的计数不能作为同范围覆盖比较。

CI 负责平台兜底；本机通过只证明当前平台与配置。debug 和 release 的条件编译覆盖面不同，release 编译检查不可移除。

日常 CI 与发布质量检查使用两个并行 job：JavaScript / 协议夹具 / UI，以及 macOS Rust。`Quality gates` 保留原检查名称，仅在两者都成功时成功；任一失败、取消、跳过或缺失均失败。Windows 的完整 Rust 单测独立保留。不使用文档路径过滤，避免依赖、资源或必需检查被误跳过。

### Rust 测试 profile

在 `src-tauri/` 使用 `cargo test --locked <筛选>`，不用 `--release` 跑用例。`ShellMode::current()` 随 `debug_assertions` 改变，依赖 dev 默认实例 `default-dev` 的用例在 release 下会出现语义不符的假红。release 编译使用 `cargo check --release --all-targets` 单独验证。

Windows debug 用例若加载即失败（`0xc0000139`），先清理相关编译缓存重试一次，不用 release 测试替代。背景见[复盘 §26](../reviews/agent-lessons.md)。

### Rust 构建缓存与磁盘占用

Windows 和 macOS 都适用。Cargo 会复用输入匹配的产物；工具链、依赖、feature、编译参数或目标平台不同，可能生成并留下多套产物。`target/debug/incremental/` 是用空间换重编译速度的缓存，`deps/` 和 `examples/` 还会累积各自链接的测试与探针程序。Windows 上按文件长度求和可能重复计算硬链接，估算能释放多少空间时要去重。[Cargo 构建缓存](https://doc.rust-lang.org/cargo/reference/build-cache.html)

- **减少新产物**：仅检查编译时用 `cargo check --locked`，只跑库单测时用 `cargo test --locked --lib <筛选>`。日常保持工具链、feature 和构建参数一致。实跑仍保留每轮隔离配置，不借用普通开发二进制。
- **共用默认值**：`src-tauri/Cargo.toml` 的 `dev` profile 让 `pnpm run dev` 和继承它的单测共用配置。本项目仅生成回溯行号所需的调试信息，依赖关闭调试信息，增量编译关闭以减少缓存；修改 Rust 代码后的重编译可能变慢。环境变量或个人 Cargo 配置中的相应设置优先级更高。Cargo 的自动清理只覆盖全局下载缓存，不清理 `target`；关闭增量编译也不会删除旧产物，需按需清理。[Cargo profile 设置](https://doc.rust-lang.org/cargo/reference/profiles.html) / [Cargo 缓存清理](https://doc.rust-lang.org/cargo/reference/config.html#cache)
- **清理前**：确认实际输出目录，检查 `CARGO_TARGET_DIR`、Cargo 的 `build.target-dir` 和命令行 `--target-dir`，默认才是 `src-tauri/target`。确认构建、测试及调试程序已结束。想保留调试程序就只清 `debug/incremental`，需要释放更多空间再清 `debug`。保留 `release`、目标平台子目录中的安装包和所需复验证据，避免直接清整个 `target`。

清整个 debug 时，先在 `src-tauri/` 执行 `cargo clean --profile dev --dry-run` 核对范围，再去掉 `--dry-run` 执行。若 Cargo 因缺少 `CACHEDIR.TAG` 拒绝清理，确认下列路径解析后仍在本仓的构建目录内，且不是符号链接或目录联接，再按平台处理。以下仅适用于默认输出位置：

| 平台 | 从 `src-tauri/` 清理默认 debug 目录 |
| --- | --- |
| Windows PowerShell | `Remove-Item -LiteralPath '.\target\debug' -Recurse -Force -ErrorAction Stop` |
| macOS shell | `rm -rf ./target/debug` |

## 数据与浏览器档案隔离

凡经 `paths::*` 解析路径的测试，读写都持有 `crate::tests::scoped_xlink_home(&临时目录)`（或模块自带的 `TestHome` / `TempXlink`）直到用例结束。`HOME` / `DSH_HOME` / `DSH_XLINK_HOME` 只通过 `scoped_xlink_home` / `scoped_dsh_home` 修改，禁止裸 `set_var` / `remove_var`。守卫持进程级锁并恢复环境；裸修改会污染并发用例。只清理本用例创建的临时目录，不递归删除解析出的家目录。事故见[复盘 §24](../reviews/agent-lessons.md)。

驱动桌面壳实跑时同时隔离四项：

| 配置 | 作用 |
| --- | --- |
| 临时 `DSH_XLINK_HOME` | 隔离设置、实例、内核树、插件物化 |
| 编译期 `TAURI_CONFIG` 的 `app.appDirectoriesOverride` | 覆盖 `app_local_data_dir`，隔离壳的浏览器档案 |
| 独立 `DSH_XLINK_CHANNEL_SUFFIX` | 隔离单实例通道，防止交接给已运行的安装版后退出 |
| 本轮独占内核端口 | 预写 `home/shell/dev/settings.json` 的 `port`（从 35000 起选空闲）；避免 3090/3091 上宿主内核被 `get_status` 误判成本进程的 |

Windows 的 `app_local_data_dir` 走 `SHGetKnownFolderPath`，改 `LOCALAPPDATA` 无效；配置须在 `cargo build` 时注入。即使只是打开页面，浏览器也会写 Cookies / Preferences，不能把真实档案交给探针。

`probe-profile-isolation` / `probe-data-directory` 只扫描测试与探针（`src-tauri/examples`、`src-tauri/tests`、`e2e/`、`plugins/*/test/`）。产品自身窗口使用产品默认档案是正常行为，不要扩大扫描到生产建窗代码；壳内复验的数据安全依赖上述隔离配置，不能只看静态判据是否通过。

### E2E 启动器（OPT-08）

`npm run e2e` 走 `e2e/launcher.mjs`，不要直接 `wdio run e2e/wdio.conf.mjs`——后者会因为缺少隔离变量直接报错，这是刻意的：裸跑会把真实家目录和浏览器档案交给测试壳。Windows 启动器在隔离设置中预先声明测试无 Defender 排除授权，避免写入宿主安全设置。

launcher 每轮创建一个独占运行根（`$TMPDIR/dsh-xlink-e2e-<runId>/`）。运行前在 `home/shell/dev/settings.json` 写入本轮空闲端口，`shell.spec.mjs` 断言 `status.kernel.port` 等于该端口且 `running=false`。运行根包含：`home/`（`DSH_XLINK_HOME`）、`appdata/`（编译期 `app.appDirectoriesOverride` 的根，覆盖 config/data/localData，cache 与 log 落在其子目录）、`evidence/`（launcher / wdio 日志与 `result.json`）、`decoy-home/`（`HOME` / `USERPROFILE` / `DSH_HOME`，macOS 另设 `CFFIXED_USER_HOME`，内放哨兵文件）、`temp/` 与 `appdata-roaming/` / `appdata-local/`（`TEMP` / `TMP` / `APPDATA` / `LOCALAPPDATA` 重定向），以及本轮独占的 `target/`。**运行时环境按白名单重建**（`e2e/launcher.mjs` 的 `INHERITED_ENV`，2026-11 FIX-06）：`DSH_DESKTOP_DATA_DIR` / `DSH_HOME` / `DSH_XLINK_HOME` / `CODEX_HOME` / `DSH_NPM_*` / `*_PROXY` / `NODE_OPTIONS` / `TAURI_CONFIG` 等覆盖变量一律不继承；`HOME` / `USERPROFILE` / `TEMP` / `APPDATA` 等目录变量显式重定向到本轮运行根。macOS 的 WKWebView 档案不认 `HOME` 与 `appDirectoriesOverride`，会落在 `decoy-home/Library/WebKit/<bundle>/WebsiteData`；Windows 的 WebView2 档案由 `appDirectoriesOverride` 覆盖。构建使用 `CARGO_TARGET_DIR=<run>/target` + 注入本轮 `TAURI_CONFIG`，不复用旧的 debug 二进制；Windows 解析 `dsh-xlink.exe`，macOS 解析 `dsh-xlink`，构建后的存在性检查与 wdio 启动共用同一路径。

启动前自检归属标记、四项隔离变量与路径都在本轮测试根内；启动后核对二进制摘要、测试 home、浏览器档案（`appdata` 或 macOS 的 `decoy-home/Library/WebKit` 至少一个有内容）以及 `DSH_HOME` / `HOME` decoy 里的哨兵文件未被改动。**wdio 启动后、用例执行前**，`e2e/isolation-probe.mjs` 再从运行中的后端取一次证据（`get_status` 的 xlink_home 与 `disk_usage` 报表里的绝对路径），canonicalize 后必须仍在运行根内；逃逸时写 `evidence/backend-isolation.json` 并让整轮在用例之前失败（fail-closed），不会带着不确定继续跑（2026-11 FIX-06）。通过时先关闭 `launcher.log`（它就在 `evidence/` 里）再删除带本轮标记的目录，删除后只写 stdout、不再碰已删路径；失败时保留整个运行根并打印路径（证据在 `home/` 之外），需要保留成功轮次可加 `--keep`（2026-11 FIX-07）。launcher 的纯函数、清理归属与真实文件 logger 行为有 `node --test scripts/e2e-launcher.test.mjs` 判据。

MiniMax 实跑须通过 `--spec`、`--mcode-package` 和 `--mcode-node` 显式指定用例及候选包、Node 的绝对路径；成功和失败均保留本轮证据。此类用例执行安装等长任务时将 WebDriver 请求等待设为 930 秒并禁用自动重试，避免一次超时重复发起有副作用的操作。

共享记忆请求探针使用 `--spec e2e/smoke/minimax-memory.spec.mjs`。启动器仅对该用例设置 MiniMax 测试区域与测试环境；用例在隔离实例写入本机审核地址，并用本机模型服务接收合成对话。先确认审核和模型请求均到达本机，再创建合成记忆，检查授权、撤销、项目不匹配和关闭开关。`evidence/minimax-memory.json` 只保存检查结果和请求计数；测试日志可能包含合成数据。该探针不使用真实账号，也不能代替真实模型或安装包验收。

### E2E 动画控制与发布矩阵

WebDriver 拉起的窗口在后台，不调度 `requestAnimationFrame`，`App.vue` 的 `<Transition mode="out-in">` leave 永不结束。E2E spec 在 `before` 里把 rAF 换成 `setTimeout`——**只作用于测试 webview**，产品代码与正式构建的动画路径一个字节都不改；普通动画另由 UI 判据与真前台窗口覆盖，不能拿 E2E 的挂载结果当作动画验证。关键面板（记忆、效果页签、用量分析）的用例必须先等标题与内容区真实挂载再断言，等不到就失败，不再 `skip`。

发布回归分两层记录，不能混写：

- **debug 集成层**：`npm run e2e`（launcher）带 WebDriver，覆盖隔离首次启动、面板切换、真实 IPC；`e2e/specs/hooks.spec.mjs` 另跑通 Hook 收件箱的界面创建接入点、服务开关、真实 HTTP 投递、图片预览与 Jenkins FINALIZED 通知；关闭/托盘/退出/停止失败路径在 release 人工门禁验证（debug E2E 未覆盖：窗口隐藏后 WebDriver 的 execute 返回 null，不能自动恢复）。当前还有一个已实测的驱动限制：`open_harness` 创建 `harness` 子 webview 后内嵌 WebDriver 的窗口表变空（`No window could be found`，驱动进程仍活着），工作台页面无法用 WebDriver 操作；侧聊 A10–A12 因此未有页面级证据，详情与后续路径见 [侧聊实机验收尝试](../features/side-chat/acceptance-2026-12-01.md)。
- **release 安装产物层**：不启用 WebDriver、不增加控制端口；在 Windows 与 Intel macOS 用同一候选 commit 的安装产物做人工门禁（隔离首次启动、面板切换与 IPC、关闭/托盘恢复/退出、停止失败提示、内置插件源码/内嵌资源/物化摘要一致）。CI runner 没有原生桌面会话时只跑自动可执行部分，人工门禁未做就记 `not_run`；fail / skip / not_run 都不计入完成，证据必须对应同一候选 commit 与产物。

### CSS 静态检查的语法边界与真实布局

`ui/test/lib/css-cascade.mjs` 是**静态检查器**，支持的语法边界写在文件头：选择器列表按顶层逗号逐分支匹配，重复声明取最后一条，`@media` / `@supports` / `@container` 默认不参与、必须由调用方用 `conditions` 显式声明，`html.dark` 默认按浅色、tokens 带 `dark` 或 `opts.theme='dark'` 才计入。`:is()` / `:not()` 内部简单选择器特异度、`!important`、简写属性展开仍未建模。**静态检查通过不等于 UI 渲染通过**：显示、裁切、滚动、主题必须走真实 WebView。

`e2e/specs/layout.spec.mjs` 在固定 1040×748 窗口里检查概览主面板的横向溢出、卡片边界与动作按钮可达，浅/深主题的 token 生效与宽度不变，记忆编辑弹窗页脚按钮可达，并用注入的超宽元素反向验证检测器会失败。失败信息带元素、期望值与实际值，不做整页像素快照。用量长列表、日志副窗与更多弹窗仍待补。

### 四组高频 IPC 契约

`contracts/ipc-contract.json` 是唯一来源，覆盖四组：状态查询（`get_status`）、内核启停（`start_kernel` / `stop_kernel`）、记忆列表（`memory_list`）、用量查询（`get_model_usage`）。每条命令记录 Rust DTO 来源、前端消费方、请求/响应字段、必需与可空字段、枚举、错误码与 Channel 终止语义。

- Rust：`src-tauri/src/shell/ipc_contract.rs`（仅测试构建）把真实 DTO 序列化后按契约校验字段名、必需字段、枚举与额外字段；`cargo test --locked --lib ipc_contract`。
- 前端：`ui/src/shell/ipc-schema.js` 是通用校验器，`ui/src/shell/ipc-contract.js` 的 `ipcCall` 校验请求与响应；已切换的四个调用点是 `store.js` 的 `get_status` / `start_kernel` / `stop_kernel`、`memory.js` 的 `memory_list`、`usage.js` 的两处 `get_model_usage`。**其余命令仍走裸 `bridge.invoke`**，本轮不做全量迁移。
- 失败分三类：`contract`（请求/响应不符，调用不会到达 Rust 或结果被拒收）、`transport`（桥未注入 / invoke 没到 Rust）、`business`（后端 `Err(String)`，保留原文）。错误码来自契约的 `errorCodes`。
- 反向验证：`ui/test/ipcContract.test.js` 人为改参数名、必需字段与枚举必须失败；`ui/test/ipcCall.test.js` / `ipcTransport.test.js` 覆盖正常、请求非法、业务失败、响应漂移与桥未注入。
- 真实行为：`e2e/specs/ipc.spec.mjs` 在隔离壳里逐组调用并复用同一份契约校验；空数据（0 / `[]`）是合法响应，空 home 的启动失败按业务错误验证，Channel 只发字符串且命令 settle 后不再有事件。Channel 的「命令结束后不再有事件」用**页面内实时计数器**判：命令 settle 后从浏览器读一次计数、隔一小段再读一次，两次必须相等（把浏览器数组序列化到 Node 再等同一份快照是假判据，2026-11 FIX-11）；反向验证是在 settle 后注入一条迟到事件，计数必须不相等。
- 改 DTO：同步契约与 Rust 对照测试；不要在前端再手抄一份字段表，也不要把四组之外的命令顺手接进来。

## 产物与证据

- 每轮独立命名，例如 `results.r14.json`、`model-requests.r14.jsonl`；证据落在待清理临时 home 之外，避免覆盖或随清理丢失。
- 改内置插件后先 `npm run prep:builtin`，再重新构建、重启壳；核对源码、内嵌资源和物化文件摘要。`plugins/builtin/materialize.rs` 只在版本、内核指纹、`sourceHash`、`outputHash` 全相符时跳过复制，不能只比较版本号。
- 确需清旧物化时，仅处理已确认的隔离实例插件目录，不把清理用户生产目录当固定前置。
- 调查上游行为优先读实际源码和真实日志，只读取证；不要从接口名或通用文档推定当前链路行为。前缀缓存诊断见[本机用量来源与诊断](../features/subscription/local-usage-sources.md#前缀缓存诊断)。

## 门禁与反向验证

判据本体放 `scripts/`，CI 和本地复用同一脚本。前置产物不存在时必须 exit 1 并提示生成命令，不能跳过后报通过。

新增 `bundle.resources` 目录时确认全新 checkout 能生成它；所有会运行 Cargo 的 workflow job 必须先执行对应资源生成步骤。内置插件资源用 `npm run prep:builtin`，接线由 `scripts/dev-builtin.test.mjs` 验证。不要只在本机已有产物时验收。

源码扫描先在原文定位锚点，再对匹配区间应用 `productionRust()` 排除注释；锚点未找到必须失败。Tauri 入口是 `.setup(|app| {…})`，不能用不存在的 `fn setup(` 切区间。反向验证前先确认原始判据通过；再确认变异确实进入被测产物，失败来自目标断言，不能把编译失败当作判据命中。

恢复文件后确认重新构建。PowerShell 恢复若保留旧时间戳，可执行 `(Get-Item <file>).LastWriteTime = Get-Date` 后再跑，避免 Cargo / Vite 复用旧产物。详见[复盘 §3、§9、§11、§17–19、§29](../reviews/agent-lessons.md)。

指令文件的仓库预算为 64000 字节，由 `agents-md-byte-budget` 检查根、UI 与 Rust 三份 `AGENTS.md`。2026-10-26 整理时文档记录的运行时上限为 65536，配置位置是已装内核 `@deepseek-ai/dsh-base/cordis.patch.yml` 的 `agent-instructions.maxBytes`；升版时重新读取，不沿用历史数字。超预算优先迁出背景和专题细节。
