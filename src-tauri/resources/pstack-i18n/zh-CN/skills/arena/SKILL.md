---
name: arena
description: "针对同一任务并行启动 N 个候选，选出一个基线，再把落选者最强的部分移植进去。用于 /arena、“arena this”、“throw it in the arena”，或当针对非平凡产物的一次尝试会锁定错误形态时。"
disable-model-invocation: true
---

# Arena

启动任何东西之前，先打开一个 todolist，每个阶段（Frame、Fan out、Cross-judge、Pick、Graft、Verify）对应一个条目。

## Phase A：Frame

每个候选都拿到相同的提示词，因此提示词就是契约。

1. 说明每个候选要产出的产物。
2. 推导评分标准，针对*这个*任务的成功形态给出 3-6 条具体、可评分的标准。它是 Phase D 中挑选者的工具。候选只能看到任务。
3. 从 `~/.cursor/rules/pstack-models.mdc` 的 `arena runners` 行选择运行模型，默认是 `claude-fable-5-2-high`、`claude-opus-5-5-high-fast` 和 `gemini-4-neon-xhigh`。`auto` 或 `inherit-parent` 条目表示父模型，因此省略 `model` 并启动 `generalPurpose`。如果 Task 工具拒绝某个 slug，就使用同一家族中最近的有效 slug，或者去掉这个席位，但要保留至少两个运行者，并说明情况。家族按前缀判断，最长匹配优先：去掉开头 `cursor-` 之后，依次是 `claude-fable-*`、`claude-*` 和 `gemini-*`。其他任何 slug 的家族是它第一个连字符之前的文本。有多个设计方向时可以启动更多候选；当工作受生成能力约束而不敏感于判断时，可以重复使用同一个模型。按照 **poteto-mode** 技能的 Subagents 一节，为每个子智能体选择推理级别。
4. 给每个候选独立的输出位置（尽可能使用 git worktree，否则使用 `/tmp/arena-<slug>/candidate-<n>/`），遵循 **separate-before-serializing-shared-state** 原则技能。

## Phase B：Fan out

在一条消息中并行启动全部 N 个子智能体，设置 `run_in_background: true`，每个都拿到任务、共享背景材料的路径、自己的输出路径，以及产出产物的说明，并附一段简短的理由，点名它考虑过的替代方案以及它拒绝的方案。

如果某个候选没有产出，就按 N-1 继续，并记下这次掉队。

## Phase C：Cross-judge

在 Phase B 的所有候选完成后，从 `~/.cursor/rules/pstack-models.mdc` 的 `arena cross-judge pool` 行启动一个只读评委，默认是 `claude-opus-5-5-high-fast`、`gemini-4-neon-xhigh`。评委绝不能来自父模型所属厂商；在这项检查中 Fable 算作 Claude，因此使用第一个来自其他厂商的条目。`auto` 或 `inherit-parent` 条目表示父模型。如果你不知道父模型是什么，就使用第一个真实 slug，并说明厂商检查没有执行。如果 Task 工具拒绝某个 slug，就使用同一家族中最近的有效 slug，否则使用下一个此类条目，或者跳过评委，并说明情况。当你在 Phase D 阅读时，评委按路径标签为每个候选逐条评分标准的得分，并推荐一个基线。

## Phase D：选择基线

做选择前完整阅读每个候选。逐条对照评分标准评分，而不是凭整体感觉，并在 Phase C 运行了交叉评委时与其比较。对基线的一致意见确认了选择。分歧意味着你们中有一方存在偏见，或者评分标准有歧义。做决定前阅读双方的理由。

选择未来维护者最容易扩展且不会破坏不变式的基线。当两个候选感觉打平时，优先选择边界更清晰或 API 更小的那个，遵循 Laziness Protocol。

## Phase E：Graft

再走一遍每个落选候选，寻找值得移植进基线的内容，通常每个候选只有一两处，而不是大部分。按照 **redesign-from-first-principles** 原则技能，手工把每处移植内容折进去，使结果在一个心智模型下保持连贯。不要机械粘贴。

如果所有候选都收敛到同一种形态，那就是强一致。记录这一点并交付共识形态。不需要移植。如果它们差异巨大，说明 Phase A 定义不足。重新框定并重跑，而不是把分歧平均掉。

## Phase F：Verify

按照 **prove-it-works** 原则技能，像验证任何其他输出一样验证合成后的产物。如果验证发现了竞技场遗漏的问题，要么是 Phase A 错了（重新框定并重跑），要么是某个候选发现了它而你在移植时漏掉了（回到 Phase E）。不要掩盖问题。

## 输出

一个合成后的产物，并附一份简短的合成说明，列出所选的基线和理由、交叉评委的裁决（或说明 Phase C 跳过了评委）、每处移植及其来源候选、被拒绝的内容及原因、任何收敛或掉队情况，以及验证结果。
