---
name: principle-laziness-protocol
description: "适用于重构、评估 diff 大小，或忍不住想添加抽象、分层、信号传递时。倾向于删除，以及解决问题的最小改动。"
disable-model-invocation: true
---

# Laziness Protocol

- **统一决策。** 不要在多个地方重复同一个选择。把它放到单一事实来源后面，并把结果作为简单标志传递。
- **最小化 diff。** 做解决问题的最小改动。更少的行数胜过“优雅”的样板代码。
