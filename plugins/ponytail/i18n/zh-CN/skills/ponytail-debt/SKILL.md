---
name: ponytail-debt
description: >
  把所有 `shortcut:` 注释（旧写法是 `ponytail:`）列成一份技术债台账。一次性报告，
  不改任何东西。用于「ponytail 欠的债」「ponytail 当时推迟了什么」「把标记出来的列一下」，
  或 /ponytail-debt。
---

每一个刻意留下的 ponytail 捷径都标着 `shortcut:` 注释，写明它的上限与升级路径
（老代码里可能写的是 `ponytail:`）。这条技能把它们收成一份台账，
让一次推迟不会悄悄地变成永久。

## 扫描

在仓库里 grep 注释标记，跳过 `.git` 以及 `.gitignore` 文件忽略的一切
（依赖、构建产物、缓存，任何技术栈皆如此）：

`git grep --no-index --exclude-standard -nE '(#|//|/[*]) ?(shortcut|ponytail):'`  （你的技术栈用别的注释前缀就补上）

用户指定了自己的标记词（`/ponytail-debt TODO`）就 grep 那个词。

每一处命中是台账的一行。注释前缀会把「只是提到这个约定」的散文挡在台账之外。
跳过不是推迟的命中，比如讲快捷键的说明。

## 输出

每个标记一行，按文件分组：

`<file>:<line>, <what was simplified>. ceiling: <the limit named>. upgrade: <the trigger to revisit>.`

约定是 `shortcut: <ceiling>, <upgrade path>`，所以上限与触发条件直接从注释里取。
每行还要标负责人？加 `git blame -L<line>,<line>`。

把腐坏的风险标出来：任何没写升级路径或触发条件的标记注释都打上 `no-trigger` 标签，
它们就是会悄悄烂掉的那一批。

结尾写 `<N> markers, <M> with no trigger.` 什么都没找到：`No shortcut debt. Clean ledger.`

## 边界

只读只报，不改任何东西。要把它固化下来，问过用户再把台账写进文件
（例如 `PONYTAIL-DEBT.md`）。一次性。
