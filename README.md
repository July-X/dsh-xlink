# dsh-xlink

**给 DSH 折腾党的版本管理器与插件急救箱。**

[![最新稳定版](https://img.shields.io/badge/stable-v0.8.5-2ea44f)](https://github.com/July-X/dsh-xlink/releases/tag/desktop-v0.8.5)
[![License: MITNC-1.0](https://img.shields.io/badge/license-MITNC--1.0-blue.svg)](LICENSE)
[![Platforms](https://img.shields.io/badge/platform-Windows%20x64%20%7C%20Intel%20macOS-lightgrey.svg)](#下载)

DeepSeek Harness（DSH）的桌面管理器：内核随便装、切、回滚；插件先沙盒预检，坏了能定位；用量 90 天一本账。

不是又一个聊天客户端。它不改官方内核一行，装的是 npm 上官方发布的包；会话、插件和技能照旧用 DSH 自己的。

[宣传站](https://dsh-xlink.pages.dev/) · [功能说明](https://dsh-xlink.pages.dev/features) · [架构](docs/architecture/architecture.md) · [文档索引](docs/README.md)

![dsh-xlink 管理面板（深色）：左侧是内核、插件、技能、用量入口，右侧是当前内核与系统健康；界面内为示例数据。](website/assets/overview-dark.webp)

## 它补的三件事

- **内核多版本，出事了能退。** `dsh` 的官方 npm 版本（含 `-rc` / `-alpha`）在「内核版本」页装、切、删；切前记配置，出事了可一键回到最近一次启动验证过的环境。
- **插件先试，再装。** 安装前在一次性沙盒里预检，按快照恢复受管状态；白屏或启动失败时自动归类，还能按嫌疑度二分：n 个插件 ⌈log₂n⌉ 轮缩到最小可疑集合。
- **账算得清。** 本地会话扫出 90 天、按天 × 模型的 token 账目；DeepSeek 余额与 MiniMax、智谱、OpenAI、opencode、2api.store 的额度并排看，只读当前实例已配置的凭据。

另有：MiniMax 作为实验内核与 DSH 各有实例、端口和浏览器档案；dev / release 两个壳能同时跑。

## 下载

[最新稳定版 v0.8.5](https://github.com/July-X/dsh-xlink/releases/tag/desktop-v0.8.5) · [Windows x64 安装包](https://github.com/July-X/dsh-xlink/releases/download/desktop-v0.8.5/dsh-xlink_0.8.5_x64-setup.exe) · [Intel macOS DMG](https://github.com/July-X/dsh-xlink/releases/download/desktop-v0.8.5/dsh-xlink_0.8.5_x64.dmg)

- 当前稳定版 v0.8.5 仍是 Windows x64 / Intel macOS 包。**Apple Silicon 原生构建已接入发布流程**：从下一个版本起随 Release 提供，由 CI 在 macOS arm64 runner 上打包并沿用 updater 签名；**尚未在 M 系列实机验收**，欢迎社区验证。
- 安装包**未做系统代码签名**：Windows SmartScreen 或 macOS Gatekeeper 可能提示来源未受信任，请先核对来源；被拦截时看[排查记录](docs/operations/troubleshooting.md#安全软件告警与文件访问失败)。
- 想尝鲜：[Releases](https://github.com/July-X/dsh-xlink/releases)；应用里「设置 → 更新与提醒」可切稳定版 / 测试版。

## 30 秒上手

1. 下载并打开，在「内核版本」页选一个官方版本点「安装」。没装 Node.js 会弹窗问你要不要自动装。
2. 回「概览」页点「启动工作台」。DSH 默认在面板的「会话」页打开。
3. 在工作台「设置 → 模型」填好 `DEEPSEEK_API_KEY`，开始对话。

会话、凭据、插件与技能都在 `~/.dsh-xlink/` 下，面板不外发使用数据。目录与隔离规则见[内核磁盘布局](docs/architecture/kernel-data-layout.md)。

## 它如何工作（30 秒版）

- Rust（Tauri v2）管安装、进程、端口、备份和自检；Vue 3 管理面板；内核由 npm 安装、按实例运行。DSH 走 `DshAdapter`，MiniMax 走 `McodeAdapter`（实验）。
- 关闭管理面板只是收进后台，任务照跑；任务结束会通知并加角标。插件预检与启动前环境快照都在这里发生。
- 想深入：[整体架构](docs/architecture/architecture.md) · [运行时与信任边界](docs/architecture/runtime-boundaries.md) · [完整功能页](https://dsh-xlink.pages.dev/features)

## 本地构建

前提：Rust 工具链（见 `rust-toolchain.toml`）、Node.js `^22.19 || >=24`。`npm run deps` 会装 Tauri CLI（自动检测 pnpm，缺失时回退到 npm）。

```sh
npm run deps
npm run dev          # 开发运行，先把内核装上
npm run build
npm run check:static # 静态检查，不编译 Rust
npm run test:changed # 按变更范围运行受影响检查（先看计划加 -- --plan）

# 完整门禁；干净 checkout 先跑 npm run prep:builtin && npm run prep:pstack（build / dev 会自己跑）
npm run check
```

界面改动跑相关 `ui/test/*.test.js` 与 `npm run build:ui`；Rust 改动跑相关单测与 Clippy；按改动选检查的细节见[开发验证](docs/operations/development.md)。发布走 [GitHub Actions](docs/operations/release.md)；整体目录见[架构](docs/architecture/architecture.md)。

## 已知限制

- 发布 Windows x64、Intel macOS、Apple Silicon macOS 构建；Apple Silicon 尚未在 M 系列实机验收，安装包均未做系统代码签名。
- 内核安装需要 Node.js 与 pnpm；pnpm 未装时按提示手动安装，或在设置里指定路径。
- 插件和技能是第三方任意代码，安装前请确认来源；外壳只对 `@deepseek-ai` 命名空间的内核与托管 Node 有来源限制。
- 更多边界与验收状态见[文档索引](docs/README.md)。

## English

dsh-xlink is a desktop manager for [DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness): install, switch and roll back DSH kernels, sandbox-test and bisect plugins, and keep a 90-day local usage ledger. Windows x64 plus Intel and Apple Silicon macOS; Apple Silicon builds have not yet been verified on M-series hardware, and all builds are unsigned. This is a community project, not affiliated with DeepSeek.

[MITNC-1.0](LICENSE)
