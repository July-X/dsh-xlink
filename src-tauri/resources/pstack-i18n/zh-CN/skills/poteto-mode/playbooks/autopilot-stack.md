### Autopilot-stack（自动导航栈）

运行 Autopilot-full 手册，但不要合并。

1. **代替步骤 5，停在已验证状态。** 当每个 PR 在其当前 head 上已验证且全绿时停止，然后把 PR 交给操作者。交接之后，没有操作者放行任何人都不推送。每次循环 tick 的提示词都会点名本文件，因此每个 tick 都能看到不合入规则。
2. **只有当 PR 建立在另一个 PR 之上时才堆叠 PR。** 这是步骤 3 的唯一例外。按照 `playbooks/opening-a-pr.md`，把该 PR 的 base 设为另一个 PR 的分支，而不是 trunk。代替步骤 2 中向 trunk 的 rebase，每个 PR 都 rebase 到其父 PR 的分支，栈根则 rebase 到 trunk。下层 PR 出现新 head 时会重新堆叠其上方的 PR；若重新堆叠后 `git patch-id` 未变，该 PR 保留其结论。

**回复：** 列出每个 PR 及其结论，代替汇报合并了什么。
