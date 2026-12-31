### Worktree 与模拟器清理

1. 快照并审计。记录 `df -h /`，然后运行 `scripts/worktree-audit.sh [-b <pr-base-ref>] [repo-path]`（principle-build-the-lever）。不带 `-b` 时，它对照 `origin/HEAD` 检查 `MERGED`，所以当 PR 目标分支不同时传入 `-b origin/<branch>`。它从 `git worktree list` 读取路径，绝不手工输入，因为手写的 `myrepo-worktrees/x` 会漏掉位于 `.cursor/worktrees/myrepo/x` 的那个（principle-encode-lessons-in-structure）。它按大小、年龄、合并状态、未提交工作、PR 状态和最近接触它的对话对每个 worktree 分类，然后建议一个桶。对话记录扫描很慢，所以放到后台运行。
2. 分桶只是建议，不是许可。被固定的对话和活动对话才是真实产物（principle-prove-it-works）。从用户或侧边栏获取这个集合，并交叉核对每个候选。该工具曾把用户固定的某个 worktree 标为 `safe`，所以以固定集合为准。
3. 删除前先核实使用情况。对每个 `verify-recent-chat` 行，或任何你怀疑的项，并行分发子智能体去阅读对话记录，报告该对话是否被固定或仍在进行，以及它触及哪些 worktree（principle-guard-the-context-window，对话记录是批量数据）。被固定的对话会通过后台子智能体在兄弟 worktree 中生成 arena 和复现树，即使它们的名字从未出现在侧边栏，这些树也仍在使用中。按照 Subagents 一节，为每个子智能体选择适合该工作的推理级别。
4. 遇到不可逆损失就暂停。`wip:N` 是 N 个已跟踪的未提交编辑。先展示 diff 并取得决定，因为删除干净 worktree 还能从其分支恢复，但未提交工作会永久丢失。`scratch:N` 是未跟踪的一次性内容，可以安全丢弃，但要列出文件名。按照 Autonomy，干净、已合并且未使用的可以继续。`wip` 和使用中的暂停。
5. 清理已确认的集合。逐个路径运行 `git worktree remove --force <path>`。如果目录因被忽略的构建产物而残留，就 `rm -rf` 它，然后 `git worktree prune`。分支引用会保留，因此不会丢失提交。用 `df -h /` 确认并重新列出。
6. 模拟器和其他回收项。模拟器通常是下一个最大的收益点。`xcrun simctl --set testing delete all`（XCTestDevices 克隆）、`xcrun simctl delete unavailable`，以及 `xcrun simctl runtime list`，然后对旧运行时执行 `runtime delete <id>`。需要时还有更多：Xcode 的 `DerivedData` 和 `iOS DeviceSupport`、`~/Library/Application Support/Cursor`（`state.vscdb.backup`，以及 `snapshots/roots/<root>`，当以某个你作为工作区打开的文件夹命名的 `<root>` 膨胀时）、包缓存（pnpm、uv、brew、yarn）。只清理用户没有说明要保留的缓存。

这是唯一一个在没有代码评审来兜住失误的情况下删除用户状态的 playbook，所以上面的门禁就是评审。

**回复：** 清理前后的 `df -h /` 与回收的空间、清理掉的 worktree，以及每个被保留项的简要原因（被哪个对话占用，或有未提交工作）。
