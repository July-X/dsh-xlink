# TypeScript 模式

`SKILL.md` 中每条规则的代码示例。底层原则与语言无关。参见 **type-system-discipline** 和 **boundary-discipline** 原则技能。

## 品牌类型

为基本类型加品牌，使它们无法被混淆。在边界处验证一次。下游代码信任该类型。

```ts
type AgentId = string & { readonly __brand: "AgentId" };

function isAgentId(input: string): input is AgentId {
  return isUUID(input);
}

function parseAgentId(input: string): AgentId {
  if (!isAgentId(input)) throw new Error(`Invalid agent id: ${input}`);
  return input;
}

function focusAgent(id: AgentId): void {
  /* input is trusted */
}
```

匹配 `readonly __brand: 'X'` 的形状。不要发明新的约定。

## 可辨识联合

用字面量判别字段为变体建模。每个变体共享同一字段名，且每个变体的值唯一，因此不可能的组合无法被表示。

```ts
// Don't. Boolean + optionals lets contradictory states exist.
type DiffState = { loading: boolean; diff?: GitDiff; error?: string };

// Do. Only valid states exist.
type DiffState =
  | { kind: "loading" }
  | { kind: "ready"; diff: GitDiff }
  | { kind: "error"; error: string };
```

选择一个判别字段名（`kind`、`type`、`tag`）并坚持使用它。

## 构造式建模

用全都合法的部分构造类型，而不是用运行时检查来限制一个宽松类型。

通过可变元组表示非空：

```ts
type NonEmpty<T> = [T, ...T[]];

// Don't: T[] plus a length check every caller must repeat
function pickWinner(entries: string[]): string {
  if (entries.length === 0) throw new Error("no entries");
  return entries[Math.floor(Math.random() * entries.length)];
}

// Do: an empty value of the type can't exist
function pickWinner(entries: NonEmpty<string>): string {
  return entries[Math.floor(Math.random() * entries.length)];
}
```

当收到普通的 `T[]` 时，用类型守卫收窄一次。这个事实随后会随类型一起传递：

```ts
const isNonEmpty = <T>(arr: T[]): arr is NonEmpty<T> => arr.length > 0;
```

偶数长度，用成对表示：

```ts
type Pairs<T> = [T, T][];
```

时间范围，用开始时间加时长表示：

```ts
// Don't: a comment holds the invariant
type TimeRange = { start: Date; end: Date }; // start <= end

// Do: a negative range can't be written; derive end when needed
type TimeRange = { start: Date; durationMs: number };
```

让 `durationMs` 保持普通数字。只有当原始数字可能被传进期望时长的位置时才给它加品牌（参见“品牌类型”），不要条件反射地加。选择让坏状态无法构造的表示方式，然后在其上暴露你需要的读取方式（`pairs.flat()`、`rangeEnd()` 辅助函数）。

## 最简单的全函数类型

不要强化所有类型。只要对它的每个操作都是全函数，就保留 `T[]`：

```ts
const sum = (xs: number[]) => xs.reduce((a, b) => a + b, 0); // [] is 0, fine
```

当宽松类型迫使其使用处说谎时才强化。迹象包括 `!`、`arr[0] as T`，以及抛出“绝不应该发生”的错误：

```ts
// Don't: partiality smuggled past the compiler
function newestSession(sessions: Session[]): Session {
  return sessions.at(0)!;
}

// Do: strengthen the input; the assertion disappears
function newestSession(sessions: NonEmpty<Session>): Session {
  return sessions[0];
}
```

把结果弱化为 `Session | undefined` 是另一种全函数签名。

## `unknown` 优于 `any`

外部数据始终是 `unknown`。使用前先收窄。

```ts
// Don't
function handle(input: any) {
  return input.foo.bar;
}

// Do
function handle(input: unknown) {
  if (typeof input === "object" && input !== null && "foo" in input) {
    // narrowed; compiler verifies access
  }
}
```

外部来源包括 RPC 负载、`JSON.parse`、`postMessage`、IPC、文件内容、环境变量、数据库结果。

## Schema 优于手写守卫

在为外部数据逐属性手写类型守卫之前，先看看仓库已有的运行时 schema 库和现有 schema。让一个 schema 负责验证，并从它派生 TypeScript 类型。不要同时维护一个 schema、一个重复的接口和一个可能与它们漂移的守卫。

```ts
import { z } from "zod";

const UserSchema = z.object({
  id: z.string().uuid(),
  role: z.enum(["admin", "member"]),
});

type User = z.infer<typeof UserSchema>;

function parseUser(input: unknown): User {
  return UserSchema.parse(input);
}
```

当失败是预期分支时使用 `safeParse`。当仓库使用其他 schema 库时，使用等价的推断辅助函数。不要为一个守卫新增 schema 依赖。这条规则优先使用代码库已经信任的 schema 系统。

## 不用 `as` 类型转换

每个 `as` 都是潜在的运行时崩溃。只在类型系统验证了该断言之后才转换。

```ts
import { z } from "zod";

// Don't
const user = data as User;

// Don't
function isUser(data: unknown): data is User {
  return typeof data === "object" && data !== null && "id" in data;
}

// Do
const userSchema = z.object({ id: z.string(), name: z.string() });
type User = z.infer<typeof userSchema>;

function parseUser(data: unknown): User {
  return userSchema.parse(data);
}
```

当类型先定义时，用该类型标注验证器所证明的类型。这样编译器会拒绝证明内容少于该类型的验证器。从下面的对象中删去 `name`，该赋值就会编译失败。

```ts
type User = { id: string; name: string };

const userSchema: z.ZodType<User> = z.object({ id: z.string(), name: z.string() });
```

当从现有代码中重构掉 `as` 时，找出 TypeScript 无法推断的原因：

- 缺少判别字段：添加一个，改用可辨识联合。
- 源类型过宽（例如 `Record<string, unknown>`）：收窄它。
- 边界未类型化：用拥有该形状的 schema 解析。只在完全没有 schema 的地方新增 schema。
- 确实无法表达：使用品牌类型或 `satisfies`。

## 收窄层级

从最佳到最后的兜底手段：

1. **可辨识联合的 switch / if。** 编译器会自动收窄。
2. **`in` 运算符。** `"key" in obj` 会收窄到包含该键的变体。
3. **`typeof` / `instanceof`。** 用于基本类型和类实例。
4. **用户定义的类型守卫。** 当上述手段不够时。
5. **`as` 类型转换。** 只在验证之后。

```ts
function area(s: Shape): number {
  if ("radius" in s) return Math.PI * s.radius ** 2; // narrowed to circle
  return s.width * s.height; // narrowed to rect
}
```

## 类型守卫

守卫必须真正验证其断言。说谎的守卫比 `as` 更糟。

```ts
function isCircle(s: Shape): s is Shape & { kind: "circle" } {
  return s.kind === "circle";
}
```

尽可能优先使用判别字段收窄。

## 穷尽性

在 default 分支中，把判别字段赋值给一个 `never` 类型的局部变量。

```ts
// Value-returning switch
function area(s: Shape): number {
  switch (s.kind) {
    case "circle":
      return Math.PI * s.radius ** 2;
    case "rect":
      return s.width * s.height;
    default: {
      const _exhaustive: never = s;
      return _exhaustive;
    }
  }
}

// Void switch
function handle(s: Shape): void {
  switch (s.kind) {
    case "circle":
      drawCircle(s);
      break;
    case "rect":
      drawRect(s);
      break;
    default: {
      const _exhaustive: never = s;
      void _exhaustive;
    }
  }
}
```

在返回值的 switch 中使用 return 风格，在语句式 switch 中使用 void 风格。

## `satisfies` 优于 `as`

`satisfies` 在验证的同时不会拓宽字面量类型。

```ts
// Don't. Widens, loses literal types.
const config = { theme: "dark", cols: 3 } as Config;

// Do. Validates AND preserves literal types.
const config = { theme: "dark", cols: 3 } satisfies Config;
// config.theme is "dark" (literal), not string
```

## 边界验证

在数据进入时验证一次。内部信任类型。参见 **boundary-discipline** 原则技能。

- **线格式**（proto、JSON-RPC）：用 `ignoreUnknownFields` 解析，使向前兼容的改动不会破坏旧客户端。
- **持久化 JSON：** 带版本号的 blob，并在解析周围加 try/catch。
- **不要重新验证**调用链深处。

## 从 Schema 派生类型

当 `.proto`、OpenAPI 规范、GraphQL schema 或数据库迁移已经定义了某个形状时，从生成的类型派生，而不是复制它们。

```ts
// Don't. Duplicate shape, drifts when the schema changes.
type CheckSummary = {
  totalCount: number;
  checks: { name: string; status: string }[];
};
function renderChecks(s: CheckSummary) {
  /* ... */
}

// Do. Derive from the generated schema type.
import type { ChecksMessage } from "<generated module>";
function renderChecks(s: Pick<ChecksMessage, "totalCount" | "checks">) {
  /* ... */
}
```

在编写新接口之前，先考虑 `Pick`、`Omit`、`Parameters`、`ReturnType`、`Awaited`、`typeof`。

## 对象参数

```ts
// Don't. Swap two args, still compiles.
openFile(uri, {
  startLineNumber: 10,
  startColumn: 1,
  endLineNumber: 10,
  endColumn: 1,
});

// Do. Order-independent, self-documenting.
openFile({
  uri,
  selection: {
    startLineNumber: 10,
    startColumn: 1,
    endLineNumber: 10,
    endColumn: 1,
  },
});
```

在热路径上跳过：逐帧渲染、分词器、解析器，以及紧密循环中任何分配成本重要的地方。
