# 侧聊 A10–A12 实机验收尝试记录（2026-12-01）

结论先行：**本轮没有拿到 A10–A12 的真机 UI 证据**。隔离壳、真实内核与侧聊内置插件的启用链路都已跑通，但 E2E 用的内嵌 WebDriver 在打开工作台子 webview 之后丢失窗口表，无法继续驱动工作台页面。阻塞点在测试驱动，不在侧聊代码；协议层证据仍以 P0′ 探针 6/6 为准。

## 1. 本轮目标

按 [design.md](design.md) §6 的验收表，补 A10（真实桌面构图）、A11（真实模型端到端）、A12（侧聊 preset 外露面）三项目证据。约束：

- 临时 `DSH_XLINK_HOME`、编译期 `app.appDirectoriesOverride`、独立 `DSH_XLINK_CHANNEL_SUFFIX`，不触碰用户真实数据目录与登录项。
- 不借用用户真实凭据；模型侧准备用本机假 provider（本地 OpenAI 兼容服务）替代，只验证「选择、发送、回复、转正」链路。
- 只用仓库内 E2E 入口（`npm run e2e`）跑真实 debug 壳。

## 2. 已跑通的链路

### 2.1 隔离壳与真实内核

- 每轮由 `e2e/launcher.mjs` 生成独立运行根（`<temp>/dsh-xlink-e2e-<runId>/`），并写入隔离 `DSH_XLINK_HOME`、app 目录覆盖、通道后缀与空闲端口。
- debug 壳构建成功（`tauri build --debug --no-bundle --features wdio`，约 2 分 37 秒），WebDriver 内嵌服务在 4445 就绪。
- 工作台页面能真实加载、桥能用、命令能通（`get_status`、`disk_usage`、`builtin_status` 均返回真实数据）。

### 2.2 `install_kernel` 在 Node 26 上失败

隔离 home 里走正常安装路径时，依赖冒烟探针失败：

```text
PROBE-FAIL @deepseek-ai/dsh-session-persistence-jsonl LOAD_FAILED
Cannot destructure property 'Weekday' of 'import_rrule.default' as it is undefined.
PROBE-FAIL-COUNT 1/1167
```

节点版本 `v26.5.0`，失败发生在安装期依赖可加载性校验。这是安装器/工具链问题（`rrule` 默认导入在该版本的解析结果不同），与侧聊无关；重试 3 次结果一致。

### 2.3 只读种入已安装内核，绕过安装探针

为继续验收，把本机已安装且可用的 `0.2.3-alpha.3` 内核树以 **只读 junction** 种入隔离 home 的 `dsh/desktop-dev/kernels/0.2.3-alpha.3`，再写 `active.txt` 与实例记录。该路径下：

| 步骤 | 结果 |
| --- | --- |
| `builtin_set_enabled{plugin:'side-chat',enabled:true}` | `ok`；`loadState: prepared`、`wired: true`、已物化到隔离实例 `home/extensions/builtin/side-chat/...` |
| `start_kernel` | `ok`；`running: true`、`port: 35000`、`runId: run-20261201-142149-c0c1` |
| 内核启动日志 | 端口就绪耗时 8.0 秒（`ready_ms=8021`，`wiring_ms=2356`，`total_ms=10583`） |
| `open_harness` | `ok`；工作台页面真实导航到 `http://127.0.0.1:35000/?token=…`，打开耗时 1911 ms（`reused=false`） |

也就是说：**真实内核 + 真实工作台窗口 + 侧聊插件已接线**这一层已经实测通过，缺的只是对工作台页面本身的自动化操作。

## 3. 阻塞点：内嵌 WebDriver 丢失窗口表

`open_harness` 之后，WebDriver 侧立刻失去可寻址窗口：

- 第一轮：`getWindowHandles()` 先返回 `[]`（约 65 秒），再短暂返回 `['main']`，随后连接被重置，壳进程退出。
- 第二轮（复现）：`open_harness` 返回 `ok` 后约 3 秒，任何 `execute` 都报 `No window could be found`；而 `deleteSession()` 仍然成功，说明 **驱动进程本身还活着，丢的是窗口/网页视图注册表**。

工作台是主窗口里的子 webview（`session_surface::add_hidden(main)` + `Kind::Harness.label() = "harness"`），不是独立窗口。两轮都表现为「创建 `harness` 子 webview 后，驱动找不到任何窗口」，与侧聊面板是否渲染无关——此时页面连一次点击都还没做。第一轮壳进程在约 78 秒后退出，第二轮壳一直活到测试收尾，退出原因未取到 stderr（默认未开 `captureBackendLogs`），不排除同一驱动问题的次生现象。

因此：

- 不是侧聊 S2/宿主/客户端逻辑失败，也不是内核或插件物化失败。
- A10/A11/A12 需要「能点击真实工作台页面」的驱动能力，本轮 E2E 驱动不提供。

## 4. 未完成项

| 项 | 状态 | 说明 |
| --- | --- | --- |
| A10 真实桌面构图 | 未验证 | 窗口能真实打开，但无法在页面内断言宽/窄窗、明暗、缩放与转正前后布局 |
| A11 真实模型端到端 | 未验证 | 假 provider 配置未生效：链路在到达模型选择前就被驱动阻塞；未使用任何真实凭据 |
| A12 侧聊 preset 外露面 | 未验证 | 需要在工作台预设选择器/会话标签里实际观察 |

协议层证据不变：`npm run probe:side-chat` 在 `0.2.3-alpha.3` 上 6/6（S2 `origin: 'side'`、无工具 preset、原生 `send` 与幂等防重发、memory 跳过、原生 fork 转正与严格回查），见 [p0-findings.md](p0-findings.md) §8。

## 5. 复现与后续路径

本轮临时 spec、`e2e/fixtures` junction 与 `captureBackendLogs` 改动都已从仓库移除；运行根会随临时目录清理，不进入提交。

可行方向（按成本从低到高）：

1. **改用 WebView2 CDP**：以 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=<port>` 启动隔离壳，用 Node 自带 `WebSocket` 连主页面与 `harness` 页面，直接 `Runtime.evaluate` 点击。可绕开内嵌驱动对子 webview 的限制，但需要让 launcher 白名单放行该环境变量。
2. **修/绕过 E2E 驱动**：定位 `tauri-plugin-wdio-webdriver` 在 `add_child` 创建子 webview 时重置窗口表的实现，补注册或改为按 webview label 解析；修好后本轮 spec 结构可直接复用。
3. **人工实机验收**：按 `npm run dev`（隔离变量按[开发验证](../../operations/development.md)设置）人工走一遍 A10–A12，并截图留证。

另需单独登记：`install_kernel` 在 Node 26 上对 `0.2.3-alpha.3` 的 `rrule` 冒烟失败会挡住全新隔离环境的安装路径，建议在安装器侧修复或明确支持的 Node 版本区间。
