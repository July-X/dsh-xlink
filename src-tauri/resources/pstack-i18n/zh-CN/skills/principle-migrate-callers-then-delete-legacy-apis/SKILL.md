---
name: principle-migrate-callers-then-delete-legacy-apis
description: "在引入新的内部 API 且旧调用者仍然存在时应用。在同一轮中迁移调用者并删除旧 API，而不是保留兼容层。"
disable-model-invocation: true
---

# 迁移调用者，然后删除旧版 API

- 更新测试以断言新契约，并删除只保护重构前实现细节的测试

**适用情形：**
- 没有外部用户依赖向后兼容
- 项目能够吸收协调一致的破坏性改动
- 新 API 是简化或重构工作的一部分
