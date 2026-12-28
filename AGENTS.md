# dsh-xlink 开发约束

- 只改本仓，不改上游或其 fork，不依赖未来上游修复。已安装内核只读；只允许安装流程写 stub 和依赖、用户明确要求卸载时删对应版本。未经许可，不使用真实用户数据、凭据或系统登录项做测试，不清理解析出的家目录。实跑用[隔离启动流程](docs/operations/development.md#数据与浏览器档案隔离)。
- 只同步当前 worktree：开工先 fetch，干净时 rebase 到 `origin/main`；推送前再同步和复验。共享分支用 merge，不改写共享历史。不得自动暂存、丢弃或提交别人的改动。定向验证通过后默认只提交本次文件；先核对暂存范围。未明确要求发布或推送时保持本地。
- 按影响面选验证；日常、提交和 PR 只跑变更命中的按需 / 增量验证（默认 `npm run test:changed`，可先 `npm run test:changed -- --plan` 看范围），不默认 `npm run check`、`npm run test:ui` 或全目标 `cargo test`（Rust 源码变更的按需计划只跑变更模块的相关单测，`--full-rust-tests` 才跑完整 `cargo test --locked --lib`；CI 两个 Rust job 固定跑完整）；只有发版前才完整运行 `npm run check`。实际界面、系统行为与恢复链不能用静态绿灯代替；源码判据变更要确认反向变异实际触发目标断言。对失败给可操作的下一步和日志路径；用户没看到或未复验的结果不要宣称通过。
- Rust 迭代提速：连续改 Rust 代码的会话用 `npm run test:changed -- --incremental`（开 cargo 增量编译，改完 Rust 的重编译约 130s → 36s，代价是 `target/debug/incremental` 缓存约 6.5GB，按需清理）。只验证一次不要开——首次构建反而更慢（约 189s）。这条规则对所有开发机一致，别只在某一台机器上用。
- 用户可见行为、数据或安全边界变化时同步相关说明。维护手册和专题在[文档索引](docs/README.md)，发布按[发布手册](docs/operations/release.md)。
- 前端 UI 设计、改版与样式优化先遵循 `.agents/skills/dsh-xlink-ui/SKILL.md`（Kami Bento 卡片统一、紧凑布局减少纵向滚动、实验功能标 `Beta`、只用 design token、改完跑定向单测与 `check:invariants && build:ui && check:ui-bundle`）。

## 本地验证的临时产物清理

- Windows 和 macOS 均适用。测试、构建、验收和浏览器自动化创建临时文件时，使用跨平台的临时目录 API，在系统临时目录或项目约定位置下为每次运行创建独立目录。用项目或任务前缀标明归属。
- 创建资源后立即登记清理。使用测试框架的清理钩子、`finally` 或 `defer`，在成功、失败和可处理的取消时执行清理。先关闭本次启动的子进程和浏览器、释放文件句柄，再回收本次创建的临时产物。
- 递归删除仅限已确认由本次运行创建的目录。遇到 Windows 目录联接（junction）或符号链接时，只删除链接本身，保留目标目录。清理失败时记录遗留路径。回收强制终止留下的目录前，确认目录归属和对应任务已结束。
- 将需要留存的日志、报告和验收证据写入项目约定的产物目录。任务明确要求保留运行目录或项目已有失败保全规则时，记录保留路径和原因。
- E2E 的失败取证和 `--keep` 沿用[隔离启动流程](docs/operations/development.md#数据与浏览器档案隔离)。
