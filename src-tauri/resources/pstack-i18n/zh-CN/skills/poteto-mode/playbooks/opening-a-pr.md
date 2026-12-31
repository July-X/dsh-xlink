### Opening a PR（开启 PR）

在每个其他手册的末尾调用。

在基于 trunk 的 git worktree 中工作，不要把无关工作带进去。Rebase 成小而可落地的一系列提交。提交前对 diff 运行来自 `cursor-team-kit` 的 `/deslop`。

标题：`type(scope): subject`，当有某个真实符号承载这次改动时，就写出该符号。正文：一份 40 行以内、一分钟能读完的简报，按此顺序使用这些 `##` 标题，空章节省略：`## Why`、`## What changed`、`## Scope`、`## Tradeoffs`（只写审查者本来会追问的被否决备选方案）、`## Blast Radius`、`## Verification`。

按 base 分支堆叠后续 PR。通过本次运行的 PR 工具以 `draft: false` 打开可供审查的 PR。如果没有该工具，就使用不带 `--draft` 的 `gh pr create`；当 Origin 的 CLI 能解析出仓库时，使用 `origin pr create --status open`。打开 PR 不会启动 babysit。
