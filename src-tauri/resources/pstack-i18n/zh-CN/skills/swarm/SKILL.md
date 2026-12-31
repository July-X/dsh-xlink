---
name: swarm
description: "并行铺开 N 个工作器，排空它们的结果，并返回一份报告。用于 /swarm、“swarm this”，或并行覆盖、竞速、连续闯关和探索。"
disable-model-invocation: true
---

# Swarm

## 开始

启动任何东西之前，先打开一个 todolist，每个阶段对应一个条目。

1. 框定
2. 并行铺开
3. 汇总
4. 报告

## Phase A：Frame

1. 陈述完成谓词，以及 swarm 必须返回的产物或报告。
2. 选择形态。划分为切片、让 N 个工作器在相同简报上竞速，或两者混合。对于竞速或混合形态，在启动前声明 `first pass`、`rank all` 或 `best-of`。
3. 从 `~/.cursor/rules/pstack-models.mdc` 的 `swarm workers` 行选择工作器模型。如果规则或该行缺失，使用 `claude-opus-5-5-high-fast`。对于 `auto` 或 `inherit-parent`，省略 `model`，让工作器运行在父模型上。如果 Task 工具拒绝某个 slug，就使用默认模型并说明原因。如果它拒绝默认模型，就从错误信息中使用同一家族中最近的有效 slug。对于模型竞速，提前点明每个实验分支使用的模型。按照 **poteto-mode** 技能的 Subagents 一节，为每个子智能体选择适合该工作的推理级别。
4. 当工作器需要写入时，给每个工作器独立的可写输出。当工作器验证或度量提交时，每份简报都点名确切的 SHA。测量简报还要点明方法（样本数量、一个样本是什么、顺序）。工作器将两者都记录在结果中。

## Phase B：Fan out

在一条消息中并行启动全部 N 个工作器，使用 `subagent_type: generalPurpose`、`environment: "cloud"`、`run_in_background: true` 以及第 3 步的模型（对 `auto` 或 `inherit-parent` 保持不设置）。只有当工作器需要访问用户计算机上的某些内容时才使用 `environment: "local"`。

当工作器必须从非默认的已推送分支开始时，传入 `cloud_base_branch`。

每份简报都独立完整。包含目标、范围、确切的切片或竞速分支、如何验证，以及要报告什么。报告使用 `PASS`、`ISSUES` 或 `BLOCKED` 并附证据。能证明某个缺陷的工作器应报告 `ISSUES` 并列出它能证明的每个问题，而不只是第一个。

如果某个工作器掉队，就按 N-1 继续并记下它。

## Phase C：汇总

读取终端结果。丢弃没有记录其简报所点名 SHA 和方法的结果，并重新生成该工作器一次。第二次仍然缺失，就记录一个缺口。缺口不算通过。对于覆盖任务，每个必需的切片都需要一个结果。对于竞速，应用提前声明的选择规则。使用 first pass、rank all 或 best-of。不要粘贴原始的工作器转储。

## Phase D：报告

返回一份统一的对话内报告，包含结果表格、问题一句话摘要、缺口或掉队情况，以及使用过的竞速规则。
