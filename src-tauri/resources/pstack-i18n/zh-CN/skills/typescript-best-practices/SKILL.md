---
name: typescript-best-practices
description: "TypeScript 最佳实践。在阅读或编辑任何 .ts 或 .tsx 文件时使用。"
paths: ["**/*.ts", "**/*.tsx"]
disable-model-invocation: true
---

# TypeScript 最佳实践

先应用 **type-system-discipline** 原则技能。

| 规则 | 摘要 |
|------|---------|
| 可辨识联合 | 用 `kind` 字面量判别字段为各变体建模，使不可能的状态无法被表示。不要用可选字段大杂烩。 |
| 品牌类型 | 用 `& { readonly __brand: "X" }` 为基本类型加品牌，使它们不会被混淆。在边界处验证一次。品牌只能来自经过验证的类型守卫（`input is AgentId`），绝不能来自 `as`。 |
| 构造式建模 | 构造数据类型，使非法值无法被构造出来。非空用 `[T, ...T[]]`，偶数长度用 `[T, T][]`，范围用 `start` 加 `duration`。这不是运行时守卫，也不是对精化类型的期望。 |
| 最简单的全函数类型 | 只要所有操作都能保持全函数，就保留 `T[]`。只有当宽松类型迫使你使用 `!`、类型转换或抛出“绝不应该发生”的错误时，才强化为 `NonEmpty<T>`。 |
| `unknown` 优于 `any` | 外部数据是 `unknown`。 |
| Schema 优于手写守卫 | 在逐属性手写类型守卫之前，使用仓库的运行时 schema 库，并从 schema 推断类型，例如 `z.infer`。 |
| 不用 `as` 类型转换 | 每个 `as` 都是一场等待发生的运行时崩溃。只在验证之后才转换。 |
| 收窄层级 | 判别字段 switch > `in` 运算符 > `typeof`/`instanceof` > 用户定义类型守卫 > `as`。 |
| 类型守卫 | 必须验证其断言。说谎的守卫比 `as` 更糟，因为 bug 躲在一个声称安全的名称后面。将其命名为 `isX` 或 `hasX`。 |
| 穷尽性 | 在 default 分支中内联 `const _exhaustive: never = x;`，这样新增变体时编译器会报错。 |
| `satisfies` 优于 `as` | 验证值而不拓宽字面量类型。 |
| 边界验证 | 在数据进入的地方解析为具名的领域类型。`Record<string, unknown>`（无论怎么写）都止步于那次解析。内部信任类型。参见 **boundary-discipline** 原则技能。 |
| 从 Schema 派生类型 | 在声明新接口之前，先考虑 `Pick`/`Omit`/`Parameters`/`ReturnType`/`Awaited`/`typeof`。 |
| 对象参数 | 传对象而不是位置参数，让参数顺序自解释。在热路径上跳过（逐帧渲染、分词器、解析器）。 |
| 真实测试 | 不要 mock 你能运行的东西。优先使用框架自带的真实测试原语，并带有泄漏/可释放检查，在运行中的构建里验证 UI。只 mock 你无法在本地运行的东西。 |
| 结构化遥测 | 优先使用结构化日志诊断，带足够上下文以便从 id 开始调试。发布的代码中不要有 `console.log`。 |

示例：`references/patterns.md`。
