---
name: show-me-your-work
description: "为长时间运行或无人值守的工作保留可审查的决策记录：一个 TSV 日志，每个决策一行（做什么、为什么、证据、结果）。默认留在本地；当审查者需要该记录来信任结果时才提交。用于 /show-me-your-work、自主运行或多阶段运行，或人类离开后回来审查的工作。"
disable-model-invocation: true
---

# 展示你的工作

只保留一份标准日志。

## 格式

单个 TSV 文件，每个决策一行。单元格保持单行。证据是一个指针，而不是一段文字。

复制 `references/decision-log-template.tsv`（表头行）以开始一份干净的日志。列包括：

- **ts.** ISO8601 时间戳。
- **phase.** 阶段或工作流。
- **decision.** 选择或做了什么，一行。
- **why.** 用平实的话说明原因。如果某个原则推动了它，就直白地说出来，而不是当作行话标签。
- **evidence.** 能证明它的链接或路径：提交 SHA、PR 编号、`file:line`，或产物、追踪记录、截图路径。绝不是一段话。
- **result.** 结果或谓词状态：`tests green`、`reverted`、`pixel-diff 0`、`INCONCLUSIVE`、`open`。

一个示例，用平实的语言写成，让审查者一眼就能读懂。

```
ts	phase	decision	why	evidence	result
2026-05-24T09:02:00Z	frame	counted the work first, about 100 components and roughly 75 hours	wanted to know the size before starting a long run	commit 3a9f1c2	found 5 things to sort out before starting
2026-05-24T09:40:00Z	harness	took screenshots of the old version before changing anything	so we can compare old against new and catch any visual change	scripts/snapshot.sh, baseline/	saved 120 reference screenshots
2026-05-24T11:15:00Z	widget	moved the widget styles over without changing how it looks	keep the change small and the result identical	commit 7c21e0a, pixel-diff 0	looks identical, tests pass
2026-05-24T12:30:00Z	widget	threw out a helper's work because its screenshots were blank	checked the real files instead of trusting its summary	worktree reset	reverted, tightened the instructions for next time
```

## 记录一行

写每条记录时，就像你在告诉同事你做了什么。用平实的词、具体的动作，不要 AI 腔或抽象行话（**unslop** 技能同样适用于日志文本）。

使用辅助脚本 `scripts/log.sh <logfile> <phase> <decision> <why> <evidence> <result>`。它会写入 `ts` 时间戳，在首次使用时写出表头，去除多余的制表符和换行符，并在任何以 `=`、`+`、`-` 或 `@` 开头的单元格前加一个单引号。直接用 `printf` 追加一行也可以，但如果单元格来自生成文本或用户提供的文本，同样要注意这些字符。

记录决策点和检查点，而不是每个动作：选择了某个分支、某个单元完成并带有验证结果、因某个触发因素而转向或回滚、暴露了某个阻塞项、修复了某个关卡。对循环运行，每次迭代记录一行。跳过琐碎和显而易见的事项。

一次运行是一次智能体对话，包括它后续的轮次以及它的任何摘要。接手、替换智能体或新开聊天会开始一次新的运行。当一次运行向已有记录的日志追加内容时，它的第一行使用阶段 `start`，在另一个运行的 `start` 行之后的第一行也同样如此。因此，一次运行若在后续轮次回到某个日志，会先读取日志的最后几行，以查看自那以后是否有其他运行写入过。`start` 行会指明它之前那些不是本次运行写入的行的 `ts` 范围，其证据则指明本次运行，例如它的 agent id。不要把阶段 `start` 用于其他任何用途。

## 存放位置

默认情况下，日志是工作产物，不提交。把它放在工作目录的 `decisions.tsv`，当多个工作同时进行时放在 `.audit/<task-slug>.tsv`，并让它不出现在 git 中。

只有当工作足够重大，以至于审查者需要这条记录来信任结果时，才提交它。

## 规则

- 只追加。错误的决定会得到一条取代它的新行。绝不要编辑或删除历史。
- 优先使用由已提交脚本生成的证据，而不是手工的一次性产物（**encode-lessons-in-structure** 原则技能）。

## 对照对话记录审计日志

在运行结束时、交回之前，检查日志是否说了实话。在当前工作区的 `agent-transcripts/` 目录下阅读本次运行的对话记录（系统提示会指明该路径）。不要跨 `~/.cursor/projects/*/` 进行 glob。那会读取不相关的私密聊天。将本次运行的各行与实际发生的事情逐一核对。每一段连续行都从本次运行的某个 `start` 行开始（如果本次运行创建了该日志，则从第一行开始），到下一个其他运行的 `start` 行之前结束：

- 检查每一行是否对应真实的决策或动作。
- 检查每一行的证据是否可以解析，并显示该行声称的内容。
- 影响了工作但未被记录的岔路、转向或被放弃的方案就是一个缺口。补上它。

修正日志，而不是修正故事。审计绝不编辑或删除任何行，即使是编造出来的行。当某一行既没有记录真实决策，也没有记录真实动作，或其声称内容、证据有误时，添加一行取代它，写明实际发生了什么以及一个可解析的指针。本次审计不检查本次运行连续行之外的记录。如果本次运行自己的工作表明其中某行有误，就像对待任何错误决定一样，用新行取代它。

## 对记录进行跨模型审查

在交回之前，启动一个使用与完成工作所用模型不同厂商模型的子智能体。自我审查不能替代这一步。该子智能体阅读审计记录和本次运行的对话记录，然后指出用户应当注意的问题。它不是重做工作，而是扫描哪些地方不够理想或有风险。按照 **poteto-mode** 技能的“子智能体”一节，为每个子智能体选择适合该工作的推理级别。

- 证据薄弱或缺失的已记录决策。
- 在对话记录中被跳过或未经证实地声称已完成的验证步骤。
- 事后看来有风险的选择（过早、扩大范围、掩盖症状）。
- 用户随意浏览时可能会错过的缺口。

对于产出了记录的每次运行，其每条回复都以“注意”（Attention）一节结尾。先单独一行写出审查者的模型（`reviewed by <model>`），然后列出每个标记，并指向具体的行或时刻。“No flags”是合法值，模型名不是。

## 审查记录

从上到下阅读，跟随证据指针，做抽查。GitHub 会将已提交的 TSV 渲染为表格。`column -s$'\t' -t decisions.tsv` 可以在终端中渲染它。

## 组合使用本技能

其他技能把它们的审计记录路由到这里，而不是另发明一套。按名称引用它，让它负责格式。不要复述各列。
