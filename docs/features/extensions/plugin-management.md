# dsh-xlink 插件管理设计

> 本文档描述桌面外壳的社区插件管理功能：集中存储、按内核物化、管理与更新界面。
> 用户文档见 [README.md](../../../README.md) 的「插件管理」一节；本文档记录布局、流程与取舍。

> **状态（2026-09-19，本文 2026-09-30 更正路径）**：本文档部分章节描述的是单内核时代的中央库与物化布局。
> 多内核改造落地后中央库迁到 Xlink home，2026-09-29 又由 `store_relocate` 从
> `dsh-plugins/` 整体搬进 `plugins/dsh[-dev]/`——**两处都搬过**，下文的
> `dsh-plugins/` 是历史布局、不是现状。物化路径切到实例维度的
> `extensions/plugins/<id>/`，profile 接线独立到每个实例的 `extensions/wiring.json`。
> 权威路径说明见
> [architecture.md §「多内核改造后的实际数据布局」](../../architecture/architecture.md)
> 与阶段性状态快照
> [multi-kernel-migration-status-2026-09-19.md](../../architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md)。
> 多内核接线已落地；下文历史目录说明不构成待开发任务。当前中央库为 `plugins/dsh[-dev]/`，实例物化与 profile 接线继续按上面的实际路径执行。
> 2026-10-31：远端「插件中心」（dshfind.com 社区目录）已移除，安装只保留手动入口；本文的社区目录与 gzip 取源两章因此删除。
> 另：随应用交付的内置插件不进社区中央库。**通道本身**（登记表 / 物化 /
> 接线 / 状态 / 命令面，现在按 N 个插件设计）见
> [builtin-plugins.md](builtin-plugins.md)；其中 OpenAI OAuth 那个插件的
> 设计与[开发计划](openai-oauth-development-plan.md)另立两文。内置插件与社区
> 插件的接线调和对象不同：前者走实例 `cordis.patch.yml` 的自有 insert 行，
> 后者走本文与 [plugin-internals.md](plugin-internals.md) 描述的中央库物化链。

## 目标

用户可以把社区 dsh 插件（GitHub `dsh-plugin` topic、npm 上的 bundle 包）安装到本地，
由桌面外壳统一管理，并且：

1. **集中管理**：所有插件源存放在 Xlink home 的 `plugins/dsh[-dev]/`，绝不直接写入某个内核安装目录内部。
2. **按内核物化**：每个内核通过「复制」或「链接」的方式从中央库读取插件；切换内核后插件无需重新下载、重新安装。
3. **更新提醒**：管理界面在有新版本时提醒用户一键更新。

## 术语

| 词 | 含义 |
| --- | --- |
| 插件（plugin） | 一个 npm 包或 git 仓库，其 package.json 声明 `dsh.bundle`（profile 层）和/或 `dsh.client`（Web 客户端代码），或仅作为普通依赖供其他插件使用 |
| 中央库（store） | `<DSH_XLINK_HOME>/dsh-plugins/`（默认 `~/.dsh-xlink/dsh-plugins/`），插件源的唯一权威副本 |
| 物化（materialize） | 把一个中央库插件以链接或复制的方式落到某个**实例**的 `extensions/plugins/` 目录 |
| 接线（wiring） | 把插件以依赖 + bundle 层的形式登记进 profile，使内核启动时真正加载它 |

## 目录布局

P4 起插件的一切都以**实例** `(family, instance_id)` 为隔离单位。以下 `<DSH_XLINK_HOME>` 默认是
`~/.dsh-xlink`（`paths::DSH_XLINK_HOME_ENV` 可覆盖）：

```text
<DSH_XLINK_HOME>/
├── dsh-plugins/                     # 中央插件库（外壳与所有内核共享，不属任何内核）
│   ├── store.json                   # 已安装插件清单（来源/版本/模式/profile/更新时间）
│   └── <plugin-id>/                 # 一个插件的源（npm 包解包或 git checkout）
│       ├── package.json             # 插件自身清单（dsh.bundle / dsh.client 声明）
│       ├── .dsh-source.json         # 外壳写入：id/来源/版本/拉取时间
│       └── node_modules/            # 仅 link 模式需要：插件自身依赖（hoisted）
├── <family>/desktop[-dev]/          # Shell 运行时目录（active.txt / 内核安装）
│   ├── active.txt                   # 活动内核版本
│   └── kernels/<version>/           # 内核安装产物（node_modules/ 在这里）
└── kernels/<family>/instances/<id>/ # 一个实例的根目录
    ├── home/profiles/<profile>/     # profile（接线落在这里；切换内核后原样保留）
    │   ├── package.json             # dependencies 指向本实例的物化目录；dsh.profile.bundles 含插件层
    │   └── cordis.patch.yml         # 用户自己的 patch 层，外壳不改写
    └── extensions/plugins/          # 物化目标：内核真正读取插件的目录
        ├── <plugin-id>/             # = 指向中央库的符号链接（link 模式）或真实副本（copy 模式）
        └── .dsh-meta/<plugin-id>.dsh-meta.json   # 物化记录 {mode, version, syncedAt}，按实例独立
```

注意 `.dsh-meta.json` 必须落在**插件目录之外**的 `.dsh-meta/`：link 模式下 `<plugin-id>` 是指向中央库的符号链接，记录若写进目标内部会被所有实例共用，而且删一个实例的 meta 会误伤另一个。插件 id 由包名/仓库名映射：`/` 替换为 `__`
（如 `@ace-zone/dsh-market` → `@ace-zone__dsh-market`）。

## 安装流程

以「安装一个 npm 插件」为例（git 插件同理，仓库 URL 作来源）：

1. **拉取进中央库**：npm 来源查询 registry 文档，取 `dist-tags.latest`（或用户指定版本）与 `dist.tarball`，先将 tarball 流式写入 `.part` 临时文件，下载完整后再 rename；GitHub 仓库来源优先查询对应仓库的 Releases API，未锁定时选择非 draft Release 中最高的 semver `tag_name`，锁定 `#tag` 时只查询该 tag，并使用响应中的 `tag_name` 构造绑定到该仓库的 GitHub API tarball 地址（`tarball_url` 仅作为 Release 可下载元数据）下载源码归档。两类归档都由 Rust 解包器校验：npm 只接受 `package/` 根，GitHub 只接受单一顶层根，二者都拒绝绝对/父级路径、符号链接、硬链接和特殊文件并限制条目数与展开体积，最后发布到 `<DSH_XLINK_HOME>/dsh-plugins/<id>/`，写入 `.dsh-source.json` 与 `store.json`。GitHub Release API、tarball 下载或解包不可用时，未锁定来源回退到原有最高 semver tag 的 `git clone`，锁定来源按指定 tag clone；非 GitHub Git 地址始终走 clone。
2. **安装自身依赖**：仅 link 模式需要。中央库里的插件目录不是 pnpm 工作区的一部分，链接后 Node 会从该目录的 `node_modules` 解析插件依赖，所以通常在库内执行一次 `pnpm install`（hoisted，日志落盘 `logs/plugin-<id>.log`）。如果 Git 仓库声明了尚未生成入口的 `prepare`，fetch 阶段会先在暂存目录中安装依赖并执行 `prepare`；后续 link 安装复用这次已经就绪的 `node_modules`，不会再次安装。发布前还会按 `package.json` 的声明检查真实入口：`main` 或 `exports` 根入口必须存在；声明 `dsh.client.platform=web` 时，`exports["./client"]` 的默认产物也必须存在。只写了 `exports` 字段但构建产物缺失的包会在安装阶段被拒绝，不会接入一个内核无法加载或没有 UI 的插件。插件声明的 `peerDependencies`（如 `cordis`、`@deepseek-ai/dsh-*` 服务定义）从活动内核的 `node_modules` 里链接（或复制）进库内 `node_modules`，记录在 `.dsh-peers.json`（按内核版本），切换内核时自动重解析——保证与内核共享同一份 cordis 实例；copy 模式不需要这些：profile 的 pnpm 会负责插件的传递依赖，peer 走内核目录的父级查找天然可达。
3. **按内核物化**：对每个已安装内核执行物化（见下节）。新安装的内核在安装完成后同样物化。
4. **接线**：把插件登记进**该实例**的 profile（`<DSH_XLINK_HOME>/kernels/<family>/instances/<id>/home/profiles/<profile>/package.json`）：
   - `dependencies["<包名>"] = "link:../../extensions/plugins/<id>"`（link 模式）
   - `dependencies["<包名>"] = "file:../../extensions/plugins/<id>"`（copy 模式）
   - 相对路径由 `relative_path(profile_dir, instance_extension_plugin_dir)` 现算，因此不随 release / dev 或目录名变化。依赖是否由壳接管（卸载/隔离时清退）由 `is_managed_spec` 按**尾部路径结构**判定：P4 起的 `.../extensions/plugins/<id>`（尾三段 `id` / `plugins` / `extensions`）与历史四段 `kernels/<version>/plugins/<id>` 都算托管，其余 spec（版本号、指向任意目录的 link/file）视为用户/CLI 管理，接线校正不动。**刻意不按 `desktop/` / `desktop-dev/` 目录名判断**——`DSH_DESKTOP_DATA_DIR` 覆写出的 spec 会被误判成用户自管。
   - 若插件清单声明 `dsh.bundle`，把包名追加进 `dsh.profile.bundles`（去重、保留模板层）。
   - 内核工作台「插件」页的官方插件开关（如实验特性）只向 `dsh.profile.bundles` 追加一行包名、不写 `dependencies`——这些包随内核自带，启用无需 pnpm 接线。每次启动的接线调和解析 bundle 行时按「是否伴随托管依赖」判断归属：没有托管依赖背书的行（官方插件开关、用户/CLI 手工添加）原样保留，只有外壳自己写过的行才在卸载/隔离后随托管依赖一起清退；因此官方插件的启用状态在重启内核后保持不变。
   - 在 profile 目录运行 `pnpm install`（profile 自带 pnpm-workspace.yaml，hoisted/peers 语义与 `dsh plugin` 一致），使 `node_modules/<包名>` 指向物化目录。内核启动时 Loader 按 bundle 名从 profile 解析并应用其 patch 层，与 `dsh plugin add` 行为一致。
5. **卸载**：反向执行——移除依赖与 bundle 层、profile pnpm install 清理、删除所有内核的物化产物与中央库目录、更新 store.json；如果上一次卸载只完成了部分步骤而隔离记录仍在，启动容错面板中的「移除并清理」可重复执行并继续清理残留隔离记录与接线。诊断页对「已装上但诊断未通过」的报告也提供同一个动作，用户确认后会删除插件本地文件，诊断日志仍保留。

### 物化双模式（复制 or 链接）

| 模式 | 内核侧产物 | 优点 | 缺点 |
| --- | --- | --- | --- |
| link（默认，优先尝试） | 实例 `extensions/plugins/<id>` 是指向中央库的符号链接（Windows 上 junction） | 省空间；更新直达；切换内核零拷贝 | 依赖符号链接支持；内核目录不自包含 |
| copy（链接失败/用户选择） | 真实目录副本（跳过未变化的文件） | 内核自包含，中央库移动/删除后照常运行；Windows 无链接权限问题 | 更新需重新同步并重跑 profile pnpm install；占空间 |

每个插件记录期望模式；Windows 上链接尝试失败时自动降级为 copy 并在 UI 明示。物化元数据记录实际模式与版本，供「待同步」状态与更新提醒判断。

## 全量同步与残留清理

管理面板的「同步」是**对当前实例**的对账动作（`sweep_instance_orphans`，作用域是该实例的 `extensions/plugins/`），不跨实例也不跨内核：它先按 `store.json` 把中央库中的每个插件重新物化，再扫描物化目录。物化目录里的条目分四类处理——在 `store` 里且目标存在的保留；不在 `store` 里但已失效（dangling link）的清理；不在 `store` 里但带 `.dsh-meta.json` 所有权记录的清理（用户手动放进 `extensions/` 的目录也算外壳托管）；**既不在 `store` 里、又不是链接、也没有 meta 的外来条目原样保留**。这样所有由外壳管理的物化结果都与中央库成员一致，即使之前卸载因文件锁只完成了一部分，下一次同步也能清理残留。

内核版本页的「已安装」列表会在每个版本号旁显示信息图标；悬停后按需读取该版本的 `plugins/` 目录，展示实际存在的插件、版本、链接/拷贝模式，以及未同步或中央库已移除状态。Tooltip 默认不显示，离开图标后自动隐藏。

没有外壳所有权记录的手工目录不会被「同步」删除，避免覆盖用户直接放入内核目录的内容；这类目录也不会被 profile 自动接线。插件从中央库删除后，若要同时移除手工目录，需要用户在内核目录中自行处理。

## 切换内核

活动内核由 `active.txt` 决定。因为**所有已安装内核在安装/更新时都已物化**，切换动作只是：

工作台启动或运行期间不能切换内核。管理面板会禁用「切换」按钮；若通过其它调用路径触发，`kernel::set_active` 也会拒绝请求。请先在概览页点击「关闭工作台」，确认停止后再切换。

1. 若新活动内核缺少某插件的物化产物，从中央库即时物化（link 模式为建链接，copy 模式为复制）。
2. 重写 profile 依赖里的内核版本路径段；清单变化时在 profile 里重跑 `pnpm install`（纯链接，离线、亚秒级）。若上次预检物料落地留下了 `.xlink-prepared-store` 标记，则必须额外执行一次 `pnpm install --force` 重建 pnpm 元数据并在成功后清除标记，即使清单没变也不能跳过。
3. 除上述预检元数据修复外，不重新取源或解析依赖——「切换内核后插件无需重新安装」。

`activate_version` 与 `start_kernel` 都会触发接线校正（`ensure_wiring`），保证任意路径进入的启动都拿到一致状态；卸载内核时其 `plugins/` 目录随目录删除。

## 更新提醒

三种来源的「最新版本」判定：

| 来源 | 最新版本来源 | 说明 |
| --- | --- | --- |
| npm 包 | `registry.npmjs.org/<包名>` 的 `dist-tags.latest` | 与内核更新菜单同一 HTTP 模式（ureq + rustls） |
| GitHub 仓库 | 对应仓库 Releases API 中非 draft Release 的最高 semver `tag_name` | 安装/更新优先使用绑定到该仓库与 tag 的 GitHub API tarball；API 不可用或没有可用 Release 时回退 Git tag |
| 其它 git 仓库 | `git ls-remote --tags` 中语义化最新的 tag | 无 semver tag 时仍回退默认分支并记录 HEAD 短 hash |

一次「检查更新」遍历中央库所有插件，把有新版的项目写回 `store.json`。网络请求在商店写锁之外执行，提交时会重新读取清单，并确认安装版本没有变化，避免旧检查结果覆盖并发完成的安装或更新。GitHub Release 查询失败时会继续尝试 `git ls-remote`；只有两种来源都不可用才向 UI 返回错误。UI 行为：

- 管理面板「插件管理」卡片头部显示 `N 个更新可用` 徽标；每行显示 `有更新` 徽标与「更新」按钮。
- 应用启动/状态刷新时若存在上次检查结果，自动提示；「检查更新」按钮手动触发全量检查。
- 自动路径受 15 分钟成功 TTL 限制（git 来源的探测会真的起子进程，不能每次切页 / 回焦都重跑）；**手动点击一律绕过 TTL**——用户点了就必须真的探测，否则按钮在 TTL 窗口内是个没有任何反馈的死按钮。插件页与技能页共用 `async.js` 的 `createUpdateChecker`，两边口径一致。
- 更新 = 重新拉取进中央库（同源同版本约束）→ 重新物化（link 模式即时生效；copy 模式差异复制）→ copy 模式下重跑 profile pnpm install，全程进度走进度面板。

插件页后台查版本，用户在插件行发起实际更新。工作台启动沿用已经接入的版本。现有依赖齐全时无需准备 pnpm，接线变更或依赖缺失需要修复时才准备工具并安装依赖。

## 手动安装

2026-10-31 起，远端「插件中心」（dshfind.com 社区目录）已整体移除：不再有目录取源、
搜索、分类、排序、分页与目录缓存。安装只剩手动入口与下面的内置推荐位，支持 npm 包名（含 `@scope` 与
`@version`）或 git URL（支持 `#tag`）；安装前的兼容性预检开关与两阶段沙盒流程不变。入口固定
在插件页「内置插件」清单下方的安装面板（同日三次调整：面板加高，同步 / 检查更新两枚
动作收进面板标题行右侧；页面不再有页签，说明性文字统一走 ⓘ tooltip）。

### 内置推荐插件

插件页的插件表里固定列出两条推荐（清单在 `ui/src/plugins/recommended.js`）：`@xbzbing/dsh-git-panel`
与 `dsh-synapse`。它们**不随应用分发**，也不进 Rust 的内置插件登记表——推荐位只是前端静态清单，
与手动安装共用同一条 npm 取源和预检 / 安装流程。

- 未安装时各占一行：蓝色「推荐」火漆印、状态「未安装」、操作列一枚「安装」按钮。
- 点安装按预检开关决定走 `precheckPlugin`（先沙盒检查，确认后再装）还是 `installPlugin`；spec 用
  裸包名（不带版本号 / 标签），由 npm 的 `dist-tags.latest` 在安装当时解析最新版。
- 装好后推荐行消失，并入下方自装行，来源火漆印从「三方」换成「推荐」；从中央库卸载后会重新
  出现在推荐位。
- 推荐行的安装参数不走输入框，因此不会清空用户正在输入的内容。

手动安装输入接受 npm 包名（含 `@scope` 与 `@version`）或 git URL（支持 `#tag`）。回车会跟随面板上的兼容性预检开关：开启时先进入沙盒做兼容性预检，关闭时直接安装。兼容性预检失败且报告显示当前实例已经装上插件时，诊断页会显示「移除并清理」；普通失败会回滚本次下载，不会把未安装的候选包交给卸载动作。

兼容性预检通过后会生成一份 30 分钟内有效的安装计划：固定来源（npm 解析出的精确版本 / git 完整 commit）、插件树摘要（含依赖）、内核版本、实例、profile、端口、平台与 Node 版本。应用按钮只消费这份计划，安装前后都会校验环境与产物摘要；计划过期、缺失或环境已变化时拒绝应用并重新预检，不会退回按原始 spec 重新解析。

应用复用沙盒已安装的运行依赖，包括构建生成的文件。若插件应用或更新时进程被强制结束，下次启动会恢复缺失的原件。正式位置已有内容时，备份会保留在壳日志指向的位置。

### 兼容性预检的信任边界

兼容性预检验证的是「装得上、接得线、起得来」：取源与完整性校验、依赖准备 / 构建、插件规范、物化与 profile 接线、沙盒内核启动探测，以及 OPT-06 的安装计划绑定。报告逐项列出每个阶段是通过、未通过还是未执行，不给「这个插件安全」的整体结论。

沙盒只是**一次性实例 + 独立目录 + 独立端口**的隔离，不是操作系统级沙盒，也不提供恶意代码防护。Git 来源在缺少预构建入口且声明 `prepare` 时，会以**当前用户权限**运行依赖安装与构建脚本，脚本可能访问该用户可读的文件、网络与外部目录；预检不会把真实实例的凭据复制进沙盒，但同一 OS 用户运行的代码本来就能读到用户可读的文件，因此「没有复制凭据」不等于「实现了权限隔离」。需要模型交互的检查优先用 stub。

失败时进度面板保持开放并引用日志；回滚只描述实际恢复的受管状态（中央库条目、物化目录与 profile 接线），不声称撤销脚本对外部目录的影响。预检中央库还原失败时，不返回可应用报告；错误、运行记录与进度通道均说明未完整还原，并给出实际失败路径和壳日志目录。清单尚未还原时保留候选实体供人工核对；异常退出时的自动还原失败也会写入壳日志。预检不建设容器或系统级沙盒，若未来需要应独立设计。

## 安全边界

- 插件是任意代码，安装动作需要用户逐次确认；第三方插件由社区提供，安装前请自行确认来源。
- 只信任两个来源解析元数据：npm registry（官方域名）与 GitHub；与内核更新菜单的信任边界一致。
- pnpm 构建脚本按 `pnpm approve-builds` 语义处理：非零退出码但产物完整时降级为警告，与内核安装一致；日志始终落盘 `logs/plugin-<id>.log`。
- 插件 id 映射只做 `/` → `__` 替换并拒绝 `..`/空段，避免路径穿越。

## 已知取舍

- link 模式的更新即时到达内核读取路径，但插件在工作内核里热替换仍需重启内核（与 `dsh plugin` 一致：profile 层在启动时快照）。
- link 模式依赖插件库目录内已有自身依赖与 peer 解析（见「安装流程」）；持怀疑态度的插件可切换为 copy 模式获得 profile 级依赖解析。
- copy 模式内核自包含，但中央库被删除后再次更新会丢失比较基准；重新安装即可恢复。
- copy 模式的重同步不做逐文件比对（既不哈希，也不看大小/修改时间）：仅当记录的版本、模式与目标形态（真实目录而非符号链接）三者都未变时整包短路跳过；任一项变化就删除整棵树重新拷贝。因此对已物化目录的手工修改不具备持久性，会被下一次重同步覆盖。
