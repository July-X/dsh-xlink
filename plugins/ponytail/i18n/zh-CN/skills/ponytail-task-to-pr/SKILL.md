---
name: ponytail-task-to-pr
description: >
  把一项任务变成一个 GitHub PR，然后持续评审并修复，直到没有遗留问题：
  包括 worktree、分支、代码、测试、PR，以及最多 10 轮评审，每轮都由一个
  全新的 ponytail-review 智能体发布行内评论，这些评论会被修复、答复并解决。
  它会向 GitHub 推送和发布内容，因此仅在用户明确点名调用 /ponytail-task-to-pr
  时才运行，绝不能自行运行。
  接受工单 URL 或 ID、纯文本、聊天中讨论的任务，
  或用于继续推进某个已有开放 PR 的 PR 链接。
disable-model-invocation: true
---

# 从任务到 PR

把一项任务从请求推进到干净、已评审的 PR。让 PR 保持开放，
交由用户合并。

需要 git、一个 GitHub 仓库、已登录的 `gh` CLI，以及随 ponytail 一起提供的
`ponytail-review` 技能。

## 1. 获取任务

- 参数是某个开放 PR 的链接：继续处理该 PR，不要新开 PR。任务就是该 PR 上仍然开放的事项。
  用 `gh pr view <n> --comments` 读取它。步骤 2：在该 PR 的分支上工作，
  使用已经检出该分支的 worktree（`git worktree list`），否则新建一个 worktree；
  不要创建分支。跳过步骤 3。步骤 4：从该 PR 上已经被驳回的发现中填充决策列表，
  把轮次计数器设为该 PR 上最高的 `ponytail-review (round N)` 之后的下一个，
  先执行 4b 和 4c，
  然后再继续 4a。
- 参数是 URL 或工单 ID：读取该工单。GitHub issue：`gh issue view <n> --comments`。
  任何其他系统（BrainJar、Notion、Linear、Jira……）：使用对应的连接器或 MCP 工具。
  没有适用于该系统的工具：请用户粘贴工单文本。
  绝不猜测工单内容。
- 参数是纯文本，或没有参数：任务就是这段文本加上
  对话中讨论过的内容。
- 用一两句话复述任务，并用平实的语言给出计划。
  说明计划包括推送分支、打开 PR、发布评审，
  以及在 GitHub 上回复并解决评论。等待用户放行，
  然后执行已批准的工作流。
  扩大范围之前先询问。

## 2. Worktree 与分支

- 如果当前检出是一个链接的 worktree，就复用它。比较
  `git rev-parse --path-format=absolute --git-dir --git-common-dir` 输出的绝对路径。
  路径不同即表明它是链接的 worktree。
- 否则从最新的默认分支创建 worktree：如果你的宿主有 worktree 工具就用它，
  否则用 `git worktree add`。如果你的宿主能把 worktree 或 PR 链接到聊天中
  （Codex desktop：`create_attachment`），
  就执行链接。
- 始终创建特性分支。如果仓库有分支命名规范就遵循它，
  否则使用 `feat/<ticket-id>-<short-slug>` 或 `fix/<short-slug>`。

## 3. 实现并打开 PR

- 实现任务。运行仓库已有的测试和 linter。
  以退出码作为关卡。
- 提交、推送，并用 `gh pr create --body-file "<file>"` 打开 PR。
  遵循仓库的 PR 模板。写明改了什么、为什么改、如何测试，
  以及工单链接（如有）。

## 4. 评审循环

维护一个从 1 开始的轮次计数器，以及一份 **决策** 列表：你驳回的发现，
每条都附带原因。

### 4a. 评审（全新智能体）

每一轮都启动一个没见过本次对话的新智能体，让它以全新的眼光评审，
并等待它的回答：

- Claude Code：使用 Agent 工具，类型为 general-purpose，不要用 fork。
- Codex：使用 `spawn_agent`，并设置 `fork_turns="none"`。
- 其他支持子智能体的宿主：使用它的子智能体工具，不要传入本次对话。
- 没有子智能体：用下面的提示词启动你的智能体 CLI 的一次全新的无界面运行
  （例如 `claude -p` 或 `codex exec`）。
  如果这也无法做到，就只根据 diff 自行评审，
  并在报告中说明这次评审不是独立的。

它的提示词：

> 评审 PR `<url>`。代码检出在 `<worktree path>`。这是
> 第 `<N>` 轮评审。不要改动代码。用户已批准将该评审
> 发布在该 PR 上。
> 1. 对 PR 应用 `ponytail-review` 技能：用你的技能工具加载它，
>    或阅读 `<path of ponytail-review/SKILL.md, in the same skills
>    folder as this skill>`。
> 2. 这些决策已经确定。除非你有新的具体案例，否则不要再次报告：
>    `<decisions list, or "none">`。
> 3. 将所有发现作为一次 GitHub 评审发布，event 为 `COMMENT`：把 JSON
>    `{"event":"COMMENT","body":"...","comments":[{"path":"...","line":N,"side":"RIGHT","body":"..."}]}`
>    写入临时文件并运行
>    `gh api repos/{owner}/{repo}/pulls/<n>/reviews --input <file>`。
>    每个发现一条行内评论，放在它针对的代码行上（涉及范围时使用 `start_line`
>    加 `line`）。每条评论正文都以
>    `**ponytail-review (round <N>): <Must fix|Should fix|Nice to have>**`
>    开头，然后包含该发现的四个部分。
> 4. 只要有一条评论位于不属于 PR diff 的行上，GitHub 就会拒绝整个评审。
>    对照 `gh pr diff <n>` 检查每一行。落在 diff 之外的
>    发现，放到它所属的最近改动行上，
>    或放进评审正文。
> 5. 没有发现：发布一条只包含正文的评审，正文为
>    `ponytail-review (round <N>): no findings.`
> 6. 回答每组发现的数量以及评审 URL。

### 4b. 收集所有未决项

收集所有作者的评审讨论串、评审正文和 PR 评论，
而不只是评审智能体的。

```bash
gh api graphql -F owner='{owner}' -F repo='{repo}' -F pr=<n> -f query='
query($owner:String!,$repo:String!,$pr:Int!){repository(owner:$owner,name:$repo){pullRequest(number:$pr){
  reviewThreads(first:100){nodes{id isResolved isOutdated path line
    comments(first:50){nodes{author{login} body url}}}}
  reviews(first:50){nodes{author{login} body state submittedAt url}}
  comments(first:100){nodes{author{login} body createdAt url}}}}}'
```

- 未解决的 `reviewThreads`：每一条都需要回答。
- 评审正文和普通 PR 评论：每一条提出了要求且你尚未回答的
  都需要处理。
- 只有正文以 `**ponytail-review` 开头的评论才来自评审智能体。
  其他一切都来自人类或其他工具。

### 4c. 判断、修复、回答、解决

对每个未决项决定以下之一：

- **真实问题：** 无论评审严重级别如何都要修复：
  must fix、should fix 和 nice to have 全部修复。
- **误报：** 评审者是错的。
  用代码中的具体案例证明。
- **有意设计：** 评审者不知道的产品或设计决策
  （来自工单、对话、仓库文档或更早的 PR）。

不要仅仅因为某个发现被写下来就接受它，
也不要仅仅因为要额外工作就驳回它。
无法判断某件事是否是有意设计时：向用户提出这一个问题，同时继续处理其余事项。

然后，按此顺序：

1. 运行测试、提交、推送。使用普通提交，不要强推，
   这样评论会留在原来的行上。
2. 在 GitHub 上回答每一项，使用平实的英文：
   - 已修复：`Fixed in <short sha>: <what changed>.`
   - 误报或有意设计：用一两句话说明原因。

   讨论串回复：
   ```bash
   gh api graphql -f id='<thread id>' -F 'body=@<file>' -f query='mutation($id:ID!,$body:String!){addPullRequestReviewThreadReply(input:{pullRequestReviewThreadId:$id,body:$body}){comment{url}}}'
   ```
   评审正文或普通 PR 评论（无法解决，只能回答）：
   把要点和回答写入一个文件，然后运行
   `gh pr comment <n> --body-file "<file>"`。
3. 解决讨论串：
   ```bash
   gh api graphql -f id='<thread id>' -f query='mutation($id:ID!){resolveReviewThread(input:{threadId:$id}){thread{isResolved}}}'
   ```
   有一个例外：来自 **人类** 且被你驳回（误报或有意设计）的讨论串
   会得到回答，但保持 OPEN，以便对方可以回复。
   你修复的讨论串，以及所有评审智能体的讨论串，
   都会被解决。
4. 把每个被驳回的发现加入决策列表。

### 4d. 继续还是结束

- 当最后一轮的评审智能体报告没有发现，且唯一未解决的讨论串是
  你已回答并保持开放的人类讨论串时，即告完成。
- 否则：轮次计数器加 1，回到 4a。
- 第 10 轮之后仍有未决项：停下。
  告诉用户还剩什么，并询问是否应继续运行更多轮。

## 5. 报告

PR 链接、轮次数、修复了什么、驳回了什么及原因、
哪些人类讨论串仍未解决并在等待回答，
以及该 PR 已开放供用户合并。
