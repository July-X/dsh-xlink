---
name: how
description: "用于 \"how does X work\"、修改前的代码走查，以及放置位置 / 所有权 / 分层问题（\"where should this live\"、\"which package owns this\"、\"is this the right layer\"）。解释子系统架构、运行时流程、入职上手的心智模型。动机原因用 why。"
disable-model-invocation: true
---

# How

探索代码库来回答“X 如何工作？”这类问题。

如果范围有歧义，陈述你的理解并开始探索。用户可以纠正方向。

## 1. 解释

启动一个 Task 子智能体，使用 `subagent_type: generalPurpose` 和 `readonly: true`，一次完成探索和解释。把用户的问题和下面这段简报交给它：

> 你正在为一位资深工程师撰写架构说明。探索代码库并写出一份解释，让不熟悉这个领域的资深工程师读完后能带走扎实的心智模型。他们应当足够理解架构，从而自信地开始在其中工作。你对代码库拥有只读访问权限。

## 2. 呈现

呈现子智能体的输出。为了清晰，或补充对话中的上下文，可以做轻微编辑。不要大幅重写。
