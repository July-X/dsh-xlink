# pstack 技能镜像仓与商店接入设计

> **状态（2026-12-13，阶段 3 收口）**：已实施并完成隔离实例实机验收（阶段 1 镜像仓、阶段 2 壳侧种子/回退与面板、阶段 3 步骤 8/9 实机验收与更新回归；证据见 `F:/DevScratch/dsh-xlink/pstack-e2e/stage3-acceptance-report.md`，不属于仓库）。实现状态以架构文档与代码为准，本文保留契约口径。形态为 **镜像仓 + 技能商店 + 发布内置快照**：镜像仓供更新，商店负责安装/更新/物化，应用随发布带一份 pstack 快照，首次启动或应用升级时种进技能库；用户可更新到镜像仓最新版，也可回退到内置快照。
> 2026-12-13 评审后修订 + 追加内置交付：安装 spec 统一用完整 URL；补跨包重名、同步空转、适配层生效与 MiniMax 约束；校正内核模型目录假设；新增 §2.6 发布快照、§4.5 种子/更新/回退与 §8 对应步骤。
> 依据是 2026-12-12 的调研报告（`D:\DevScratch\MiniMax\dsh-xlink\pstack-research\pstack-research-2026-12-12.md`，不在仓库内）。本文只写设计与实施步骤，不含实现代码。
> 商店侧契约见 [skill-management.md](skill-management.md)；内置插件那条通道（本次不用）见 [builtin-plugins.md](builtin-plugins.md)。

## 1. 目标与范围

### 1.1 做什么

把 poteto 的 pstack 以「技能包」的形式接进 dsh-xlink 的技能商店；发布时随应用带一份 pstack 快照，用户更新 dsh-xlink 后无需手动安装，首次启动即可用（先 `/pstack-dsh`，再 `/poteto-mode`）。上游有更新时用户可选择更新到镜像仓最新版，或回退到应用内置快照。

具体交付四样：

1. 一个自建镜像仓，根目录就是 pstack 的内容，带 LICENSE，带版本记录。
2. 一条同步流水线，每天从 `cursor/plugins` 拉 `pstack/` 子树、裁剪、校验、提交。
3. 一份适配层（一个技能目录），把 pstack 正文里的 Cursor 名字映射到 dsh-xlink 上能用的东西。
4. 一份内置快照：发布构建把镜像仓的 tag 放进应用资源；壳在首次启动/应用升级时按商店包格式种进技能库；面板提供“更新到最新”和“回退到内置版本”。

> **授权留痕（2026-12-13 19:01）**：第 4 项（内置基础快照：种子、回退、发布打包、面板入口）是在 2026-12-13 拍板「方案 A：技能商店 + 自建镜像仓，仓库零改动」之后，由用户补充追加的授权。追加后壳侧改动面不再为零：多出内置种子/回退、资源管线与面板入口（见 2.6、4.5）。用户 2026-12-13 19:01 确认该追加。本文此前只写「用户要求…」，没有日期与来源，这里补齐。

### 1.2 不做什么

- 不改商店的取源/更新/物化逻辑。安装、更新、回退复用现有的包格式与三段式；只新增“内置快照种子/回退”这一层（见 4.5）。
- 不改 pstack 的技能正文。适配靠一份映射文档，不靠改写上游文件。
- 不做内置插件（方案 B）：不碰 `builtins.rs`、`upstream.rs`、`materialize.rs`；pstack 是技能，用商店的种子包，不用插件 provider/rank 600 兜底。
- 不带 Cursor 专属内容：`automations/benny/`（Cursor Automations）、`assets/logo.png`、`docs/guide/images/`。
- 不带 statechart 的 Lean 4 与 TLA+ 语料（`skills/statechart/scripts/lean/`、`skills/statechart/scripts/test/corpus/`）。
- 不解决 MiniMax 内核侧的适配。首次内置 seed 显式把 61 条技能的 `mcode_enabled` 置为 `false`（所有者 2026-12-13 拍板；手动用商店安装的同源包仍按商店默认跟随启用），需要时在面板用 MiniMax 总开关整包打开；本文不设计 MiniMax 形态。
- 不自动拉上游。用户点「检查更新」才更新，与 ponytail 的自动同步不同；应用升级自带的**内置快照**在用户没主动更新过时自动跟随（见 4.5）。

### 1.3 关键事实与约束

| 事实 | 出处 |
| --- | --- |
| pstack 无 npm 包、无 tag、无 release；版本只在 `plugin.json` 与 `.cursor-plugin/plugin.json`（0.15.51） | GitHub API `/releases`、`/tags` 返回空数组；npm 上的 `pstack` 是 26medias 的无关包 |
| pstack 无 hooks，只有技能、agent 定义、文档 | `pstack/` 子树 787 条里没有 hook 相关文件 |
| 商店的来源解析不支持仓库子路径 | `src-tauri/src/skills/manage.rs` 的 `parse_spec`（`SkillSpec` 只有 origin / source / pin / id / name / repo_url） |
| 商店扫描深度 3，目录含 `SKILL.md` 即技能并独占子树 | `manage.rs` 的 `SCAN_MAX_DEPTH = 3` 与 `walk_package` |
| 包内 frontmatter 重名整包拒绝；缺 `name`/`description` 或非 kebab-case 跳过并 warn | `manage.rs` 的 `scan_package_skills` |
| 商店对无 semver tag 的 git 源用 `git ls-remote <url> HEAD` 与本地 HEAD 短 hash 比对 | [skill-management.md](skill-management.md) 「更新提醒」 |
| 更新是 `.tmp-*` → `.new-*` → `.backup-*` 三段式替换，失败保留旧版与启用状态 | 同上 |
| Windows 上活动视图用 junction，链接失败降级为整树复制 | 同上 「安装流程」第 3 步 |
| 内核支持 `disable-model-invocation` 与 `user-invocable` 两个 frontmatter 字段 | 同上 「内核侧对接面」 |
| rank：项目级 100/200、壳活动视图 300、用户 dsh 400、用户 agents 500、bundled 600，小者胜 | 同上 |
| 应用资源随安装包分发；壳可读 Tauri `resource_dir`，内置插件资源管线是现成先例 | `tauri.conf.json` 的 `resources`；`scripts/prepare-builtin-plugins.mjs` |
| 应用版本可从 Tauri package info 取，用于判断“同一应用版本内卸载过” | `lib.rs` 启动段 |

## 2. 镜像仓设计

### 2.1 目录结构

镜像仓的根目录就是 pstack 的内容，**保持上游的相对布局**，因为 pstack 的技能正文用 `../../docs/...`、`../../README.md`、`../<name>/SKILL.md` 这类相对路径引用同伴。

```
pstack-mirror/                      # 镜像仓根 = 商店的「包根」
├── LICENSE                         # 上游 pstack/LICENSE（MIT，Copyright (c) 2026 Lauren Tan）
├── README.md                       # 上游 README + 顶部一段镜像说明
├── plugin.json                     # 上游清单，版本号来源
├── .cursor-plugin/plugin.json      # 上游清单，版本号来源
├── skills/                         # 上游 60 个技能目录 + 适配层 1 个
│   ├── poteto-mode/                #   SKILL.md + playbooks/ + references/ + scripts/ + worker.md
│   ├── poteto-help/                #   SKILL.md + references/
│   ├── principle-*/                #   24 条原则
│   ├── statechart/                 #   SKILL.md + references/ + scripts/（去掉 lean/ 与 test/corpus/）
│   ├── pstack-dsh/                 # 适配层（我们写，同步时不动）
│   │   ├── SKILL.md
│   │   └── references/
│   │       └── mapping.md          #   Cursor → dsh-xlink 映射表
│   └── …                           #   其余 33 个
├── agents/                         # 上游内容层（2 个 agent 定义）
│   ├── poteto-agent.md
│   └── comment-sicko.md
├── docs/                           # 上游内容层（12 个 md，不含 images/）
│   ├── guide/*.md
│   └── harness/claude-code.md
├── pstack-version.json             # 版本记录（同步脚本写）
├── pstack-manifest.json            # 技能清单与逐文件 sha256（同步脚本写）
└── .github/workflows/sync.yml      # 同步流水线
```

四块各管一摊：

- **上游内容层**（`skills/` 除 `pstack-dsh/`、`agents/`、`docs/`、`LICENSE`、`README.md`、两份 `plugin.json`）：每次同步整体重写，脚本不保留本地改动；`README.md` 正文来自上游，顶部镜像说明由脚本重新生成。
- **适配层**（`skills/pstack-dsh/`）：同步脚本永远不碰，冲突时人工处理。
- **元数据层**（`pstack-version.json`、`pstack-manifest.json`）：每次同步重写，内容不变时尤其不能只改 `syncedAt`。
- **仓库自身文件**（`.github/workflows/sync.yml`、`README.md` 顶部镜像说明）：脚本保留/生成，整树替换时漏掉会被删。

**为什么适配层要做成技能目录，而不是放在包根的 `adapter/`**：商店的物化单位是技能，活动视图里每个条目指向中央库里的技能目录，包根的 `adapter/` 不会进活动视图，也不会出现在技能目录里；模型只有知道绝对路径才读得到。放进 `skills/pstack-dsh/` 才能和 60 个技能一起被物化。

发布构建用的不是这个镜像仓的工作区，而是镜像仓某个 tag 的整棵树，原样放进应用资源 `resources/pstack/`；桌面壳只读这份快照。见 2.6/4.5。

### 2.2 同步流水线

五步，任何一步失败都不提交，镜像仓保持上一版。

```
取源 → 裁剪 → 生成清单 → 判据校验 → 提交
```

**第 1 步 取源。** 浅克隆上游到临时目录，只取 `pstack/` 子树：

```sh
git clone --depth 1 --filter=blob:none --sparse https://github.com/cursor/plugins.git .staging/upstream
git -C .staging/upstream sparse-checkout set pstack
```

记录两个 commit：`upstreamHead` = `cursor/plugins` 的 HEAD；`upstreamCommit` = 最近一次改动 `pstack/` 的提交（GitHub API `GET /repos/cursor/plugins/commits?path=pstack&per_page=1`；API 不可用时回退 HEAD，并在 `pstack-version.json` 记 `upstreamCommitSource: "head-fallback"`）。`upstreamCommit` 用于版本标识与 tag，`upstreamHead` 只用于排查。取 `pstack/plugin.json` 的 `version` 字段作为上游版本。

**第 2 步 裁剪。** 按 2.3 的规则把 `pstack/` 的内容、现有的 `skills/pstack-dsh/`（适配层原样）、`.github/workflows/sync.yml` 都拷进 `.staging/next/`；`README.md` 由“上游 README + 顶部镜像说明（`upstreamVersion`、`upstreamCommit`、来源）”生成，不直接拷上游原文。头部不要写 `upstreamHead`，否则 cursor/plugins 的无关提交会改变内容哈希。

**第 3 步 生成清单。** 先算内容树 `contentSha256`：只哈希上游内容层（`skills/` 除 `pstack-dsh/` 外、`agents/`、`docs/`、`LICENSE`、`README.md`、两份 `plugin.json`；README 只哈希上游正文，不哈希镜像头），不含适配层、元数据与 workflow；按相对路径 + 字节排序哈希。与 `pstack-version.json` 里的上一版 `contentSha256` 一致就退出 0：不写 `syncedAt`、不 commit、不打 tag，避免上游无关提交、甚至没有提交时每天空提交，把商店的“可更新”角标点亮。有变化才把两个文件写进 `.staging/next/`：

```json
// pstack-version.json
{
  "upstreamRepo": "https://github.com/cursor/plugins",
  "upstreamPath": "pstack",
  "upstreamVersion": "0.15.51",
  // 最近一次改动 pstack/ 的提交；API 不可用时回退 cursor/plugins HEAD
  "upstreamCommit": "aa9d1dfec8a1e0a24e6cd71fb4f85d8ce66e75cb",
  "upstreamCommitSource": "pstack-path",
  // cursor/plugins 的 HEAD，只用于排查；示例里与 upstreamCommit 同值，实际通常不同
  "upstreamHead": "aa9d1dfec8a1e0a24e6cd71fb4f85d8ce66e75cb",
  "upstreamCommitDate": "2026-12-04T02:00:21Z",
  "syncedAt": "2026-12-13T03:00:00Z",
  "fileCount": 246,
  "bytes": 1146435,
  // 上游内容层按相对路径 + 字节排序哈希；未变化时同步直接退出，不写 syncedAt、不提交
  "contentSha256": "…"
}
```

```json
// pstack-manifest.json（节选）
{
  "skills": [
    { "name": "poteto-mode", "path": "skills/poteto-mode", "sha256": "…", "bytes": 11238 }
  ],
  "excluded": ["assets/", "docs/guide/images/", "automations/", "skills/statechart/scripts/lean/", "skills/statechart/scripts/test/corpus/"]
}
```

**第 4 步 判据校验。** 全部通过才继续，任一条不过就退出非零。判据实现成独立脚本，`workflow_dispatch` 可只跑校验不提交；PR 上也跑同一份脚本：

| 判据 | 规则 | 对应商店行为 |
| --- | --- | --- |
| frontmatter | 每个 `skills/*/SKILL.md` 有 `name`（kebab-case）与非空 `description` | 商店跳过缺字段的技能，用户会看到「装了却少一条」 |
| 名称唯一 | 包内 `name` 不重复 | 商店整包拒绝安装 |
| 数量 | 技能目录数与 `pstack-manifest.json` 一致，且与上一版相比的增删改名逐条列出 | 商店更新时会拆链补链 |
| 根目录 | 根目录下的 `*.md` 只有 `README.md`，且它没有技能 frontmatter | 商店会把根目录带 frontmatter 的 `.md` 当成扁平技能 |
| 适配层 | `skills/pstack-dsh/SKILL.md` 存在，`name` 与 `pstack-dsh` 逐字相同 | 适配层丢了等于映射失效 |
| 许可 | `LICENSE` 存在且与上游 `pstack/LICENSE` 逐字相同 | 许可必须随包 |
| 禁用路径 | 不含 `assets/`、`docs/guide/images/`、`automations/`、`statechart/scripts/lean/`、`statechart/scripts/test/corpus/` | 体积与工具链 |
| 链接 | 树里没有符号链接 | 商店跳过符号链接，会造成重复计入或越界 |
| 体积 | 总字节 ≤ 1.5 MB，文件数 ≤ 400 | 超出说明上游加了新的大块，要人工看 |

**第 5 步 提交。** 校验通过后，用脚本做整树替换：删除工作区中不在 `.staging/next/` 的文件，再复制 next 的内容（跳过 `.git` 与 `.staging`）；CI 里可直接用 `rsync -a --delete --exclude .git --exclude .staging .staging/next/ ./`，然后删掉 `.staging`。CI 工作区是一次性的，不需要 `.new-*`/`.backup-*` 三段式；也不要留下 `.backup-*`——`git add -A` 会把它一起提交。然后 `git add -A && git commit`，打 tag `mirror/v<上游版本>-<upstreamCommit 前 7 位>`，`git push --atomic origin main refs/tags/<tag>`。workflow 需要 `permissions: contents: write` 并配 `git config user.name/email`；校验不通过就什么都不提交，只把失败原因写进 Actions 日志。

### 2.3 裁剪规则与体积

**带什么**（有证据）：`docs/` 与 `agents/` 都带。

- `skills/poteto-help/SKILL.md` 正文引用 `../../README.md`、`../../docs/guide/01-setup.md`、`../../docs/harness/claude-code.md`。
- `skills/poteto-mode/SKILL.md` 正文要求把 `poteto-agent` 的绝对路径写进每个子代理的 brief，也就是 `agents/poteto-agent.md` 要在。

**不带什么**（用户拍板 + Cursor 专属）：`assets/`、`docs/guide/images/`、`automations/`、`skills/statechart/scripts/lean/`、`skills/statechart/scripts/test/corpus/`。

**体积实算**（GitHub tree API，`pstack/` 共 643 个 blob、6,598,249 字节）：

| 档 | 排除内容 | 文件数 | 字节 |
| --- | --- | --- | --- |
| 上游原样 | 无 | 643 | 6,598,249 |
| T1（本次采用） | assets、guide/images、automations、statechart/scripts/lean、statechart/scripts/test/corpus | 246 | 1,146,435 |
| T2 | T1 + statechart/scripts/test 下的测试文件 | 约 240 | 822,935 |
| T3 | T2 + statechart/scripts 其余脚本 + poteto-mode/scripts | 约 230 | 547,155 |

T1 保留的 1.15 MB 里，statechart 的非 lean 脚本与测试约 463 KB，poteto-mode 的 watch-pr 脚本 136 KB，docs 的 12 个 md 89 KB，60 个 SKILL.md 合计 186 KB。**T1 不是报告里说的「约 0.5 MB」**，差异说明见第 9 节。

### 2.4 版本标识

pstack 没有 tag，所以版本标识是两段：

```
<上游 plugin.json 版本>-<upstreamCommit 前 7 位>
例：0.15.51-aa9d1df
```

- `upstreamCommit` 是最近一次改动 `pstack/` 的提交（见 2.2 第 1 步），不是 `cursor/plugins` 的 HEAD；后者另记 `upstreamHead`，只用于排查。
- 镜像仓 tag：`mirror/v0.15.51-aa9d1df`。
- `pstack-version.json` 记完整 sha、来源与提交时间；`upstreamCommitSource` 只允许 `pstack-path` / `head-fallback`。
- 商店面板上能看到的是 git 的 HEAD 短 hash（因为仓库无 semver tag），语义版本要去读 `pstack-version.json`。

**校验**：`upstreamCommit` 与 `upstreamHead` 都必须匹配 `^[0-9a-f]{40}$`，版本必须匹配 `^\d+\.\d+\.\d+$`；不匹配就拒绝写进任何文件。`upstreamCommitSource` 不是两个枚举值之一同样拒绝。版本标识会进 tag 名，不校验等于让远端决定我们写到哪里。

### 2.5 纪律落到具体机制

| 纪律 | 在镜像仓里的机制 | 在商店里的机制（已有） |
| --- | --- | --- |
| 上游内容与适配层分目录 | `skills/pstack-dsh/` 同步时不动；清单里单列 | 商店按技能物化，适配层是一个独立技能 |
| 先组装再替换 | `.staging/next/` 组装完整树（含适配层、workflow、README、元数据），校验通过才整树替换回工作区（CI 可用 `rsync --delete`，本地用跨平台文件操作）；CI 里不做 `.backup-*`（一次性 runner，备份只会被 `git add -A` 提交） | `.tmp-*` → `.new-*` → `.backup-*` 三段式 |
| 上游无变化不产生新版本 | 内容树 `contentSha256` 不变就退出，不写 `syncedAt`、不 commit、不打 tag | 商店 HEAD 没变就不会提示更新 |
| 保留至少两版 | git tag `mirror/v<版本>-<sha7>`，回滚 = `git revert` 到该 tag 再推 | 商店更新失败保留旧版与启用状态 |
| 24 小时节流 | Actions cron 每天一次（`0 3 * * *`），外加 `workflow_dispatch` 手动触发 | 商店不自动更新，用户点「检查更新」 |
| 失败只短退避，不吃每日额度 | 失败**不自动重试**、不提交、不改 tag；下一次 cron 照常跑 | 商店失败保留旧版，面板显示原因 |
| 版本标识进 tag 前必须校验 | sha 与版本正则，见 2.4 | 商店按自己的 id 规则落中央库 |
| 失败如实透出 | 脚本非零退出 + Actions 失败通知；`README.md` 顶部写当前上游版本与 commit | 商店把失败原因显示在面板 |

**与 ponytail 的差别要说清**：ponytail 的 24 小时节流与 30 分钟失败退避是在进程里用状态文件实现的（`upstream.rs` 的 `UpstreamState`、MCode 插件的 `state.json`）。镜像仓跑在 GitHub Actions 上，runner 是一次性的，状态不落盘，所以节流靠 cron 周期实现，退避靠「失败不自动重试」实现。这两条在效果上等价（一天最多打一次上游，失败不会当天反复重试），实现上不是同一套代码。

### 2.6 发布快照

发布构建从镜像仓取一个 tag（`mirror/v<版本>-<sha7>`），把 tag 的整棵树放进应用资源：

```text
src-tauri/resources/pstack/            # 生成物，不进 git
├── bundle-manifest.json               # mirrorUrl / mirrorTag / mirrorCommit / pstackVersion / pstackCommit / contentSha256 / fileCount
├── skills/ ...                        # 含 skills/pstack-dsh
├── agents/ docs/ LICENSE README.md plugin.json ...
└── pstack-version.json pstack-manifest.json
```

- `scripts/prepare-pstack-bundle.mjs`：按 `PSTACK_BUNDLE_TAG` 取 tag（或本地镜像 checkout），跑与镜像仓 CI 同一套校验，写资源目录与 manifest；`--check` 校验逐文件 sha256、tag 后缀与 `pstackCommit` 一致、`mirrorCommit` 形状、适配层存在。tag 确实指向 `mirrorCommit` 这件事由生成阶段在 checkout 上用 `git rev-parse <tag>` 核对；`--check` 不联网，不承担这条。
- `tauri.conf.json` 的 `resources` 加 `"resources/pstack": "pstack"`；发布构建缺 bundle 或 `--check` 失败就中止。
- 发布记录里写内置的 pstack 版本/commit；安装包增加约 1.15 MB；`LICENSE` 随包（MIT）。
- **两个环境变量分工不同，不要混用**：`PSTACK_BUNDLE_DIR` 只给打包脚本 `scripts/prepare-pstack-bundle.mjs` 用，指向本地镜像 checkout（与 `PSTACK_BUNDLE_TAG` 二选一）；`PSTACK_BUNDLE_ROOT` 只给 dev 壳运行时用，指向已含 `bundle-manifest.json` 的资源目录。壳不认 `PSTACK_BUNDLE_DIR`：显式传错会写 `store.warning` 并按 bundle 无效跳过 seed，不阻断启动。
- 发布 job 在镜像同步成功后取最新 tag；镜像仓 lag 时内置快照可能落后，面板更新会提示。

## 3. 适配层

### 3.1 边界

**不改 pstack 的技能正文。** 上游的 60 个 `SKILL.md` 一个字都不改。适配层是一个独立技能 `pstack-dsh`，它只做一件事：在模型要用 pstack 之前，告诉模型 Cursor 的名字在 dsh-xlink 上对应什么。

适配层随镜像包一起走：内置快照、商店更新、回退三份内容都包含 `skills/pstack-dsh`；不要单独维护第二份。

这条边界来自上游自己的先例：`docs/harness/claude-code.md` 就是一份映射表，Claude Code 装的是生成出来的同一份内容，靠映射表对齐，而不是改写技能。

### 3.2 适配技能的形态

```yaml
---
name: pstack-dsh
description: dsh-xlink 上运行任何 pstack 技能之前先读这份映射。Use before running /poteto-mode or any pstack skill in dsh-xlink, to map Cursor tool names, subagent fields, model slugs and paths onto what this workbench actually has.
---
```

正文结构照 `docs/harness/claude-code.md` 的四张表来写，开头一句约定：

> 本文件每个会话读一次；用户在新会话第一次用 pstack 前先打 `/pstack-dsh`。pstack 技能正文里出现的 Cursor 名字，按下面的表换成 dsh-xlink 上真实存在的东西。表里没有的字段，丢掉并说明一句，不要把工具 schema 不认的值传进去。

### 3.3 映射表

**工具**

| Cursor | dsh-xlink | 证据或状态 |
| --- | --- | --- |
| `Task`（起子代理） | `subagent`（`description` 必填，brief 放 `prompt`；继续对话用 `send_message`） | 当前工作台会话可用；子代理类型按普通子代理处理（见 7.1/7.3） |
| `AskQuestion` | `ask_user_question` | 当前工作台会话可用（见 7.2） |
| todolist 工具 | `todo_write`（`0.3.0-rc.1` 内核自带 `@deepseek-ai/dsh-tool-todo`，预设已启用）；确实不可用时再把清单写进回复并逐阶段更新 | 见 7.2；不要为 pstack 清单另起任务树 |
| 安装/管理插件（`/add-plugin`、Customize 侧栏 Plugins 页） | 不需要：pstack 已随应用内置种入技能库；换来源时才在面板「手动安装」填完整 URL（见 4.1） | 商店已装，按「已装」跳过并说明 |
| `/plugin marketplace add`、`/plugin install` | 没有对应命令：dsh-xlink 的技能商店没有 marketplace 概念 | 无对应命令，跳过并说明 |
| `Grep` / `Glob` | 优先用内核的 `grep` / `glob`；不可用时回退 shell `rg` | 当前会话有 `grep`/`glob` |
| 跑另一个 pstack 技能（`/name` 或「the **name** skill」） | `Read <活动视图>/<name>/SKILL.md` 并照做 | 照 claude-code.md 的做法；不要指望技能工具能直接调 pstack 技能 |
| 告诉用户敲命令 | 写 `/<name>`（本仓不加插件前缀） | dsh-xlink 的技能没有 `pstack:` 前缀 |

**子代理字段**

| Cursor | dsh-xlink | 说明 |
| --- | --- | --- |
| `subagent_type: generalPurpose` | 普通子代理 | 当前按“不支持自定义类型”处理（见 7.3） |
| `poteto-agent`、`comment-sicko` | 读 `<包根>/agents/<name>.md` 的正文，贴进子代理的 brief | 没有证据表明内核能注册自定义 agent，所以降级成「brief 里贴正文」 |
| `poteto-agent` 文件里的 `model:` 行 | 丢掉，不传 model | 那是 Cursor slug，传给内核会报错 |
| `readonly: true` | 内核没有只读子代理标志；在 brief 里写「不要改文件」，事后 `git status` 核一遍 | 见 7.3 |
| `environment: "cloud"` | 换成工作树隔离（branch / worktree），并在 brief 里写清检出哪个分支 | 壳侧有工作树概念 |
| `run_in_background: true` | 省略 | 子代理默认后台跑 |
| `resume` | 用 `send_message` 继续同一个子代理；上下文不够时新起一个并把上一轮结果贴进 brief | 子代理可续聊 |
| `file_attachments` | 在 brief 里列路径 | 没有附件对象，只能给路径 |

**模型**

| Cursor | dsh-xlink | 说明 |
| --- | --- | --- |
| `claude-<family>-<version>-<effort>[-fast]` | 省略 `model`，让它跑当前会话模型，并说明一句 | 内核不认 Cursor slug |
| `gemini-*` 等非 Claude slug | 省略 `model` | 同上 |
| `auto` / `inherit-parent` | 省略 `model` | 同上 |
| `~/.cursor/rules/pstack-models.mdc` | 没有对应物，按 3.4 处理 | 内核没有 always-apply 规则文件机制 |
| `/setup-pstack` 的角色模型配置 | 降级：不写任何规则文件，所有角色跟随当前会话模型 | 见 3.4 |

**路径**

| Cursor | dsh-xlink |
| --- | --- |
| `.cursor/skills/`、`~/.cursor/skills/` | 项目级 `<projectRoot>/.dsh/skills/`（rank 100）或 `<projectRoot>/.agents/skills/`（rank 200） |
| `../../docs/...`、`../../README.md` | `<包根>/docs/...`、`<包根>/README.md`（绝对路径，见 3.5） |
| `../<name>/SKILL.md` | `<活动视图>/<name>/SKILL.md`；活动视图里没有该条目时改读 `<包根>/skills/<name>/SKILL.md` |
| `https://github.com/cursor/plugins/blob/main/pstack/<path>` | 本地 `<包根>/<path>` 存在就读本地，不要去 fetch |
| `~/.cursor/projects/<slug>/agent-transcripts/` | 没有对应物，按 3.4 跳过 |

### 3.4 映射不到的项目怎么处理

统一规则：**在回复里写一行 `Skipped in dsh-xlink: <这一步>. <原因>.`，然后继续下一步；不要停下来问、不要重试。** 后面的步骤需要这一步的产物（一个 URL、一把 key）时，留占位符并在那行里点名。

具体清单：

| 项目 | 处置 |
| --- | --- |
| `/setup-pstack` 写 `~/.cursor/rules/pstack-models.mdc` | 不写文件。回复里说明「dsh-xlink 没有 always-apply 规则文件，pstack 的角色模型全部跟随当前会话模型」，其余步骤（预算、角色确认）照做但只用于展示 |
| Cursor Automations、`api2.cursor.sh/automations`、routine、`SendToUser` | 跳过并说明 |
| Bugbot | 跳过并说明；PR 上的普通 review 线程照常处理 |
| Cursor cloud agents | `environment: "cloud"` 按工作树处理；需要云端看板或它自己机器的步骤跳过 |
| 内置 PR 工具 | 用 `gh` 命令，这不是跳过，不写那一行 |
| `cursor-team-kit` 的 `/deslop`、`control-ui`、`control-cli` | 跳过并说明（那是另一个插件，不在 pstack 里） |
| transcript 挖掘（`automate-me`、`recall`、`show-me-your-work` 读 `agent-transcripts/`） | 跳过并说明；这三处都明确要求只读本工作区的 transcript，没有对应目录就不猜 |
| custom mode（Option/Alt+Enter 常驻） | 没有对应物。说明「pstack 在 dsh-xlink 上不能常驻，需要时重新打 `/poteto-mode`」 |
| `/loop`（按间隔重跑某条指令） | 没有对应物：用 `todo_write` 逐阶段推进并在回复里报进度，跳过并说明 |
| `/create-skill`（Cursor 生成技能骨架） | 没有对应命令：直接写 `<活动视图>/<name>/SKILL.md`，或用面板新建技能，跳过并说明 |
| Cursor Plan Mode（`Shift+Tab` 计划模式） | 没有对应物：把计划写进回复 / `todo_write`，用户确认后再动手，跳过并说明 |

### 3.5 包根路径怎么告诉模型

pstack 正文里的 `../../docs/...` 依赖「物理路径解析」：活动视图条目是 junction，操作系统按组件解析时，`..` 落在链接目标的父目录上，所以 `<活动视图>/poteto-help/../../docs/guide/01-setup.md` 实际解析到 `<包根>/docs/guide/01-setup.md`。但这依赖两件事：链接模式（复制模式下 `../../` 直接断），以及工具不做词法路径拼接（`path.join` 会先把 `..` 算掉）。两条都要验证，见 7.4；适配层不依赖它，所以不阻塞。

> **2026-12-13 实测更正（Windows / Node 26）**：上面的「junction 物理解析」假设在 Windows 上**不成立**。Win32 路径处理会先按链接所在路径词法折叠 `..`，从活动视图出发的 `../../docs/...` 与 `path.join` 版本都返回 `ENOENT`；只有从中央库包根的物理路径读才成功。原始输出见 7.4。结论不变但理由更强：适配层**必须**给绝对包根路径，任何 `../../` 依赖都不能当成可用能力。

所以适配层**不依赖相对路径**，直接给绝对路径。包根不能按 spec 形式写死：简写安装是 `<owner>__pstack-mirror`，URL 安装是 `github.com__<owner>__pstack-mirror`；统一用 URL 后实际是后者。给模型两条定位命令（Windows，pwsh）：

```powershell
# 优先：按包名找中央库目录（两种 spec 形式都能命中；正常只有一个，多个说明混用了 spec 形式）
Get-ChildItem "$env:USERPROFILE\.dsh-xlink\skills\packages" -Directory -Filter '*__pstack-mirror' |
  Select-Object -ExpandProperty FullName

# 备选：从活动视图条目的 junction 目标向上两级；复制模式下 Target 为空，退回上面一条
(Get-Item "$env:USERPROFILE\.dsh-xlink\skills\active\poteto-mode").Target
```

默认 `DSH_XLINK_HOME = ~/.dsh-xlink`，但内核进程只保证注入 `DSH_HOME` 等变量，`DSH_XLINK_HOME` 不一定在模型侧 shell 里；命令用 `$env:USERPROFILE\.dsh-xlink` 兜底，用户确实重定向了再替换。macOS/Linux 对应 `~/.dsh-xlink/skills/packages/*__pstack-mirror`。

内置快照种出的包与 URL 安装是同一个 id/source；上面的包根定位命令同样适用。

### 3.6 中文覆盖层（zh-CN）

内置 pstack 面向中文用户，但上游镜像只有英文版。适配层之外再加一层**中文覆盖层**，与 ponytail 的 `i18n/zh-CN/` 同一做法：

- 仓库资源 `src-tauri/resources/pstack-i18n/zh-CN/` 放 60 条英文技能的 `SKILL.md` 及配套提示文件（`playbooks/`、`references/`、`worker.md`、`agents/`，共 90 个 Markdown）的中文译本与 `manifest.json`（逐文件记录译文依据的上游原文 sha256）。
- 壳在启动 seed 之后、以及每次技能命令结束后，把译本覆盖进中央库里已安装的 pstack 包（`skills/packages/github.com__July-X__pstack-mirror/`）。不修改内置快照与镜像仓里的上游原文。
- `/` 菜单的 description 与会话注入的 `<skill_content>` 读的是同一份文件，所以覆盖文件一处即同时变中文；复制模式的活动根条目随后由 `reconcile` 按新内容修复，链接模式即时生效。
- 指纹判定：当前文件等于译本 → 不动；等于 manifest 记的上游原文 → 覆盖；等于上次写下的译本（中文层更新）→ 重写；都不是（上游更新或目录被重物化）→ 仍用现有中文译文覆盖并标记陈旧，保证技能更新后中文不丢，等中文层按新上游更新 manifest 后补上新内容。
- 不翻译 `docs/`（人类阅读的指南与 README）、`statechart/scripts/test/` 测试语料与 `pstack-dsh/`（适配层本来就是中文）；未列入 `manifest.json` 的文件保持上游原文。
- 资源目录 `resources/pstack-i18n` 在 `tauri.conf.json` 的 `resources` 登记；dev 可用 `PSTACK_I18N_ROOT` 指向中文层目录。维护时改完译本执行 `node scripts/prepare-pstack-i18n.mjs` 重算清单（上游快照需已由 `npm run prep:pstack` 生成）。

## 4. 商店侧接入

### 4.1 安装 spec 与中央库 id

**统一用完整 URL 安装，不要用 `owner/repo` 简写。** 两条分支算出的中央库 id 不同：

| 输入 | 中央库 id | 出处 |
| --- | --- | --- |
| `<MIRROR_OWNER>/pstack-mirror` | `<MIRROR_OWNER>__pstack-mirror` | `manage.rs` 简写分支 `id_for_name(s)`；**不推荐**：更新时 `source` 会被重新解析成 URL，id 变成下一行，第二次落另一个中央库目录 |
| `https://github.com/<MIRROR_OWNER>/pstack-mirror` | `github.com__<MIRROR_OWNER>__pstack-mirror` | `parse_spec` 的 URL 分支 `id_for_name(repo_id_base(url))`；**推荐**：更新前后 id 一致，且 `#tag` 只在这个分支生效 |

同一个包用两种写法在默认情况下不会静默装两遍：第二次安装会先建第二个中央库目录，再因活动视图同名冲突回滚；只有第一个包全部停用时才可能装成两份。仍然不要混用；文档、README、适配层里一律写完整 URL。

包根路径因此不是固定的：URL 安装是 `<DSH_XLINK_HOME>/skills/packages/github.com__<MIRROR_OWNER>__pstack-mirror/`；用 3.5 的定位命令，不要写死。

内置快照的种子固定用 URL 形式（见 4.5），所以用户手动恢复/更新时也必须写完整 URL，才能落在同一个 item 上。

### 4.2 用户操作流程

内置快照在启动时种入；前置条件只有一条：活动视图里没有同名冲突（pstack 的 `how`、`why`、`tdd`、`recall` 等是通用名；商店跨包同名是整包安装失败）。有冲突时 seed 跳过并写 warning，先处理冲突再重启。

1. 更新 dsh-xlink 并启动；壳在技能库种入内置快照（离线），面板出现 pstack 包，61 条技能默认 `enabled = true`、`mcode_enabled = false`。
2. **启用范围是包级总开关**（2026-12-13 所有者要求）：pstack 这一行只渲染「全部 61 项技能」+ DeepSeek / MiniMax 两枚总开关，不枚举 61 条逐项开关。开启 = 全包启用，关闭 = 全包禁用；**主动关闭会先弹确认框**（说明即时生效、文件仍留在中央技能库、随时可重新开启），取消则不调后端。其他社区技能包仍是逐技能开关，行为不变。
3. 工作台 `/` 菜单里出现 `/poteto-mode`、`/poteto-help`、`/setup-pstack`、`/pstack-dsh` 等命令。新会话第一次用 pstack 前先打 `/pstack-dsh`（适配层不会自动注入，见 4.4），再打 `/poteto-mode`。
4. 上游更新时，面板点「检查更新」：商店比镜像仓 HEAD；有更新点「更新」，三段式替换并保留当前的启用状态（整包开/关与 MiniMax 总开关）。
5. 想回退时，包行点「回退到内置版本」，确认后覆盖当前更新版，保留当前的启用状态；之后仍可再点更新。
6. 需要手动恢复/换来源时，才用「手动安装」填完整 URL；不要用简写。
7. 停用整包（总开关）时，商店从活动视图摘掉全部条目，中央库保留；再开启时重建全部链接。历史上被逐项关过的包可能显示「部分启用（X/61）」，打开总开关会一次补齐。

应用升级时，如果用户没有主动更新过（`installed_version == 上次内置种子版本`）且没有钉版，壳会用新应用的内置快照重种；用户更新过就不覆盖。规则见 4.5。

> MiniMax：首次内置 seed 把 61 条技能的 `mcode_enabled` 显式置为 `false`（升级重种与回退只保留用户已有开关，不改回默认值），在面板用 MiniMax 总开关整包打开才会同步给 MiniMax；本文不含 MiniMax 适配。

### 4.3 60 条技能与 `/poteto-mode` 的呈现

- 内核只发现活动根下**直接一层**，所以 61 个条目各占一个，名字取 frontmatter 的 `name`。
- `/poteto-mode` 在 `/` 菜单里是一个普通技能命令，本仓不加 `pstack:` 前缀。
- `poteto-mode` 被调用后，它的正文要求模型把 playbook 的步骤抄进 todo，再按步骤路由到其他技能。路由方式是读 `<活动视图>/<name>/SKILL.md`，不是靠模型自动挑技能。
- `poteto-mode` 正文要求把 `poteto-agent` 的绝对路径写进每个子代理的 kickoff，这个路径在适配层里改成 `<包根>/agents/poteto-agent.md`。

### 4.4 `disable-model-invocation` 的实际效果

上游 60 个技能里 59 个带 `disable-model-invocation: true`（例外是 `setup-pstack`），内核认这个字段（[skill-management.md](skill-management.md) 「内核侧对接面」）。效果是：

- 模型**不会**自己挑这些技能，只有用户显式打 `/<name>` 或被 `poteto-mode` 路由时才进上下文。
- 按当前内核（0.3.0-rc.1）的调用策略，`disable-model-invocation: true` 的技能**不进**模型目录，所以 59 条描述不会占固定上下文；占模型上下文的只有 `pstack-dsh` 和例外 `setup-pstack`。用户 `/` 菜单仍有 61 条，这是菜单长度问题，不是上下文问题；换内核版本要复核。见 7.6。
- `pstack-dsh` 适配技能建议**不**带 `disable-model-invocation`（允许模型调用），description 写明「运行任何 pstack 技能之前先读」。但**不要依赖模型自己想起来**：新会话第一次用 pstack 前先打一次 `/pstack-dsh`，见 4.2 第 2 步。

### 4.5 内置快照的种子、更新与回退

**为什么用“商店种子包”，不用内置插件（方案 B）**：pstack 的物化单位是技能。内置插件要自己注册 skill provider、以 rank 600 始终兜底；商店里逐技能停用后，内置层还会把同名技能重新暴露出来，per-skill 开关就失效了。种子包就是一个普通商店包：逐技能开关、更新、回退都在一处，取源/物化/三段式全部复用。

**随包资源。** 见 2.6：`resources/pstack/` 是镜像仓一个 tag 的整棵树，另有 `bundle-manifest.json`。发布构建缺 bundle 或 `--check` 失败就中止。

**种子的数据形态。** 种子不是新来源类型，而是一次“用本地内容创建/刷新一个普通 git 包”：

- item id/source 用镜像仓 URL 的 URL 分支（`parse_spec`），保证与用户手动 URL 安装、后续更新是同一个包；不要用简写。
- item：origin `git`、source = `mirrorUrl`、repo_url = `mirrorUrl`、installed_version = `mirrorCommit` 前 7 位、pinned = false、mode = link、skills = 扫描结果、materialized_sha256 = 指纹。`pstackCommit` 只用于显示/版本说明，不能拿来当商店版本——商店更新比的是镜像仓 HEAD。
- 中央库内容来自 bundle 复制（`.tmp-*` → 校验 → 发布），不联网；复制时排除 `bundle-manifest.json`（应用侧元数据，不是镜像包内容）。`.dsh-source.json` 写 git/source URL/version，后续 updater 正常接管。
- **首次 seed 的默认开关**：61 条技能一律 `enabled = true`、`mcode_enabled = false`（所有者 2026-12-13 拍板）。升级自动重种与回退只保留用户已有的 `enabled` / `mcode_enabled`，不按默认值覆盖用户改过的开关。
- **bundle 根从哪来**：打包脚本读 `PSTACK_BUNDLE_TAG`（或 `PSTACK_BUNDLE_DIR`）产出资源；壳运行时读 Tauri `resource_dir`，dev 用 `PSTACK_BUNDLE_ROOT` 覆盖。两者不可互换，见 2.6。
- 种子状态 `<DSH_XLINK_HOME>/skills/packages/pstack-bundle.json`：`{ packageId, appVersion, seedVersion, seededAt }`；`seedVersion` 是 `mirrorCommit` 的短 hash（不是 `pstackCommit`）。写路径拿商店锁；失败只写 `store.warning`，不覆盖现有 item。

**启动规则**（建窗前；先跑 `skills::reconcile` 清理孤儿，再 seed；seed 失败不影响 reconcile 结果）：

1. 读 bundle manifest 与 bundle 内 `pstack-version.json`；校验 `contentSha256`/文件清单；不通过就跳过并告警。
2. 读 store + seed 状态：
   - **没有 item**：若 `seedState.packageId == id` 且 `seedState.appVersion == 当前 appVersion`，说明用户在这个版本里卸载过，**不重种**；否则 seed。seed 前检查活动视图同名条目，有冲突就跳过并写 warning（不覆盖用户技能）。
   - **有 item**：只认 `item.id == 目标 id`（URL 形式，含/不含 `.git` 都是同一 id）且 `origin == git`；其他 id/来源不碰。
     - `installed_version == seedState.seedVersion`、`pinned == false`、`bundle.mirrorCommit 前 7 位 != seedState.seedVersion` → 用新 bundle 重种；保留逐技能 `enabled`/`mcode_enabled`。
     - 其他情况（用户已更新、钉版、id 不同）→ 不动用户内容；只写 `seedState`（`packageId`、`appVersion=current`），`seedVersion` 不变。
3. seed/重种/回退走与 `update` 相同的增删链（新增补链、消失拆链）；成功写 item、物化、写 state（`packageId`, `appVersion=current`, `seedVersion=bundle.mirrorCommit 前 7 位`）；失败回滚，旧 item 与活动视图不变。
4. 同一 app 版本反复启动不重复 seed；seed 幂等。
5. **旧告警随成功一起消失**：内置快照自己写的 `store.warning` 统一带前缀 `内置 pstack：`；真正种入成功或回退成功后，壳只清这个前缀的告警，其它来源（商店更新改名保留用户文件等）的 warning 原样保留。

**更新。** 面板「检查更新」用现有 `check_updates`：无 semver tag 的 git 源比镜像仓 HEAD；种子 item 的 `installed_version` 是内置 commit，所以内置快照就是基线。

- 更新走现有 `skill_update`：取镜像仓、重扫、增删链、保留启用状态；成功后 item.version != seedVersion，应用升级不会再覆盖用户的选择。
- 远程 HEAD 等于内置 `mirrorCommit` 短 hash 时不显示更新；内置快照过期才显示。

**回退。** 包行显示 `builtin_version`（来自 bundle manifest）和「回退到内置版本」动作（`installed_version != builtin commit` 时显示）：

- `skill_rollback_builtin(id)`：只接受内置包 id；读 bundle，按种子同样的本地发布流程覆盖中央库（`.new-*`/`.backup-*` 三段式，失败恢复旧版），保留当前启用状态（含 `mcode_enabled`），`pinned = false`，`latest_version` 清空；进度说明“已回退到内置 <version>”。
- 回退不联网；旧更新版可由「更新」重新拉回；确认框写明会替换当前更新版、保留技能开关。
- 回退后 `seedState.seedVersion = bundle.mirrorCommit 前 7 位`，未来应用升级的自动跟随重新成立。

**包级总开关（2026-12-13 所有者要求）。** pstack 在面板上的启用范围是**一个整包开关**，不枚举 61 条子技能：

- 后端判据 `SkillRow.package_toggle = builtin::is_package_toggle_id(item.id)`：只有镜像包（内置 seed 或手动完整 URL 安装，两者同一 id）为 `true`；其它社区包仍逐技能呈现，行为不变。
- 开启 = `skill_set_package_enabled(id, true)`：在商店锁内把全部技能重新物化，**任何一条中途失败（如同名冲突）都逆序撤回本次新物化的条目、不写 store**，不会出现半包启用。关闭 = 同一命令 `false`，全部摘链、中央库保留。
- MiniMax 走 `skill_set_package_mcode_enabled`：整包统一 `Some(true/false)`，一个锁一次写盘，不碰活动视图。
- **主动关闭先确认**：面板弹确认框说明「即时生效、文件仍在中央技能库、随时可重新开启」；取消不调后端。MiniMax 总开关同理，写明「不影响 DeepSeek 侧」。开启无需确认。
- 升级重种与回退沿用整包态：既有全部技能停用时，新出现的技能继承 `enabled = false`；既有 `mcode_enabled` 统一为 `Some(true/false)` 时，新增技能继承该值。
- 历史混合态（老版本逐项关过）显示「部分启用（X/61）」，打开总开关一次补齐。

**迁移与冲突。**

- 之前手动用完整 URL 装过镜像包的：item 已存在且 id 相同，seed 不覆盖；回退按钮直接可用。
- 用简写装过的：id 不同，seed 目标 id 不存在；活动视图同名冲突 → seed 跳过并写 warning，文档/面板提示先卸载简写包、用 URL 重装。
- 用户卸载：同一 app 版本不重种；下次应用升级若 item 仍不存在则重种（内置属性）；不想恢复的用户需在升级后再次卸载（本次不做“永不再种”偏好）。

**壳侧改动面**（不是零改动）：

- `src-tauri/src/skills/`：新增 `builtin.rs`（或 manage 内）做 bundle 校验、seed 状态机、seed/回退；抽共用的“发布暂存包 + 物化 + 写 store”。
- `commands.rs`：`skill_rollback_builtin`；`SkillRow.builtin_version`。
- `lib.rs`：启动时用 app 资源/版本调 `skills::builtin::ensure_seeded()`（在 `reconcile` 之后、建窗前）。
- `ui/src/skills/`：回退按钮、内置版本 chip、确认框。
- 发布：`tauri.conf.json` 的 `resources`；`scripts/prepare-pstack-bundle.mjs`；release job；LICENSE/第三方声明。
- 不碰内置插件通道（`builtins.rs`/`upstream.rs`/`materialize.rs`）。

## 5. 更新判据与回归

### 5.1 与商店的版本判据对接

商店对 git 源有三种判据（[skill-management.md](skill-management.md) 「更新提醒」）：npm 看 `dist-tags.latest`；git 有 semver tag 看 `git ls-remote --tags`；**无 semver tag 时用 `git ls-remote <url> HEAD` 与本地 HEAD 短 hash 按前缀比较**。

镜像仓不打 semver tag（上游没有 tag，镜像仓自己造 semver tag 会让商店走第二条判据，语义反而更乱），所以走第三条：只有镜像仓 main 上有新 commit（即 pstack 内容变化）时，商店才提示可更新；无关提交不会产生新 commit。语义版本放在 `pstack-version.json` 里，由适配层或 README 告诉用户怎么读。

内置种子 item 的 `installed_version` 是内置快照的 `mirrorCommit` 短 hash；它与镜像仓 HEAD 的比对就是更新判据。用户更新后 `installed_version` 变化，应用升级不再覆盖（见 4.5）。

**安装时钉版本**：`#tag` 只在**完整 URL** 分支生效，所以写 `https://github.com/<MIRROR_OWNER>/pstack-mirror#mirror/v0.15.51-aa9d1df`；简写形式不支持 `#tag`（会把 `#` 拼进 id 和 source）。40 位 commit sha 也已支持（同一分支，`shallow_clone_commit`），见 7.5。**pinned 包不参与更新**：`check_updates` 对 pinned 只比 semver tag，更新动作也会直接拒绝“已锁定版本，如需升级请卸载后重新安装”。不需要复现时不要用 pin。

### 5.2 上游更新后怎么证明没把本地集成打坏

每次镜像仓同步提交后跑一遍回归，全部通过才算这次同步有效：

| 检查 | 怎么查 | 红了说明什么 |
| --- | --- | --- |
| 技能集合 | `pstack-manifest.json` 的技能名集合与上一版 diff，逐条列出新增、消失、改名 | 上游改了技能名或删了技能，商店更新时会拆链 |
| frontmatter | 每个 `SKILL.md` 的 `name` 与目录名一致、kebab-case、`description` 非空 | 商店会跳过这些技能，用户看到少条目 |
| 重名 | 包内 `name` 唯一 | 商店整包拒绝安装 |
| 适配层 | 同步前后 `skills/pstack-dsh/` 逐字节相同（脚本不碰；不要和“上一版”比，正常修改 mapping 会被误判） | 同步脚本误删/改动了适配层 |
| 相对引用 | `poteto-help`、`poteto-mode` 正文里出现的 `../../`、`../` 目标在镜像仓里都存在 | 上游改了目录结构，映射表要跟着改 |
| 映射表覆盖 | 正文里出现的 Cursor 独有 token（`AskQuestion`、`subagent_type`、`run_in_background`、`environment: "cloud"`、`.cursor/`、`agent-transcripts`、`cursor-team-kit`；用词边界匹配，不用 `Task`/`environment:` 这类通用词）在 `mapping.md` 里都有对应行 | 上游引入了新的 Cursor 概念，适配层漏了 |
| 体积 | 文件数与字节数在预算内 | 上游加了大块内容 |

**内置交付的回归**（每个应用版本至少一次）：

1. 空技能库启动 → 内置包出现、61 条、离线可用；再次启动不重复 seed。
2. 用户没更新过，升级应用且内置快照变新 → 自动重种，逐技能开关保留。
3. 用户点过更新 → 升级应用不覆盖；回退按钮回到内置版本，开关保留，更新按钮再次出现。
4. 用户卸载 → 同版本不重种；应用升级若 item 仍不存在则重种（见 4.5）。
5. 活动视图有同名技能 → seed 跳过并 warning，不覆盖用户技能。

**反向变异**（必做，否则上面这些绿灯可能只是判据没牙齿）：在镜像仓的一个分支上故意造三种坏情况各一次，确认校验脚本会红（商店只查 frontmatter/重名，许可/链接/体积只有镜像仓 CI 查）：

1. 把某个 `SKILL.md` 的 `description` 删掉。
2. 把两个技能的 `name` 改成一样。
3. 删掉 `LICENSE`。

三种都要真的红一次，再把分支删掉。不要只靠 cron：workflow 提供 `workflow_dispatch` 的 validate-only 入口（或在 PR 上跑同一份脚本），造完坏情况手动触发一次。

**实机回归**（每次大版本同步后做一次）：装到隔离实例，工作台里打 `/pstack-dsh` 再打 `/poteto-mode`，确认模型没有去调 Cursor 专有工具名、缺能力时按一行说明跳过。

## 6. 风险与回滚

| 风险 | 表现 | 对策 | 回滚 |
| --- | --- | --- | --- |
| 上游删技能 | 商店更新后活动视图少一条，进度里列出被拆的条目 | 同步 commit message 里列增删；适配层不引用具体技能名 | `git revert` 镜像仓到上一个 tag，商店再更新一次 |
| 上游改技能名 | 旧名字的条目被拆，新名字补链 | 同步时逐条列出改名，人工确认是否要写别名说明 | 同上 |
| 上游改目录结构（`../../` 目标挪位） | 技能正文里的相对引用落空 | 5.2 的「相对引用」检查会红 | 改 `mapping.md`，不改上游 |
| 撞名（与其它商店包） | 活动视图只能有一个同名条目；安装或 seed 到冲突项时整包回滚/跳过，错误提示里的“移走冲突文件”按钮可能不存在（冲突列表只遍历已安装包） | 安装前核一遍 `skills/active/`；pstack 的 `how`、`why`、`bro`、`teach`、`tdd`、`recall`、`reflect`、`swarm`、`architect`、`arena`、`correct`、`sharpen`、`unslop`、`technical-writing` 都是通用名；先把旧包的同名技能在面板停掉再装；seed 遇冲突跳过并 warning | 停掉旧包同名技能后重装/重启 |
| 撞名（项目/用户级技能） | 内核按 rank 决定：项目级 100/200 会盖住活动视图 300；用户 500 与 bundled 600 被 300 盖住 | 安装前核一遍；面板的 shadow 提示会列出被盖住的同名文件 | 在面板用 DeepSeek 总开关停用 pstack，或移走项目级技能 |
| 内置种子覆盖用户更新 | 应用升级把用户更新过的 pstack 换回内置旧版 | seed 只在 `installed_version == 上次 seedVersion` 且未 pin 时跟随；用户更新/钉版不碰 | 从镜像仓再更新 |
| seed 失败/存储损坏 | 首次启动没有 pstack，或半包 | seed 走商店三段式、失败回滚；读不到 store 不按空清单处理，写 warning；下次启动重试 | 清残留后重启，或手动 URL 安装 |
| 用户卸载后被升级种回 | 用户不想再要 pstack | 同一 app 版本不重种；升级后按内置属性重种（本次不做“永不再种”偏好） | 再卸载 |
| 回退覆盖更新版 | 用户点回退后当前更新版被替换 | 确认框写明；三段式备份，失败恢复；当前启用状态（含 MiniMax 开关）保留；更新可重拉 | 再点更新 |
| 内置快照过期/包体积 | 应用很旧，内置落后于镜像仓；安装包 +1.15MB | 面板更新提示；发布记录写内置版本；体积/许可检查 | 更新应用或点更新 |
| 镜像仓回退/内置比远端新 | 无 tag 的 hash 判据没有时间序，面板可能提示“更新”到更旧的 HEAD | 镜像仓只前进；发布取最新 tag；回退镜像仓需同时发版/说明 | 不点更新或重新发版 |
| 面板关停导致兄弟路径断链 | `poteto-mode` 的 `../<name>/SKILL.md` 指向活动视图，关掉某技能后读不到 | 适配层写明：活动视图里没有该条目时改读 `<包根>/skills/<name>/SKILL.md`（中央库保留全量） | 重新启用该技能 |
| 相对引用（`../../docs/...`） | 链接与复制两种模式在 Windows 上都**不**成立：Win32 按链接所在路径词法折叠 `..`，见 7.4 实测 | 适配层一律给绝对包根路径，不依赖 `../../` | 无需回滚（正文不用改） |
| 复制模式（链接失败降级） | `../../docs/...` 同样解析不到包根 | 同上：绝对路径 | 无需回滚 |
| 许可 | MIT，要求保留版权与许可声明 | 镜像仓根、内置快照与安装包都带 `LICENSE`，README/发布说明写出处与上游 commit；`cursor-team-kit` 不打包 | 无 |
| 体积/菜单 | T1 约 1.15 MB；`/` 菜单多 61 条用户命令（模型目录只多 2 条描述） | 体积预算 1.5 MB；菜单过长时可在面板用 DeepSeek 总开关整包停用 | 在面板用 DeepSeek 总开关整包关停 |
| MiniMax | 内置 seed 已把 `mcode_enabled` 置为 `false`；用户手动打开后 MiniMax 侧会读到原始 Cursor 内容（无映射） | 默认关闭；需要时在面板用 MiniMax 总开关整包打开 mcode；本文不设计 MiniMax 适配 | 在面板用 MiniMax 总开关整包关掉 mcode |
| 第三方指令/脚本 | 内置快照在首次启动/升级时自动种入 60 条技能正文；statechart/watch-pr 等脚本可能被 agent 执行；应用安装包即信任边界 | 只从固定镜像仓 tag 打包；发布时审查 bundle；README/发布说明写出处；不要把 cursor-team-kit 打进包 | 卸载技能包 |
| 与 ponytail 同时启用 | 两套「少写代码」规则叠加，ponytail 会话开始注入规则集，pstack 被调用时注入原则 | 由用户决定是否同时开；设计上不互斥 | 关掉其中一个 |

## 7. 待验证项、已确认事实与验证方法

每一项写清读哪个文件或跑什么命令。验证在隔离实例上做，不动用户的 release 实例。

### 7.1 内核的子代理工具名

- **要回答**：pstack 正文里的 `Task` 在 dsh-xlink 上叫什么。
- **怎么验**：在工作台里让模型列出它当前可用的工具名；或只读已安装内核树里的 `node_modules/@deepseek-ai/dsh-*/`（不改内核目录），找工具注册表。
- **已确认（当前工作台）**：`subagent`（brief 放 `prompt`，`description` 必填）；继续对话用 `send_message`。换 preset/内核版本要复核。

### 7.2 `AskQuestion` 与 todolist 的对应物

- **要回答**：有没有结构化提问工具、有没有 todo 工具。
- **已确认（当前工作台）**：有 `ask_user_question`；`0.3.0-rc.1` 内核自带 `@deepseek-ai/dsh-tool-todo`（`todo_write`）且预设已启用，所以优先用 `todo_write` 维护 pstack 清单；若某次会话里该工具确实不可用，再把清单写进回复并逐阶段更新。

### 7.3 内核是否支持自定义子代理类型与只读子代理

- **要回答**：`pstack/agents/*.md` 能不能注册成子代理类型；`readonly: true` 有没有对应物。
- **怎么验**：在已安装内核的 `node_modules/@deepseek-ai/` 里搜 `subagent_type`、`customAgent`（壳的 `src-tauri/src` 不是内核，别只搜那里）；再到工作台里让模型尝试起一个名为 `poteto-agent` 的子代理，看是报错还是被忽略。
- **设计默认值**：按「不支持」处理，降级成 brief 里贴正文。

### 7.4 技能目录里的 `references/`、`scripts/` 是否可达，以及 `../../` 的解析

- **要回答**：模型能不能读到技能目录下的 `references/`、`scripts/`、`playbooks/`；`../../` 在 junction 下是否物理解析。
- **已知**：商店物化的是整个技能目录（link 或 copy），文件一定在；第 1 步只是实机确认一次。
- **怎么验**：
  1. 装上镜像仓后，用 shell 工具列 `<活动视图>/poteto-mode/`，确认 `playbooks/`、`references/`、`scripts/`、`worker.md` 都在。
  2. 跑 `node -e "console.log(require('fs').readFileSync('<活动视图>/poteto-help/../../docs/guide/01-setup.md','utf8').length)"`。能读到说明物理解析成立。
  3. 同一路径用 `path.join` 词法拼接再读，预期失败。这两条的差异就是适配层必须给绝对路径的理由。
  4. 把某个活动视图条目手工换成复制副本，重跑第 2 步，确认复制模式下 `../../` 失效。
- **设计默认值**：一律用绝对包根路径，不依赖 `../../`。
- **2026-12-13 隔离实例实测（Windows 11 / Node 26.12 / 活动视图 junction）**：
  1. 文件可达：`<活动视图>/poteto-mode/` 下 `playbooks/`、`references/`、`scripts/`、`worker.md` 全部在，61 条技能逐条列出。
  2. `fs.readFileSync('<活动视图>/poteto-help/../../docs/guide/01-setup.md')` → **`ENOENT`**（设计原预期成功，实测失败）。
  3. `fs.readFileSync(path.join('<活动视图>/poteto-help', '../../docs/guide/01-setup.md'))` → `ENOENT`（符合预期）。
  4. 把 `poteto-help` 复制到活动视图外的副本再按 2 读 → `ENOENT`（符合预期）。
  5. 对照组：从中央库物理路径 `<包根>/skills/poteto-help/../../docs/guide/01-setup.md` 读 → 5601 B 成功；`<活动视图>/poteto-help/../poteto-mode/SKILL.md` 也成功（相邻技能）。说明 `..` 的基准是链接所在路径而非目标目录，`../../` 落到 `<活动视图>/../docs`。
  6. 因此 adapter 的绝对路径指引是**必需**而不是可选优化；不要把 pstack 正文里的 `../../docs/...` 直接交给 Windows 侧的文件工具。

### 7.5 `#pin` 能不能用 commit sha

- **要回答**：无 tag 的仓库，`https://github.com/<owner>/<repo>#<sha>` 能不能钉住。
- **已确认（读代码）**：URL 分支支持 40 位 commit（`shallow_clone_commit`）；tag 也支持；**简写分支不支持 `#`**。pinned 包的 `check_updates` 只比 semver tag（镜像仓没有），`update` 直接拒绝，所以不会有更新提示。
- **设计默认值**：需要复现时用镜像仓 tag `mirror/v<版本>-<sha7>`；不需要时不要 pin，否则永远没有更新提示。

### 7.6 模型目录与用户菜单的开销

- **要回答**：装之前/之后模型目录的固定上下文差多少；用户 `/` 菜单多几条。
- **已知**：按当前内核，59 个 `disable-model-invocation` 技能不进模型目录，模型目录只多 `pstack-dsh`（+ 例外 `setup-pstack`）两条；用户菜单多 61 条。换内核版本要复核。
- **怎么验**：同一个会话、同一个模型，装前/装后各发一条短消息比对 token；菜单条数直接在面板数。**影响**：默认启用范围只为菜单长度服务，与模型上下文无关。

### 7.7 `/setup-pstack` 的降级是否够用

- **要回答**：不写任何模型规则文件时，pstack 的多模型流程（arena、interrogate、swarm 的模型列表）会怎么表现。
- **怎么验**：在隔离实例上跑一遍 `/setup-pstack`，看它是否在「探测模型」这一步卡住；再看 `poteto-mode` 的 panel 类 playbook 在没有角色模型时的行为。
- **设计默认值**：全部角色跟随当前会话模型，panel 类步骤按「一个子代理」执行并在回复里说明。

### 7.8 内置种子的状态机

- **要回答**：首次/应用升级/用户更新/卸载/冲突各路径，seed 是否覆盖、是否重种、开关是否保留。
- **怎么验**：隔离实例 + 临时 `DSH_XLINK_HOME`，按 5.2 内置回归五条跑；检查 store item、`pstack-bundle.json`、活动视图、`installed_version`。

### 7.9 发布快照的打包与体积

- **要回答**：`prepare-pstack-bundle.mjs --check` 能验证 tag/commit/contentSha/适配层；安装包包含 `resources/pstack`；断网 seed 成功。
- **怎么验**：用镜像仓 tag 生成资源，断网启动，检查 61 条；改一个文件不重新生成，`--check` 应红；解包安装器确认资源清单。

## 8. 实施步骤与验收标准

### 步骤 1：建镜像仓骨架

- 建 `<MIRROR_OWNER>/pstack-mirror`，放 `LICENSE`（上游 `pstack/LICENSE` 逐字）、`README.md`（上游 README + 顶部镜像说明）、`skills/pstack-dsh/`（先放占位 `SKILL.md`）、`pstack-version.json`、`pstack-manifest.json`、`.github/workflows/sync.yml`。
- **验收**：仓库根目录只有上述文件；`LICENSE` 与上游逐字相同。

### 步骤 2：写同步脚本

- 按 2.2 的五步实现，裁剪规则按 2.3 的 T1。
- **验收**：本地跑一次，上游内容层产出 246 个文件、约 1.15 MB（镜像仓另有适配层、workflow 与两份 JSON）；`upstreamHead` 与 `git ls-remote` 的 HEAD 一致，`upstreamCommit` 与 GitHub API 的 pstack 最近提交一致（或明确标注 `head-fallback`）；`contentSha256` 写入；再跑一次内容未变时不产生新 commit、不更新 `syncedAt`；`pstack-manifest.json` 的技能数与 `skills/` 下的目录数一致（60 + 适配层 1）。

### 步骤 3：写判据校验

- 按 2.2 第 4 步的九行判据实现成独立脚本，可只跑校验不提交。
- **验收**：五种坏情况各造一次（缺 description、重名、缺 LICENSE、删适配层、塞一个符号链接），校验全部报红并拒绝提交；再在分支上跑三种反向变异（见 5.2），手动触发一次即可。

### 步骤 4：写适配层

- 写 `skills/pstack-dsh/SKILL.md` 与 `references/mapping.md`，内容按第 3 节；开头写明“新会话先用 `/pstack-dsh`”。
- **验收**：`mapping.md` 覆盖 5.2 「映射表覆盖」那一行列出的全部 Cursor 独有 token；`pstack-dsh` 的 `name` 与目录名逐字相同。

### 步骤 5：接 Actions

- cron 每天一次加 `workflow_dispatch`（含只跑校验的入口）；失败不重试、不提交；`permissions: contents: write` + git user，commit/tag 一起 `--atomic` 推送。
- **验收**：手动触发一次成功并推 main、打 tag；再触发一次无内容变化，确认没有新 commit、`syncedAt` 没动；再造一次失败，确认仓库没有新 commit、tag 没动、Actions 标红。

### 步骤 6：接发布快照

- 实现 `scripts/prepare-pstack-bundle.mjs`；`tauri.conf.json` 加 `resources/pstack`；发布 job 传 `PSTACK_BUNDLE_TAG`；`--check` 接 `npm run check`/发布门禁。
- **验收**：按镜像仓 tag 生成 `resources/pstack` + `bundle-manifest.json`；断网启动可用；缺 bundle/篡改时 `--check` 与发布构建都红。

### 步骤 7：写种子、回退与面板

- 新增 `skills` 内置种子模块（bundle 校验、seed 状态机、seed/回退、共用发布/物化）；`lib.rs` 启动 seed；`commands.rs` 回退命令；`SkillRow.builtin_version`；UI 回退按钮/确认/chip。
- **验收**：5.2 内置回归五条全绿；单元测试覆盖：无 item、应用升级、用户更新、pinned、卸载、冲突、bundle 损坏、回退失败恢复；seed/回退离线。

### 步骤 8：装进隔离实例做实机验收

- 用发布构建（带 `resources/pstack`）启动，按 4.2 走一遍；不手动安装。再补一次手动 URL 恢复。
- **验收**：
  1. 空技能库/新用户：断网启动，内置包出现、61 条、默认全启用；再次启动不重复 seed。
  2. 应用升级（新内置快照）：未更新过的包自动重种，逐技能开关保留；点过更新的包不被覆盖。
  3. `/` 菜单里能选到 `/poteto-mode`；模型能读到 `poteto-mode/SKILL.md` 与 `playbooks/bug-fix.md`，内容与上游逐字一致。
  4. 适配层生效：先打 `/pstack-dsh` 再打 `/poteto-mode`，模型没有去调 Cursor 专有工具名，缺能力时按一行说明跳过。
  5. 更新/回退：更新到镜像仓 HEAD；回退到内置版本；逐技能开关保留；回退后更新按钮再次出现。
  6. 卸载后同版本不重种；应用升级后若 item 仍不存在则重种。
  7. 同名冲突：seed 跳过并 warning，不覆盖用户技能；手动 URL 恢复可用。

### 步骤 9：跑更新回归

- 按 5.2 的七行 + 内置回归跑一遍；更新用完整 URL 安装/种子包，确认中央库 id 不变。
- **验收**：七行全绿；内置回归五条全绿；三种反向变异各红一次；更新后中央库仍是同一个 `github.com__...` 目录；回退后 `installed_version` 等于内置 `mirrorCommit` 短 hash；镜像仓 revert 到上一个 tag 后商店再更新，技能集合回到上一版且启用状态不变。

### 步骤 10：补文档

- 把本文登记进 [docs/README.md](../../README.md) 的专题表；补发布说明（内置 pstack 版本/commit、MIT 声明、更新/回退入口）。
- **验收**：索引里能点到本文；发布说明与 `bundle-manifest.json` 的版本一致。

## 9. 与 2026-12-12 调研报告的差异

| 项 | 报告里的说法 | 本文的口径 | 为什么改 |
| --- | --- | --- | --- |
| 裁剪后体积 | 约 0.5 MB | T1 实算 1,146,435 字节（246 文件） | 报告 5.5 的 0.5 MB 与本次口径不同：本次只排除 Lean/TLA+ 语料与图片，保留 statechart 其余脚本与测试（约 463 KB）、poteto-mode 的 watch-pr 脚本（136 KB）、docs 的 12 个 md（89 KB）；要接近 0.5 MB 得走 T3（547,155 字节），那会拿掉 statechart 与 babysit 的能力，需另行拍板 |
| `docs/` 与 `agents/` | 待定 | 都带 | 有证据：`poteto-help` 正文引用 `../../docs/guide/01-setup.md`、`../../docs/harness/claude-code.md`、`../../README.md`；`poteto-mode` 要求把 `poteto-agent` 的绝对路径写进子代理 brief |
| 适配层位置 | 镜像仓的 `adapter/` 目录 | `skills/pstack-dsh/` 技能目录 | 商店只物化技能目录；包根的 `adapter/` 不进 `<available_skills>`，模型只有知道绝对路径才读得到 |
| 安装 spec | 未细化 | 统一用完整 URL；内置 seed 也用它 | `parse_spec` 两条分支算出的中央库 id 不同；简写安装后更新会按 URL 重新解析成另一个 id（见 4.1），混用会在活动视图同名冲突；URL 分支还支持 `#tag`/`#sha` |
| 模型上下文 | 60 个技能都会出现在技能目录里，占固定上下文 | 59 个 `disable-model-invocation` 技能不进模型目录；模型目录只多 2 条描述 | 当前内核调用策略（见 4.4/7.6） |
| 交付形态 | 方案 A（商店+镜像仓，零改动）或方案 B（内置插件） | A + 发布内置快照种子 | 用户 2026-12-13 要求“更新 dsh-xlink 即可用，可选更新/回退”，2026-12-13 19:01 确认追加内置快照授权（见 1.1）；内置插件会破坏逐技能开关（见 4.5） |
| 产品改动 | A 零改动 | 新增内置种子/回退 + 发布打包；商店取源/更新/物化不动 | 内置交付必须有壳侧 seed/rollback 与资源管线（2026-12-13 19:01 追加授权，见 1.1） |
| 内置快照 | 未涉及 | 发布 job 取镜像仓最新 tag，`resources/pstack`，首次/升级 seed，离线可用 | 用户 2026-12-13 要求“发布时内置最新版本”，同日 19:01 确认（见 1.1） |
| 版本判据 | 与商店「无 tag 比 HEAD 短 hash」对接 | 同上，另加镜像仓 tag 用于钉版本 | 镜像仓不打 semver tag，避免商店走 `ls-remote --tags` 那条判据 |
| 24 小时节流与 30 分钟退避 | 参照 ponytail | 镜像侧靠 cron 周期与「失败不自动重试」实现 | Actions runner 是一次性的，状态不落盘；效果等价但不是同一套实现 |
