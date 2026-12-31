---
name: statechart
description: "使用 TLC 或 Lean 4 证明检查 TLA+ 模型，并将其绘制为 Mermaid。为 TLA+ 报告最短 bug 路径，为 Lean 4 报告通俗语言的引理图、证明树、缺口、失败步骤、原生代码和自定义公理。用于 /statechart。"
disable-model-invocation: true
---

# Statechart

用操作者自己的话，描绘 TLA+ 系统如何在状态之间迁移，或 Lean 4 证明如何展开。

## 运行

`scripts/statechart` 会使用 Node 22.18 至 22.x、Node 23.6 或更高版本、Bun 1.1.5 或更高版本，或 Deno 2.0 或更高版本来运行 `scripts/statechart.ts`。在原生 Windows 上，请使用 Node 22.18 至 22.x 或 Node 23.6 或更高版本运行 `node --disable-warning=ExperimentalWarning <skill dir>/scripts/statechart.ts`。第一个位置参数选择 TLA+ 或 Lean 4 模式。在两种模式下，`--out DIR` 都必须是新目录或空目录。

### TLA+ 模型

在仓库之外的临时文件夹中工作，编写 TLA+ 规约及其配置，然后运行：

```sh
<skill dir>/scripts/statechart SPEC.tla [--config FILE] [--view FILE] [--out DIR]
```

首次 TLA+ 运行会通过 mise 安装 TLC 和 Java，并且需要网络访问。`--tactics` 仅适用于 `.lean` 文件，对 `.tla` 输入会以退出码 2 退出。

### Lean 4 证明

对一个固定使用 Lean `v4.34.1` 的 `.lean` 文件运行，或对一个没有 `lean-toolchain` 的独立 `.lean` 文件运行：

```sh
<skill dir>/scripts/statechart FILE.lean THEOREM [--view FILE] [--tactics] [--out DIR]
```

- `THEOREM` 接受完整声明名，或 `FILE.lean` 中唯一的点分后缀。unsafe 声明和非定理定义会以退出码 2 退出。
- 将 `--out` 指向仓库之外的临时文件夹，以免图表留在你的 checkout 中。未提供 `--out` 时，输出会写到 `FILE.lean` 旁边的 `<short-theorem>-proof`。
- `--view FILE` 将用平实语言编写的视图模块应用到 `lemmas.mmd` 和 `proof.mmd`。
- `--tactics` 会在 `proof.mmd` 的方框中显示原始 Lean tactic 行。
- `--config` 仅适用于 TLA+ 规约，对 `.lean` 输入会以退出码 2 退出。
- 工具链查找会依次检查 `LEAN_SYSROOT`，然后从包根目录检查 `PATH` 上的 `lean` 和 `lake`，再检查针对 `v4.34.1` 固定的 `mise` `http:lean` 安装。每个解析出的二进制都必须报告 `v4.34.1`。任何其他固定版本或版本都会以退出码 2 退出。
- 对 Lake 包运行时，会在原位置调用 `lake setup-file`。`lake setup-file` 会写入被 gitignore 的 `.lake/` 文件夹，并可能在包中没有 `lake-manifest.json` 时创建该文件。请先将 Lake 包复制到临时文件夹，以免 `.lake/` 留在你的 checkout 中。

## TLA+ 工作流

### 编写规约

- 把操作者认可的每条规则写成一个 `INVARIANT`。规则可以检查屏幕、结果、存储值或消息。添加规则所需的任何变量，绝不要为了让规则成立而弱化规则。
- 将 `Next` 写成动作的析取，例如 `YouPressPlay \/ YouPressStop`。否则 TLC 会将每一步都命名为 `Next`。
- 没有出边的状态会破坏 `NoDeadlock`，即使它是一个有效的结束状态。如果已有 `INVARIANT` 或 `PROPERTY` 使用了 `NoDeadlock`，则规则名为 `CHECK_DEADLOCK`。向 `Next` 添加一个空操作的结束状态动作，例如 `Done == phase \in {"paid", "failed"} /\ UNCHANGED vars`，并在 `step()` 中为它设置标签。

### 选择 TLA+ 图表

把操作者的状态标签、箭头标签、阶段、颜色和标题放进 `--view FILE` 模块。它的 `state(vars)` 导出决定图表形状：

- 字符串绘制扁平图表：`export const state = (v) => (v.paid ? "Paid" : "Paying");`
- 数组绘制父状态：`export const state = (v) => v.main.split(".");`
- 对象为每个键绘制一个并行区域：`export const state = (v) => ({ Playback: v.playback, Volume: v.volume });`

用操作者看得到或关心的内容来标记状态，例如“Paying”或“Lease held, write pending”，而不要使用变量名。在 `vars` 中，TLA+ 序列是以 1 为起始键的对象，因此 `v.pc[1]` 就是 `pc[1]`。集合是数组。

导出 `step(action, from, to)`，根据 TLC 动作名以及前后的 `vars` 为箭头设置标签。写出操作者看到发生了什么，例如“你按下播放”或“连接失败”，不要使用代码或 TLA+ 动作名。当两个动作产生相同的图表迁移时，给它们相同的标签，让它们共用一个箭头。

当某一步需要条件时，用操作者的话将它附加在方括号中，例如 `you press play [while the file loads]`。在区域图表中，对其他区域省略方括号条件。命令会自动添加其他区域的条件，例如 `[when Offline]`，而自定义方括号会覆盖它们。当一个未标注的值决定目标状态时，在标签中写明结果，例如“名单读取失败”。

视图还可以导出三个可选属性：

- `group(vars)` 返回阶段名。当图表状态对应的模型状态属于不同分组时，该图表状态不获得颜色。
- `colors` 将每个分组名映射到 `blue`、`orange`、`purple`、`yellow`、`teal`、`tan` 或 `pink`。
- `title` 设置图表标题。

让 `state()`、`group()` 和 `step()` 只依赖它们的参数。命令对每个模型状态最多调用一次 `state()` 和 `group()`，对每一步最多调用一次 `step()`，并在图表和 `report.md` 中复用这些结果。

图表会省略停留在同一个状态标签内部的步骤。当操作者必须看到这类步骤时，请拆分标签。

目标是 20 条或更少的箭头。首先粗化 `state()` 标签。合并行为相似的值，并去掉操作者不需要的细节，例如返回值不会带来任何变化的进行中调用。保留每个 bug 路径上的状态和每个标记。绝不要把 `breaks` 状态变成 `mayBreak`，也不要合并破坏不同规则的状态。如果图表仍然过于繁杂，对不需要的步骤（例如全局重置或重复箭头）让 `step()` 返回 `null`。隐藏步骤时，请遵循四条规则：

- 确保每个图表状态都能通过箭头从某个起始状态到达。
- 确保模型中能够迁移的每个图表状态至少有一条出边箭头。
- 要么隐藏一条箭头背后的所有步骤，要么一个都不隐藏，以免缩窄该箭头的条件。
- 在交接说明中列出被隐藏的步骤。

### 阅读 TLA+ 报告

- 当一个状态背后的所有模型状态都破坏某条规则时，该状态获得 `breaks`；当只有部分模型状态破坏规则时，获得 `mayBreak`。图例按标记列出被破坏的规则，并将多条规则合并到同一个标记上，因此要在交接说明中指出哪个状态破坏了哪条规则。在区域图表中，当包含某状态的每一种区域状态组合都可能破坏规则时，该状态获得标记。当某个组合可能破坏规则且其中没有任何状态带有标记时，该组合中的每个状态都会获得标记。
- TLC 会继续探索已破坏的状态之后的状态，因此图表包含 bug 之后的状态，并且无界模型可能永远运行下去。保持常量较小，或添加 `CONSTRAINT`。
- 使用 `VIEW` 或 `SYMMETRY` 时，TLC 会将等价状态折叠为一个代表状态。箭头可能指向该代表状态，而不是这一步实际到达的状态；`report.md` 会在出现这种情况时予以说明。
- TLC 会检查越过 `CONSTRAINT` 或 `ACTION_CONSTRAINT` 的状态上的规则，但不会探索这些状态，也不会检查它们是否死锁。只有当最短 bug 路径终止于某个越界状态时，图表才会绘制该状态，并且 `report.md` 会给出这条路径。TLC 还会检查被 `ACTION_CONSTRAINT` 排除的步骤之后的规则，即使另一条路径到达了下一个状态。只有当最短 bug 路径以某个被排除的步骤结束时，图表才会绘制该步骤。
- 命令按所写的配置使用单个 worker 运行 TLC。当某条规则被破坏时，它移除该规则并重新运行 TLC，直到没有规则被破坏。第一次破坏之后的重新运行会在 100,000 个不同状态处停止。如果重新运行触及该上限或因错误而停止，`report.md` 会在“未检查的规则”（Rules not checked）下列出被跳过的规则，图表也不给它们加标记。这些规则可能成立，也可能被破坏。从配置中移除被破坏的规则，或缩小模型以便检查它们。由于上限模块会改变 TLC 的变量顺序，`PROPERTY` 的重新运行可能返回不同的反例。
- `tlc.out` 保存按所写配置运行 TLC 的输出。当图表省略某条被破坏规则的 bug 路径时，`tlc-RULE.out` 保存找到该路径的那次运行的输出。当 Java 使用 `-XX:+UseParallelGC` 运行且 TLC 重复其第一条警告时，`tlc.out` 只记录一次该警告，因为 TLC 会在 `-tool` 输出中省略重复项。

## Lean 4 工作流

一次运行只对 `FILE.lean` 执行一次 elaboration，并向 `--out` 写入最多四个文件：

- `lemmas.mmd` 以 `flowchart TD` 绘制定理依赖，最多 60 个节点。每个引理顶部是其 docstring 摘要（按词或子句边界截断），下方是其短名称；图例注明 `Arrows mean uses`。实线边只跨越编译器辅助定义。虚线 `via def` 边跨越用户定义、opaque 或 inductive。粗线边标示最短的未证明路径。
- `proof.mmd` 在定理包含 tactic 步骤时以 `flowchart TD` 绘制证明树，最多 40 个块。方框省略类型和绑定器前缀，并去掉嵌套分裂中重复的父前缀，例如 `mp.`。它们会把标准 Lean 分支标签 `mp`、`mpr`、`inl`、`inr`、`zero`、`succ`、`nil`、`cons`、`true` 和 `false` 翻译为平实英文。未使用 `--tactics` 时，方框省略原始 tactic 脚本，展示声明、新的局部假设、调用的引理以及结果：`Proven`、`Unproven gap (sorry)`、`Failing step`、`Open goal` 或 `Depends on unproven gap`。
- `report.md` 列出审计结论、最短未证明路径、完整公理列表、未截断的假设、每个块的目标和 tactic 脚本、引理陈述，以及限定在目标定理范围内的 Lean 诊断信息。
- `facts.json` 保存来自 `scripts/lean/Extract.lean` 的 `format: 1` JSON。

### 编写 Lean 4 视图

将通俗语言的标题、声明摘要、分组名和分支描述放进 `--view FILE` 模块：

- `title` 是字符串或 `{ lemmas?: string, proof?: string }`。
- `lemma(info)` 返回通俗语言的字符串、`{ label, group?, hide? }`、用于隐藏一个干净辅助引理的 `null`，或 `undefined`。
- `group(info)` 返回用于替换原始模块名的通俗语言子图标题、`null` 或 `undefined`。
- `branch(info)` 为证明树节点返回通俗语言的字符串或 `{ label, detail? }`。`info` 携带稳定的 `id` 值，例如 `"root"` 和 `"root.0"`，以及 `goal`、`newHyps`、`tactics`、`lemmas`、`status`、`caseTag`、`rawCaseTag`、`depth`、`isRoot`、`isLeaf` 和 `times`。当 `times > 1` 将具有不同目标的分支折叠时，`info.goal` 为 `""`，`info.newHyps` 为空。
- `caseLabel(tag, info)` 为分裂分支返回通俗语言的边标签，或返回 `undefined`。

编译器强制执行三条可靠性规则：

- 视图永远不能隐藏目标定理、任何带 `sorry` 或失败步骤的节点、任何自定义公理、任何原生计算节点，或任何依赖未证明缺口或公理的引理。如果视图尝试隐藏其中之一，命令会以退出码 2 退出。
- 视图永远不能改变信任类别，也不能将未证明的分支变为绿色。状态类别、红色或琥珀色形状、粗线和信任徽章始终来自 Lean 事实。
- 当视图隐藏一个干净辅助引理时，编译器会在其两侧桥接传递依赖边，保留所有公理使 `checkAxioms` 仍与 `Lean.collectAxioms` 一致，并在图表图例和 `report.md` 中记录隐藏数量。

### 退出码与信任边界

- 退出码 `0` 表示证明已闭合，且最多只使用 `propext`、`Classical.choice` 和 `Quot.sound`。
- 退出码 `1` 表示存在审计发现：`sorry`、目标定理中的失败步骤、未完成的目标、未经检查的原生代码（例如 `native_decide` 或 `Lean.ofReduceBool`），或自定义公理。
- 退出码 `2` 表示参数无效、`--view` 导出有误或违反可靠性规则、不支持的 Lean 版本固定、带 `module` 头的文件、定理缺失或有歧义，或 `checkAxioms` / `checkTree` 不变量校验失败。
- 退出码 `130` 或 `143` 表示 `SIGINT` 或 `SIGTERM` 终止了运行，杀死了 worker 进程组，且没有写入任何内容。

tactic 提取会对包代码执行 elaboration，因此 Lean 图表用于解释证明，不能替代独立构建或公理验证关卡。

## 展示图表

对于 TLA+，以 `mermaid` 代码块展示 `chart.mmd`；对于 Lean 4，先展示 `lemmas.mmd`，并将 `proof.mmd` 作为可选的深入展开。

对于 TLA+，图表上限是按所写配置由 TLC 计数的 500 个状态。超过 500 个状态时，命令只绘制 bug 路径；如果没有规则被破坏，则不写出 `chart.mmd`。它仍会检查每条规则，`report.md` 会给出状态数量和每条 bug 路径。缩小模型以绘制整个图。

当操作者要求图片，或图表过大而无法以文本阅读时，按 `references/render.md` 使用 Pele 渲染图表。除非操作者要求，否则不要使用其他渲染器。

## 交付

向操作者提供每张图表、其 Mermaid 文本，以及将文件重新生成到新的 `--out` 文件夹的命令。

- 对于 TLA+，为每个 bug 添加一行，写明规则、操作者对这条规则的表述，以及 `report.md` 中编号的路径。说明模型省略了什么，以及 `--view` 隐藏了哪些步骤。
- 对于 Lean 4，以通俗语言的引理图表 `lemmas.mmd` 开头，并包含可选的 `proof.mmd` 作为深入展开。列出每条未证明路径和 `report.md` 中的退出结论，并注明 `--view` 隐藏了哪些辅助引理。

当 TLA+ 模型描述代码时，将每条 bug 路径针对真实代码重放为测试或实时复现，每个动作一步。如果 bug 没有发生，在证明并非如此之前，应认为模型有误。
