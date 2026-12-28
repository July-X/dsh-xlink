# 开发验证

本文记录测试、探针和门禁的执行方法。开发约束入口见[根 AGENTS.md](../../AGENTS.md)，发布流程见[发布手册](release.md)。

## 按改动选择检查

分三层，日常不要默认跑全量：

- **默认单次修改**：开发、提交和 PR 前运行 `npm run test:changed`，只执行变更命中的静态检查与受影响测试（Rust 源码变更只跑变更模块的相关单测，`--full-rust-tests` 才回退完整单测）；先看范围用 `npm run test:changed -- --plan`。按需计划不替代对实际界面、系统行为、恢复链和真实产物的验证。
  每条实际执行的命令独享临时目录（`TEMP`、`TMP`、`TMPDIR`），退出后即回收，包括失败退出。需保留的诊断证据请写到项目产物目录。
- **合并前**：确认 `npm run test:changed -- --plan` 的计划覆盖本次改动影响面（跨切面或根配置变更会回退对应侧完整门禁），并在当前平台复跑命中项；CI `desktop-ci.yml` 用同一脚本按 PR base / 已通过的 main push 基准计算变更范围。
- **发版前**：只有这时完整运行 `npm run check`；`desktop-release.yml` 的 `quality-js` / `quality-rust` 也保留完整全量命令（`pnpm run check:js`、`npm run check:rust:fmt`、`npm run check:rust:tests`），发布步骤见[发布手册](release.md)。

只验协议夹具时用 `npm run build:protocol-fixture`，不需要编译 Tauri。

### `test:changed` 用法与映射

`scripts/test-impact.mjs` 同时提供本地命令行与 CI 入口：

| 用法 | 说明 |
| --- | --- |
| `npm run test:changed` | 相对 `origin/main` 计算变更（merge-base + 已提交 / 未提交 / 未跟踪；缺 `origin/main` 时回退 `HEAD`），依次执行受影响检查；任一失败立即以该退出码退出；无变更打印说明并退出 0 |
| `npm run test:changed -- --plan` | 只打印计划、命中原因和受影响组，不执行任何会写仓库或联网的命令 |
| `--json` | 输出 `{ base, changedFiles, commands: [{ id, command, args, reason }], groups }` 结构化计划 |
| `--files a,b,c` | 显式文件列表，不查 git |
| `--base <ref>` | 指定比较基准；空字符串或全 0 SHA 视为 `HEAD^`；无法解析时回退全文件范围并打印警告 |
| `--group js\|rust\|windows\|all` | 选择执行组；本地默认 `all`，CI 的 JS / Rust / Windows job 分别用 `js` / `rust` / `windows` |
| `--lint` | 给 `rust` 组额外加 Clippy；本地默认不加，CI `quality-rust` 用 `--group rust --lint` |
| `--full-rust-tests` | 强制跑完整 `cargo test --locked --lib`；本地默认只跑变更模块的相关单测，CI 两个 Rust job 都显式带这个开关 |
| `--incremental` | 给 cargo 开增量编译（`CARGO_PROFILE_DEV_INCREMENTAL=true`）：改完 Rust 的重编译约 130s → 36s，代价是 `target/debug/incremental` 缓存约 6.5GB。首次构建反而更慢（约 189s），只验证一次别开 |
| `--github-output` | 只打印摘要并向 `GITHUB_OUTPUT` 追加 js 与 rust 的真假值，供 CI detect 使用 |

映射范围与回退：

- **静态检查**：任何变更至少运行 `node scripts/check-invariants.mjs`；按路径再加 `check:duplicates`（`ui/src` / `src-tauri/src`）、`check:cfg-gates`（Rust 源码 / 协议夹具）、`check:webdriver-gating`（Cargo / workflow / 清单）。内置插件源码变更加 `prep:builtin` + `check:builtin`；pstack 相关变更才加 `prep:pstack` + `check:pstack`，无关变更不联网 clone。无法识别的文件也保留 invariants，不会静默无检查；日常计划不出现完整 `check` / `check:js` / `check:rust:tests` / `test:ui` / `test:plugin`；Rust 源码变更的完整单测是 `cargo test --locked --lib`。
- **JavaScript / UI**：对 `ui/test/**/*.test.js`、`scripts/*.test.mjs`、`plugins/*/test/*.test.mjs`、`website/site.test.mjs`、`src-tauri/examples/*.test.mjs` 建依赖图，递归解析相对 import / export from / import() / require()（含 Vue `<script>` 内 import），并扫描字符串字面量、无插值模板与模板静态前缀（`new URL(...)`、`readFileSync('ui/src/...')`、目录读取、glob 前缀等）。只运行命中测试文件；UI 测试命令为 `node --test --test-concurrency=6 <files>`，脚本 / 插件 / 探针 / 网站用 `node --test <files>`；独立的 `scripts/smoke-pullstring.mjs` 单独以 `node scripts/smoke-pullstring.mjs` 执行。依赖 `scripts/lib/shell-source.mjs` 的测试按文件名在 `src-tauri/src` 下找源码，因此把该目录整体记为依赖。选中的脚本测试若引用协议夹具（如 `p1_protocol_fixture` / `rust-fixture-runner`），计划先构建 fixture example 再跑测试。UI 构建触发输入包括 `ui/src/**`、`ui/index.html`、`ui/public/**`、`vite.config.mjs`、根配置（`package.json`、`pnpm-lock.yaml`、`pnpm-workspace.yaml`）和预算脚本 `scripts/check-ui-bundle-budget.mjs`：变更时先构建 UI 再跑 `check:ui-bundle`，构建排在预算检查前；仅 `ui/test` 变更不强制构建。根配置变更回退全部脚本、smoke 与 UI 测试，但不带动插件 / Rust。
- **Rust**：`src-tauri/src` 下的源码变更按**目录链前缀**圈定要跑的单测（`hooks/config.rs` → 过滤词 `hooks`，`cargo test --locked --lib -- hooks`）：前缀取「最近的那个真模块目录」（`hooks/fixtures/` 只是数据目录，要退到 `hooks`），它是真实模块路径的上游，命中自己的测试一定包含它，`#[path]` 挂载的模块（如 `lan_transfer/files_tests.rs` 实为 `lan_transfer::files::files_tests`）也落在前缀内，不会漏跑；圈不住时（`#[path]` 指向别的目录、crate 顶层文件在 `lib.rs` 里没有同名 `mod` 声明）回退完整单测。跨模块回归不在本地这一层的覆盖范围内，由 CI 的完整 `--lib` 兜底——本地要全量加 `--full-rust-tests`。Rust 源码变更同时运行 `cargo check --locked` 与（`rust` 组）`cargo fmt --all -- --check`；`--lint` 才加 Clippy。前置产物（`prepare-frontend-dist` / `prepare-builtin-plugins` / `prepare-pstack-bundle`）在缺少产物或相关脚本 / 源码变更时自动排在所有 cargo 编译之前。`Cargo.toml` / `Cargo.lock` / `build.rs` / `rust-toolchain.toml` / `tauri*.conf.json` / `capabilities` / `permissions` / `lib.rs` / `main.rs` 等跨切面输入回退完整 Rust 门禁（fmt + prep + 完整 `cargo test --locked --lib` + `--lint` 的 Clippy）；`src-tauri/protocol-fixture/**` 触发 fixture 构建与相关 Rust 检查；`src-tauri/examples` 变更做编译覆盖。`windows` 组只做 prep + cargo test，不跑 fmt / Clippy。
- **Rust 迭代提速**：本仓是一个 crate（242 个源文件），改任何 Rust 文件都要重编整 crate，实测 130s；仓库默认 `incremental = false`（省磁盘，见「Rust 构建缓存与磁盘占用」）。连续迭代时用 `npm run test:changed -- --incremental`（脚本给 cargo 子进程设 `CARGO_PROFILE_DEV_INCREMENTAL=true`），同一份源码的后续重编译降到约 36s；代价是 `target/debug/incremental` 缓存约 6.5GB，按需清理。首次构建比不开更慢（约 189s），只验证一次不要开。
- **完整 Rust 单测的耗时构成**：实测 `cargo test --locked --lib` 约 100s（2047 个用例 + 21 个忽略）。曾经约 257s，其中 `skills::builtin` 一组就占 100s——26 个用例各持全局 env 锁（`scoped_xlink_home`）所以串行，每个夹具还要物化 60 条技能，而 Windows 上每条技能一次 junction 就要起一个 `cmd /C mklink`。现在常规用例用 12 条技能的快照，生产规模（61 条）由 `first_seed_materializes_all_skills_with_mcode_off` 一条用例守住，整组降到约 26s。
- **CI 的 rust 组不再单独跑 cargo check**：带 Clippy 时 `clippy --all-targets` 查的是同一份代码，而且是超集（lib / bin / test / example 都查），少一次整 crate 的元数据编译；Clippy 排在单测之前，类型错误与 lint 先报。不带 Clippy 的本地计划仍跑 `cargo check`（它是本地最快的类型信号）。
- **CI 与本地**：Ubuntu 的 `scope` job 先运行 `scripts/ci-scope.mjs`，统一输出 base、js、rust、windows、native_ui。PR 比较真实 base；main push 从本 workflow 已成功、可达且启用新门禁的最近祖先比较，避免前一轮 Rust 变更随取消而丢失。历史不可用、首次启用、手动运行或调度门禁变更时用 `:full` 全文件范围。各下游 job 使用同一基准和 `test-impact.mjs` 映射；纯 UI 或文档改动无需申请 macOS/Windows runner。依赖锁和 Vite 配置变更需要在原有 Mac 双架构、Windows job 中实跑原生前端构建，Rust 仍按需运行。Ubuntu 的 `Quality gates` 仅接受 scope 明确计划的跳过，任何必需 job 缺失、失败或取消都判红。保留全平台 Rust 检查和现有 required-check 名称，不过滤 workflow 触发。

`test:ui` 不使用 `--test-force-exit`：Node 24.22.1 下该选项会在文件末尾用例尚未完整报告时退出，同一文件集出现不同通过数。必须让测试自然结束；若遗留句柄阻止退出，应修复测试生命周期而不是强制退出。CI 的 Node 版本按 workflow 的 `node-version: 24`；本轮完整 TAP 与此前强制退出的计数不能作为同范围覆盖比较。

CI 负责平台兜底；本机通过只证明当前平台与配置。debug 和 release 的条件编译覆盖面不同，release 编译检查不可移除。

检查失败时按 [CI 作业](../../.github/workflows/desktop-ci.yml) 定位。desktop-ci 已按变更范围执行，不添加 `paths` 过滤；资源或检查不得被误跳过。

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

### Windows 工作台后台内存试验

仅在隔离启动时给壳进程设置 `DSH_XLINK_BACKGROUND_MEMORY=1`；默认关闭，移除此变量后下次启动恢复默认行为。DeepSeek 工作台子视图被切走，或其宿主确实隐藏、最小化时，支持该接口的 WebView2 会收到 `Low`；重新显示时回到 `Normal`。失焦或遮挡不算后台；不对管理面板、MiniMax 或官方页设档，也不暂停或卸载工作台。当前档位变化经 WebView2 回读确认后才记入壳的 `workbench-memory` 日志。

微软的 [WebView2 内存档位接口](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2_19?view=webview2-1.0.3537.50) 只承诺尽力减少后台物理内存驻留；回读确认的是档位，不代表内存已经减少。验证时同时记录私有工作集、私有提交量、可见性、原渲染进程和返场延迟；另检查后台流式及终端不中断、草稿与滚动保留。此试验不能作为前台 300 MB 或释放文档内存的验收。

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

命令和字段表只维护在 [IPC 契约](../../contracts/ipc-contract.json)。定向检查：`cargo test --locked --lib ipc_contract` 及 `node --test ui/test/ipcContract.test.js ui/test/ipcCall.test.js ui/test/ipcTransport.test.js`。
- 真实行为：`e2e/specs/ipc.spec.mjs` 在隔离壳里逐组调用并复用同一份契约校验；空数据（0 / `[]`）是合法响应，空 home 的启动失败按业务错误验证，Channel 只发字符串且命令 settle 后不再有事件。Channel 的「命令结束后不再有事件」用**页面内实时计数器**判：命令 settle 后从浏览器读一次计数、隔一小段再读一次，两次必须相等（把浏览器数组序列化到 Node 再等同一份快照是假判据，2026-11 FIX-11）；反向验证是在 settle 后注入一条迟到事件，计数必须不相等。
- 改 DTO：同步契约与 Rust 对照测试；不要在前端再手抄一份字段表，也不要把四组之外的命令顺手接进来。

## 产物与证据

- 每轮独立命名，例如 `results.r14.json`、`model-requests.r14.jsonl`；证据落在待清理临时 home 之外，避免覆盖或随清理丢失。
- 改内置插件后先 `npm run prep:builtin`，再重新构建、重启壳；核对源码、内嵌资源和物化文件摘要。`plugins/builtin/materialize.rs` 只在版本、内核指纹、`sourceHash`、`outputHash` 全相符时跳过复制，不能只比较版本号。
- 确需清旧物化时，仅处理已确认的隔离实例插件目录，不把清理用户生产目录当固定前置。
- 调查上游行为优先读实际源码和真实日志，只读取证；不要从接口名或通用文档推定当前链路行为。前缀缓存诊断见[本机用量来源与诊断](../features/subscription/local-usage-sources.md#前缀缓存诊断)。

## 门禁与反向验证

判据本体放 `scripts/`，CI 和本地经 `scripts/test-impact.mjs` 复用同一套映射。前置产物不存在时必须 exit 1 并提示生成命令，不能跳过后报通过。

新增 `bundle.resources` 目录时确认全新 checkout 能生成它；所有会运行 Cargo 的 workflow job 必须先执行对应资源生成步骤。内置插件资源用 `npm run prep:builtin`，pstack 内置快照用 `npm run prep:pstack`；接线由 `scripts/dev-builtin.test.mjs` 等门禁验证。不要只在本机已有产物时验收。

**Rust 门禁自带前置**：`npm run check:rust:tests`（以及包着它的 `check:rust:ci` / `check:rust`）先跑 `prep:frontend-dist` → `prep:builtin` → `prep:pstack`，最后才进 cargo。干净 checkout 上直接跑 Rust 门禁即可，不必先手工备产物。`test:changed` 的 Rust / Windows 计划在缺少产物或相关脚本 / 源码变更时也会把三个 prep 排在所有 cargo 编译之前。`prep:pstack` 要联网（浅克隆镜像仓），不想联网时设 `PSTACK_BUNDLE_DIR` 指向本地镜像仓 checkout。Windows 那个 job 不走 npm，由 `scripts/test-impact.mjs` 用 node 直调 prep 脚本本体。

### pstack 内置快照与 `check:pstack`

`src-tauri/resources/pstack/` 是构建期产物（`.gitignore` 挡住），同时登记在 `tauri.conf.json` 的 `bundle.resources` 里。手工执行 `npm run check` / `npm run check:static` 之前必须先 `npm run prep:pstack`（缺目录或 `--check` 不匹配会直接报错中止，不会静默跳过）；`test:changed` 仅在 pstack 相关变更或缺少产物时先 prep:pstack 再 check:pstack，Rust 侧的门禁自己会备产物，见上一节。不想联网时可设 `PSTACK_BUNDLE_DIR` 指向本地镜像仓 checkout 再跑生成脚本。

**别拿占位目录顶替产物**：正式打包必须装进镜像仓那一版，空目录或半份内容都不能进安装包。让某个门禁在缺产物时也能跑，用「先生成再校验」的前置（`prep:*` + `check:*`），不要改 `build.rs` 去造占位目录——那等于让缺产物也打得出来。同理，前端占位页只服务于 Rust 编译（tauri-codegen 要求 `frontendDist` 目录存在），真前端由 `beforeBuildCommand`（`npm run build:ui`）产出，vite 会先清空目录，占位页进不了安装包。

两个环境变量分属两侧，不要混用：

| 变量 | 使用者 | 指向 |
| --- | --- | --- |
| `PSTACK_BUNDLE_DIR` | `scripts/prepare-pstack-bundle.mjs` | 镜像仓 checkout（有 `pstack-version.json`、没有 `bundle-manifest.json`） |
| `PSTACK_BUNDLE_ROOT` | dev 壳运行时 `skills::builtin` | 生成好的快照目录（含 `bundle-manifest.json`，如 `src-tauri/resources/pstack`） |

壳侧把 `PSTACK_BUNDLE_ROOT` 配错（目录不存在、缺 manifest）或误传 `PSTACK_BUNDLE_DIR` 时会写 `store.warning` 并跳过种入，不再静默当作「dev 没带快照」。

源码扫描先在原文定位锚点，再对匹配区间应用 `productionRust()` 排除注释；锚点未找到必须失败。Tauri 入口是 `.setup(|app| {…})`，不能用不存在的 `fn setup(` 切区间。反向验证前先确认原始判据通过；再确认变异确实进入被测产物，失败来自目标断言，不能把编译失败当作判据命中。

恢复文件后确认重新构建。PowerShell 恢复若保留旧时间戳，可执行 `(Get-Item <file>).LastWriteTime = Get-Date` 后再跑，避免 Cargo / Vite 复用旧产物。详见[复盘 §3、§9、§11、§17–19、§29](../reviews/agent-lessons.md)。

指令文件的仓库预算为 64000 字节，由 `agents-md-byte-budget` 检查根、UI 与 Rust 三份 `AGENTS.md`。2026-10-26 整理时文档记录的运行时上限为 65536，配置位置是已装内核 `@deepseek-ai/dsh-base/cordis.patch.yml` 的 `agent-instructions.maxBytes`；升版时重新读取，不沿用历史数字。超预算优先迁出背景和专题细节。
