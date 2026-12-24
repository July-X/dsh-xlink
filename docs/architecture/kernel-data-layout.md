# 内核磁盘布局与生效链路

本文回答两个问题：**dsh-xlink 把内核相关的东西放在哪**，以及**这些文件怎么变成"正在跑的那个内核"**。
行末标「实测」的数字/内容取自 2026-10-13 本机 `~/.dsh-xlink`（release 壳，family = `dsh`）。

## 1. 三个根，别混

| 环境变量 | 作用域 | 默认值 | 备注 |
| --- | --- | --- | --- |
| `DSH_XLINK_HOME` | **壳**自己的数据根 | `~/.dsh-xlink` | `shell/paths.rs` 的 `xlink_home()`，全仓路径都从它展开；只解析、不创建目录 |
| `DSH_HOME` | **内核进程**的用户数据根 | 内核自己默认 `~/.dsh` | 壳启动实例时注入为**实例 home**；与 `DSH_XLINK_HOME` **不互相回退**（`paths.rs` 设计约束 1） |
| `DSH_DESKTOP_DATA_DIR` | 壳运行时元数据根 | `<xlink_home>/<family>/desktop[-dev]/` | `kernel::lifecycle::data_dir` 的完整覆盖（高级用法）。解析链只有两级，**没有 app-data 兜底** |

`kernel::data_dir(family)` 的 `family` 来自 `instance::default_family()`：本壳当前实例 → 本壳默认实例 → `dsh`。
它一级都不读注册表指针——`data_dir` 装的是内核安装树，让另一壳的写入影响它就是跨壳竞态（`check:invariants` 第 12 项）。

## 2. 完整目录树

```
<DSH_XLINK_HOME>/                                = ~/.dsh-xlink
├── shell/<release|dev>/                         壳自己的状态（两壳各一份）
│   ├── settings.json                            端口 / profile / current_instance_id / 自启偏好
│   ├── kernel-selection.json                    实验管理页的 DSH / MiniMax 选择
│   ├── mcode.json                               当前壳的 MiniMax 实例、包、Node 与端口配置
│   ├── memory-sharing/module.json               通用模块授权，绑定两侧实例及 profile（不含正文）
│   ├── memory-sharing/target-use.json           接收方使用开关（DSH / MiniMax 能否使用记忆，不含正文）
│   ├── memory-sharing/grants.json               实验性逐条跨内核记忆授权（不含正文）
│   ├── codex-usage-consent.json                 Codex 额度读取许可
│   ├── hooks/config.json                        局域网 Hook 配置（默认关闭；启用状态 / 端口）
│   ├── hooks/inbox.db                            Hook 收件箱（SQLite，WAL；事件/附件元数据）
│   ├── hooks/blobs/<event>/<attachment>          Hook 附件文件（P2 起；图片与文本日志）
│   ├── hooks/tmp/                                上传中的临时文件（同盘 rename）
│   └── logs/<mode>-<kind>-<name>-<date>.log     壳日志 + 内核 stdout/stderr（日志面板只扫这里）
├── dsh/desktop[-dev]/                           = kernel::data_dir("dsh")
│   ├── kernels/<version>/                       DSH 内核安装树
│   ├── active.txt                               本壳活动版本（一行版本号）实测: 0.2.1-alpha.2
│   ├── kernel.pid                               旧单实例启动路径的 pid（`pid port`）实测: 39000 3090
│   ├── quarantine.json                          启动看护隔离的插件记录
│   ├── disk-usage-cache.json                    磁盘面板的测量缓存
│   ├── webview-official-chat/                   「官方对话」窗口的 WebView2 user-data
│   └── tools/node/<version>/                    托管 Node 运行时（用系统 Node 时不存在）
├── mcode/desktop[-dev]/kernels/<version>/       MiniMax 实验性受管安装树
├── kernels/.memory-sharing.lock                 跨壳记忆记录与共享授权事务锁
├── kernels/<family>/instances/<id>/             实例目录（第 3 节展开）
├── kernels/<family>/versions/<version>/         P1 规划位，**当前不存在**
├── plugins/<family>[-dev]/                      插件中央库：<plugin-id>/ + store.json + .npmrc
├── skills/{packages,active}/                    技能中央库 / 活动视图（两壳**有意共享**）
├── state/instances[-dev].json                   实例注册表（按壳模式分文件）
├── backups/<id>/                                迁移 / 恢复前的备份
└── cache/                                       可重建的下载缓存
```

安装 DSH 或 MiniMax 内核时，外壳在安装目录的 `package.json` 中写入 `packageManager`，固定为与仓库一致的 pnpm 版本。启动时只读已安装的内核，旧版清单缺少该字段也会原样保留。运行 pnpm 前，外壳不会把内核的版本设置写入插件或 profile 的清单。

`shell/<mode>/hooks/` 是壳级 Hook 模块（不按内核族/实例分裂）：目录 Unix 0700，`config.json` 与 `inbox.db` 0600；WAL 运行时另有 `inbox.db-wal` / `-shm`。备份需完全退出应用并确认进程结束，再复制整个 Hook 目录（含存在的 WAL/SHM、`blobs/` 与运行安全标记）；仅关闭接收开关仍有后台维护，不足以保证一致性。事件元数据在 SQLite，附件字节在 `blobs/`（路径由内部 ID 组成，不使用发送方文件名），两处需一起备份/恢复。

实测体积（MiB，**逻辑大小**；`profiles/` 与中央库里大部分文件是 pnpm store 的硬链接，实际增量见第 6 节）：

| 路径 | 体积 |
| --- | --- |
| `dsh/desktop/kernels/0.2.1-alpha.2` | 477.8 MiB / 27906 文件 |
| `dsh/desktop/kernels/0.2.1-alpha.1` | 476.4 MiB / 26742 文件 |
| `kernels/dsh/instances/default` | 435.0 MiB |
| `kernels/dsh/instances/default-dev` | 3.4 MiB |
| `plugins/dsh` + `plugins/dsh-dev` | 372.4 MiB + 463.0 MiB |

## 3. `kernels/<family>/instances/<id>/` 逐项

MiniMax 实验接入以 `family=mcode` 使用同一实例根：`home/` 传为 `MINIMAX_DATA_DIR`，`browser/` 保存工作台及其授权弹窗的浏览器档案；`runtime/pid` 记录壳持有的启动器。Unix 上另有 `runtime/process-tree.json`（跟踪器落盘的进程树身份名册：pid + 启动时间 + 进程表来源），壳重启后据此核对旧树是否真的全部退出——名册里的身份都不在、两个端口也都空闲时，壳自动清理运行记录与运行占位并写 `mcode-lifecycle` 日志；名册机制上线前写的旧记录没有证据文件，改用「启动器已不在 + 它所在进程组已空 + 双端口空闲」核对后同样自动清理；只有证据损坏 / 仍有活进程时才保留「重启后清理记录」，此时需要用户确认。自动清理不按旧 PID 杀任何进程。Windows 依赖 Job 的 `KILL_ON_JOB_CLOSE`（壳关闭即整树结束），PID 不在 + 端口空即可清理。当前壳的包路径、Node 路径、实例 ID 和两个端口保存在 `shell/<mode>/mcode.json`，不改 DSH 默认实例。MiniMax 自身可能读取用户和项目的外部技能，不能将数据目录重定向等同于所有读取均被隔离。

受管 MiniMax 候选包落在 `mcode/desktop[-dev]/kernels/0.1.7/`，已有外部 npm 安装可只读检测；两者均不与 DSH 的安装树合并。Windows 新建实验实例的 `home/skills/` 是从共享技能中央库生成的实例视图，`.xlink-mcode-lifecycle/` 和 `.xlink-skill-work/` 保存离线租约、运行占位及对账记录；Ponytail 的原生物化目录和来源也在该实例内，现有用户目录发生冲突时保留现场。旧实例不凭 PID 缺失自动认领，Intel macOS 尚未启用此流程。上述新接线与异常恢复尚待集中验证，不能因为目录存在就判定能力已生效。

记忆权威记录仍分别在 `kernels/<family>/instances/<id>/memory/<profile>/memory.json`。逐条共享的授权存于本壳 `memory-sharing/grants.json`，指向来源实例、记录和目标实例，不复制正文；未经授权或 MiniMax 记忆开关关闭时不应参与该内核检索。每个接收方的「能不能用记忆」开关存于本壳 `memory-sharing/target-use.json`（DSH / MiniMax 各一项，缺省跟随旧设置）；关闭后该目标的自动检索与注入都不返回记忆，记录与已有授权原样保留，另一个目标不受影响。项目授权绑定项目路径，原记录范围扩大或切到别的项目后需重新授权；实现与撤销时序仍须以集中测试为准。

启用 MiniMax 记忆接线时，外壳在实例 `home/plugins/xlink-memory/` 物化受管插件。`home/.xlink-memory-owned-<nonce>-<digest>` 保存归属记录，`.xlink-memory-transaction.json` 记录未完成的安装或升级，`.xlink-memory-stage-<id>/` 与 `.xlink-memory-backup-<id>/` 分别保留暂存和旧版。升级只在实例离线并核对归属及内容后进行；无归属目录只在内容与当前资源一致时只读兼容，不认领或覆盖。Windows 新版生命周期锁在持有进程退出时由系统释放；旧版残留锁和无法确认的运行占位仍会阻断恢复，不能凭 PID 缺失自动清除。升级保留的备份不会自动清理。

授权和记录变更的目标时序是：记忆内容写入（含编辑、删除、停用、范围变更）、逐条撤销和关闭 MiniMax 记忆许可与桥响应写出通过同一把可重入系统锁串行化；已经写出的响应不能撤回。生产调用链和时序尚需集中验证。

| 项 | 内容 | 谁写 | 说明 |
| --- | --- | --- | --- |
| `instance.json` | 实例执行记录：`id` / `kernel_family` / `kernel_version` / `profile` / `port` / `workspace` / `created_at_ms` / `label` | `resolve_instance_record` 每次启动前重写 | **启动的执行依据**。注册表只是列表，不是这里 |
| `home/` | DSH 实例的 `DSH_HOME`；MiniMax 实验实例的 `MINIMAX_DATA_DIR` | 内核 + 壳接线 | 各实例独立，不自动合并账号或会话 |
| `workspace/` | 内核进程 `cwd`（可被用户改成外部目录） | 壳建、内核用 | 内核写出的 cwd 派生路径从这里展开 |
| `runtime/pid` | `pid port mode` 三段的身份记录（实测 `39000 3090 release`） | `start_instance` | 旧格式（两段）仍可读；判活要过 `pid_is_kernel` 身份校验，pid 会被系统复用 |
| `runtime/status.json` | `InstanceRuntime`：status / pid / port / started_at_ms / failure_reason | start / stop | 给 UI 与 2.5s 状态轮询用，`port` 是"启动时实际绑定的端口"的副本 |
| `runtime/module-resolve-cache.json` | DSH 只读安装树内的 Node 模块解析缓存 | 壳预加载器 | 实例独立；安装清单、Node 版本或启动参数变化时重建，缺失 / 损坏不阻断启动 |
| `snapshots/state.json` | 环境回退点（装/卸/更新插件、切版本前打点） | `diagnostics::snapshot` | 按实例存——"上一个能跑的组合"是某一个实例的事实 |
| `usage/state.json` | 本地 token 账目 | `usage::local` | 跟着实例走，两个壳读同一份 |
| `diagnostics/runs/` | 启动诊断的每次运行记录 | `diagnostics::run` | 「上一次启动停在哪一步」按实例存 |
| `subscription-cache.json` | 云端套餐用量缓存 | `usage::subscription` | 按实例隔离：换实例（换账号）不能把上个账号的余额显示出来 |
| `extensions/plugins/<id>/` | 插件物化目录（`link:` 时为软链目标，`copy` 时为真实拷贝） | `plugins::center` 接线 | 按 `(family, instance_id)` 隔离；`extensions/wiring.json` **没有生产调用方**，见第 7 节 |

`home/` 内部（官方 DSH 的 home 约定 + 壳的接线产物）：

```
home/
├── profiles/<name>/                 内核的 profile 项目（实测只有 web）
│   ├── package.json                 dsh.profile.bundles（内核读）+ dependencies（pnpm 装）
│   ├── pnpm-workspace.yaml          nodeLinker: hoisted / minimumReleaseAge: 0
│   ├── cordis.yml                   空清单模板（改动请走 cordis.patch.yml）
│   ├── cordis.patch.yml             用户层 patch（热重载）
│   └── node_modules/                插件依赖闭包（大量 store 硬链接）
├── sessions/<工作区>/session-<uuid>/ 会话正文（附件在各自的 attachments/）
├── storages/                        工作区清单等（会话列表的来源是 workspace.json）
├── attachments/v1/                  会话附件
├── logs/                            内核自己的日志目录
├── cache/attachments/               附件缓存
├── extensions/builtin/<id>/         内置插件物化：<插件版本>/<内核兼容键>/{host,client,…} + state.json
├── plugins/builtin/<id>/            内置插件的数据区：upstream/<版本>/、peers/<包>@<版本>/、upstream.json
├── cordis.patch.yml                 ★ 壳管理的 loader 行（技能接线等）就追加在这里
├── .credentials.yaml                DSH 的凭据（凭据引用优先取 profile 的 apiKeyEnv）
└── .anonymous-user-id / .dsh-home-migrated / settings.yaml*
```

**`home/` 里哪两处是壳写的、其余别碰**：`profiles/<name>/package.json` 的两个键（`dependencies` 的托管 spec、`dsh.profile.bundles` 的托管行）与 `cordis.patch.yml` 的追加行。`settings.yaml*`、`.credentials.yaml`、`sessions/`、`storages/` 都是内核或用户的地盘。

DSH 实例的 PID 记录同时记录启动端口、所属壳和真实启动 profile，供 Hook 分析核对正在运行的工作台。旧记录仍可用于停止内核；需要确认 profile 时，以重新启动后的记录为准。

## 4. 生效链路：从点「启动工作台」到内核跑起来

```
UI 点启动
  └─ kernel::lifecycle::start_instance(family, id, …)
       ① resolve_instance_record          ← 读 instance.json（缺失则按壳默认派生）
                                           然后用壳侧权威值覆盖：
                                             port / profile ← shell/<mode>/settings.json
                                             kernel_version ← <data_dir>/active.txt
                                           再写回 instance.json
       ② 端口检查                          ← port_open + instance_workbench_running（幂等）/ 报"端口被占用"
       ③ adapter.prepare_instance          ← 建实例目录骨架；profile_manifest::seed 写
                                             profiles/<profile>/{package.json,pnpm-workspace.yaml}；
                                             修/建 $DSH_HOME/cordis.patch.yml；写技能接线行
       ④ adapter.resolve_install_dir       ← 先试 kernels/<family>/versions/<version>/（不存在），
                                             再落 <data_dir>/kernels/<version>/（实际生效位）
       ⑤ plugins::center::ensure_wiring    ← 中央库 store.json → 物化到
                                             <instance>/extensions/plugins/<id>（link 或 copy）
                                             → 改写 profile 的 dependencies / dsh.profile.bundles
                                             → 清单变了或缺 node_modules 时跑 pnpm install
       ⑥ adapter.start                     ← node <install_root>/node_modules/@deepseek-ai/dsh/lib/bin.js
                                             web --no-open --port <record.port>
                                             cwd = <instance>/workspace
                                             env: DSH_HOME=<instance>/home、DSH_PROFILE=<profile>、
                                                  DSH_CUSTOM_SKILL_DIRS、CLAUDE_CONFIG_DIR、内置插件桥令牌…
                                            stdout/stderr → shell/<mode>/logs/<mode>-<family>-<instance>-kernel-<date>.log
                                                            （实测 release-dsh-default-kernel-2026-10-13.log）
       ⑦ shell::instance::write_pid        ← runtime/pid = "pid port mode"
```

内核最终加载什么，由**三份文件**共同决定，且优先级如上：

| 维度 | 权威来源（高 → 低） |
| --- | --- |
| 用哪个版本 | `active.txt`（壳级）→ `instance.json.kernel_version` |
| 用哪个端口 / profile | `shell/<mode>/settings.json` → `instance.json` |
| 加载哪些插件 | `$DSH_HOME/profiles/<profile>/package.json` 的 `dsh.profile.bundles` + 同目录 `node_modules/`，用户层再叠 `$DSH_HOME/cordis.patch.yml` |

一个容易误解的点：**bundle 名字不是全部从 profile 装的**。内核对 `dsh.profile.bundles` 里的每一项按「**内核安装树优先、profile 兜底**」解析（`@deepseek-ai/dsh-app-boot` 的 `resolveBundleDir`，注释写明这是 in-box bundle 永远来自运行中那份安装的契约）。所以 `@deepseek-ai/dsh-base` / `dsh-web-app` / 各 experimental bundle 在 profile 里一个字节都没有，只有**插件**（以及插件自己的 `dependencies`）才真的落在 profile 的 `node_modules/`。

## 5. 布局的三代与迁移关系

| 代 | 位置 | 现状 |
| --- | --- | --- |
| v0.2.x 平铺 | `<xlink_home>/desktop[-dev]/` | 启动期由 `resolve_family_runtime_dir` 同卷 `rename` 搬进 `<family>/desktop[-dev]/`；搬迁失败**继续用旧目录**（宁可平铺也不能让用户看到空的新目录） |
| 更早的官方默认 home | `~/.dsh/`（内核不注入 `DSH_HOME` 时的落点） | `instance::migrate_legacy_dsh_home_if_needed` 按清单**递归并入 release 实例**的 home（目标优先、`node_modules` 不动、schema 版本化可补跑）；清单外的壳旧目录原样保留 |
| P1 规划位 | `<xlink_home>/kernels/<family>/versions/<version>/` | **已定义、无写方**：只有 `DshAdapter::resolve_install_dir` 读它；实际安装仍落 `<family>/desktop[-dev]/kernels/<version>/`。排查内核问题不要去 `versions/` 找 |

`instance.json` 与 `state/instances[-dev].json` 的分工也属于同一类历史分层：注册表是**列表**（顶部页签、`is_default` 判定），`instance.json` 是**启动依据**；两者不一致时以"启动前 `resolve_instance_record` 重写后的 `instance.json`"为准。

## 6. 磁盘归属：哪些字节是真的

| 数据 | 真实占用 | 原因 |
| --- | --- | --- |
| `<data_dir>/kernels/<version>/` | **每版本 ~478 MiB，独占** | 安装固定 `--config.package-import-method=copy`，新树不与 pnpm store 共享 inode。这是 2026-09-30 黑屏事故（store 硬链接的 inode 侧信道 → NTFS ChangeTime → 内核 HMR 误判 bundle 重建）的根治手段 |
| 实例 `home/profiles/<name>/node_modules/` | **≈0 新增字节** | 其中 ≥1 MB 的文件全部是指向 `%LOCALAPPDATA%\pnpm\store\v11\files\…` 的硬链接（`fsutil hardlink list` 实测）。逻辑上有 383.7 MiB，实际是链接条目 |
| `plugins/<family>[-dev]/` | 视插件而定 | 中央库存源码 + 插件自己的 node_modules；同样可能大量命中 store |
| `~/.dsh-xlink` 之外的 pnpm store | 全机器共享 | 本机 5.2 GiB；`pnpm store prune` 回收无引用内容 |

**所以「省盘」的第一顺位是卸载不用的内核版本（~478 MiB/版本），而不是去动 profile**。

### 为什么 release / dev 的内核树不共用（`desktop/` vs `desktop-dev/`）

开发机上同一版本会被装两遍（实测：两棵树各持 `0.2.1-alpha.1` + `0.2.1-alpha.2`，合计 ~1.9 GiB，内容逐字节相同、inode 各自独立）。这是**刻意的**，三种「共用」里只有第三种在理论上成立：

1. **合并成一棵目录**——不安全。`uninstall` 是整目录 `remove_dir_all`（`lifecycle.rs::remove_kernel_dir`），而守卫 `ensure_own_shell_stopped` 只停**本壳**内核。共用一棵树时，dev 卸载版本会删掉 release 正在跑的树。另外 `kernel_deps.rs` 会在上游缺包时往 stub 写 `overrides` 降级钉版——**目录名是版本号、不是内容摘要**，一棵树被两个壳共写后「0.2.1-alpha.2 到底是哪份 closure」无人能说清。
2. **硬链接去重 inode**——不安全，而且**正是 2026-09-30 黑屏事故的成因**：NTFS 上增删硬链接会更新 inode 的 ChangeTime，内核 `dsh-client-hmr` 每 500 ms stat 轮询客户端 bundle，把这种噪声当成「bundle 重建」推给活页面，页面换模块即崩。`--config.package-import-method=copy` 就是为消灭这条侧信道而加的。**跨壳共享 inode = 把一个已修好的 bug 装回去。**
3. **只读共享（junction / 软链指向一份内容寻址的只读树）**——理论上可行：junction 是 reparse point，不产生硬链接数变化，装新版本写新 inode，也就没有第 2 条的 ctime 噪声。但它要新建一套跨进程协调（共享树上的装/卸必须**两个壳都停**，现在只停本壳）；而收益只落在开发机（打包用户只有 release 壳），上限就是这里的两份重复。

**不要用 `DSH_DESKTOP_DATA_DIR` 把 dev 壳指到 release 的目录**：那不仅共用内核树，还共用 `active.txt` / `kernel.pid` / `quarantine.json` / `webview-official-chat/`。前三个直接破坏"版本与进程归属"的判定（dev 切版本会改掉 release 下次启动用的版本），最后一个的共享约束在代码里只按"同一进程内的多个环境"验证过（见 `commands.rs::open_official_chat` 的注释），跨进程共写同一个 user-data 目录没有设计保证。

## 7. 两处文档 / 代码不一致（2026-10-13 核对）

1. **per-instance `extensions/wiring.json` 不存在**。`paths::instance_wiring_file` 带 `#[allow(dead_code)]`、无生产调用方，本机实例目录下也没有该文件。接线状态的事实源是中央库 `store.json` 里的每条 item（物化模式、指纹）+ 每次接线重算。[architecture.md](architecture.md) 的目录树与 `plugins/precheck.rs`、`plugins/sandbox.rs` 的注释仍按旧描述写。
2. **`<data_dir>/kernel.pid` 与 `<instance>/runtime/pid` 是两代**。前者由 `commands.rs` 的旧单实例启动路径写（本机存在 `39000 3090`），后者由 `start_instance` 写（本机 `39000 3090 release`）。排查看实例那份；`kernel.pid` 只在旧路径与兼容读取里出现。

## 8. 路径解析与隔离契约

本节从根 `AGENTS.md` 移入，集中记录路径相关的实现约束；前文标注日期的磁盘样本仍是历史快照。

### 数据根与默认值

`lib.rs::setup()` 通过 `kernel::data_dir` 解析 `<xlink_home>/<family>/desktop/`（release）或 `desktop-dev/`（debug）。family 由 `instance::default_family()` 按本壳当前实例 → 本壳默认实例 → `dsh` 选择，不读取注册表 `default_instance_id` 指针。路径建不出来时记录原因，仍使用该路径，让后续操作明确报错；不转到平台 app-data 目录。v0.2.x 平铺的 `<xlink_home>/desktop[-dev]/` 启动时整体搬入族目录，失败则继续使用旧目录。

默认端口为 release 3090、debug 3091，用户保存的端口优先于 `Settings::default()`。默认实例分别是 `default` / `default-dev`，生产调用方通过 `instance::resolve_default()` 或 `plugins::default_instance_key()` 取值，不硬编码 `DEFAULT_INSTANCE_ID`。

### 按壳模式分家

| 数据 | 路径 / 归属 |
| --- | --- |
| 设置 / 日志 | `shell/<mode>/` |
| 安装树 / `active.txt` | `<family>/desktop[-dev]/` |
| 实例注册表 | `state/instances.json` / `state/instances-dev.json` |
| 实例 home / 插件物化 | `kernels/<family>/instances/<id>/`，按实例 id 分开 |
| 插件中央库 | `plugins/dsh/` / `plugins/dsh-dev/`，内层名称对应内核族 |
| 技能中央库 / 活动视图 | `skills/packages/` + `skills/active/`，有意共享 |

`registry_split::ensure_scoped` 在 setup 一次性拆分旧共享注册表：认领、让位须顺序无关且幂等，顶部页签只列本壳实例，不把两个列表合回去。`default_instance_id` 只由 `ensure_default_registered` 按本壳默认值认领；其他模块不写具体 id，也不读取该字段作决策。当前选择写 `settings.current_instance_id`，读取时校验本壳注册表成员资格；已删除或已让位则回退默认，注册表读失败时保留选择。

创建新布局目录前先运行 `store_relocate::ensure_ready` 接住旧插件中央库：release 整体搬、dev 复制种子；目标已存在绝不覆盖，失败只记 stderr，不阻塞启动，没有旧目录就不创建空中央库。技能共享不会改变工作台的会话、模型或插件，不能据此合并插件中央库。

`instance::ensure_instance_mutable` 仍作为兜底：两个壳若被指向同一实例，且实例内核存活，拒绝插件和内核版本变更。它不替代默认路径下的物理隔离。

### 技能接线

共享活动视图的接线按实例写：每次 `prepare_instance` 经 `kernel_adapter::ensure_skill_wiring` 向实例 `$DSH_HOME/cordis.patch.yml` 追加 `xlink-skill-filesystem` loader。当前内核从插件配置读取 `customSkillDirs`，不读取 `DSH_CUSTOM_SKILL_DIRS`，不能只注入环境变量就宣称技能可见。

接线只追加，不改写已有 patch；顶层不是列表时不碰，写失败记 `shell_events` 而不阻断启动。追加文本的公共规则复用 `kernel/patch_file.rs`。验证需同时检查配置与 `skills/list`，细节见[技能管理](../features/extensions/skill-management.md#技能接线壳怎么让内核看见活动视图)。

### 历史搬迁与找回会话

历史 `~/.dsh` 只搬入 release 实例；跨盘条目先复制到私有暂存区，完整后排他发布，再删除源，失败不会留下可被下轮跳过的半成品目标；`instance::migrate_legacy_dsh_home_if_needed` 仍在启动时按条目递归并入默认实例 home（目标优先、只补缺失，`node_modules` 不动）。数据迁移向导与依附它的「找回历史会话」面板已在 v0.6.0 之后整体移除（OPT-11）：不再有只读扫描、复制回收或回滚入口，旧会话、工作区清单和历史 backup 原样保留在磁盘上，不被清理也不被自动改写。

预检沙盒使用独占创建的实例目录，并写入创建进程归属标记。启动清理只回收带有效标记且创建进程已退出的沙盒；无标记的旧目录与仍在使用的目录保留，不凭 `sbx-` 名字删除。

## 预检物料缓存（2026-11-04）

`paths::plugin_precheck_dir()` 返回当前壳模式的 `<DSH_XLINK_HOME>/shell/<mode>/plugin-precheck/`。版本 4 的计划保存 `plan.json`、私有取源记录 `item.json`、插件树 `tree/` 和已安装的运行依赖 `profile/`。计划绑定物料摘要、目标实例、运行配置、平台、Node 版本和内核指纹。界面只接收取源记录的摘要，避免在报告中返回可能含认证信息的原始来源。Unix 缓存目录权限为 0700，记录文件为 0600。旧计划需重新预检。

取源、构建和候选依赖的初始安装在预检执行。沙盒启动验证后保存实际使用的 `node_modules`、清单、锁文件和链接映射，包括获准执行的安装脚本生成的文件。应用时校验接线和物料摘要，直接搬迁依赖树并重建链接。Windows 目录链接沿用 junction。运行树之外只接受指向本实例物化、中央库或对应内核的链接，遇到无法搬迁的链接会要求重新预检。应用时无需执行 pnpm。应用会写下 `.xlink-prepared-store` 标记；下次进入接线（包括启动或切换内核前的同步）必须用 `pnpm install --force` 重建含沙盒绝对路径的元数据，成功后清除标记，失败则保留并在后续启动重试。这样 DSH 内部的插件管理器接手时不会遇到指向已删除沙盒的虚拟存储路径。

缓存有效期 30 分钟、最多 16 份。应用与预检沿用中央库串行锁。插件应用和普通更新在 `.rollback-<随机标识>/` 中保存同盘原件及 `paths.json`。工作副本复制完成后才换下原件，普通失败会恢复受管路径。启动对账前会识别未提交的事务并恢复缺失的原件。正式位置已有内容或备份来自旧版本时，保留现场并在壳日志中记录备份位置，供用户核对。
