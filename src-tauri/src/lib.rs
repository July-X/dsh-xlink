//! dsh-xlink：围绕 DeepSeek Harness 内核的 Tauri 壳。
//!
//! 壳负责管理固定版本的内核（通过 pnpm 从官方 `dsh-v*` 发布版本安装）、
//! 运行当前激活内核的 `dsh web` 服务器，并在专属 webview 窗口中打开其
//! UI。所有管理操作都通过 [`commands`] 中的命令，由本地 `ui/` 前端
//! 发起。
//!
//! ## 死代码策略
//!
//! `tauri dev` 默认会打开所有编译期 warning。多内核改造（P0–P8 共 9 个
//! stage）有意保留了一批「预留 API」——例如 [`kernel::kernel_adapter::AdapterCapability`]
//! / [`kernel::kernel_adapter::resolve_install_root`]
//! 等适配器 trait 骨架——它们是后续 PR 启用 per-instance 写动作、第二内核
//! 接入的入口，删了就找不回来。下面这条 `allow(dead_code)` 让
//! `cargo check` / `cargo test` 都静默这一类预留 API 的 dead_code 警告；
//! 只关 dead_code，不关 unused_imports / unused_variables——那两类是真
//! 报警（未使用的导入 / 变量通常是上一笔 commit 的失误），不允许用
//! allow 抹掉。
//!
//! **2026-10-12 删掉了原先列在这里的 `commands::plugin_install_instance`
//! 等四条实例范围命令。** lib.rs 曾经说它们「删了就找不回来」——这句是错的：
//! 被零调用遮住的只是那层 `#[tauri::command]` 薄包装，底层的
//! [`plugins::center::install_for_instance`] 等全部有生产调用方
//! （`install_for_instance` 走沙盒预检、`ensure_wiring_for_instance` 走诊断恢复），
//! 而包装模式在同文件的 `run_plugin_mutation_command` 里现成。要做多实例 UI 时
//! 重新加一层即可，**真正找不回来的是底层函数，而底层一行没动**。
//!
//! 这条 allow 本身也是过度设计审计的对象（未处理）：它正是 `InstanceLock` 那样
//! 「声称是锁、其实是覆写文件」的东西能长期藏身的原因——编译器本该在它们最后
//! 一次被摘掉调用方时就报出来。清理它之前，先把 allow 列表逐条核对：凡是零生产
//! 调用方的，要么接上，要么删，别留在 allow 底下。
//!
//! 当某个预留 API 在后续 commit 真正被接入时，**移除对应 item 上方的
//! allow 标注**（或整体移除本 allow 然后逐步加 item 级 allow）。

// 按功能分模块（2026-09-30）。每个目录一个 mod.rs，子模块声明为 `pub(crate)`，
// 于是外部写 `crate::<组>::<模块>::X`——分目录改的是文件的摆放，不是调用方
// 要记的路径形状。

// **冷档案**：一份「**登录态在、站点缓存不在**」的**一次性**浏览器档案副本
// （DeepSeek 那条正文端点是**增量协议** ⇒ ⇒ 复用用户自己那份档案会拿到
// **空增量** ⇒ ⇒ 「引用带不出正文」的根因，见 `official_chat::session_body`）。
//
// ⚠️ **这一层刻意是 `pub`** —— 生产与**探针 example**
// （`examples/official_chat_merge_probe.rs`）**共用同一份实现** ⇒ ⇒ 探针验的
// 就是生产那套白名单与拷贝逻辑，不是「另写一份差不多的」。
pub mod cold_profile;

mod account_switch;
mod acp;
mod commands;
mod diagnostics;
mod diskusage;
mod harness;
mod hooks;
mod kernel;
mod lan_transfer;
mod memory;
mod node;
mod notify;
mod official_chat;
mod openai;
mod pkg;
mod plugins;
mod shell;
mod skills;
mod usage;

use std::sync::Mutex;

use commands::AppState;
use tauri::{Manager, WindowEvent};

/// 锁定一个互斥锁；当另一个线程 panic 时取回内部值。
pub fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 启动期把 Node 运行时缓存焐热（在后台线程里跑一次 `cached_node`）。
///
/// 探测要派生 `node --version`，壳进程里一次派生 ~250ms（fork 要逐区域复制
/// WKWebView 的 ~4900 个 VM 区域，见 lifecycle.rs 的 `process_command` 注释），
/// 冷探测几百毫秒。首条 `get_status` 在面板 webview 加载完成后才会来（晚于
/// setup 数百毫秒到数秒），后台线程大概率已经把缓存填上，这笔钱不再记进第一
/// 条状态刷新——2026-10-01 perf 实测首条 refresh 的 `node` 段 497ms（同一
/// 二进制被探测两遍，另见 detect.rs 的候选去重）。
///
/// 竞态无害：`cached_node` 在探测前先释放锁，与首条轮询撞车只是多一次幂等的
/// 探测（P2-27）。预热线程起不来也不阻断启动——退化成今天的同步探测。
pub(crate) fn warm_node_cache(app: &tauri::AppHandle) {
    let handle = app.clone();
    let spawned = std::thread::Builder::new()
        .name("dsh-node-warm".to_string())
        .spawn(move || {
            let settings = shell::settings::load_for_shell(shell::settings::current_mode());
            let state = handle.state::<commands::AppState>();
            let _ = commands::cached_node(&state, &settings);
        });
    if spawned.is_err() {
        eprintln!("dsh-xlink: Node 缓存预热线程未启动；首次状态刷新将同步探测");
    }
}

/// 应用入口；由 `main.rs` 调用。
pub fn run() {
    if acp::mcp::run_stdio_if_requested() {
        return;
    }
    // 单实例守卫必须排在**一切**之前：Windows 上点系统通知横幅会让系统再
    // 拉起一个本 exe（未打包应用的默认激活行为）。第二个进程绝不能走到
    // `setup()`——那里会 `reap_orphans` 回收内核，等于用户点一下通知就把
    // 自己正在跑的内核杀了。抢不到唯一实例时，意图转交给在跑的那个就退出。
    if notify::activate::claim_or_handoff() == notify::activate::Startup::HandedOff {
        return;
    }
    // 登录自启标记要在建窗**之前**判定：`setup` 里要据此决定面板是否可见，
    // 而那时窗口已经建好、马上要显示。早判一帧都不会有「闪一下再消失」。
    //
    // 排在单实例守卫之后是有意的：被交接走的第二个进程（用户点了通知横幅
    // 或又双击了一次图标）不是登录项拉起的，它不参与这个判断——它连
    // `setup` 都走不到。
    shell::resident::mark_started_by_autostart(shell::resident::detect_autostart_arg(
        std::env::args(),
    ));
    // 灰度抗锯齿（实验）要在**任何 WebView2 环境创建之前**写进进程环境：
    // Tauri 的配置窗口在 `app.run()` 里创建，而 `setup()` 更晚。放在
    // `Builder` 之前是唯一还来得及的位置。开关默认关，关闭时环境原样保留。
    #[cfg(target_os = "windows")]
    shell::webview_rendering::apply_startup_environment();
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build());
    // 内嵌 WebDriver 服务端，只在 `wdio` feature 打开时注册。
    //
    // **门控必须写 feature，不能写 `debug_assertions`**：依赖是 optional 的，
    // release 不带 feature 时这个 crate 根本未声明，用 `debug_assertions`
    // 门控在 release 里等价于不门控之外的多余一层，且一旦谁把它改成
    // `#[cfg(feature = "wdie")]` 这样的错名，插件会**静默不注册且不报任何错**
    // ——门禁 scripts/check-webdriver-gating.mjs 盯的就是这两边名字一致。
    //
    // 依赖声明处的取舍（为什么不能用 target.'cfg(debug_assertions)'，cargo
    // 对那种写法会直接警告它不生效）写在 Cargo.toml 的注释里。
    #[cfg(feature = "wdio")]
    let builder = builder.plugin(tauri_plugin_wdio_webdriver::init());
    let app = builder
        .setup(|app| {
            // 主窗标题挂壳版本号：报版本 / 对版本不用回面板翻（2026-12-01 用户要求）。
            if let Some(main) = app.get_window("main") {
                let _ = main.set_title(&shell::window::main_title());
            }
            shell::appearance::watch_system_theme(app.handle());
            plugins::builtin::runtime::configure(app.handle());
            tauri::async_runtime::spawn_blocking(plugins::prepared::cleanup);
            // **P4 协议 §5**：官网对话「会话目录结构」的真实取数要**开窗**（要复用
            // 用户自己那份 user-data 目录才拿得到登录态，协议 §2.5），而那条路由
            // 是在**启动内核**时起的（`kernel/kernel_adapter.rs`）——那一刻**拿不到**
            // `AppHandle` ⇒ 这里登记一份，取数模块才拿得到壳。
            official_chat::session_structure::bind_app(app.handle());
            account_switch::broker::bind_app(app.handle());
            // 激活通道监听：接收「点通知横幅回到工作台」的交接请求。排在
            // setup 最前面，让它与 `claim_or_handoff` 之间只隔一个建窗过程。
            notify::activate::serve(app.handle());

            // 副窗吸附跟随：模型用量窗口 + 日志查看器共用同一套 dock /
            // 移动跟随逻辑（详见 `shell::window::attach_dock_listener`）。主窗拖动时
            // 副窗按合帧窗口（~60fps）持续 set_position，保持贴在主窗右侧。
            // 两个监听器都挂在 main 的 on_window_event 上，事件源单一不
            // 会形成两窗互拉的回环；未开的窗口由 `get_webview_window`
            // 短路掉，不影响 setup 流程。
            shell::window::attach_dock_listener(app.handle(), shell::window::USAGE_VIEWER_LABEL);
            shell::window::attach_dock_listener(app.handle(), shell::window::LOG_VIEWER_LABEL);
            shell::window::attach_dock_listener(
                app.handle(),
                shell::window::SUBSCRIPTION_VIEWER_LABEL,
            );

            // 家族命名空间：data_dir 按（注册表里）默认实例的内核族解析到
            // `<xlink_home>/<family>/desktop[-dev]/`，并把 v0.2.x 的平铺
            // 目录（`<xlink_home>/desktop[-dev]/`）一次性搬迁进去。
            let family = crate::shell::instance::default_family();
            let data_dir = kernel::lifecycle::data_dir(&family);
            // 把解析出的 data dir 打到 stderr，让同时运行 `tauri dev` 与
            // 已安装 release 壳的开发者能一眼看出到底是哪一个
            // （release → `~/.dsh-xlink/<family>/desktop/`，debug →
            // `~/.dsh-xlink/<family>/desktop-dev/`）真正拥有这个进程。
            // 这种廉价的保险能避免经典的「我在 dev 壳里改了设置，
            // release 壳却看不到」踩坑。
            eprintln!(
                "dsh-xlink: data_dir = {} (family: {family}, build: {})",
                data_dir.display(),
                if cfg!(debug_assertions) {
                    "dev"
                } else {
                    "release"
                }
            );
            // 必须在任何状态管理之前回收本壳实例遗留的内核：崩溃 / 被杀的壳
            // 会把内核留在实例 workspace 里，同一实例上两个内核会向同一会话
            // 日志追加内容，导致日志损坏（seq gap）。回收按实例 pid 记录 +
            // 命令行 + 启动端口 + workspace 四层身份确认，不靠旧的
            // cwd == data_dir 扫描（现役内核的 cwd 是实例 workspace）。必须
            // 早于 start_kernel，否则启动会观察到「端口已被占用」或直接撞上
            // 遗留内核。失败的回收只记录，不改运行状态。
            let recovery = kernel::lifecycle::reap_orphans(&family);
            if !recovery.is_empty() {
                eprintln!("dsh-xlink: 遗留内核回收：{}", recovery.summary());
            }
            // 实例系统：把现有用户从旧 active.txt + settings 迁过来的状态
            // 灌进实例注册表。旧版壳首次启动或升级到 P8 之后的 dev 跑，
            // 实例系统都是空——不主动跑这一步，顶部 dropdown 会一直显示
            // 「加载中」、PluginsPanel「所有实例」tab 会显示「实例注册表
            // 加载失败」。这里是**唯一**入口：曾经还有一个前端从不调用的同名
            // Tauri 命令，它把 id 写死成 `DEFAULT_INSTANCE_ID`，dev 壳走到它就会
            // 往共享注册表里塞一条名为 `default`、端口取 dev 的 3091 的幽灵记录。
            //
            // 必须**早于** `app.manage(AppState { data_dir, ... })`——后者
            // 会 move 走 data_dir，之后再借用就拿不到了。
            // 注册表按壳模式分文件（`state/instances.json` / `instances-dev.json`）：
            // 两个壳各持一份，跨进程的读-改-写从「同一个文件两把进程内锁」变成
            // 「两个互不相干的文件」，跨壳竞态从根上消失。必须在下面注册默认实例
            // **之前**跑——认领要读本壳那份文件，dev 壳第一次启动时那份还不存在。
            if let Err(error) =
                crate::shell::registry_split::ensure_scoped(crate::shell::settings::current_mode())
            {
                eprintln!("dsh-xlink: 实例注册表分家失败（{error}）；本壳将退回共享的旧文件");
            }
            if let Err(error) = crate::shell::instance::ensure_default_registered(&data_dir) {
                eprintln!("dsh-xlink: 默认实例注册失败（{error}）");
            }
            // 代理地址现在只从**当下**读到的系统配置来（`pkg::net_proxy`）。
            // 旧机制落下的那份「上次成功过的代理」快照没人读了，清掉——留在
            // 数据目录里会让人以为壳"写死"了代理地址，里面存的还是那个改过
            // 端口的旧地址。
            crate::pkg::net_proxy::retire_remembered_proxy_file();
            // 回收上一次预检崩溃留下的沙盒实例目录。这些目录对用户没有任何
            // 价值，却会让实例目录越攒越多，也会让人以为系统里真有一个叫
            // 「沙盒预检」的实例。放在实例注册之后，保证随后 `load_registry`
            // 看到的是干净状态。族列表取自适配器注册表——接入新内核只需在
            // `adapters()` 里追加实现，这里自动跟上。
            for adapter in crate::kernel::kernel_adapter::adapters() {
                let family = adapter.family();
                let removed = crate::plugins::sandbox::sweep_stale(family);
                if removed > 0 {
                    eprintln!("dsh-xlink: 回收了 {removed} 个残留的预检沙盒目录（{family}）");
                }
            }
            // 技能中央库的启动对账。此前 `skills::manage::reconcile` 定义在那里
            // 却**没有任何生产调用方**（2026-10-11 全仓 grep 证实：`reconcile_home`
            // 的五个调用点全在 `#[cfg(test)]` 内），于是两件事同时成立：
            // ① `fetch_into_store` 那两步 rename 之间崩溃留下的 `.backup-*`
            //    （此刻正式位置是空的）永远没人收拾；
            // ② `manage.rs` 给用户的那句「下次启动时 reconcile 会接手」承诺的
            //    那次启动永远不会到来。
            //
            // 同步跑而不是丢后台线程：它与上面的 `sandbox::sweep_stale` 同构
            // （都是回收上次崩溃的残留），而窗口随后才建——放在建窗前，用户不会
            // 看到技能列表先错后修。`reconcile` 自己吞错误、只落 `store.warning`
            // 与 stderr，失败不阻断启动。
            //
            // 它的破坏性是受控的，别照着 `reconcile_home` 里那段 `remove_target`
            // 就推断它会删技能：`load_store_checked` 读不出清单就整体退出
            // （把损坏当成空清单，会让它把活动根里所有指向中央库的条目当孤儿删光，
            // 运行中的内核随即丢掉全部技能），清单文件不存在时也不做清扫
            // （P0-4），只在存在时删「指向中央库的链接」与「指纹仍在清单里的
            // copy 孤儿」两类，用户自己放进去的内容永远不碰。
            crate::skills::manage::reconcile();
            // 内置 pstack 技能快照的种子（设计稿 §4.5）。放在 reconcile 之后：
            // 先让对账把上一轮崩溃留下的暂存目录收拾干净，再把内置快照种进
            // 中央库；两者都发生在建窗前，用户不会看到技能列表先错后修。
            // 没有快照（dev 未带 bundle）或快照损坏时只写 warning，不阻断启动。
            crate::skills::builtin::ensure_seeded_with(
                &crate::shell::paths::dirs_home(),
                &app.package_info().version.to_string(),
                crate::skills::builtin::resolve_bundle_root(app.handle()),
            );
            // 内置 pstack 的中文覆盖层：种子/更新后把已安装包里的英文技能正文
            // 按指纹换成中文译本；上游变了的文件仍覆盖中文并标 stale。只改中央库文件，
            // 链接模式立即生效；复制模式随后由 reconcile 按新内容修复。
            if let Some(locale_root) = crate::skills::pstack_i18n::resolve_locale_root(app.handle())
            {
                let outcome = crate::skills::pstack_i18n::apply_installed(&locale_root);
                if outcome.changed {
                    crate::skills::manage::reconcile();
                }
            }
            // 插件中央库的启动对账，与上面那句同构、同一批事故类型。此前
            // `plugins::center::reconcile_store` 定义在那里却**零生产调用方**
            //（2026-10-12 全仓 grep 证实：四个调用点全在 `#[cfg(test)]` 内），
            // 于是：① 装/更新/卸载中途崩溃留下的 `tmp-*` / `new-*` /
            // `backup-*` 暂存目录永久堆积；②「已发布但目录缺失」的中间态
            // 永不修复；③ v0.2.x 的平铺中央库搬迁（`migrate_legacy_store`）
            // 从未在任何用户机器上发生过。
            //
            // 与 skills 那句的差别只有一处：它只回收**带暂存前缀**的目录——
            // 壳自己装/更新/卸载时造的中间产物，用户数据从不落在那里。唯一
            // 会删正式插件目录的孤儿清扫（`sweep_orphans`）维护者决定暂缓
            // 接线，那段见 `plugins/center.rs` 里的说明。
            //
            // 同步跑、建窗前，理由同上：它在 sandbox sweep 之后，窗口随后才
            // 建，用户不会看到插件列表先错后修。失败只落 stderr，不阻断启动。
            plugins::prepared::recover_interrupted();
            crate::plugins::center::reconcile_store(&data_dir);
            // 内核 home 一次性搬迁：多内核改造前内核一直以默认 `~/.dsh` 运行
            // （旧启动路径从不注入 `DSH_HOME`），会话 / 凭据 / profile 都在
            // 那里；改造后内核经 `DSH_HOME` 指向实例目录，不搬迁等于让用户
            // 面对一个空工作台。失败不阻塞启动：数据原封留在 `~/.dsh`，下次
            // 启动自动重试（逐项并入，可安全续跑）。
            // 历史数据只搬进 release 实例（`legacy_migration_target`）：dev 壳与
            // release 壳各有各的默认实例，谁先跑谁搬走的话 release 的历史就丢了。
            let (legacy_family, legacy_instance) =
                crate::shell::instance::legacy_migration_target();
            if let Err(error) = crate::shell::instance::migrate_legacy_dsh_home_if_needed(
                legacy_family,
                legacy_instance,
                &crate::shell::paths::dirs_home().join(".dsh"),
            ) {
                eprintln!(
                    "dsh-xlink: 内核数据搬迁 ~/.dsh 未完成（{error}）；\
                     遗留数据原样保留，修复后重启桌面端会自动重试"
                );
            }
            app.manage(AppState {
                data_dir,
                running: Mutex::new(None),
                lifecycle: Mutex::new(()),
                node_cache: Mutex::new(None),
                harness_url: Mutex::new(None),
                harness_page: Mutex::new(harness::harness_window::HarnessPage::default()),
                official_chat_tabs: Mutex::new(Vec::new()),
                official_chat_runtime: Mutex::new(
                    harness::official_chat::OfficialChatRuntime::new(0),
                ),
                pending_startup_warning: Mutex::new(None),
            });
            // Gemini · Antigravity 的 ACP 连接表：壳级状态，不进 AppState
            // （内核状态仍只有 AppState 一处）。
            app.manage(acp::broker::AcpState::default());
            // 启动后在后台用 `agy usage --json` 核对一次真实登录态；只读、
            // 不建会话，结果 Unknown 时保留持久化的上次验证结论。
            acp::broker::spawn_startup_login_probe(app.handle());
            acp::native::configure(app.handle());
            // setup 期只做孤儿内核回收（`reap_orphans`）与日志目录的轻量
            // 修复。历史插件中央库搬迁由 `store_relocate` 在实际读取中央库时
            // 自动完成；数据迁移向导已在 v0.6.0 之后整体移除（OPT-11）。

            // 日志目录的启动期修复：把旧命名（`X.log.1`，扩展名是 `1`）的
            // 轮转备份改名为 `X.1.log`，它们此前永远不出现在日志面板里。
            // 纯改名、失败即跳过，不影响启动。
            let logs_dir = kernel::lifecycle::logs_dir(&app.state::<AppState>().data_dir);
            crate::shell::process::migrate_legacy_rotated_logs(&logs_dir);
            // 过期日志清理：每个「日期 × kind」三代 × 8 MiB 且日期只增不减，
            // 不裁剪会长期累积到 GB 级（P2-62）。
            let removed = crate::shell::process::prune_old_logs(&logs_dir);
            if removed > 0 {
                eprintln!("dsh-xlink: 已清理 {removed} 个过期日志文件（保留 30 天 / 200 MiB）");
            }
            // 诊断记录的孤儿详情清扫。`prune` 只清「被 20 条上限挤掉」的
            // 那些；详情文件先落地、索引后写入，壳在两者之间被强杀就会留下
            // 索引里查不到的 `run-*.json`——列表读索引看不到它们，它们却带着
            // 整份事件流一直占盘。按本壳的默认实例扫一次，与 prune_old_logs
            // 同一个位置：都属于「不需要用户授权的清理」。写失败不阻塞启动。
            let (diag_family, diag_instance) = crate::shell::instance::resolve_default();
            let orphaned = crate::diagnostics::run::sweep_orphans(diag_family, diag_instance);
            if orphaned > 0 {
                eprintln!("dsh-xlink: 已清理 {orphaned} 个索引里已不存在的诊断详情文件");
            }
            pkg::updater::spawn_background_check(app.handle());
            // Node 运行时缓存预热：探测要派生 `node --version`，壳进程里
            // 一次派生 ~250ms（fork 逐区域复制 WKWebView 的 ~4900 个 VM
            // 区域），冷探测几百毫秒。放到后台线程与 WebView 加载并行——
            // 首条 `get_status` 在面板加载完成后才会来（晚于 setup 数百
            // 毫秒到数秒），大概率已经命中热缓存，这笔钱不再记进第一条
            // 状态刷新（2026-10-01 perf 实测首条 refresh 的 node 段 497ms，
            // 修复后应归零）。竞态无害：cached_node 在探测前释放锁，
            // 撞车只是多一次幂等探测（P2-27）。
            warm_node_cache(app.handle());
            // 局域网 Hook 接收器：默认关闭；配置启用时随壳启动。启动失败只记录
            // 状态与 shell 日志（"hooks" 日志面板可见），不阻断应用启动。
            crate::hooks::service::auto_start();
            // 建立常驻入口图标：Windows 是通知区域托盘，macOS 是菜单栏。
            // 2026-10-02 起两平台语义统一——关闭与最小化都只是收起窗口，
            // 程序继续在后台运行，重开与退出都在图标菜单里，所以它必须在
            // 任何窗口可能被收起之前就绪。失败不阻断启动：没有图标时窗口
            // 仍可正常使用，只是「收起后只能靠重新启动找回」这一退化行为，
            // 代价写进日志供排查。
            if let Err(error) = shell::resident::setup(app.handle()) {
                eprintln!(
                    "dsh-xlink: 无法建立常驻入口图标（{error}）；\
                     关闭按钮仍会把窗口收进后台，但届时只能通过重新启动应用找回界面。\
                     若界面显示异常，重启应用重试；仍失败请用 `npm run dev` 在终端启动，\
                     连同上面的完整输出一起反馈。"
                );
            }
            // 登录自启拉起时不显示面板：开机弹一个窗口挡在用户面前，正是
            // 自动启动最招人烦的地方。必须在**任何窗口可见之前**判定并收起，
            // 否则用户会看到面板闪一下再消失。图标已经建好（上面），所以
            // 收起之后程序仍在后台，菜单栏 / 托盘图标是全部可见痕迹。
            //
            // 收起必须走 [`shell::resident::hide_to_shell`] 这一份实现，不能
            // 裸调 `window.hide()`：那份实现还会在 macOS 上把激活等级降到
            // Accessory（Windows 上补 skip-taskbar）。只 hide 的话进程带着
            // Regular 等级、零可见窗口地留在 Dock 里——图标上挂着「在运行」
            // 的小点，点它又什么都不会发生（`RunEvent::Reopen` 原先只抬工作
            // 台）。2026-10-05 重启实测：登录项拉起后 `lsappinfo` 报该进程
            // `type="Foreground"`，Dock 常驻图标 + 无窗口，正是「Dock 有启动
            // 状态、看不到主界面」报告的直接成因。接线由 check:invariants
            // 第 17 项钉住。
            if shell::resident::started_by_autostart() {
                shell::resident::hide_to_shell(app.handle());
                eprintln!(
                    "dsh-xlink: 由系统登录项拉起，管理面板已收进后台；\
                     点菜单栏 / 托盘图标可打开界面。"
                );
                // 用户显式开了「登录后自动启动工作台」才顺带起内核（默认关）。
                // 判定与失败处理都在 `should_launch_kernel_on_autostart` /
                // `start_kernel_blocking` 里，这里只负责发起。
                //
                // **必须派后台线程**：启动要派生 pnpm / node / 内核进程并阻塞
                // 等端口就绪，最坏几分钟（受防护的重试会重装依赖）。而
                // `setup` 跑在 Tauri 主线程上、后面还跟着事件循环启动——
                // 在这儿等几分钟等于开机后几分钟界面无响应。
                let autostart_handle = app.handle().clone();
                let spawned = std::thread::Builder::new()
                    .name("dsh-autostart-kernel".to_string())
                    .spawn(move || {
                        let data_dir = autostart_handle
                            .try_state::<AppState>()
                            .map(|state| state.data_dir.clone());
                        let Some(data_dir) = data_dir else {
                            return;
                        };
                        // 版本没装时不起（`None` → 不做），而不是起了再失败：
                        // 开机那一刻用户不在跟前，失败日志没人看得见。
                        let active = kernel::lifecycle::read_active(&data_dir);
                        if !shell::autostart::should_launch_kernel_on_autostart(active.as_deref()) {
                            eprintln!("dsh-xlink: 登录自启未拉起工作台（开关关闭或内核未安装）");
                            return;
                        }
                        let mut log = |message: &str| eprintln!("dsh-xlink: [自启] {message}");
                        match commands::start_kernel_blocking(
                            &autostart_handle,
                            &data_dir,
                            &mut log,
                        ) {
                            Ok(report) if report.running => {
                                eprintln!("dsh-xlink: [自启] 工作台已在后台启动");
                            }
                            Ok(report) => {
                                eprintln!(
                                    "dsh-xlink: [自启] 工作台未能启动：{}",
                                    report
                                        .warning
                                        .clone()
                                        .unwrap_or_else(|| "未知原因".to_string())
                                );
                            }
                            Err(error) => {
                                eprintln!("dsh-xlink: [自启] 启动工作台失败：{error}");
                            }
                        }
                    });
                if spawned.is_err() {
                    eprintln!("dsh-xlink: 登录自启线程未启动；工作台需要手动开启");
                }
            }
            // 自动把 `~/.dsh-xlink` 数据主目录加进 Defender 排除项（见
            // `shell::av_trust`）。冷启动那 55 秒的大头是 Defender 对这些文件的
            // **首次打开扫描**（实测冷文件 open+close 7.7ms，热态 0.07ms），
            // 排除之后内核再打开它们几乎不花钱。只排一个主目录，不区分内核是否
            // 安装；改排除项要管理员，所以会弹一次 UAC（用户点「是」就是明确
            // 同意，拒绝即不做）；加过一次之后记录文件会挡住重复弹窗。**这是生产接线**：摘掉这一行，那套逻辑就只是零调用
            // 的库函数，`cargo test` 照样全绿而线上什么都没发生。
            shell::av_trust::spawn_auto();
            // 在 debug 构建中自动打开管理窗口的 DevTools。
            // Tauri 的 webview 快捷键（`Cmd+Option+I`、`Cmd+Shift+I`、
            // F12）在 macOS 上不一定能触达 WKWebView，因此调试入口
            // 必须从嵌入端主动打开。`setup` 在已配置窗口创建之后
            // 才触发，所以这里的 `main` webview 已经可取；
            // `#[cfg(debug_assertions)]` 门控让 release 构建
            // （其本身就 `with_devtools(false)`）免于这次调用。
            #[cfg(debug_assertions)]
            if let Some(window) = app.get_webview("main") {
                window.open_devtools();
            }
            Ok(())
        })
        // 运行中的窗口图标跟任务栏主题走（只 Windows）：新窗口不继承窗口图标，
        // 第一次获得焦点时补一次；启动时已存在的窗口由 `tray::setup` 设过，
        // 之后切主题由 `tray::watch_theme` 统一刷新（见 shell/tray.rs）。
        .on_window_event(|window, event| {
            if window.label() == "main" {
                match event {
                    tauri::WindowEvent::Moved(_)
                    | tauri::WindowEvent::Resized(_)
                    | tauri::WindowEvent::Destroyed => {
                        harness::session_quota_popover::hide_if_open(window.app_handle());
                    }
                    tauri::WindowEvent::Focused(false) => {
                        harness::session_quota_popover::hide_if_unfocused(window.app_handle());
                    }
                    _ => {}
                }
            }
            #[cfg(target_os = "windows")]
            if matches!(event, tauri::WindowEvent::Focused(true)) {
                crate::shell::tray::apply_window_icon(window);
            }
            #[cfg(target_os = "windows")]
            crate::shell::resident::handle_main_window_event(window, event);
            #[cfg(target_os = "windows")]
            if matches!(event, tauri::WindowEvent::Resized(_)) {
                harness::background_memory::host_changed(window, false);
            }
            #[cfg(not(target_os = "windows"))]
            let _ = (window, event);
        })
        .on_webview_event(lan_transfer::on_webview_event)
        .on_page_load(|webview, payload| {
            if payload.event() == tauri::webview::PageLoadEvent::Started {
                lan_transfer::clear_drop_on_navigation(webview);
            }
            if payload.event() == tauri::webview::PageLoadEvent::Started
                && webview.label() == webview.window().label()
            {
                shell::appearance::initialize(webview.window());
            }
            if payload.event() == tauri::webview::PageLoadEvent::Finished {
                // 文档重载会清掉宿主标记，按当前窗口状态补回。
                harness::session_surface::sync_launcher_visibility(webview);
                // 重载后的页面按创建时的外观渲染；壳把当前配色再钉一次，
                // 不依赖页面脚本是否已经跑起来。
                harness::session_surface::sync_surface(webview.app_handle(), webview.label());
            }
        })
        .invoke_handler(tauri::generate_handler![
            shell::appearance::set_window_appearance,
            shell::appearance::report_shell_theme,
            shell::appearance::get_shell_theme,
            commands::get_status,
            commands::clear_startup_warning,
            commands::detect_node,
            commands::install_node,
            commands::save_settings,
            commands::get_global_agents,
            commands::save_global_agents,
            commands::preview_global_agents,
            commands::resolve_global_agents_conflict,
            commands::open_global_agents_dir,
            commands::set_mcode_experience,
            commands::get_mcode_experience,
            commands::set_grayscale_antialiasing,
            commands::set_update_channel,
            commands::list_log_files,
            commands::read_log_file,
            commands::open_data_dir,
            commands::check_shell_update,
            commands::install_shell_update,
            commands::confirm_shell_ready,
            commands::fetch_releases,
            lan_transfer::lan_transfer,
            // 局域网 Hook（默认关闭、仅回环；P1 纯文本入箱）。
            hooks::cmd::hooks_status,
            hooks::cmd::hooks_save_config,
            hooks::cmd::hooks_list_endpoints,
            hooks::cmd::hooks_create_endpoint,
            hooks::cmd::hooks_set_endpoint_enabled,
            hooks::cmd::hooks_set_endpoint_mcp_enabled,
            hooks::cmd::hooks_rotate_endpoint_token,
            hooks::cmd::hooks_rotate_endpoint_notification_token,
            hooks::cmd::hooks_delete_endpoint,
            hooks::cmd::hooks_inbox_list,
            hooks::cmd::hooks_event_detail,
            hooks::cmd::hooks_attachment_preview,
            hooks::cmd::hooks_delete_event,
            // Hook → DeepSeek 分析:准备页与记录管理(主面板);take/report/
            // sessions_report 只允许工作台窗口调用(命令内校验 label)。
            hooks::analysis::hooks_analysis_plan,
            hooks::analysis::hooks_analysis_handoff,
            hooks::analysis::hooks_analysis_status,
            hooks::analysis::hooks_analysis_reopen,
            hooks::analysis::hooks_analysis_delete,
            hooks::analysis::hooks_analysis_sessions,
            hooks::analysis::hooks_analysis_take,
            hooks::analysis::hooks_analysis_checkpoint,
            hooks::analysis::hooks_analysis_report,
            hooks::analysis::hooks_analysis_sessions_report,
            commands::install_kernel,
            commands::activate_version,
            notify::navigation::notification_navigation_ready,
            notify::navigation::notification_navigation_result,
            commands::remove_version,
            commands::start_kernel,
            shell::kernel_selection::get_kernel_selection,
            shell::kernel_selection::set_kernel_selection,
            commands::get_mcode_status,
            commands::detect_mcode_installation,
            commands::refresh_mcode_node,
            commands::list_mcode_builtin_catalog,
            commands::save_mcode_installation,
            commands::save_mcode_ports,
            commands::start_mcode,
            commands::install_mcode,
            commands::remove_mcode_version,
            commands::list_mcode_installed_versions,
            commands::list_mcode_available_versions,
            commands::set_mcode_ponytail,
            commands::set_mcode_plugin_target,
            commands::upgrade_mcode_ponytail,
            commands::check_mcode_ponytail_update,
            commands::open_mcode_workbench,
            commands::close_mcode_popups,
            commands::discard_mcode_run_record,
            commands::stop_mcode,
            commands::stop_kernel,
            commands::open_harness,
            commands::resolve_harness_url,
            harness::harness_cmd::harness_open_loading,
            harness::session_surface::set_session_surface_slot,
            harness::session_surface::set_session_surface_popped_out,
            harness::session_quota_popover::show_session_quota_popover,
            harness::session_quota_popover::hide_session_quota_popover,
            harness::session_quota_popover::resize_session_quota_popover,
            harness::session_quota_popover::get_session_quota_popover_state,
            harness::harness_cmd::harness_force_reload,
            harness::harness_cmd::harness_reload_backoff,
            harness::harness_cmd::stash_harness_draft,
            harness::harness_cmd::take_harness_draft,
            harness::harness_cmd::clear_harness_draft,
            harness::harness_cmd::show_workbench_edit_menu,
            commands::report_harness_fault,
            commands::open_log_window,
            commands::open_official_chat,
            commands::close_official_chat,
            commands::official_chat_tabs,
            commands::switch_official_chat_tab,
            commands::focus_main_shell,
            // 磁盘占用报表（只读，无删除入口——见 diskusage.rs 的模块文档）。
            diskusage::disk_usage,
            // 磁盘用量下钻：某个条目下一层子项的占用（只读，路径限定在
            // xlink_home 之内）。
            diskusage::disk_usage_children,
            // 本地记忆（面板侧）。运行侧注入由内置插件经回环桥走同一个
            // store；这八条命令只服务管理面板。
            memory::cmd::memory_jobs,
            memory::cmd::memory_status,
            memory::mcode_cmd::mcode_memory_status,
            memory::mcode_cmd::mcode_memory_list,
            memory::mcode_cmd::mcode_memory_save,
            memory::mcode_cmd::mcode_memory_set_enabled,
            memory::mcode_cmd::mcode_memory_set_state,
            memory::mcode_cmd::mcode_memory_delete,
            memory::mcode_cmd::list_mcode_memory_shares,
            memory::mcode_cmd::list_all_memory_shares,
            memory::mcode_cmd::revoke_memory_share,
            memory::mcode_cmd::set_mcode_memory_share,
            memory::mcode_cmd::revoke_mcode_memory_share,
            memory::cmd::memory_list,
            memory::cmd::memory_save,
            memory::cmd::memory_set_state,
            memory::cmd::memory_tidy_apply,
            memory::cmd::memory_delete,
            memory::cmd::memory_clear,
            memory::cmd::memory_set_enabled,
            memory::module::memory_module_status,
            memory::module::memory_module_set_enabled,
            memory::module::memory_module_list,
            memory::module::memory_pool_review_list,
            memory::module::memory_pool_decide_candidate,
            memory::module::memory_pool_review_legacy,
            memory::targets::memory_target_use_status,
            memory::targets::memory_set_target_use,
            memory::targets::memory_set_pool_target,
            memory::cmd::memory_decide_candidate,
            memory::cmd::memory_recent_injections,
            memory::cmd::memory_pending_count,
            memory::cmd::memory_preview_context,
            memory::cmd::memory_workspaces,
            memory::cmd::memory_export,
            memory::cmd::memory_open_exports,
            memory::cmd::memory_effect_report,
            memory::cmd::memory_effect_session,
            memory::cmd::memory_effect_experiment_start,
            memory::cmd::memory_effect_experiment_stop,
            // 后台常驻与登录自启（2026-10-02）。三条命令都在 shell::autostart
            // 里，不进 commands.rs——那里只剩调度与端口 / 插件那几族。
            shell::autostart::autostart_status,
            shell::autostart::autostart_set,
            shell::autostart::autostart_set_kernel,
            // Defender 排除项（2026-11-02）。读现状 + 手动重试 / 移除。加入本身
            // 由启动时 `shell::av_trust::spawn_auto` 自动做一次。
            shell::av_trust::av_trust_status,
            shell::av_trust::av_trust_set_exclusion,
            commands::plugin_status,
            commands::plugin_install,
            plugins::precheck_cmd::plugin_precheck_install,
            // 内置插件（状态一次返回全部 + 按 id 启停 + 按 id 立即拉上游）。
            plugins::builtin::cmd::builtin_status,
            plugins::builtin::cmd::builtin_set_enabled,
            plugins::builtin::cmd::builtin_check_upstream,
            // 内嵌 openai-oauth 的授权命令面（P2）。
            openai::cmd::openai_account_status,
            openai::cmd::openai_account_switch,
            openai::cmd::openai_account_remove,
            openai::cmd::openai_account_reauth_start,
            account_switch::cmd::account_switch_state_get,
            account_switch::cmd::account_switch_set_enabled,
            account_switch::cmd::account_switch_set_alias,
            account_switch::cmd::account_switch_set_usage_guard,
            account_switch::cmd::account_switch_set_relay,
            account_switch::cmd::account_switch_set_relay_order,
            account_switch::cmd::account_switch_set_order,
            account_switch::cmd::account_switch_set_paused,
            account_switch::cmd::account_switch_clear_cooldown,
            account_switch::cmd::account_switch_clear_conflict,
            account_switch::cmd::key_account_add,
            account_switch::cmd::key_account_switch,
            account_switch::cmd::key_account_remove,
            account_switch::cmd::key_account_import_current,
            account_switch::cmd::opendesign_login_start,
            account_switch::cmd::opendesign_login_poll,
            account_switch::cmd::opendesign_login_cancel,
            account_switch::cmd::opencode_account_add,
            account_switch::cmd::opencode_account_switch,
            account_switch::cmd::opencode_account_remove,
            account_switch::cmd::opencode_account_import_current,
            openai::cmd::openai_authorize_start,
            openai::cmd::openai_authorize_cancel,
            openai::cmd::openai_logout,
            openai::cmd::openai_catalog_refresh,
            // 常用模型选择（工作台卡片上的勾选列表）。
            openai::cmd::openai_models_selection_get,
            openai::cmd::openai_models_selection_set,
            commands::plugin_set_precheck,
            plugins::precheck_cmd::plugin_precheck_apply,
            diagnostics::snapshot_cmd::snapshot_list,
            diagnostics::bisect_cmd::bisect_view,
            diagnostics::bisect_cmd::bisect_start,
            diagnostics::bisect_cmd::bisect_probe,
            diagnostics::bisect_cmd::bisect_abort,
            diagnostics::run_cmd::diagnostic_run_list,
            diagnostics::run_cmd::diagnostic_run_get,
            diagnostics::run_cmd::diagnostic_run_latest,
            diagnostics::run_cmd::diagnostic_run_clear,
            diagnostics::snapshot_cmd::snapshot_preview_restore,
            diagnostics::snapshot_cmd::snapshot_restore,
            commands::plugin_update,
            commands::plugin_uninstall,
            commands::plugin_sync,
            commands::plugin_set_mode,
            commands::plugin_check_updates,
            commands::plugin_resolve,
            commands::skill_status,
            commands::skill_install,
            commands::skill_update,
            commands::skill_uninstall,
            commands::skill_set_enabled,
            commands::skill_set_mcode_enabled,
            commands::skill_set_package_enabled,
            commands::skill_set_package_mcode_enabled,
            commands::skill_move_aside_shadowed,
            skills::skill_conflict::skill_move_aside_conflicts,
            commands::skill_check_updates,
            commands::skill_rollback_builtin,
            commands::notification_status,
            commands::notification_mark_read,
            commands::notification_save_settings,
            commands::notification_test,
            commands::notification_test_sound,
            commands::confirm_close_shell,
            shell::quit::acknowledge_quit_request,
            // P2：实例管理命令。
            commands::list_instances,
            commands::create_instance,
            commands::delete_instance,
            commands::set_default_instance,
            commands::start_instance,
            commands::stop_instance,
            commands::restart_instance,
            // 模型用量统计：扫描与聚合都住在 usage.rs，不经 commands.rs。
            usage::local::get_model_usage,
            usage::local::open_usage_window,
            // 外部 agent 工具（Codex / MiniMax Desktop / Orca）的用量来源开关。
            usage::external::set_usage_external_sources,
            // 云端套餐用量：查询、缓存与建窗都住在 subscription.rs。
            usage::subscription::get_subscription_usage,
            usage::subscription_codex::set_codex_usage_enabled,
            usage::subscription::open_subscription_window,
            // Gemini · Antigravity（ACP，实验、默认关）。命令面在
            // acp/cmd.rs；连接与进程回收在 acp/broker.rs。
            acp::cmd::acp_status,
            acp::cmd::acp_get_preset,
            acp::cmd::acp_save_preset,
            acp::cmd::acp_set_preset_enabled,
            acp::cmd::acp_workbench_confirmation,
            acp::cmd::acp_check,
            acp::cmd::acp_set_enabled,
            acp::cmd::acp_set_cli_path,
            acp::cmd::acp_forget_project,
            acp::cmd::acp_forget_projects,
            acp::cmd::acp_pick_project,
            acp::cmd::acp_pick_cli,
            acp::cmd::acp_list_sessions,
            acp::cmd::acp_session,
            acp::cmd::acp_open_session,
            acp::cmd::acp_prompt,
            acp::cmd::acp_stop,
            acp::cmd::acp_answer_permission,
            acp::cmd::acp_set_config_option,
            acp::cmd::acp_close_session,
            acp::cmd::acp_delete_session,
        ])
        .build(tauri::generate_context!())
        .unwrap_or_else(|error| {
            // 走到这里说明 Tauri 连应用实例都没建起来（窗口/插件/运行时初始化
            // 失败）。`generate_context!` 已在编译期把配置与前端资源清单烘焙进来，
            // 所以运行期失败基本是环境问题而非代码缺陷 —— 给出可操作的下一步，
            // 而不是把英文 panic 甩给用户。
            eprintln!(
                "dsh-xlink: 启动失败，无法创建应用窗口：{error}\n\
                 请先确认管理面板产物存在（在项目根目录执行 `npm run build:ui` 生成 ui/dist），\
                 然后重新启动应用；\n\
                 若仍失败，用 `npm run dev` 在终端启动可看到完整输出，请连同上面的信息一起反馈。"
            );
            std::process::exit(1);
        });

    // 管理窗口的关闭请求**一律**只把窗口收进后台，内核与工作台继续运行；
    // 真正退出只由常驻入口图标菜单里的「退出 dsh-xlink」发起。
    //
    // 2026-10-02 之前这里按平台分叉：Windows 收进托盘，macOS 在内核运行
    // 时弹「完全退出？」。同一份产品两种心智模型，用户换平台只能靠试。现在
    // 两端统一，实现在 `shell::resident`（托盘 / 菜单栏只提供图标与菜单，
    // 行为这一层只有一份）。
    //
    // 「内核在跑要不要问一句」这个诉求没有丢，只是挪了位置：托盘 / 菜单栏的
    // 「退出」走 `resident::request_quit`，它把窗口叫回前台并广播
    // `request-quit-confirm`，前端照旧弹确认、再依次 `stop_kernel` 与
    // `confirm_close_shell`。页面两秒未应答时由 `shell::quit` 的原生确认兜底。
    // 问的是**真要结束时**，而不是每次收起。
    //
    // 确认退出时先拆会话宿主、再销毁主面板并显式 exit；不能等到
    // `RunEvent::Exit` 才拆窗。退出事件负责兜底回收绕过确认的路径，
    // 如 Cmd+Q 或操作系统关机。
    app.run(|handle, event| {
        if let tauri::RunEvent::WindowEvent {
            label,
            event: WindowEvent::CloseRequested { api, .. },
            ..
        } = &event
        {
            // 只有主面板收进后台；独立会话宿主管理自己的关闭事件，
            // 点系统关闭时把会话归位到面板。
            if shell::resident::intercept_close(handle, label, api) {
                return;
            }
        }
        // 只有实际显示的工作台才算已看过结果，管理面板的其它页面不算。
        if let tauri::RunEvent::WindowEvent { label, event, .. } = &event {
            let focused = match event {
                WindowEvent::Focused(focused) => Some(*focused),
                WindowEvent::Destroyed => Some(false),
                _ => None,
            };
            if let Some(focused) = focused {
                harness::session_surface::host_focus_changed(handle, label, focused);
            }
        }
        // 显示缩放变化（窗口被拖到另一块 DPI 不同的屏幕，或系统缩放被改）后按新的
        // `SM_CXSMICON` 重选托盘帧。托盘图标是 shell 侧的一张 HICON 快照，系统不会
        // 替我们按新 DPI 重取：不重设的话，125%/150% 缩放下会一直用 100% 那一档
        // 被 shell 拉大（发虚），或反过来被缩小（丢掉 16px 帧的清晰度）。
        #[cfg(target_os = "windows")]
        if let tauri::RunEvent::WindowEvent {
            label,
            event: WindowEvent::ScaleFactorChanged { .. },
            ..
        } = &event
        {
            if label == shell::tray::MAIN_WINDOW {
                shell::tray::refresh_icon(handle);
                // WebView2 在隐藏 / 最小化期间错过 DPI 变化时页面会停旧比例，
                // 这里也补一次（可见窗口换屏 / 改缩放走这条事件）。
                if let Some(window) = handle.get_window(label) {
                    crate::shell::window::refresh_webview_rasterization_scale(&window);
                }
            }
        }
        // macOS：应用被**重新打开**（点 Dock 图标、`open` Apple Event）。工作台
        // 开着就把它抬到台前。工作台没开时**必须自己把管理面板叫回来**：macOS
        // 的激活只把进程带到前台，不会替我们显示 `hide()` 掉的窗口；缺了这步
        // 兜底，Dock 上那枚「在运行」的图标点了没反应（2026-10-05 重启实测）。
        // 接线由 check:invariants 第 17 项钉住。
        //
        // **这条不是「点通知横幅」的路**（2026-10-13 本机实测，macOS 26.7.1）：
        // 横幅点击只让应用被激活，`applicationShouldHandleReopen` 一次都没有
        // 派发，所以这个回调对它根本不会来——此前注释里"点通知横幅"那半句是
        // 一个从未验证过的假设。横幅那条在 `notify::activate::serve` 注册的
        // 激活观察者里，两条路终点都是 `activate::focus_workbench`。别合并。
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen { .. } = &event {
            if !notify::activate::raise_workbench_if_open(handle) {
                shell::resident::show_main_shell(handle);
            }
        }
        if let tauri::RunEvent::ExitRequested { api, .. } = &event {
            if !shell::shutdown::is_shutting_down() {
                api.prevent_exit();
                shell::quit::request(handle);
            }
        }
        if let tauri::RunEvent::Exit = event {
            // 先置位退出标记：手动启动这条路径看到它之后就不再派生内核
            // （标记与闸门都在 `shell::shutdown`，单一真值）。
            shell::shutdown::begin();
            // 再拿派生闸门：此刻可能已经有一个启动线程正在 `start_instance`
            // 里面（它拿到闸门后会复查标记才派生）。等它做完这一次派生，
            // 退出清理就能确定「之后不会再有新的内核 pid」。
            let _spawn_gate = shell::shutdown::spawn_gate();
            // Hook 接收器先停：退出后不应再接受任何外部事件。
            crate::hooks::service::stop();
            lan_transfer::stop();
            // ACP 自有子进程（用户选的项目根下运行的 agy acp）随壳退出回收；
            // 只收本壳派生的连接，不动用户自己启动的 CLI。
            acp::broker::shutdown(handle);
            if let Err(error) = kernel::mcode_service::stop() {
                shell::shell_events::record("shell-quit", &format!("停止 MiniMax 失败：{error}"));
            }
            // 回收内核，使 app 退出后不会留下仍在服务的 dsh web 进程。
            // 内存中的 child 覆盖本会话启动的内核；pid 文件覆盖上一次壳
            // 运行（例如崩溃后）留下的孤儿，由 `kill_pid` 的内核检查把关。
            //
            // **「后台常驻」不改变这一段**：常驻指的是关窗之后内核继续跑
            // （2026-10-02 拍板，内核随壳一起停），所以退出时该收的照样收。
            // 换句话说这里不需要跨进程认领协议，也就不会出现「壳退出了
            // 端口还被谁占着」「下次启动认不认得这个孤儿」那类问题。
            //
            if let Some(state) = handle.try_state::<AppState>() {
                let (family, instance_id) = shell::instance::resolve_default();
                let data_dir = state.data_dir.clone();
                let current = shell::settings::load_for_shell(shell::settings::current_mode());
                let tracked_port =
                    kernel::lifecycle::recorded_kernel_port(&data_dir).or(Some(current.port));
                {
                    let mut guard = lock(&state.running);
                    if let Some(mut child) = guard.take() {
                        let pid = child.id();
                        let port = tracked_port.unwrap_or(current.port);
                        // 应用退出是预期 teardown：优先用自有 Child try_wait 确认
                        // 存活，只有查询失败才回退 pid 身份探测；停止失败由 helper
                        // 回滚预期标记，保证仍在跑的进程随后崩溃仍可归因。
                        let alive = kernel::lifecycle_state::stop_target_alive(&mut child, || {
                            kernel::lifecycle::dsh_kernel_liveness(pid, port)
                        });
                        let marked = alive
                            && kernel::lifecycle_state::mark_expected_exit(
                                family,
                                instance_id,
                                Some(pid),
                                kernel::lifecycle_state::ExpectedExitReason::AppExit,
                            );
                        let _ = kernel::lifecycle::stop_with_expected_exit(
                            family,
                            instance_id,
                            pid,
                            marked,
                            || {
                                let outcome = kernel::lifecycle::stop(&mut child);
                                outcome.failure(pid).map_or(Ok(()), Err)
                            },
                        );
                    }
                }
                // 判据同样不看配置端口：内核可能绑在用户改端口之前的那个
                // 端口上，用当前配置端口探测会漏掉它，让它继续占着端口活到
                // 下一次启动。
                if let Some(pid) = kernel::lifecycle::workbench_pid(&data_dir, &current) {
                    // 同 stop_kernel：带上记录里的启动端口（P2-1）。
                    let port = kernel::lifecycle::recorded_kernel_port(&data_dir);
                    let marked = kernel::lifecycle::mark_expected_exit_if_kernel(
                        family,
                        instance_id,
                        pid,
                        port,
                        kernel::lifecycle_state::ExpectedExitReason::AppExit,
                    );
                    let _ = kernel::lifecycle::stop_with_expected_exit(
                        family,
                        instance_id,
                        pid,
                        marked,
                        || {
                            let outcome = kernel::lifecycle::stop_tracked_pid(pid, port);
                            outcome.failure(pid).map_or(Ok(()), Err)
                        },
                    );
                }
                kernel::lifecycle::clear_pid(&data_dir);
                // 闸门内只认 `state.running` 与 `kernel.pid`，而这两份都要等
                // 内核就绪后才写。刚派生、还没监听的内核只写在实例 pid 文件
                // 里（`start_instance` 当场写），按它兜底回收：否则退出清理
                // 之后它就成了占端口的孤儿（Windows 没有 `reap_orphans`）。
                if let Some(record) = shell::instance::read_pid(family, instance_id) {
                    // 启动中断 / 尚未就绪的内核同样按预期退出口径标记；只在它仍活着
                    // 时标记，已崩溃的内核保持可归因的意外退出状态。
                    let marked = kernel::lifecycle::mark_expected_exit_if_kernel(
                        family,
                        instance_id,
                        record.pid,
                        record.port,
                        kernel::lifecycle_state::ExpectedExitReason::AppExit,
                    );
                    let _ = kernel::lifecycle::stop_with_expected_exit(
                        family,
                        instance_id,
                        record.pid,
                        marked,
                        || {
                            let outcome =
                                kernel::lifecycle::stop_tracked_pid(record.pid, record.port);
                            outcome.failure(record.pid).map_or(Ok(()), Err)
                        },
                    );
                }
            }
            // 事件订阅线程是壳自己的：退出前显式停掉并等在途的重连/读循环
            // 收尾，避免进程退出时留下一个还在往已销毁的 AppHandle 上发事件
            // 的线程。
            notify::task::stop_watcher();
            notify::mcode_watch::stop();
        }
    });
}

/// 把管理面板主窗口恢复到前台（`show` + 取消最小化 + 前台聚焦）。
///
/// 把管理面板主窗口恢复到前台（`show` + 取消最小化 + 前台聚焦）。
///
/// 2026-10-02 起实现**只有一份**，在 [`shell::resident::show_main_shell`]：
/// 常驻语义既然已经两平台统一，这里就没有可分发的差异了。曾经这个函数按
/// 平台各写一份，而 `shell::tray::show_main_shell` 又回调它——Windows 上点
/// 托盘图标直接 `thread 'main' has overflowed its stack`（首版即如此）。
/// **不要把动作挪回本函数**：托盘 / 菜单栏图标、工作台拉绳
/// （`focus_main_shell`）与系统 Dock 激活都调它，抄一份就会漂。
///
/// Windows 上必须做一次 always-on-top 往返：焦点经 IPC 到达时
/// `SetForegroundWindow` 会被系统静默忽略，先置顶再解除才能让窗口真正浮到
/// 最前；其它平台是无害的 no-op。
pub(crate) fn show_main_shell(handle: &tauri::AppHandle) {
    shell::resident::show_main_shell(handle);
}

/// 内核当前是否在对外服务。
///
/// 内存中的句柄只有在内核**确实还活着**时才算数：内核自行退出或被外部杀掉
/// 之后句柄仍留在槽位里，只看 `is_some()` 会让这里一直撒谎（关窗时弹出一个
/// 与实际状态矛盾的确认为）。句柄失效后回落到 [`kernel::lifecycle::workbench_running`]，
/// 它同样不以配置端口为判据——内核可能绑在用户改端口之前的那个端口上。
///
/// 对 crate 内公开：托盘菜单的「退出」要用它判断是否需要先弹确认。
pub(crate) fn kernel_running(handle: &tauri::AppHandle) -> bool {
    let Some(state) = handle.try_state::<AppState>() else {
        return false;
    };
    {
        let mut guard = lock(&state.running);
        let alive = guard
            .as_mut()
            .map(|child| child.try_wait().is_ok_and(|status| status.is_none()))
            .unwrap_or(false);
        if alive {
            return true;
        }
        if guard.is_some() {
            // 句柄还在但进程已经退出（或查询失败）：清掉僵尸句柄，
            // 避免它继续影响状态判断。
            *guard = None;
        }
    }
    kernel::lifecycle::workbench_running(
        &state.data_dir,
        &shell::settings::load_for_shell(shell::settings::current_mode()),
    )
}

/// 测试专用 RAII：把 `DSH_XLINK_HOME` 临时指向给定路径，离开作用域时还原。
/// 进程内串行化（`OnceLock<Mutex>`），防止并行测试相互覆盖 env。
///
/// 仅在 `cfg(test)` 下编译；生产代码看不到，避免误把测试逻辑拖进发布版。
#[cfg(test)]
pub(crate) mod tests {
    use std::path::Path;
    use std::sync::{Mutex, MutexGuard, OnceLock};

    /// Xlink / DSH 各持一把进程级锁——两把 env 互不踩，同一进程内可同时
    /// 持有一对 `EnvGuard`（如路径测试需要既 mock `DSH_XLINK_HOME`
    /// 又 mock `DSH_HOME`）。
    static XLINK_ENV_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    static DSH_ENV_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    /// 持有进程级互斥锁 + 旧 env 值；drop 时按 RAII 释放锁并还原 env。
    /// 调用方只需 `let _guard = scoped_xlink_home(&root);`。
    ///
    /// `var` 决定改 `DSH_XLINK_HOME`（Xlink 路径解析）还是 `DSH_HOME`
    ///（旧布局 + kernel 解析），也决定用哪把锁。
    pub(crate) struct EnvGuard {
        _lock: MutexGuard<'static, ()>,
        var: EnvVar,
        previous: Option<std::ffi::OsString>,
    }

    enum EnvVar {
        XlinkHome,
        DshHome,
    }

    impl EnvVar {
        fn name(&self) -> &'static str {
            match self {
                EnvVar::XlinkHome => crate::shell::paths::DSH_XLINK_HOME_ENV,
                EnvVar::DshHome => "DSH_HOME",
            }
        }
        fn lock(&self) -> &'static Mutex<()> {
            match self {
                EnvVar::XlinkHome => XLINK_ENV_LOCK.get_or_init(|| Mutex::new(())),
                EnvVar::DshHome => DSH_ENV_LOCK.get_or_init(|| Mutex::new(())),
            }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => std::env::set_var(self.var.name(), value),
                None => std::env::remove_var(self.var.name()),
            }
        }
    }

    fn acquire_env_guard(home: &Path, var: EnvVar) -> EnvGuard {
        let lock = var
            .lock()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let previous = std::env::var_os(var.name());
        std::env::set_var(var.name(), home);
        EnvGuard {
            _lock: lock,
            var,
            previous,
        }
    }

    /// 进入作用域时拿锁、把 `DSH_XLINK_HOME` 指向 `home`；drop 时还原 env
    /// 并释放锁。返回 [`EnvGuard`] 是 RAII 写法。
    pub(crate) fn scoped_xlink_home(home: &Path) -> EnvGuard {
        acquire_env_guard(home, EnvVar::XlinkHome)
    }

    /// 进入作用域时拿锁、**移除** `DSH_XLINK_HOME`；drop 时还原 env 并释放
    /// 锁。测「缺省解析到 `~/.dsh-xlink`」这类默认路径时必须走这里，不能
    /// 裸调 `shell::env::remove_var`——后者只在本地锁里串行，拦不住别的模块正持
    /// 着 [`scoped_xlink_home`] 往临时目录写文件，env 一被摘掉那些写入就
    /// 全部落到用户真实的 `~/.dsh-xlink`（夹具泄漏进真实数据的根因）。
    pub(crate) fn scoped_xlink_home_unset() -> EnvGuard {
        let lock = EnvVar::XlinkHome
            .lock()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let previous = std::env::var_os(EnvVar::XlinkHome.name());
        std::env::remove_var(EnvVar::XlinkHome.name());
        EnvGuard {
            _lock: lock,
            var: EnvVar::XlinkHome,
            previous,
        }
    }

    /// 进入作用域时拿锁、把 `DSH_HOME` 指向 `home`；drop 时还原 env
    /// 并释放锁。旧布局的路径解析测试需要它——`DSH_HOME`
    /// 决定，与 `DSH_XLINK_HOME` 正交。
    pub(crate) fn scoped_dsh_home(home: &Path) -> EnvGuard {
        acquire_env_guard(home, EnvVar::DshHome)
    }
}
