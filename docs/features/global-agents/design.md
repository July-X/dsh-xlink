# 多内核全局 AGENTS.md：统一编辑与按内核生效

状态：**设计提案 + 云端可复跑可行性验证**，不是已发布的桌面功能。依据：2026-12-28 `main` `f7e02c393929b2d6b81f7baa638a75d0e4f89abf`。相关背景：[多内核设计](../../architecture/multi-kernel/dsh-xlink-multi-kernel-design.md)、[Gemini ACP 接入](../gemini-acp/design.md)。

## 1. 用户目标与结论

在 dsh-xlink 设置中只编辑一份通用开发规则。先在 DeepSeek 工作台使用，关闭或切换到 MiniMax，再回来时，新开会话能读取**同一最新版本**。保留每个内核原有的私有设置、账号、历史会话、项目级 `AGENTS.md` 与确有必要的内核专用规则。已有任务不因编辑规则被终止或改变权限；不要求用户记住多个数据目录。

**推荐单一权威文件 + 原生规则文件受管理区块。** 两个桌面内核都支持实例 home 中的 `AGENTS.md`，但 home 不同；不能把 home 统一指向系统目录。实验证明 MiniMax 原生编辑器对规则文件采用原子替换：若只用软链接或硬链接，保存后链接都会断开，权威文件仍留着旧内容。把规则作为每次用户消息的隐藏前缀也会污染会话历史、重复消耗上下文，并改变原生权限语义。

| 方案 | 单一编辑 | 原生加载 | 关键问题 |
| --- | --- | --- | --- |
| 复制整个文件 | 是 | 是 | 会覆盖已有本地规则；无外部修改检测 |
| 文件软链接/硬链接 | 理论上是 | 是 | MiniMax 保存断链实测；Windows 链接环境差异 |
| 共享整个内核 home | 是 | 不可靠 | 账号、会话、配置与锁串数据，不可取 |
| 受管理区块，启动前原子投影 | 是 | 是 | 需要明确适配能力、冲突处理和生效时机；推荐 |

## 2. 数据与职责

```text
<xlink_home>/instructions/AGENTS.md            # 唯一权威文件，可由用户手动编辑
<xlink_home>/kernels/dsh/instances/<id>/home/AGENTS.md
<xlink_home>/kernels/mcode/instances/<id>/home/AGENTS.md
<xlink_home>/kernels/<family>/instances/<id>/runtime/global-agents.json  # 应用回执
```

根目录沿用 `shell::paths::xlink_home()`，支持 `DSH_XLINK_HOME`，不硬编码 C 盘，不改 OS 用户 HOME，不改变 `DSH_HOME` 或 `MINIMAX_DATA_DIR` 的原语。权威文件单独放 `instructions/`，不放在工作区或 `<xlink_home>` 根目录，避免内核沿工作区父目录发现中央文件后再次注入（云端无 Git 工作区的探索性测试曾观察到同一标记两次，隔离权威目录后通过）。Release / Dev 使用同一份中央文件是本功能**有意共享的用户数据**；实例投影和回执仍各自隔离。生产实现只写该目录与经已注册、已校验实例 ID 解析出的规则文件，不能写安装包目录、真实外部 CLI home 或项目工作区。

| 层级 | 读写责任 | 何时生效 |
| --- | --- | --- |
| 中央 `instructions/AGENTS.md` | 设置页、用户明确手动编辑，唯一权威 | 保存后即有新 revision；未同步不等于已生效 |
| 内核 `home/AGENTS.md` | shell 只管理标记区块；保留实例局部内容 | 目标实例安全启动前完成投影 |
| 项目及更具体目录 `AGENTS.md` | 原生内核自行发现，shell 不写 | 原生规则、工作区和原生预算决定 |
| ACP 系统指令 | 仅协商出支持时交给协议 | 新建、加载、恢复请求，不能保证活跃上下文立刻刷新 |

中央内容只允许 UTF-8 Markdown；建议保持简短，上限 16 KiB（预留局部规则空间，不是工具输出预算）。MiniMax 已验证的两个版本全局指令上限均为 32 KiB，合成后以字节计不超 32 KiB；DSH 还应核对自身实际全局链预算、共享 `.agents` 文件及是否有截断。不能静默截断、把超限文件当空文件或显示虚假的「已生效」。首次未配置与明确保存空文件不同：未配置维持旧行为，用户明确清空仅移除受管理区块。

### 2.1 投影与冲突

```markdown
<!-- dsh-xlink:global-agents:v1 sha256=<canonical-body-sha256> -->
# 共同规则（示意）
- 优先使用可用的 FastSh 执行轻量查询。
<!-- dsh-xlink:global-agents:end -->
# 此实例原有规则（原字节保留）
```

中央文本作为区块置前，原文件无区块内容保持字节和顺序（包括 BOM、CRLF、专用规则和空白）；空文件正常。摘要对实际投影正文（无尾换行则补一个）做 SHA-256。仅保留一个受管理区块。对已有有效区块，替换为新 revision；与当前内容完全一致时不写文件。中央文本不能含保留标记。中央文件缺失且未启用，不自动从某个内核覆盖其他内核；已启用但文件异常消失、不可读或编码损坏时显式报告，不删除有效的旧投影。禁止向符号链接、目录联接、非普通文件写入或将父路径解析到实例以外。

`runtime/global-agents.json` 记录当前实例最后确认的中央 revision 与管理区块摘要（不重复存储规则正文、不进遥测），用于识别原生编辑器删掉整个区块。先原子提交投影并回读校验，再提交回执；因崩溃回执落后时，完整且自校验的区块能够恢复回执；若回执证明曾管理而区块不存在，不能把它视为首次导入。区块内容被原生修改、标记异常或重复、回执与实际状态不能解释时，提示冲突。原生编辑仅改变区块外内容时保留并正常同步。初次可能存在与中央完全相同的旧文本，提供导入预览，用户选择将其提升为共享并移除该实例的完全相同副本，**不做语义合并或自动清理**。

写入使用现有 `shell::atomic_write::atomic_write_preserving_permissions` 或私有文件写入模式；以实例已有启动/租约保护所有投影操作。中央保存使用 revision 对比与跨壳文件锁：两个设置窗口同时基于同一版本保存，后提交者看到「内容已改变，重新读取/对比」而不是覆盖。只在目标实例处于**确认未运行**时修改其原生文件。无法确认进程已退出则标待应用；不杀进程，不在运行中同时与原生编辑器争抢写入。中央保存失败不改变投影；单个实例应用失败不回滚已保存的中央文件，不传播错误到其他实例。

## 3. 适配器与切换流程

### DeepSeek

`kernel/lifecycle.rs::start_instance` 先确认端口与遗留进程不冲突，经 `DshAdapter::prepare_instance` 生成实例；在已有启动保护范围内、`DshAdapter::start` 注入 `DSH_HOME` 并拉起进程前调用统一投影。实际 DSH 0.4.0-rc.1 的 `dsh-agent-instructions` 会读 `$DSH_HOME/AGENTS.md`，之后还可读共享 agents home 和项目规则。不要用 `AGENTS_HOME` 改整个共享根来借用其规则路径：那也涉及技能/其他消费者，不是本功能的职责。原生文档说明首次请求加载基线、恢复会话对账，外部编辑不会持续主动监视；不能保证运行中旧会话立刻替换上下文。

### MiniMax

`kernel/mcode_service.rs::start` 有自身启动、安装、端口、旧进程与 lease 保护；在确认 home 不运行、准备实例后、`McodeAdapter` 拉起 WebUI 之前投影。`MINIMAX_DATA_DIR` 仍是该实例原生 home。已验证 WebUI 0.1.12 和 0.2.0 的官方 npm 构件：`createHarnessPortFromHost(...).getGlobalInstructions()` 读取 `<dataDir>/AGENTS.md` 并返回 32768 字节上限；`setGlobalInstructions()` 的原子保存断开软/硬链接。另在实际 bundle 中确认 prompt reader 使用同一文件或 GlobalInstructions 服务；**未发送真实模型请求，不能将设置读取称为模型已遵守规则**。

### Gemini / Antigravity ACP

本仓的 Gemini 是 DSH 工作台的 ACP 能力，不是另一份 DSH/MiniMax 原生 home；不要自动写用户真实 `~/.gemini/AGENTS.md`，也不要注入登录凭据、扩大工作区或改变权限。2026-11-06 后，[ACP v1 已标准化客户端系统指令能力](https://agentclientprotocol.com/announcements/client-system-prompt-stabilized)。只有 initialize 明确公布 `agentCapabilities.sessionCapabilities.systemPrompt` 时，才由 `acp/broker.rs` 在实际 `session/new` / `session/load` / `session/resume` 中通过[规范字段](https://agentclientprotocol.com/protocol/v1/session-setup#system-prompt)提供：

```json
{"systemPrompt":{"mode":"append","content":[{"type":"text","text":"<该用户审定的中央规则快照>"}]}}
```

仅 `append`，不 `override`，不为旧 agent 伪造字段；空内容省略。本轮不记录会话快照 revision，UI 也不区分会话已用版本；按协议恢复允许携带原快照，更新后可延期到上下文重建。若用户明确清空，已有会话不能通过发送空 `content` 强制替换（协议禁止），应说明新建会话使用默认规则。未公布能力时只标「此内核版本暂不支持全局规则同步」，正常工作台仍可用；不把共享内容夹进 `session/prompt`，不使用协议外通道。Google 官方[规则文档](https://antigravity.google/docs/rules/)另列其全局路径，但本功能不写其他产品的配置目录。ACP 样本只验证请求形状和能力分支，不代表真实 Antigravity 已公告该能力；需真实 CLI 握手后才开放。

### 切换流程与结果语义

```text
编辑全局 → 保存中央 revision R2 → 更新目标状态为待应用
       └─ 当前任务继续（旧会话或活跃内核不可强制重启）
用户切换内核/启动所选实例
  ├─ 目标已运行：保留运行态，提示“新规则待应用”，可主动结束任务后重启
  ├─ 停止且确认 home 安全：读中央 R2 → 保留局部内容 → 原子投影 → 回读 R2 → 正常启动
  ├─ 冲突/超限：保留旧文件 → 明确提示差异/处理选项，不宣称新规则已生效
  └─ ACP：只对 capability 支持的会话设置 append；其他显示未支持
```

用户准备工作时看到 `已同步 R2` 代表原生目标文件（或 ACP 请求）已有对应版本，**不等于模型的每轮行为一定遵循**。若目标正在运行且已有其他工作台会话，切换视图本身不能触发重启；UI 必须显示待应用而不是默默切换或声称统一。用户可以选择保留旧规则继续启动，须显示旧 revision；失败不能静默当成功。正常操作无需每次确认；仅首次导入、冲突和明确重启才需要选择。

## 4. UX 与接口合同（实施阶段）

在现有「设置」增加跨内核的「全局规则」卡片，不嵌进当前内核专属页、不增一级导航。规则编辑使用等宽 Markdown 文本、即时 UTF-8 字节计数、保存/打开文件位置；用户手动编辑同一文件后进入设置可重新读取。清爽紧凑，沿用 Kami Bento、语义图标、现有浅/深主题 token；不凭借颜色单独表达状态。示意：

```text
┌ 全局规则                              打开文件  ┐
│ 所有支持的内核共用一份规则       1.8 / 16 KiB │
│ ┌──────────────────────────────────────────────┐ │
│ │ # 开发习惯                                    │ │
│ │ - 轻量查询优先使用 FastSh                     │ │
│ │ - 重型任务使用共享构建入口                    │ │
│ └──────────────────────────────────────────────┘ │
│                           [还原未保存] [保存]   │
│ DeepSeek      已同步 · 新会话读取                │
│ MiniMax Code  待应用 · 工作台运行中 [查看详情]   │
│ Antigravity   未协商到支持                       │
└──────────────────────────────────────────────────┘
```

建议 Tauri API（最终命名沿现有项目惯例）：`get_global_agents` → `{text, revision, exists, max_bytes, per_kernel[]}`；`save_global_agents(text, expected_revision)` → 中央提交结果及各实例状态；`preview_global_agents(instance)` → 当前本地规则与受管理区块差异、字节预算、冲突原因；`resolve_global_agents_conflict(instance, choice, expected_revision, expected_file_digest)` → 只在停止实例执行用户选定的保留本地/提升共同规则/恢复管理区块。输入是已解析的实例 ID，前端不能传任意写入路径。`per_kernel[]` 包含 `supported`, `pending`, `applied`, `conflict`, `unsupported`, `unverified` 的实际含义，revision 和起因；具体可用的操作根据状态与现有启停控制显示，不在错误时自动重试或覆盖。日志只记录状态和摘要，绝不写规则正文。

## 5. 云电脑可行性验证（2026-12-28）

环境：Linux 云电脑、Node v24.24.0，未使用用户真实 home、真实账号或模型，未修改安装树；隔离 `mkdtemp`、退出清理。下载官方注册表固定制品，`npm install --ignore-scripts --no-audit --no-fund --save-exact`，保留 lock 和完整性验证。探针使用 npm 包的公开导出，而非只搜索字符串或修改上游代码。实际项目运行时仍需 Windows/macOS 主流程验收。

| 证据 | 结果 |
| --- | --- |
| `@deepseek-ai/dsh-agent-instructions@0.4.0-rc.1` 的真实 `loadBaselineInstructions` | 共同、DSH 局部及项目规则全部可见，共同标记一次；切回后新基线读取 Beta，无遗留 Alpha |
| `@minimax-webui/minimax-code@0.1.12` / `0.2.0` 的实际导出 `createHarnessPortFromHost` | 两版实际 getter 均读取投影、保留局部，返回 32768 bytes；从 Alpha 切到 Beta 对应目标 home 内容更新 |
| 两版实际 `setGlobalInstructions` 对 symlink / hardlink 保存 | 4/4 断链，中央 Alpha/Beta 文件未修改，直接证明链接方案不可靠 |
| 投影原型 | 未启用不写、同 revision 不重复写、跨内核切换、异常区块/移除标记不覆盖、超限失败、空规则清除保留 BOM/CRLF、拒绝 symlink 目标 |
| ACP 形状 fixture | 缺能力省略字段，能力存在只用 `append`，空文本省略；真实 Agy 的 handshake / 模型读入未验证 |

全部 **16 项探针通过**（每项可有多个断言）；在独立检出按锁文件安装依赖后，`npm run test:changed` 命中的 `check-invariants` 全部通过。推送前同步到 0.8.9 基线 `47040c7d260b87dc63dff41c05016bdc697938bf`，相关适配器、启动链和路径代码未改变；16 项探针及按需检查再次通过。这不是桌面 UI 或模型行为验收。脚本：[global-agents-feasibility.mjs](../../../scripts/probes/global-agents-feasibility.mjs)。复现（shell 只使用临时目录和当前 repo；原生依赖不执行安装脚本，不启动服务，Windows 上链接创建可能需开发者模式，不能用禁用保护解决）：

```sh
repo=$(pwd)
probe=$(mktemp -d "${TMPDIR:-/tmp}/xlink-global-agents-repro.XXXXXX") || exit 1
trap 'rm -rf -- "$probe"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
for spec in 'dsh @deepseek-ai/dsh-agent-instructions@0.4.0-rc.1' \
  'mcode-old @minimax-webui/minimax-code@0.1.12' \
  'mcode-new @minimax-webui/minimax-code@0.2.0'; do
  set -- $spec
  mkdir -p "$probe/$1"
  (cd "$probe/$1" && printf '{"private":true,"type":"module"}\n' > package.json && \
    npm_config_cache="$probe/npm-cache" npm install --ignore-scripts --no-audit --no-fund --save-exact "$2") || exit 1
done
env -i PATH="$PATH" HOME="$probe" USERPROFILE="$probe" node \
  "$repo/scripts/probes/global-agents-feasibility.mjs" \
  "$probe/dsh/node_modules/@deepseek-ai/dsh-agent-instructions/lib/index.js" \
  "$probe/mcode-old/node_modules/@minimax-webui/minimax-code/server/runtime.js" \
  "$probe/mcode-new/node_modules/@minimax-webui/minimax-code/server/runtime.js"
# EXIT trap 只回收本次 mktemp 创建的目录，安装失败或已处理的中断也会清理。
```

## 6. 开发与验收闸门

1. **P0：已验证**：真实上游读取接口、链接断开反例、受管理投影纯原型。本文 PR 只交付设计和可运行探针，不改变桌面功能或已有用户文件。
2. **P1：实施核心**：Rust 路径函数和共享 revision/原子保存、实例投影及回执；复用已有启动生命周期与租约、明确错误态，DSH+MiniMax 两端接入。写单元测试、两壳同时保存同 revision 的并发测试、回执写失败/进程中断后幂等恢复测试；符号链接/目录联接指外部、实际文件编码错误、只读 home、合成超限、用户原生编辑冲突均不得覆盖。无中央文件的老用户升级不改变其字节、登录和会话。
3. **P2：设置与验收**：真实 UI 保存、打开文件、外部编辑重新读取、跨主题与窄窗口；用隔离工作台按“DeepSeek A → MiniMax A → 设置改 B → 切回 DeepSeek B → MiniMax B”循环，检查不同实例 hash、项目规则、旧 session 不被改写，覆盖已运行内核、启动失败、默认版本与 Dev/Release 并行。用无模型本地 prompt reader 或可核对的实际注入证据验收，真实模型答复另验，不把 getter 当成遵循证据。Windows 普通用户、macOS Intel/arm64 各验证；系统不支持链接亦不能阻断核心实现。
4. **P3：ACP 条件接入**：基于真实官方 `agy acp` handshake 验证能力、请求 `append`、会话恢复、清空和错误状态；在未支持/未验证时不给已生效标记。保持官方登录、工作区和权限流程不变；不为支持一个第三方内核改变其他用户程序的配置。

验收关键判据：中央一次保存后，**每个选中且确认离线再启动的原生内核**使用最新投影并且局部规则、账号、历史、项目文件字节不变；没有重复注入；运行中的旧会话以待应用状态明确提示；缺能力/损坏/超限不能呈现成功；无中央配置的老用户使用体验不变化。实现 PR 中需从真实启动入口与设置 UI 验证上述结果，设计探针不能替代整机验收。

## 7. 实现说明与本轮边界

- 设置卡片保存单一权威文件；DeepSeek 与 MiniMax 启动链在拉起新进程前投影。已运行工作台不强制退出。Release/Dev 中央写锁互斥，保存与冲突决定均依据版本摘要。
- 冲突处理只记录经用户确认的决定，下次安全启动核对中央和目标摘要后备份、应用并回读。遇无法解释的文件冲突，本轮暂停该实例启动，处理后重试；暂不开放使用旧规则绕过的入口。回执记录中央 revision 与管理区块摘要，不存规则正文。清空只去除受管理区块。
- 中央文件内容不合规（超过 16 KiB、不是 UTF-8、含保留标记）时设置页仍能加载并显示问题，用户改好再存即可修复；只有读不出来（不是普通文件、超过 1 MiB）才要求手动处理。区块标记解析容忍 CRLF，只读、链接与非 UTF-8 目标一律拒绝写入并保留原数据。文件操作与中央写锁在 Windows 上对瞬时拒绝和撞锁做短暂重试，删除确认记录失败只记事件、不影响已完成的投影。
- ACP 仅在握手声明 `systemPrompt` 能力后向会话建立请求追加共同文本；没有能力时不传字段，也不修改外部配置。已恢复会话仍可能保留历史提示。本轮尚未连接真实 Antigravity，不能宣称其实际支持。
- 云端验证：16 项设计探针、原生投影模块 4 项 Rust 测试（隔离测试真实源模块，涵盖跨内核更新、原生编辑冲突、过期决定、备份、写锁、清空与字节保留）、设置卡片 5 项测试、前端构建与预算检查。Linux 环境缺少桌面 GTK/WebKit 开发库，Chromium 可执行文件也缺失；完整 Tauri 构建、原生工作台启停与 UI 实机仍待 Windows/macOS 验收。
