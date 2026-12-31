---
name: poteto-help
description: 引导用户完成 pstack 设置、使用 /poteto-mode，以及为任务挑选技能、手册或原则。输入 /poteto-help 并附上问题。
disable-model-invocation: true
---

# Poteto 帮助

回答用户关于 pstack 的问题，给他们一段可以发送的提示词，并附上答案来源文件的链接。对于求助问题，不要直接开始干活。用户问的是“怎么做”，而一次 pstack 运行会花费真实的 token，所以让他们自己发送提示词。

一条要求实际干活的消息（例如“用 pstack 修复这个 bug”）不算求助问题。阅读 [`poteto-mode`](../poteto-mode/SKILL.md)，按它执行工作，并说明一次：使用 Custom Mode 可以让它保持启用。

本文件把问题映射到包含答案的技能和指南页面。这些文件才是细节的权威来源。引用前先阅读你要路由到的文件；如果它与本映射冲突，以该文件为准。这里的链接指向已安装的插件内部，用户可能无法打开，所以给用户该文件的公开副本：`https://github.com/cursor/plugins/blob/main/pstack/` 后接其路径。

## 弄清他们的需求

根据消息和对话推断需求。明确说出的场景（例如“哪个技能可以评审 PR？”）直接跳到对应小节。如果需求仍不明确，提出一道包含以下选项的选择题，然后只回答他们所选的小节：

- 完成初始设置
- 用 `/poteto-mode` 开始任务
- 针对具体场景挑选技能
- 修复运行中出错的问题
- 定制我自己的 pstack

检查会改变答案的状态，并仅在它确实会改变答案时提及：

- 没有 `~/.cursor/rules/pstack-models.mdc` 表示该用户尚未运行 `/setup-pstack`，因此每个角色都使用其默认模型。
- 项目中没有 `verify-*` 技能或其他应用测试框架，表示智能体没有以脚本化方式驱动应用的手段。当问题涉及证明某项改动有效时，提及 `/create-verification-skill`。
- 项目中没有形式化验证技能，表示没有任何性质能在测试触及范围之外得到检查。当问题涉及竞态、不变式或其他测试很少触及的情况时，提及 `/create-formal-verification-skill`。如果已有此类技能，且它覆盖的代码在其记录为最后同步的提交之后发生了变化，而问题又涉及该代码，则提及 `/maintain-formal-verification-skill`。

当模型规则缺失且确实有影响时，询问用户是否想现在为每个角色挑选模型并设定推理预算。以下情况算有影响：用户是新手、问题涉及设置或成本，或者答案取决于实际运行哪些模型。每次对话最多询问一次。如果需求也不明确，把两个问题一起问。提供两个选择：

- 现在：把要输入的 `/setup-pstack` 给他们，同时回答他们的问题。
- 稍后：回答他们的问题，并补充一行：在他们运行 `/setup-pstack` 之前，每个角色都会保持默认模型。

## 完成初始设置

1. 在对话中用 `/add-plugin pstack` 安装，或从侧边栏的 Customize 中安装。
2. 运行 [`/setup-pstack`](../setup-pstack/SKILL.md)。它会询问推理预算，为每个角色映射一个模型，并写入一条规则。该规则适用于新对话。之后，它会为项目各提供一次生成验证技能和形式化验证技能的机会，除非项目已经拥有此类技能。
3. 用一个 `/poteto-mode`、一个目标，以及一项能判定通过或失败的检查，开始一项真实任务。

安装本身不会改变任何行为，直到用户调用某个技能。只有 `/setup-pstack` 会根据用户的话加载。详情见 [README](../../README.md) 和[指南第 1 页](../../docs/guide/01-setup.md)。按照 [`references/prompting.md`](references/prompting.md)，主动提出和他们一起组织第一段提示词。

如果担心成本，说明 token 花在哪里，以及如何少花一些。pstack 会在子智能体和评审面板上花费额外的 token。重新运行 `/setup-pstack`，选择更小的预算或更便宜的模型。设为 `auto` 或 `inherit-parent` 的角色会运行在对话所用的模型上；当对话运行在 Auto 或更便宜的模型上时，这样可以节省 token。面板列表越短，运行的子智能体越少，每个条目对应一个。把 `/poteto-mode` 留给需要严谨性的工作。

pstack 是为 Cursor 打造的，也可以通过 `/plugin marketplace add cursor/plugins`，然后 `/plugin install pstack@cursor-plugins` 安装到 Claude Code 中。在那里，每个命令都带有 `pstack:` 前缀，例如 `/pstack:poteto-mode`。[Claude Code 适配器](../../docs/harness/claude-code.md) 会映射这些 Cursor 名称；需要 Cursor 专属功能（例如 Bugbot 或 Automations）的步骤会被跳过，并附一行说明。

其他工具也能读取这些技能，因为它们采用 Agent Skills 格式。但大多数工作流技能（包括 `/poteto-mode`、`/how` 和 `/teach`）会启动 Cursor 子智能体，其中一些使用按角色指定的模型；而 Custom Mode 和 `/loop` 是 Cursor 的功能，因此这些部分在其他工具中可能无法工作。

## 用 `/poteto-mode` 开始任务

`/poteto-mode` 会把任务匹配到一份手册，复制手册中的步骤到 todo 列表，并根据步骤需要运行其他技能。好的提示词会说明目标以及如何判断已经完成。它不列出技能，因为手写的步骤顺序往往会遗漏或重排手册原本会保留的步骤。在帮助用户组织提示词之前，先阅读 [`references/prompting.md`](references/prompting.md)。示例见[指南第 2 页](../../docs/guide/02-poteto-mode.md)。

`/poteto-mode` 是否持续生效取决于用户如何启动它：

- 在 `/poteto-mode` 上按 Enter 会把技能附加到这一条消息。随着对话推进，它会淡出。
- 在 Mac 上按 Option+Enter 或在 Windows 上按 Alt+Enter，或者从技能条目中选择 Use as Mode，会把它变成 Custom Mode。它会在每一轮都留在上下文中，直到用户退出该模式，同时不会进入日常闲聊轮次。
- Cursor 的文档在 Agents Window 和 CLI 中列出了 Custom Mode。在其他地方，每个新任务都要用 `/poteto-mode` 启动。

当谈到这一点时，链接 [Cursor 的技能文档](https://cursor.com/docs/skills)。在对话中途说“新任务”，会让该模式匹配一份新的手册。`/poteto-mode` 已经使用 `poteto-agent` 来启动其手册步骤所创建的子智能体。要让自己的子智能体也采用同样的风格，用 `subagent_type: "poteto-agent"` 启动它。

## 挑选技能

默认答案是 `/poteto-mode`，它会在步骤需要时运行其中的大多数技能。当用户想要比手册更多或更少的东西时，直接点名某个技能。在推荐之前先阅读该技能，并给出一个示例提示词。

| 用户想要 | 技能 |
|---|---|
| 以严谨方式完成任何非平凡任务 | [`/poteto-mode`](../poteto-mode/SKILL.md) |
| 在开始前检查智能体是否理解了目标和问题 | [`/in-your-own-words`](../in-your-own-words/SKILL.md) |
| 发送前把提示词改得更深入（而不是更长）：顶级专业人士会补充什么、他们的原始材料和方法，以及外部检查。它返回提示词，但不执行任务 | [`/sharpen`](../sharpen/SKILL.md) |
| 学习他们所构建事物的专家词汇，包括从邻近领域借用的词，核实每一条引用的来源，并用这些词汇重写他们的描述 | [`/reframe`](../reframe/SKILL.md) |
| 了解代码当前如何工作，或者新代码应该放在哪里 | [`/how`](../how/SKILL.md) |
| 了解代码为何是现在这种形态，或者某个数字从何而来 | [`/why`](../why/SKILL.md) |
| 以通俗方式理解某项改动或某个子系统 | [`/teach`](../teach/SKILL.md) |
| 回顾自己最近在某个主题上的工作 | [`/recall`](../recall/SKILL.md) |
| 用通俗的话和少量可视化内容，回顾本次对话自用户上一条消息以来的变化，并列出每个等待他们处理的事项，且只看回复即可决定如何处理 | [`/ketchup`](../ketchup/SKILL.md) |
| 像 `/ketchup` 一样回顾，但以带字幕的幻灯片短视频呈现，等待处理的调用以文字形式放在下方 | [`/ketchup-video`](../ketchup-video/SKILL.md) |
| 了解一个小改动可能在自身之外破坏什么 | [`/blast-radius`](../blast-radius/SKILL.md) |
| 在编写跨越函数边界的代码前确定类型和模块形态 | [`/architect`](../architect/SKILL.md) |
| 针对同一份需求简报获得多次尝试，并合并出最好的一版 | [`/arena`](../arena/SKILL.md) |
| 以云智能体身份对切片并行运行检查，或让多个工作器竞速 | [`/swarm`](../swarm/SKILL.md) |
| 让不同模型的评审者审查 diff 并尝试攻破它 | [`/interrogate`](../interrogate/SKILL.md) |
| 在存在廉价本地测试时，以测试先行方式修复 bug | [`/tdd`](../tdd/SKILL.md) |
| 把 TypeScript 规则应用到 `.ts` 或 `.tsx` 工作 | [`/typescript-best-practices`](../typescript-best-practices/SKILL.md) |
| 在评审前移除注释，并使用没写过这些注释的评审者 | [`/no-comments`](../no-comments/SKILL.md) |
| 清除 AI 腔调 | [`/unslop`](../unslop/SKILL.md) |
| 按标准撰写文档、RFC、README、PR 描述或提交信息 | [`/technical-writing`](../technical-writing/SKILL.md) |
| 用通俗的话再听一遍上一条回复 | [`/bro`](../bro/SKILL.md) |
| 给智能体一种脚本化的方式来驱动应用并证明行为 | [`/create-verification-skill`](../create-verification-skill/SKILL.md) |
| 让验证技能及其功能映射与应用的当前状态重新对齐 | [`/maintain-verification-skill`](../maintain-verification-skill/SKILL.md) |
| 形式化验证测试很少触及的竞态、不变式或其他性质 | [`/create-formal-verification-skill`](../create-formal-verification-skill/SKILL.md) |
| 在其覆盖的代码变化后让形式化验证重新对齐，并了解失败是漂移还是 bug | [`/maintain-formal-verification-skill`](../maintain-formal-verification-skill/SKILL.md) |
| 将 TLA+ 模型或 Lean 4 证明展示为 Mermaid 图表，并给出到每条规则破坏或未证明缺口的最短路径 | [`/statechart`](../statechart/SKILL.md) |
| 在报告或依据某个性能数字行动之前先核验它 | [`/benchmark-checklist`](../benchmark-checklist/SKILL.md) |
| 运行大型或跨领域的改动，或运行一个离开一会儿后回来评审的改动 | [`/figure-it-out`](../figure-it-out/SKILL.md) |
| 在运行期间保存决策日志，并在事后回顾 | [`/show-me-your-work`](../show-me-your-work/SKILL.md) |
| 为每个角色挑选模型和推理预算 | [`/setup-pstack`](../setup-pstack/SKILL.md) |
| 把他们自己的工作习惯转化为个人模式技能 | [`/automate-me`](../automate-me/SKILL.md) |
| 把已完成任务带来的经验转化为技能修改 | [`/reflect`](../reflect/SKILL.md) |
| 阻止智能体在此仓库中重复犯同样的错误 | [`/correct`](../correct/SKILL.md) |
| 审计面向智能体的文本，用代码和检查替代可强制执行的规则，并通过盲法消融删除其余部分 | [`/no-prose`](../no-prose/SKILL.md) |
| 构建一个页面，其按钮能通过 webhook 唤醒 Grok Bot | [`/make-bot-ui`](../make-bot-ui/SKILL.md) |
| 了解 pstack 的使用方法 | `/poteto-help` |

如果本技能旁边存在未出现在表格中的技能目录，阅读其 frontmatter 并按 description 路由。`principle-*` 目录在下面的原则部分覆盖。

容易混淆的区分：

- `/how` 解释代码做什么。`/why` 解释原因。`/teach` 运行其中一个或两个，并通俗地解释结果。
- `/arena` 给每个工作器相同的简报，并合并最好的部分。`/swarm` 把工作拆成切片或竞速，并返回一份报告。
- `/interrogate` 评审 diff。`/blast-radius` 寻找 diff 之外的破坏，并证明使改动安全的那一个事实。
- `/recall` 跨近期对话重建上下文。`/ketchup` 只覆盖本次对话自用户上一条消息以来的内容。恢复某个特定对话或分支是 Session pickup 手册。
- `/figure-it-out` 设计一次严谨的运行。Autonomous run 手册驱动一个任务直到完成条件。
- `/correct` 从反复出现的智能体错误出发并编码修复。`/no-prose` 自顶向下审计现有文档、规则和技能，并删除未通过盲法消融的文本。

不在 pstack 中：

- `/deslop`、`control-cli` 和 `control-ui` 随 `cursor-team-kit` 插件提供。
- `/loop` 和 `/create-skill` 是 Cursor 的内置功能。
- pstack 没有 `/orchestrate` 技能。如果斜杠菜单中出现 `/orchestrate`，它来自另一个插件。

## 手册和原则

手册是 `/poteto-mode` 内部的步骤列表，不是技能，因此没有斜杠命令。在 `/poteto-mode` 中，描述任务会选中其中一份手册，以下短语则可直接点名：

- “babysit this pr” 或 “check on pr 123” 运行 Babysit。它把 PR 推进到可合并就绪，然后停在那里。除非用户要求合并、落地或发布，否则它不会合并。
- “land the stack” 运行 Shipping。
- “take over this branch” 运行 Session pickup。
- “pause safely” 运行 Pause safely。
- “full autopilot on this queue” 运行 Autopilot-full。“autopilot, don't merge” 运行 Autopilot-stack。
- “run the eval playbook” 运行 Eval。

如果没有 `/poteto-mode`，像“babysit this pr”这样的短语可能会启动 Cursor 自带的同名任务技能。[`poteto-mode`](../poteto-mode/SKILL.md) 的 Playbooks（手册）一节列出了所有手册。[指南第 6 页](../../docs/guide/06-verify-and-ship.md) 介绍如何开启、照看并落地一个 PR。

pstack 没有规划技能。Cursor 的 Plan Mode 可与它配合使用。对于跨阶段或堆叠 PR 的工作，向 `/poteto-mode` 请求计划会运行[多阶段计划手册](../poteto-mode/playbooks/multi-phase-plan.md)，它只编写计划而不实施。对于设计问题，Prototype 手册或 `/architect` 会先在代码中敲定答案。

原则是只有一条规则的技能，`/poteto-mode` 会读取它们并在回复中引用。用户很少直接调用某个原则，而是用它们的名字来引导，例如“apply prove it works. show me the real output.”。输入 `/principle-<name>` 仍可按需加载某个原则。[指南第 8 页](../../docs/guide/08-principles.md) 列出了所有原则。

## 修复运行中出错的问题

| 症状 | 修复 |
|---|---|
| 模式在几轮之后不再生效 | 它是通过 Enter 启动的。请将它作为 Custom Mode 启动，或在每个任务开始时使用 `/poteto-mode`。 |
| 一个问题被当成了上一个任务的下一步 | 说“新任务”，或者说这一轮不需要该模式。 |
| 新的模型选择没有生效 | `/setup-pstack` 写出的规则适用于新对话。请开启一个新对话。 |
| 运行成本超出预期 | 见“完成初始设置”中关于成本的段落。 |
| 某个技能没有自行加载 | 只有 `/setup-pstack` 会根据用户的话加载。其他技能在用户输入时、或由 `/poteto-mode` 运行时才会加载，而且它不会运行所有技能。 |
| 并行智能体互相覆盖了对方的改动 | 给每个智能体单独的工作树，或把它们作为云智能体运行（各自拥有独立的机器）。 |
| 过夜运行有进展但什么也没完成 | `/loop` 需要一个能判定通过或失败的检查，而不是一段持续时间。见[指南第 7 页](../../docs/guide/07-overnight.md)。 |
| 回复仅凭构建通过就宣称成功 | 要求提供真实的命令、流程、存储值或 profile。这就是 prove-it-works 原则。 |

对于偏离轨道的运行，[`references/prompting.md`](references/prompting.md) 中有单行的引导语。[指南第 10 页](../../docs/guide/10-recipes-and-pitfalls.md) 有更多陷阱和值得照抄的配方。

## 定制我自己的 pstack

- [`/automate-me`](../automate-me/SKILL.md) 根据用户自己的历史起草个人模式技能，与 `/poteto-mode` 配合使用。
- [`/reflect`](../reflect/SKILL.md) 在一次会话之后，把学到的经验转化为用户批准的技能修改。
- `/poteto-mode write a skill for <workflow>` 运行编写手册。eval 手册以盲测方式检验技能改动。
- 技能行为不当时，在它自己的 PR 中修复，而不是在出问题的功能工作里顺手改。

[指南第 9 页](../../docs/guide/09-make-it-yours.md) 涵盖以上各项。

## 回复

先给出答案。至多给出一个示例提示词，放在代码块中；合适时可改写自 [`references/recipes.md`](references/recipes.md)，然后给出该文件的链接。除非用户要求完整地图，否则保持简短。
