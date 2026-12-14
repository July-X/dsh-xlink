# dsh-xlink 已知坑

环境 / 平台 / 权限相关的常见症状与处理。约定性约束见 [AGENTS.md](../../AGENTS.md)。

| 症状 | 处理 |
| --- | --- |
| 升级时出现 `builtin-model-setup-refresh` 提示「已保留原配置」 | 壳只自动移除能确认归属的旧版模型引导。同名自定义插件、重复行或无法安全识别的配置会原样保留，不因本次清理阻断启动。若工作台仍报告旧插件入口缺失，先备份该实例的 `profiles/<profile>/cordis.patch.yml`，核对 `xlink-model-setup` 的入口后再处理。 |
| 管理面板显示 localhost 拒绝连接、白屏，托盘「退出」也没有反应 | 旧版退出流程依赖页面 JavaScript。现在退出请求两秒内未收到主面板应答，会弹出系统原生确认框；确认后停止内核并清理窗口，取消则继续运行。停止失败会保留程序并记录到 `shell/<mode>/logs/*-shell-quit-<date>.log`。如果安装版仍访问 `localhost:5174`，应使用 `npm run build:win` 生成的正式安装包重新安装，普通 `cargo build --release` 产物不能代替正式打包。 |
| 点「关闭工作台」提示「无法停止内核进程 / 无法确认是否已停止」 | 停止失败现在会**保留**进程句柄、pid 记录与桥接凭据，方便原样重试（旧版会清掉记录、第二次可能误报成功）。到任务管理器 / 活动监视器结束提示里的那个 pid，回面板再点一次即可；不要为此重装内核或删数据目录。原因见同一条提示与「查看日志」。 |
| 插件安装失败后，列表里没有这个插件 | 安装后的写步骤失败会自动回滚（摘中央库记录、删实例物化与中央库目录、重写 profile 接线），不会留下「已接线但从未通过校验」的条目。若提示「自动回滚也失败」，按提示到插件页手动卸载后重新预检。 |
| 启动诊断显示「内核已在服务」，随后约 30 秒超时，内核日志为空 | 旧版壳把阶段开始误记成成功，并在固定 30 秒后结束仍在冷启动的进程。本机健康内核的隔离冷启动实测约 50 秒才监听；新版等待上限为 120 秒，且只有真实监听才记录端口就绪。先更新壳后重试，无需据此删除内核或停用插件。若新版仍超时，检查本次运行对应的完整日志；空日志本身不足以归因给任何插件。 |
| `pnpm install` 装出其他仓库内容 | 独立项目应在本仓库根目录运行 `pnpm install`，不要从包含它的上级目录启动命令 |
| GUI 启动（Finder/开始菜单）下检测不到 nvm 的 Node，内核安装报「未检测到 Node.js」 | GUI 进程继承的 launchd / Window-Station PATH 不含 `~/.nvm/versions/node/*/bin` 或 `%NVM_HOME%\v*` —— `node.rs` 直接扫描 nvm 根并按 default 别名解析 + 版本降序探测；仍失败时在 `<data_dir>/settings.json` 里手动指定 `node_path`，改完回概览页点 Node.js 行的「重新检测」 |
| 目标机器完全没有 Node（nvm 没装 / 装了但未 install / 系统未装） | `node.rs` 没有任何候选可探测 —— 空结果文案分别给出三类安装路径：① 版本管理器 nvm/fnm/volta；② 系统包管理器 brew/winget/apt；③ 官方安装包；并附手动路径（`settings.json` 的 `node_path`）兜底 |
| GUI 启动下检测不到用户 PATH 里的 pnpm/npm（`%AppData%\npm`），误走自动安装 | 检测扫进程 PATH 只能看到系统 PATH —— `node.rs` 的 `path_dirs()` 一律扫 `env::merged_path()`（合并注册表 `HKCU\Environment\Path`）；新增 PATH 探测点同样必须用 merged_path |
| 首次安装报「无法运行 npm 以自动安装 pnpm：系统找不到指定的路径 (os error 3)」 | `run_with_progress` 开日志时 `<data_dir>/logs/` 尚未创建（`install_version`/`kernel::start` 都在其后）—— 现在开日志前 `create_dir_all` 父目录；排查同类错误先看日志文件是否真的落盘 |
| 安装内核报 `ERR_PNPM_NO_MATCHING_VERSION` / 「No matching version found for …@<版本>」 | 先确认本机是否把 `DSH_NPM_REGISTRY` 指到了镜像：**镜像的版本线同步是逐包到达的**。2026-10-28 实测 npmmirror 已同步 `@deepseek-ai/dsh@0.2.2-alpha.2` 与部分子包，而 `dsh-fs` / `dsh-commands` / `dsh-session-telemetry-otel` / `dsh-web-deepseek-api` 仍停在 `0.2.1-alpha.5`，pnpm 解析依赖树失败——这不是网络问题，重试网络无用；改回官方源（默认）重装，或等镜像同步完再试。默认源已是 `registry.npmjs.org`，此时仍报缺版本说明是上游漏发了某个被精确钉住的官方子包（2026-09-29 实测：内核 `0.2.0-rc.2` 的 `dsh-web-app@0.2.0-rc.2` 精确钉住 `@deepseek-ai/dsh-client-ui-settings-account@0.2.0-rc.2`，官方与镜像都没有）。壳的兜底是自动选一个**同一 `major.minor` 版本线内较低的已发布版本**钉进 `overrides` 后重试，进度面板会明说降级了什么。若最终报「依赖没有发布完整」，说明同一版本线里也没有可退的版本：等上游补发，或改装上一个 rc（此时重试网络毫无意义）。自查某版本是否真的存在：`npm view @deepseek-ai/<包名> versions`，或直接读 registry 的 packument |
| Tauri 同步命令里创建 webview 卡死 | 用新线程创建（`open_harness` 模式） |
| debug/dev 模式使用 `@deepseek-ai/dsh@0.1.2-alpha.1` 时首次打开工作台白屏，第二次点「打开工作台窗口」才正常 | alpha.1 的工作台 URL 带进程级 launch token；当天内核日志可能残留上一次进程的旧 token，旧 token 会返回 `401`。外壳现在会在打开 WebView 前用当前端口验证 token，并等待新 token；若仍失败，打开概览页「系统健康 → 日志系统」并根据日志路径重试，或切换/重装内核版本 |
| 冷启动点「工作台」后，工作台窗口停在「dsh web authentication required; reopen the URL printed by dsh web.」，关掉窗口再点「工作台窗口」就正常 | 2026-11-02 根因：冷启动先开一扇加载态窗（`tauri://localhost`），内核就绪后曾用 `navigate()` 把它切到内核地址；内核的 launch token 靠 303 重定向下发 `SameSite=Strict` 会话 cookie，从另一个 site 发起的导航在重定向后的 `/` 上不带这颗 cookie → 401 认证页（本机 WKWebView 实测：同一 URL 由新窗口首次加载正常，对 401 页再 `reload()` 也正常）。现在改为拆掉加载态窗、按内核地址新开一扇（`open_harness`）。旧版本上遇到时，关掉工作台窗口再点「工作台窗口」重新打开；导航记录见 `<构建>-harness-window-<日期>.log` |
| 主面板 invoke 全部报 `xxx not allowed. Command not found`、状态卡「加载中…」 | `src-tauri/permissions/` 一旦存在任何应用级权限文件，应用命令就从「本地窗口默认放行」翻转为「必须显式授权」。新增 `tauri::generate_handler!` 命令时必须把命令名同步进 `permissions/app-commands.json` 的 `allow-local-commands` 列表；工作台 webview（远程源）的命令单独走 `allow-focus-main-shell` + `capabilities/harness-remote.json` |
| macOS 访问 `127.0.0.1:3090`（dev 壳为 3091）失败 | WKWebView 默认允许环回，勿加 `NSAppTransportSecurity` 例外 |
| 主面板不在桌面上，分不清是最小化还是关闭 | 原生最小化后从 Windows 任务栏 / macOS Dock 恢复；点主面板的关闭按钮则会收进后台，从 Windows 通知区域托盘 / macOS 菜单栏图标恢复。日志、模型用量、套餐用量副窗关闭后不会收进托盘。 |
| 远程桌面 / 改分辨率或缩放后，管理面板 UI 突然变大或变小、与原生标题栏比例不一致，切回本地也恢复不了 | WebView2 在窗口隐藏或最小化期间错过显示变化时，页面会停在旧尺寸与 `devicePixelRatio`（wry #1979）。从托盘或任务栏恢复时，壳会读取当前 `GetDpiForWindow` 并把 `RasterizationScale` 先 +1e-5 再改回，强制 WebView2 重排；见 `shell/window.rs::refresh_webview_rasterization_scale`。旧版本遇到时退出进程再打开即可恢复。 |
| 管理面板或独立查看器没有系统标题栏或按钮 | 当前版本由系统绘制窗框与按钮。先确认运行的是更新后的构建；开发时核对主窗配置和副窗建窗参数，确保原生装饰在创建时已启用。不要在运行时切换装饰，也不要用修改 Vue 样式的办法修窗口按钮。 |
| 任务跑完没有角标 / 没有通知气泡 | 先看「设置 → 任务通知」的提示：`尚未连接内核事件流` 说明壳没订阅上——内核没启动，或 WebSocket 断了（`lastError` 有原因）。订阅线程按 1→20 s 退避重连并每次重新认证，内核重启后自愈。dev 构建（`npm run dev`）里点「模拟一次任务完成」可把整条链路走一遍（正式版没有这个按钮，它只在 `dev_build` 为 true、且未开启 release 预览时渲染）：**角标**与构建是否打包无关，`tauri dev` 也能看到；**系统通知气泡**在 macOS 上要求进程位于 `.app` bundle 内，裸二进制会被系统丢弃（日志里是 `NotificationCenter: Unable to find valid bundle with backupPath: …/target/debug/dsh-xlink`，但投递函数仍返回成功），面板会以灰字说明这一点，验证请用 `npm run build -- --debug` 产出的 `.app` 或安装版。Windows 未安装的构建会以 PowerShell 名义显示通知。设计见 [notification-design.md](../features/notifications/notification-design.md) |
| 通知没有声音 | 「设置 → 任务通知 → 通知声音」打开后点同排的「试听」：它直接调系统的提醒声音接口（macOS `AudioServicesPlayAlertSound`、Windows `MessageBeep`），不需要打包、也不需要通知权限，听到声音就说明系统这一侧正常；听不到先查系统音量与输出设备（Windows 上 `MessageBeep` 失败会给出这条提示）。试听按钮在声音开关关闭时禁用——那不是故障 |
| 通知里的会话名是「未命名会话 xxxx」而不是真标题 | 会话标题是**投影**：创建时为空，第一轮之后才由模型生成，而且它的变化只在 `session/control` 流上推送（`$events` 里没有标题事件）。壳连上内核时用这条流的 `baseline` 播种标题表、之后跟 `projection` 帧保鲜；只有内核不认这条流（老版本）时才退回一次 `session/list` 快照。排查顺序：先看侧栏里该会话有没有标题（没有 = 内核还没生成）；再看日志有没有 `dsh-xlink: 会话控制流不可用`（有 = 该内核没有 `session/control`，标题只能退化到快照值）；标题在任务跑完之后才生成时，通知会先显示占位名，投影一到就把记录改回真名 |
| 通知开着但角标一直是 0 | 角标记的是**用户没在看工作台时**完成的任务数：工作台在前台时完成的任务既不计数也不提醒（默认策略，可在「设置 → 任务通知」关掉「仅当工作台窗口不在前台时通知」）；子代理会话的完成也不打扰用户，均属预期 |
| 改内核事件流相关代码后怎么验证 | 跑真实内核上的集成测试：`DSH_DESKTOP_DATA_DIR=~/.dsh/desktop DSH_XLINK_LIVE_PORT=<端口> cargo test --lib -- --ignored live_`，它覆盖 launch token → cookie、WebSocket 握手、`$events` 就绪帧、`session/control` 的 baseline → 标题表、以及 `session/list` 兜底快照。**不要**改成轮询 `session/list`：实测一次约 0.5 s 内核 CPU（本机 205 个会话 663 KB） |
| Windows 本机跑门禁冒出一批「源码判据找不到 X」/正则失配，而 CI（Linux）全绿 | 工作树行尾被 `core.autocrlf=true` 转成了 CRLF，而源码判据里有一批把 `\n` 写死在正则/分隔符里（`check-invariants` 的行级扫描、`ui/test` 的源码断言、`check-entrypoints.test.mjs` 解析 workflow）。仓库已加 `.gitattributes`（`* text=auto eol=lf`）强制 LF；**更新到含该文件的提交后要重新检出一次**（工作区干净时，先运行 `git rm -r --cached .`，再运行 `git reset --hard`），否则旧工作树仍是 CRLF。2026-10-18 实测：同一提交在 LF 下 UI 577/577、脚本 40/40（37 通过 3 跳过）、不变量全过，而 CRLF 下出现 9 项不变量 + 3 条 UI + 1 条脚本的假红 |
| 编辑器报 `capabilities/default.json` 缺 `$schema` | schema 由首次 `tauri build` 生成，属正常 |
| updater 显示"已是最新"但实际有新版 | endpoint `/releases/latest/download/latest.json` 拿到 404——发布版本是 draft 或 prerelease。检查 `.github/workflows/desktop-release.yml` 是否被改过或最近一次 GitHub Release 是否被标成 prerelease |
| Windows 更新后仍能从旧目录或旧快捷方式启动 | `tauri-plugin-updater` 的 NSIS `/UPDATE` 会覆盖安装但不执行旧版本卸载。新版本首次状态刷新后，对更新标记记录的不同安装目录调用其 `uninstall.exe /S`，同目录则直接删除历史 exe 和默认快捷方式，同时清理受限范围内的 updater 临时目录；若文件被占用或卸载失败，查看 `release-shell-update-cleanup-<日期>.log`，重启应用会自动重试。没有写入更新标记的用户自定义安装目录不会被扫描或删除 |
| Windows 上点通知区域图标（或托盘菜单「显示主界面」）后进程直接消失，系统弹「dsh-xlink has stopped working / Error launching CrashSender.exe」 | 那是栈溢出的表现（`thread 'main' has overflowed its stack` 被写进 stderr，GUI 启动时看不到）。首版把恢复动作写成了 `tray::show_main_shell → lib::show_main_shell → tray::show_main_shell` 的自我递归。**恢复动作现在只有一份，在 `shell::resident::show_main_shell`**（托盘图标、菜单、工作台拉绳、通知交接都调它，`lib::show_main_shell` 只是别名），改动时不要互相回调。注意 GUI 启动的应用没有 stderr，要复现请在终端里跑 `src-tauri/target/debug/dsh-xlink.exe` 才能看到 panic / 栈溢出信息 |
| 登录自启把面板收进后台后，点任务栏 / 开始菜单里的启动项唤回它，**窗口出来了但任务栏上没有它的按钮**，只能再点一次启动项 | `hide_to_shell` 的 `set_skip_taskbar(true)` 走 `ITaskbarList::DeleteTab` 把按钮删掉了，`show()` 不会让它自己回来，补回的那一步曾经住在 `tray::show_main_shell` 里而没有任何调用方走它。现已把 `set_skip_taskbar(false)` 收进 `resident::show_main_shell`（与删除动作成对），`check:invariants` 第 17 项 ④ 钉住这一对必须同时存在（2026-10-09 修） |
| Windows 任务栏图标不更新 | `tauri-build` 默认不发 `cargo:rerun-if-changed`，需要 `Stop-Process dsh-xlink` 后再 `cargo build`；重启 Explorer（`ie4uinit.exe -show`）清任务栏缓存。**固定到任务栏后是空白页**是另一回事：安装器在更新模式下没重建开始菜单快捷方式，旧 `.lnk` 的 TargetIDList 还指着上一版 exe，见 [更新安装后的快捷方式图标](../ui/icon-design.md#更新安装后的快捷方式图标) |
| 工作台起不来，事故面板说「暂未能归因」，内核日志里是 `Error: Cannot find module '…'` + `Require stack: - internal/preload`，退出码 1 | 用户级环境变量 `NODE_OPTIONS` 里的 `--require` / `--import` 指向**一个已被删除的文件**（装过某个 Node 工具、它卸载了而变量没跟着清）。Node 在**预加载阶段**就抛 `MODULE_NOT_FOUND` 退出，内核代码一行都没加载——因此与插件、与内核版本都无关，**重装内核 / 切换版本都不会解决**。查 `HKCU\Environment\NODE_OPTIONS`（Windows：系统属性 → 环境变量）里 `--require` 的目标文件是否还在；把它删掉，或把那个文件装回去，然后**重启本应用**（它读的是自己启动时继承的环境变量）。壳侧的 `shell/node_options.rs` 会在派生子进程时剔除指向不存在文件的预加载项（只剔坏的，用户的转译器 / CA 注入 / 代理补丁原样保留），但**改环境变量后仍要重启应用**才生效 |
| macOS Dock 图标不更新 | 杀掉 Dock（`killall Dock`）或重启应用清缓存 |
| 卸载插件后工作台无法启动，内核日志报 `cannot resolve profile bundle "<包名>"` | 托管 spec 原本按目录名子串 `desktop/kernels/` 判定，dev 壳（`desktop-dev/`）接线的插件卸载后依赖与 bundle 层残留在 profile manifest，内核沿悬空符号链接解析失败 —— 现改为按尾部路径结构判定（与壳的数据目录名无关），**同时识别 P4 起的新布局 `extensions/plugins/<id>` 与 P4 之前已经落盘的旧布局 `kernels/<version>/plugins/<id>` 两种 spec**；手工恢复：定位到对应实例的 DSH home（按 `family + instance_id`），清掉其 profile manifest 里该插件的 dependencies 与 bundles 条目，删 `node_modules/` 下悬空链接后 `pnpm install` |
| 启动容错面板中移除插件后告警仍显示 | 若上次卸载已删除中央库记录但留下 `quarantine.json`，重新点击「移除插件」会按隔离记录完成幂等清理；若正在运行旧版 dev shell，需要重启并重新构建 Rust 端后再操作 |
| 概览横幅一直显示「启动容错已介入」，但工作台可以正常用 | 横幅读的是 `<data_dir>/last-incident.json`，那是**上一次事故的持久记录**，只在**下一次干净启动**时清除（`boot_once` 判定就绪后 `clear_incident`）；关窗口 / 重开窗口 / 重启壳都不清，与当前内核是否健康无关。先按横幅标题与「查看详情」里的判断/证据决定要不要处置：`kernel-boot` 一类（页面自检上报的槽位装配不变量）**不是插件问题**，别停用插件或重装内核。想清掉：概览页先「关闭工作台」再「启动工作台」——那会停掉内核，工作台里正在跑的会话与任务会中断。另：「查看启动诊断」只在这桩事故**关联着某次启动记录**时出现；运行期事故没有关联记录，不显示它，是因为打开「最近一条启动」会看到另一次成功启动的时间线，把两件事读成一件 |
| 启动 MiniMax 工作台报「MiniMax 服务提前退出（exit code: 1），请检查安装和依赖」 | 先看报错里给出的 `mcode-*-kernel-<日期>.log`（旧版壳不落日志，只剩一句退出码）。2026-11-09 实机根因：上一轮启动因等待页面就绪超时 / 手动停止被**强制杀进程**，MiniMax 0.1.7 的 v2 迁移锁（实例目录下的 `home.lock`，`proper-lockfile` 的 `stale` 是 30 分钟）没被释放，下一轮迁移重试约 60 秒后失败、服务退出 1——不是安装或依赖问题。现在壳会在确认没有服务运行时先清掉这个残留锁，并把服务的 stdout/stderr 落进日志；旧版壳上等 30 分钟，或确认没有 MiniMax 进程后删掉该实例目录的 `home.lock` 再启动 |
| 端口突然回到默认值 3090（dev 为 3091），概览页出现「设置文件损坏」告警 | `<data_dir>/settings.json` 解析失败，壳改用默认设置并把原文件备份为 `settings.json.corrupt`（改好它并重启即可恢复）。备份只在内容与磁盘上那份损坏文件不同时才写：状态轮询每 2.5 s 走一次这条路径，无条件复制会一直重写同一个备份 |
| 点「启动工作台」后弹出「上一个内核进程（pid …）仍在运行」的提示，但工作台确实起来了 | 内存里的句柄槽位被替换时旧内核进程还活着（同一数据目录下不该同时存在两个内核）。壳不杀它——它可能正服务着某个会话——而是交给后台线程等待回收，并把这件事报给面板；按提示确认是否有残留进程（`ps`/任务管理器里搜 `dsh`），或关闭工作台后重试 |
| 某个曾经装过的内核版本从「内核版本」页消失了，但 `kernels/<版本>/` 目录还在 | 目录里没有内核入口 `node_modules/@deepseek-ai/dsh/lib/bin.js`，说明那次安装（或重装）中途失败、留下的只是残骸——它永远启动不了，因此不再被列为「已安装版本」（与「切换」按钮的判据一致）。删掉该目录后重新安装即可；残骸本身故意保留，方便对比或手动处理 |
| 工作台白屏 / 抛 `scope '…' rendered without an installed adapter`，且时间点刚好是另一次 dev 操作之后 | 两个壳曾经共用同一个内核实例：dev 装完内核重跑接线会改写实例的 `profiles/web/package.json`，dev 更新中央库里的插件源码会被 link 物化直接送到 release 正在跑的内核上，工作台当场崩。**现在 dev 壳用 `default-dev` 实例、与 release 的 `default` 分家**（见 [architecture.md](../architecture/architecture.md)「多实例隔离」）。若仍在旧版本上：先停掉两个壳的内核，再各启动一次（`instances/default` 与 `instances/default-dev` 会自动建立），dev 侧用「插件页 → 同步内核」把中央库的插件物化过去——dev 实例初始是干净的，看不到 release 的会话历史与第三方插件是预期 |
| 操作被拒：「这个实例正被另一个 dsh-xlink（release 壳，进程 …）使用」 | 两个壳指向了同一个实例，而那个实例的内核还在跑。装/卸插件、切物化模式、切内核版本都会重写 profile 接线，落在别人正跑着的内核上会当场弄坏它。按提示在**那个壳**里停止该实例的内核，或在实例页换成别的实例。pid 文件第三段记的就是启动方的壳（`release` / `dev`），旧格式文件读不出时按「认不出」放行 |
| 实例列表里多出一条名为 `default`、端口却是 3091 的实例；或顶部页签点了没反应、release 壳下次启动找错数据目录 | 共享注册表 `<xlink_home>/state/instances.json` 曾被写坏：一个**前端从不调用**的死命令把 id 写死成 `default`，dev 壳走到它就会塞进一条属于 release 名字的幽灵记录；顶部页签的「切换实例」也曾直接改写共享指针，改完不可自愈。**两条都已修复并有门禁兜底**（`check:invariants` 第 10 / 11 项）。已经中招的机器：先停掉两个壳的内核，删掉 `instances/default/` 里那份幽灵实例目录，把 `instances.json` 里的 `default_instance_id` 改回 `"default"`（或整个删掉该文件，下次启动会自动重建），再各启动一次 |
| 工作台抛 `renderSlot('root') before any 'root' registration (boot order)`，页面一片空白或只剩壳 | 全仓库唯一注册 `root` 槽的是 `@deepseek-ai/dsh-client-ui-layout`；它没激活（模块行缺失 / bundle 导入失败 / 注入的客户端服务没到齐）就必然抛这条。**最常见的因是某个客户端模块 bundle 加载失败，而内核对失败的模块行是静默丢弃的**——页面照常起来，只在渲染时才炸。**升级后的版本会一并上报失败脚本的完整 `/plugins/…` 地址**，事故面板把它拆成「类型 / 涉及的客户端模块 / 原始证据 / 页面」四段、模块逐个列成标签，并能一键复制整段——单成员地址能直接归因到具体插件或内核版本，多成员组合则至少能一眼看出多了谁、少了谁。旧版本只能看到「前端 bundle 异常（未定位到包名）」。手工排查：打开概览「系统健康 → 日志系统」，找 `skipping profile bundle` / `cannot resolve profile bundle`；再到「插件页 → 同步内核」让接线重跑一遍，然后重启工作台。若报错紧跟一次切换内核，且旧版本壳上发生——先确认 profile 里有没有那个新内核并不存在的 bundle 行，删掉后 `pnpm install`。（`scope '…' rendered without an installed adapter` 是**另一个错**，见下面「装 / 删内核」与 `scope … adapter` 两行） |
| 启动成功后提示「检测到 N 个用户安装的插件与当前内核 … 不兼容，内核已跳过它们」 | 这些是用户在内核工作台自行安装的插件（不是壳管理的插件）。内核的兼容闸门只跳过它们、**不会因此拒绝启动**，工作台与会话照常可用；壳会在本次启动成功后提醒一次，登录自启等当时没有面板的启动则在管理面板下次可见时补提示。不自动升级、也不改用户的依赖。按提示到 **工作台左侧「插件」页** 把列出的插件升级到与内核同版本，再重启工作台；升级前照常使用。日志里的同款证据是 `skipping profile bundle "<包名>" … is incompatible with dsh <版本>`。 |
| 装 / 删内核时**另一个壳**的工作台黑屏（2026-09-30 定案：pnpm store 的 inode 侧信道，**不是**资源争用） | 两个壳的数据没有互相污染（安装树物理不相交），但 pnpm 的内容寻址 store **按文件内容去重**——两个壳的树与 store 里内容相同的文件是**同一个 inode**。对面的树在被硬链接 / 取消链接时，NTFS 会更新这些文件的 ChangeTime，而内核 `dsh-client-hmr` 每 500ms stat 轮询每个客户端 bundle，把这种噪声当成「bundle 重建」推给**活页面**，页面在换模块的窗口里撞 `scope '…' rendered without an installed adapter` 死掉（当天五次装 / 删全部在 4~6 秒内命中，与 CPU / 磁盘无关；看门狗全程没响，内核日志一行都没有）。判据：那个壳的 `harness-window.log` 里「页面开始加载」紧跟着对面的装 / 删时刻，`last-incident.json` 的 `at` 落在装 / 删时间窗内。壳侧分层对策：**⓪ 新装内核用 `package-import-method=copy`**——树持有全新 inode，装 / 删从此物理上碰不到对面的文件（**根治**，代价是每个版本真实占盘约 450 MB、安装慢几秒）；**① 恢复动作等风停**（页面自愈刷新先问 `harness_reload_backoff`，壳自动重建走 `recreate_when_quiet`，不把刷新 / 重建落进风暴里）；**② 没发出去的那段话由壳保管**（`harness_draft.rs`）；**③ 真黑屏了自己换窗口**（`recreate_after_fault`，预算为 3 次 + 20s 冷却）。**旧版硬链接装的树**在「删除 / 重装」时仍会惊动对面一次（自愈会兜住）——版本页行上带**「共享存储」标记**的就是那种版本，卸载后重装一次即隔离、标记消失；本壳全部版本隔离后这条横幅**自动消失**（它按两侧树的实际共享状态门控，不再无条件常驻）。**装 / 删内核不会因为另一个壳在工作台而被拒绝**（跨壳判据只提示）；**本壳工作台运行期间仍然拒绝装 / 删**。排查看「概览 → 系统健康 → 日志系统」里的 `harness-window.log`（页面导航 / 加载 / 重载 / 重建时刻，导航行还会标注「跨壳装包活动进行中」）、`child-scheduling.log` 与 `kernel-other-shell-*.log` |
| 工作台抛 `scope '…' rendered without an installed adapter`，页面一片空白 | 与 `renderSlot('root')` 那行**不是**同一个错：全仓库只有 `dsh-client-ui-session` 会装 `session` 作用域，而它装在一个 effect 里、**disposer 会把作用域摘掉**（`dsh-client-ui-renderer/lib/client.js:1466`）。模块图在页面活着的时候被换掉时，它被销毁；`ScopeProvider` 订阅着 `scopeRevision`，只要在「已删除、尚未重装」的窗口里重渲染一次，整个工作台就抛这一句、页面死透。**触发机制 2026-09-30 定案**：pnpm store 的 inode 共享 + NTFS ChangeTime + 内核 `client-hmr` 的 500ms stat 轮询把链接数噪声当成 bundle 重建，推 `rebuilt` 帧给活页面（五次装 / 删全部 4~6 秒内命中；内核 HTTP 全程 200、进程健康）。**不是插件问题**，面板也不会因此隔离任何插件。**已做的处理**：① 新装内核用 copy 落盘（树不再与任何路径共享 inode，根治触发）；② 本壳工作台运行期间禁止装 / 删内核版本；③ 页面命中这类文案时先落证据再自愈刷新一次——**刷新前先问壳「风停没停」**（对面包活动进行中就等，≤5s 一轮、上限约 150s；IPC 失败按老行为 3 秒照刷）；④ 刷新救不回来时壳自动换窗口（3 次 + 20s 冷却，等风停再动手），输入框里没发出去的话由壳保管并写回。**内核侧的两个缺陷仍在**（把 stat 噪声当重建推给活页面；换模块窗口里的槽位不变量会崩），归内核仓库根治 |
| 工作台抛 `scope '…' rendered without an installed adapter` 或 `renderSlot('root') before any 'root' registration (boot order)`，页面一片空白 | 内核自己的**槽位装配不变量**：工作台挂载抢在了某个客户端模块激活之前。最典型的链条是 `dsh-client-ui-renderer` 的 `renderRoot` 无条件把应用包进 `ScopeProvider scope="session-maybe"`，而那个 scope 的 adapter 只由 `dsh-client-ui-session` 安装——它 inject 了 `sessions` / `slots` / `remote` 三个服务，任一没到位就不激活（2026-09-29 在 0.2.0-rc.1 上实测）。**这不是插件问题**，面板也不会因此隔离任何插件。**先什么都不做，等几秒**：页面自己会重载一次（额度存在 sessionStorage；对面包活动进行中会先等风停），仍不成就说明刷新救不回来，壳随后**自动换一整个窗口**（`recreate_after_fault`，3 次 + 20s 冷却），**输入框里还没发出去的那段话会由壳保管并写回**。手动那条路是两步：先关掉工作台窗口，再点概览页的「工作台窗口」重新打开（那一步走完整建窗路径，同样是换掉渲染进程；概览页原有的那枚一键「刷新工作台」2026-10-15 起不在界面上）。自动重建够不到这一类时优先用它。若自动与手动都换过仍然黑屏，再到内核版本页换一个版本，并向内核侧反馈自检证据里的错误原文。旧版本壳会把这条判成「前端 bundle 异常（未定位到包名）」并建议去停用第三方插件——那既治不了、又会冤枉无辜插件 |
| 工作台窗口**整片黑**（能点到窗口但没有内容，或画面停在黑屏，`reload` 后仍然黑） | 这是**渲染进程**死了，不是页面没加载：内核 0.2.0-rc.2 的 `reload()` 落在同一块死掉的文档上，用户原话是「reload 后，还是会黑屏」（2026-09-30 实测）。自动看门狗在这里是哑的——它的判据是「Started 之后 15s 没等到 Finished」，而渲染进程是在页面**早就加载完成之后**崩的。**手动出路：两步——关掉工作台窗口，再点概览页的「工作台窗口」重新打开**（走完整建窗路径，= 换掉渲染进程，是壳侧唯一能换掉它的动作；那枚一键的「刷新工作台」2026-10-15 起已不在界面上）。代价：窗口里的滚动位置、侧栏面板、终端标签回到初始状态，**会话在服务端不受影响**。自动重建的**成与败**都会记进「查看日志」里的 `harness-window.log`：成功那行在建窗成功之后才写、带本进程第几次与预算；失败那行写「重建失败：<原因>」并给出下一步（关窗重开）。关窗重开走的是另一条路、不记那一行。若这一步提示「内核未在运行」，按提示先用主按钮「工作台」把内核起起来——那不是黑屏，是内核本身没起来 |
| 工作台 DevTools 一堆 `Failed to load resource ... 404 ... .js.map`（默认安装约 44 条，仅 debug 构建自动开启的 DevTools 可见） | 内核 `@deepseek-ai/dsh` 的 npm tarball 故意不带 `.js.map` 体积，但构建产物末尾仍带 `//# sourceMappingURL=`，浏览器于是逐个去拉并得到 404。这是内核包的正常形态：**壳不再往已安装内核目录里补 sidecar**（2026-10-18 起安装树保持只读），忽略这些调试提示即可；若想真正看到源码，另装带 source map 的本地内核构建 |
| 模型用量的历史数字忽然变少、或「今日」从头开始 | 用量账目（`usage/state.json`，一份**可重建**的派生账目）损坏，被当成「从零重扫」并覆盖回去。它由 `sessions/` 里的帧重算，丢的只是增量 checkpoint——重扫会算回来，**不会丢真实用量**（原始会话文件才是事实源）。2026-10-17 起这条账目走免 fsync 的原子写（每次保存省掉两次 fsync），掉电时可能留下半截文件；代价就是下一次打开面板时重扫一遍。每次重建都会在「查看日志」里记一行 `usage-state.log`（写明损坏原因与文件路径）。若重扫后数字仍然不对，再去看 `sessions/` 目录是否被挪走 / 清空 |
| 需要定位「启动工作台」在哪一步慢 | 「查看日志」里 `<构建>-startup-timing-<日期>.log` 每次启动都会有一行 `启动工作台耗时：total_ms=… outcome=… detect_node_ms=… resolve_pnpm_ms=… wiring_ms=… spawn_ms=… ready_ms=… health_ms=…`；`<构建>-workbench-open-<日期>.log` 另有窗口打开耗时（`reused=true` 表示复用窗口）。对比多台机器时先看 `wiring_ms`（依赖/插件接线）和 `ready_ms`（内核就绪），再看 `detect_node_ms` / `resolve_pnpm_ms`。 |
| 需要采集管理面板状态耗时 | `v0.5.0` 之前默认开启性能采样；采样结果会写入「查看日志」里的 `<构建>-perf-status-<日期>.log`（release 壳为 `release-perf-status-…`，dev 壳为 `dev-perf-status-…`）。每行是 `key=value`，可按 `source=poll/refresh` 统计 `total_us`、各分段的 p50/p95/max。`v0.5.0` 及之后默认关闭，启动前设置 `DSH_XLINK_PERF=1 npm run dev`（也接受 `true` / `on`）可开启；设置为 `0`（或 `false` / `off`）可关闭。**2026-10-17 起**用量账目改走免 fsync 落盘（它可从会话文件重算），所以 `usage_scan` 那几行里 `save_fsync_us` 只剩「写临时文件」的时间、`save_dirsync_us` 恒为 0——不是漏记。 |
## 安全软件告警与文件访问失败

启动失败时，先保存原始错误、完整路径和发生时间，在概览页「系统健康 → 日志系统」打开同一时段的日志。内核进程启动失败会列出 Node 路径、内核入口、工作目录和日志目录；Node 探测也会保留操作系统错误。进程尚未启动时可能没有新的内核输出，应同时查看启动诊断和 `<构建>-kernel-start-<日期>.log`（release 壳为 `release-kernel-start-…`，dev 壳为 `dev-kernel-start-…`；内核启动的每条失败出口都会写一行），避免把上一次启动的内核日志当成本次证据。

| 现象 | 处理 |
| --- | --- |
| SmartScreen 提示未知发布者，或 Gatekeeper 提示未受信任 | 当前安装包未做操作系统代码签名，先核对是否来自项目 Releases。更新器的 Tauri 签名只校验更新制品，不能替代 Windows Authenticode；这种提示本身不等于病毒检出 |
| `拒绝访问` / `os error 5` / `EACCES` / `EPERM` | 先核对同一时刻的安全软件防护记录（扫描 / 拦截 / 隔离）——本机实测这条最常是过滤器驱动扫目录时的**瞬时**拒绝（同一目录里 `create_dir_all` 刚成功过），peer 目录链接会自动重试三次。再检查当前用户对报错路径的访问权限。单凭错误码不能确认误报 |
| `os error 1314`（`ERROR_PRIVILEGE_NOT_HELD`） | 和上一条不是一回事：这是**确定性**的权限失败——当前账户没有创建符号链接所需的 Windows 特权，重试不会好。在系统「设置 → 隐私和安全性 → 开发者选项」里开启**开发者模式**（或以管理员身份运行）后重启应用。插件链接模式此时会降级为复制并显示「复制」徽标；内嵌插件的 peer 链接没有降级路径，不开开发者模式就起不来 |
| `os error 32` / `33` | 文件共享或锁定冲突。等待扫描或其他文件操作完成后重试；反复发生时按路径查占用进程与防护记录。peer 目录链接沿用现有的短暂重试，持续失败时保留原始错误 |
| `os error 225` / `226`，或安全软件明确显示检出、隔离 | Windows 已报告安全防护处置。记录厂商、检测名称、处置动作、时间、完整路径和文件 SHA-256；确认文件来源和完整性后，再决定恢复或提交误报申诉 |
| 内核入口或 Node 文件消失 | 先核对路径和隔离记录。内核文件确认缺失后，在停止工作台并保留实例数据的前提下，从「内核版本」页卸载对应版本再重新安装；Node 则通过原安装渠道恢复。不要手改已安装的内核包 |

Windows 上可对**仍然存在的告警文件**运行 `Get-FileHash -Algorithm SHA256 -LiteralPath '<完整路径>'` 保存哈希；文件已隔离时从防护记录取得信息，不必为取哈希而先恢复。确认误报需要实际告警与样本，不能用一次成功重试证明。向 [360 误报申诉](https://fuwu.360.cn/shensu) 或 [Microsoft 文件提交](https://www.microsoft.com/wdsi/filesubmission)提交前，先确认样本是可公开的应用或依赖文件，不含凭据、会话或用户附件。

保持安全防护开启，不要给整个用户目录、临时目录或 Node / PowerShell 进程添加排除，也不要关闭防护本身。**唯一允许的例外**是「设置 → Defender 排除项」里那个 `~/.dsh-xlink` 数据主目录——这是用户明确选择的宽口径（整个主目录都会免检，包含会话、凭据与设置，见下节；应用只加这一个目录，不区分内核是否安装，用户只需在那一次 UAC 弹窗里点「是」）。我们不会通过关闭防护来判断问题是否解决。

开发测试出现告警时，另记测试命令与失败用例，先区分编译出的测试程序、临时夹具和真实依赖。发布清单测试已把安装包名放在内存中，不再写出内容无效的 `.exe`；真实目录遍历、签名读取与文件名筛选仍有覆盖，成功测试分为遍历和筛选两段。这项清理不能证明此前告警来自该夹具，也不能保证其他测试不会被检出。报告时请附受影响文件和检测名称，不要先放行整个测试目录。

## 工作台冷启动慢（杀软的首次扫描）

**现象**：点「启动工作台」之后，面板不动、工作台窗口迟迟不来；隔几十秒到一分钟才出页面。第二次就快了。

**代价落在哪儿**（2026-11-02 本机实测，360 安全卫士 + Defender 实时保护同时在跑）：

| 环节 | 实测 |
| --- | --- |
| 壳自己的开销 | 合计不到 1 秒（接线 641ms、进程派生 2,029ms） |
| 内核派生到端口就绪 | **38～59 秒**（热启动只要 7～10 秒） |
| 杀软对**冷文件**的 open+close | **7.7ms / 文件**（同一个文件再 open 0.07ms；**stat 冷态也只有 0.07ms**） |
| 内核这次要 open 的文件 | 约 7,700 个（隔离复现：7,682 reads） |

⇒ 7,700 × 7.7ms ≈ 55 秒，冷热差就是这个量级。**不是代码慢，也不是 CPU 不够**：隔离复现里两次运行的 IO 计数完全一致，CPU 时间反而是热跑更高。

**怎么确认是你这台机器**：① 「查看日志」里 `<构建>-startup-timing-<日期>.log` 的 `ready_ms` 就是「内核派生到端口就绪」那一段（`wiring_ms` / `spawn_ms` 是壳自己的开销，都很小）；② 冷启动一次，再到「设置 → Defender 排除项」看状态那句话。

**两处缓解，都不改变内核代码**：

1. **排除项（自动，仅 Windows）**：启动后应用会把整个 `~/.dsh-xlink` 数据主目录自动加进 Microsoft Defender 的排除项——只有一个目录，不区分 release / dev、内核版本或实例，也不要求先安装内核；会弹一次 UAC 授权窗口，点「是」才生效，拒绝即不做、之后也不再自动弹（设置页那张卡可以手动重试）。做过一次就记在账上，之后启动不再动。**只对 Defender 生效**：360 这类第三方杀软没有公开接口，得在它们各自的信任区里手动添加。代价：整个主目录里的东西被篡改时 Defender 不会当场发现——这里**包含会话、凭据与设置**，是用户明确选择的宽口径；只排除这一个主目录，不排除整个用户目录。这个功能只在 Windows 设置页显示。
2. **先给一扇看得见的窗**：点「启动工作台」后工作台窗口立刻开出来，显示「内核启动中」，内核就绪后同一扇窗切进工作台（不重建，位置与渲染进程都留着）；起不来就把那扇窗收掉，不留一扇永远写着「内核启动中」的窗。

**实测**（2026-11-02，同一个内核版本 `0.2.2-alpha.2`）：排除项生效前 08:01 那次 `total_ms=57839 / ready_ms=55118`；生效后 13:56 那次 `total_ms=14868 / ready_ms=12525`。剩下的 12.5 秒已经贴着内核自己的底：10-27 的隔离复现里热跑 CPU 就要 11.9 秒——文件扫描那一层基本没了。两条读数都不是严格冷启动（当天文件缓存已被反复读热），要下结论得重启后再看一次 `ready_ms`。

`DshAdapter::start` 用 `startup-cache.mjs` 复用只读安装树内的成功解析结果。首轮启动时，同目录的模块可以共享结果，后续启动读取实例的 `runtime/module-resolve-cache.json`。Node 版本、启动参数或安装清单变化时重建。缓存缺失、损坏或不可写时，启动继续走 Node 原生解析。工作区和动态插件始终使用原生解析，显式配置 `NODE_OPTIONS` 时整轮使用原生解析。缓存有新增记录才定期落盘，以便 Windows 终止进程树后仍可复用。实现采用 Node 22.19 及以上版本支持的[同步模块钩子](https://nodejs.org/api/module.html#customization-hooks)。

需要排查缓存影响时，用 `DSH_XLINK_DISABLE_STARTUP_CACHE=1` 启动壳。该进程派生 DSH 时会使用原有启动命令，已有缓存文件可在下一次正常启动时继续使用。

**Windows 桌面复验**（2026-11-29，Windows 10 22H2、DSH `0.2.2-rc.5`、Node `26.12.0`）。同一份隔离调试构建、内核和浏览器档案交替开关缓存。计时从 WebView2 收到真实点击开始，到进度遮罩关闭且工作台可见的首次配置按钮可操作为止，采样间隔约 0.2 秒。首轮填充缓存用了 28.2 秒，生成约 3.6 MB 缓存。复用轮与对照轮分别重新启动壳和内核。

| 轮次 | 原有启动命令 | 复用模块缓存 |
| --- | ---: | ---: |
| A | 33.6 秒 | 24.2 秒 |
| B | 27.6 秒 | 24.9 秒 |
| C | 33.6 秒 | 64.8 秒（同期有 Rust 编译） |
| D（先测缓存） | 20.9 秒 | 22.6 秒 |

四轮全部计入后，中位数从 30.6 秒降到 24.5 秒，约缩短 20%。单次耗时会随本机负载和文件缓存波动。本轮未测系统重启后或 macOS 的耗时。

**原来那条「预热」已移除**（`refactor(shell): 移除「启动时后台预启动」`）：它存在的唯一目的是把扫描代价提前付掉，排除项把代价去掉之后它只剩「多等几秒才起内核」。

**还有一处不在我们这边**：内核启动时会批量拉模型目录（实测一次 47～130 次串行请求，上游超时 5 秒）。那是内核自己的行为，本项目不改内核代码，只能上报。

## 分层改造的已知残留缺口（2026-09-30 下午更新，如实记着，别让人重新踩一遍）

分层方案已落地（⓪ inode 隔离 / ① 恢复等风停 / ② 草稿 / ③ 自动换窗口，见 [docs/architecture/architecture.md](../architecture/architecture.md) 与 [AGENTS.md](../../AGENTS.md) 的「装 / 删内核不许惊动另一个壳的工作台」），但有这些**没有**覆盖到的地方，如实列出：

1. **存量硬链接树**。2026-09-30 之前安装的内核树与 pnpm store 共享 inode——**删除 / 重装**这样的版本仍会惊动对面正在服务的工作台页面一次（自愈链会兜住：等风停 → 自愈刷新 → 换窗口）。版本页带「共享存储」标记的就是；把该版本**卸载后重装一次**即隔离（新装走 `package-import-method=copy`；覆盖重装不保证重新导入全部文件，别当迁移手段），本壳全部版本隔离后跨壳横幅自动消失。采样的理论漏判面：锁步重装只换部分包的「混合树」可能被误判独立（采样覆盖内核入口 + 客户端 bundle + 第三方包清单，仍非穷举），靠两侧门控 + 自愈兜底。此外，**依赖 `@deepseek-ai/dsh-client-*` 的插件安装**理论上仍能经同一 store 触发同一机制（插件装包不走内核安装参数），同靠自愈兜底。
2. **草稿有三个窄窗口**。① **600ms**：记草稿的时机是「停止输入 600ms 之后」而不是页面卸载时（卸载那一刻发起的 IPC 多半等不到回程）。所以「最后一个字打完不到 600ms、窗口恰好在这时被拆掉、且卸载钩子没触发」这一种组合仍会丢。② **发送后 1 秒**：把「已经发出去的那句话」作废靠页面每秒看一眼输入框（发送时编辑器是程序化清空的，**不派发 input**，没有事件可听）。所以「发出后一秒内页面被换掉、那次清盘 IPC 又没落地」时，磁盘上会留着那句已送达的话，下一次打开工作台它仍会回填。③ **图片恢复要等 3 秒核对**：注入之后要数一遍轨道上的图有没有变多才敢认成功，这 3 秒里页面被换掉的话图片会丢（文字通常已经回去了）。窗口都窄，但方向不同：①②一个是**该存没存**（丢内容）、一个是**该删没删**（重复一句）。
3. **草稿只保管图片，不管非图片附件**。内核对非图片附件走的是**立即上传**（eginFileUpload），附件轨道上只剩一张文件卡片，**页面里拿不到字节**（lob: 对象 URL 只有图片那种草稿才有）。拿不到就不假装保管——那些文件在页面被换掉之后仍然会丢。这是内核的数据模型决定的；要改得内核先给非图片附件也留一份页面读得到的字节。
4. **文字回来了而图片没回来的那种情况，图是真的丢了**。注入失败时如果文字已经写回输入框，壳会**清掉**草稿而不是放回——放回只会让下一次空的输入框收到一份重复的文字。页面侧留了痕迹：控制台一句 warn 与 window.__DSH_HARNESS_DRAFT_PARTIAL__。目前**没有面向用户的提示**（那是内核的页面，壳没有插话的位置），排查时看这两处。
5. **内核侧的两个缺陷仍在**：dsh-client-hmr 把 stat 噪声（链接数变化引起的 ChangeTime）当成 bundle 重建并推给活页面；页面换模块的窗口里槽位装配不变量会崩。⓪ 让这两者失去触发源，但缺陷本身归内核仓库根治。
6. **插件安装 / 更新不打装包信标**。恢复退避目前只在装 / 删内核两端踩刹车；插件装包尚无实测证据表明需要，真需要时再补。

## 跟随系统未响应明暗变化

**0.4.3（2026-10-09）**：那版 macOS 窗口主题调用会设置整个应用的外观。打开强制深色的工作台或副窗后，管理面板的系统配色查询也会被覆盖，即使偏好仍是「跟随系统」，系统转为亮色时页面也可能保持深色。修复把原生外观限制在当前窗口，并取消 macOS 建窗时的应用级主题覆盖：管理面板、日志与用量窗口独立继承系统。

**工作台那半边在 2026-10-18（v0.5.5）才修**。用户实测：系统浅色 + 内核「设置 → 通用设置 → 外观 = 跟随系统」，工作台仍渲染深色。根因是同一族：0.4.3 之后 app 级 `on_page_load` 钩子对**每个** webview 都调 `appearance::initialize`，工作台（label `harness`）也被钉成 `NSAppearanceNameDarkAqua`；Windows 上则是建窗 `.theme(Some(Dark))` → `tauri-runtime-wry` → wry 的 WebView2 `SetPreferredColorScheme`。内核的 `system` 一档只在页内用 `matchMedia('(prefers-color-scheme: dark)')` 解析（`dsh-client-ui-theme` 的 README 与 boot 脚本），所以「跟随系统」恒等于深色。机制实测：一份最小 WKWebView 程序里把窗口设成 DarkAqua，页内 `matchMedia` 与 `@media(prefers-color-scheme:dark)` 都翻成 dark，且页加载**之后**再改会推送真实的 `change` 事件（内核 ThemeRuntime 订阅的正是它），因此不是只影响首帧。

修法两条：① 壳不再给工作台钉任何建窗主题——`appearance::initial_theme(WORKBENCH_LABEL)` 两平台恒 `None`，`appearance::initialize` 按窗口 label 跳过它；② 新增注入脚本 `harness/workbench-appearance.js`，按内核发布的 `html[data-ds-theme-source]`（**偏好**）镜像原生外观：`system` 一律不覆盖（若镜像解析结果，页内的媒体查询会被自己冻住，系统切档时内核再也收不到变化，「跟随系统」第二次失效），`dark` / `light` 钉同档（这样 2026-10-07 那个「深色内容 + 浅色标题栏」也不会回来）。

验收：系统浅色，内核设置选「跟随系统」→ 工作台应变浅；内核选「深色」→ 内容与原生标题栏都深；再切系统深色 → 「跟随系统」下的工作台跟着变，管理面板与副窗同步。**已知残留**：工作台窗口底色在**外观同步之前**仍是 `CHROME_BACKDROP`（`#16171a`）——浅色档用户从打开窗口到页内脚本下发主题之间会看到一瞬深底，几百毫秒。同步完成后底色跟着页面主题换（浅色白 / 深色 `CHROME_BACKDROP`）：页面给滚动条留的 `scrollbar-gutter: stable` 槽里不画底色，固定深底会让 macOS「始终显示滚动条」下的浅色页右侧出现一条黑边（2026-11-09 用户报，`set_window_appearance` 里两扇工作台窗口一起换底色）。内核 `window.open` 弹窗没有外观脚本，仍用固定深底。

## `test:ui` 要带 `--test-force-exit`，别把它当多余的参数删掉

2026-10-16 实测：那些「慢文件」**不是导入慢，也不是测试慢**——断言本身 1 秒内跑完，剩下 7～10 秒是进程空转，在等 Element Plus 的 toast 定时器到期。`ElMessage` 内部那个 `setTimeout` 到测试结束也不会 clear（9000ms 来自 `ui/src/plugins/plugins.js` 的来源漂移告警，6000/3200 是 `shell/notify.js` 的两个默认值），事件循环就活到最长的那个到期。证据：`applyPluginChange` 最后一条用例 988ms 结束，进程 10006ms 才退出。

`--test-force-exit` 让 node 跳过这段排空，**不改变任何结果**：

```
node --test --test-force-exit ui/test/*.test.js     # 19.2s → 8.3s，549 pass / 0 fail（数字一模一样）
```

取证手法：用内联 `--import` 探针改写 `globalThis.setTimeout` 记录调用栈，就能看到空转期间还挂着哪些定时器（`message.vue_vue_type_script_setup_true_lang.mjs` 那条栈）。

两个不要：**不要加到 `test:plugin` / `test:scripts`**（那两个套件没有 EP 的 toast 定时器，加了没收益）；**不要动 `--test-concurrency`**（实测 4/8/12/16/19/24/32 都不比默认快，默认已饱和）。
