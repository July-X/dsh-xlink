---
name: principle-guard-the-context-window
description: "适用于上下文快满时：大输出、长文件、重复读取、并行铺开规划。把批量工作路由给子智能体；主线程保留摘要，而不是原始载荷。"
disable-model-invocation: true
---

# Guard the Context Window

**为什么：** 上下文溢出会降低推理质量、产生压缩伪影并中断进展。

**模式：**
- **按阶段控制规模并限制范围。** 限制每个阶段的文件数，设置轮次预算，计入机制成本。
