---
name: principle-separate-before-serializing-shared-state
description: "适用于并发参与者可能写入同一文件、分支、键或状态对象时。先消除共享；只有当单一共享写入者确实是真实不变式时，才在结构上串行化。"
disable-model-invocation: true
---

# Separate Before Serializing Shared State

当并发参与者可能写入同一文件、分支、键或对象时，先问它们是否需要同一个共享对象，还是在发布相互独立的事实。默认给每个参与者自己的文件、键、分支或状态目录，只在读取状态的地方合并。两个工作器各自往同一个 `state.json` 写入自己的字段，仍然是共享变更。

只有当单一共享写入目标是真实不变式时，才在结构上串行化访问（锁文件、单写入者、顺序阶段、compare-and-swap）。指令不是并发控制，“我们需要一把锁”是一个应先检查的坏味道。
