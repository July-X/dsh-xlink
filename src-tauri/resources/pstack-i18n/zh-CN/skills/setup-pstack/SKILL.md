---
name: setup-pstack
description: 配置 pstack 每个角色使用的模型以及推理预算。检测你当前可用的模型，并写入一条始终应用的规则，用它覆盖技能默认值。用于 /setup-pstack、“配置 pstack 模型”、“pstack 预算”，或更改 pstack 的模型选择。
---

# 配置 pstack

写入 `~/.cursor/rules/pstack-models.mdc`，这是一条始终应用的规则，用来设置 pstack 各角色的模型。

## 步骤

### 1. 检测可用模型

枚举你在此会话中能传给 `Task` 子智能体的模型 slug。这是最可靠的来源。如果 Cursor 还提供了列出用户有权使用的模型的 models API 或 CLI，优先使用它以保证完整性。如果检测不到任何模型，请让用户粘贴他们有权访问的 slug。绝不要写入你尚未确认可用的真实 slug。别名 `inherit-parent` 和 `auto` 始终有效，即使无法检测到它们作为 slug。

### 2. 加载当前状态

默认的角色到模型映射是下面第 5 步所示的规则形态。如果 `~/.cursor/rules/pstack-models.mdc` 已存在，读取它，并把其中的 `# budget` 行和各角色值当作当前选择。否则从这些默认值开始。某一行中的角色不在第 5 步中（例如 `hardest tasks`、`architect runners`、`reflect tooling` 或 `why investigators`），说明它来自已退役的角色，删除它。

较早的默认值会在面板席位中放入另一个 Gemini 模型，然后是 `gemini-4-neon-high`。因此，在任何规则里，如果面板角色（`arena runners`、`arena cross-judge pool`、`interrogate reviewers`）中出现 `gemini-4-neon-high` 条目，或出现 `gemini-4-*` 中除 `gemini-4-neon-*` 之外的条目，那都是旧的默认值。每个这样的条目都改为 `gemini-4-neon-xhigh`。其他任何层级上的 Gemini 4 Neon 条目都是用户的选择，保留不动。告诉用户你替换了哪些条目。

没有 `# defaults: 3` 行的规则来自较旧的设置。那种设置会为每个角色写一行，因此其中有些值是旧默认值，而不是用户选择。在第 3 步之前，替换以下值：

- `arena cross-judge pool` 列表恰好包含一个 `claude-fable-*` 条目、一个 `claude-opus-*` 条目和一个 `gemini-*` 条目（顺序不限）时，改用该角色第 5 步中的列表。Fable 和 Opus 属于同一厂商，所以 Fable 条目只能在 Opus 条目也能评审的地方评审。
- `# budget: unlimited` 行改为 `large`，因为任何角色都不会运行到高于 `xhigh`。
- 如果规则中也没有 `# defaults: 2` 行，那么匹配 `grok-*` 的 slug 就是旧 slug。`feature, refactoring`、`bug-fix`、`perf-issue`、`hillclimb` 或 `swarm workers` 中的旧 slug 改用该角色第 5 步的默认值。在面板角色（`arena runners`、`arena cross-judge pool`、`interrogate reviewers`）中，如果列表恰好包含一个 `claude-opus-*` 条目和一个旧 slug（顺序不限），改用该角色第 5 步的列表。在其他任何列表中，每个旧 slug 都改为 `claude-opus-5-5-high-fast`。

其他所有值都是用户的选择，保持不变，包括其他任何角色中的旧 slug，以及所有 `inherit-parent` 或 `auto` 值。告诉用户你替换了哪些值。

### 3. 确定预算、映射并确认

**（a）询问预算。** 优先使用 AskQuestion 而不是自由文本。提供以下三个选项，使用这些确切的标签；如果规则中记录了当前预算，也一并说明。没有规则时，说明 `large` 与技能默认值一致。

- `large — xhigh reasoning`
- `medium — high reasoning`
- `small — medium reasoning`

**（b）应用预算。** 从技能默认值构建工作表；重新运行时，保留任何你按模型家族、列表或别名（`inherit-parent`、`auto`）改动过的角色。模型家族是 **arena** 技能的 Phase A 所定义的那些，因此 Fable 自成一家族。每个角色都有一个目标 effort，它是该角色默认值的 effort 按预算移动后的结果。`large` 保持不变，`medium` 沿阶梯 `xhigh` > `high` > `medium` > `low` 降低一档，`small` 降低两档。任何角色都不会运行到高于 `xhigh`，到达阶梯底部的目标保持不变。大多数默认值位于 `xhigh`，每个预算标签也指明了这些默认值会落到哪里。把角色中每个真实 slug（包括面板条目）的 effort token 设为该角色的目标值。effort token 是最后一个 token，或者在以 `fast` 结尾时是倒数第二个。如果结果不是检测到的 slug，就用同一家族中检测到的、effort 不高于目标的最高 effort slug；否则把该角色标记为需要选择。`inherit-parent` 和 `auto` 不变。因此 `medium` 会把 `claude-opus-5-5-xhigh-fast` 变成 `claude-opus-5-5-high-fast`，把 `claude-opus-5-5-high-fast` 变成 `claude-opus-5-5-medium-fast`；而 `small` 会把它们变成 `claude-opus-5-5-medium-fast` 和 `claude-opus-5-5-low-fast`。Opus 5.5 始终使用其 `-fast` slug，因此所有 Opus 5.5 值都以 `-fast` 结尾。Fable 5.2 和 Gemini 没有 fast slug，因此绝不要为它们写入 fast slug。Gemini 4 Neon 的 slug 从 `low` 到 `xhigh`，没有 `max` 或 `fast` slug，所以它的席位使用 `gemini-4-neon-xhigh`，也就是它的最高 slug。面板角色中的 Gemini 4 Neon 条目采用它自己的目标值，即 `xhigh` 按预算移动后的结果：`large` 保持 `gemini-4-neon-xhigh`，`medium` 写入 `gemini-4-neon-high`，`small` 写入 `gemini-4-neon-medium`。

**（c）展示角色并确认。** 展示每个角色及其模型，把不在检测集合中的真实 slug 标记为需要选择。同时列出第 2 步删除的每一行。询问是原样接受还是更改特定角色；选项提供检测到的、effort 在 `xhigh` 或以下的模型，以及 `inherit-parent` 和 `auto`（两者都表示：该角色运行在父对话的模型上，这正是 Auto 用户继续使用 Auto 的方式）。优先使用 AskQuestion 而不是自由文本。对于面板角色（arena runners、interrogate reviewers），值是列表，每个条目运行一个子智能体（包括别名条目），因此列表长度决定数量。`arena cross-judge pool` 也是列表，但 Arena 只运行一个评委。它会按列表顺序，只尝试来自与父模型不同厂商的值，因此请按偏好排序。Fable 和其他 Claude 模型属于同一厂商。`inherit-parent` 或 `auto` 值永远不会担任评委。`swarm workers` 是每个工作器的默认模型，除非竞速或对比为某个分支指定了其他模型。

### 4. 校验

写入的每个真实 slug 都必须位于检测集合中，且 effort 在 `xhigh` 或以下。`inherit-parent` 和 `auto` 始终通过。如果所选的真实 slug 不可用，停下来重新询问。

### 5. 写入规则

写入 `~/.cursor/rules/pstack-models.mdc`，其中包含 `alwaysApply: true`、`# defaults: 3` 行、带有所选标签及该标签所对应 effort 的 `# budget` 行，以及每个角色一行，使用与 poteto-mode 相同的标签。覆盖整个文件，使重新运行保持幂等。形态如下：

```
---
description: pstack per-role model choices (overrides skill defaults)
alwaysApply: true
---
# pstack model configuration. One line per role. Delete a line to fall back to the skill default.
# `inherit-parent` or `auto` as a value: the role runs on the parent chat model (omit Task `model` and spawn `generalPurpose`). Alias entries in a panel list still count toward its fan-out.
# defaults: 3
# budget: large (xhigh)
feature, refactoring: claude-opus-5-5-xhigh-fast
bug-fix: claude-opus-5-5-xhigh-fast
perf-issue: claude-opus-5-5-xhigh-fast
hillclimb: claude-opus-5-5-xhigh-fast
judgment and prose: claude-opus-5-5-xhigh-fast
arena runners: claude-fable-5-2-high, claude-opus-5-5-high-fast, gemini-4-neon-xhigh
arena cross-judge pool: claude-opus-5-5-high-fast, gemini-4-neon-xhigh
swarm workers: claude-opus-5-5-high-fast
interrogate reviewers: claude-fable-5-2-high, claude-opus-5-5-high-fast, gemini-4-neon-xhigh
```

### 6. 确认

告诉用户规则已写入，并将应用于新会话。重新运行本技能会更新它。

### 7. 提供验证技能（可选）

检查项目是否已有驱动真实应用以取得证明的方式（`verify-*` 技能，或现有测试框架）。如果没有，只提供一次：“想不想加一个项目本地的验证技能，让智能体像用户一样驱动应用并证明改动有效？我可以用 /create-verification-skill 生成一个。”如果同意，调用 `/create-verification-skill`（它会在 pstack 安装的任何位置解析：工作区、用户或插件）。如果不同意，继续处理，不要强推。

### 8. 提供形式化验证技能（可选）

检查项目是否已有形式化验证技能（一种对代码运行模型检查器、证明或其他验证器的项目技能）。如果没有，只提供一次：“想不想加一个形式化验证技能，让智能体证明代码的关键性质在范围内所有情况下都成立，而不只是测试触及的情况？我可以用 /create-formal-verification-skill 生成一个。”如果同意，调用 `/create-formal-verification-skill`（它会在 pstack 安装的任何位置解析：工作区、用户或插件）。如果不同意，继续处理，不要强推。
