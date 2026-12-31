# Bugbot 分诊

当 Babysit 手册（`../playbooks/babysit.md`）处理 Bugbot 或评审自动化评论时使用本参考。目标不是默认忽略 Bugbot，而是不再把每条评论都当作必须修改代码的要求。

## 决策标准

在采取行动前，对每个 Bugbot 讨论线程分类：

- `fix`：评论指出了可能的正确性、安全、隐私、数据丢失、认证、计费、迁移、幂等性、竞态或已发布行为问题。在拥有该代码的最低层 PR 中修复，然后用提交 SHA 回复并解决该线程。
- `dismiss`：评论符合已记录的低风险噪声模式，且当前代码/上下文证明该关切不需要改代码。用简短理由回复并解决线程。
- `ask`：评论是新颖的、高严重性的、涉及安全/隐私/数据的，或存在歧义。此时询问用户，而不是猜测。

有疑问时就问。跳过一个噪声性的代码质量评论代价很低；跳过一个真正的数据或安全 bug 则不是。

## 经验模式格式

按以下形态添加未来的模式：

```markdown
### <short pattern name>

- Confidence: candidate | recurring | strong
- Skip when: <conditions that must be true>
- Do not skip when: <risk boundaries>
- Example signal: <phrases or code context that identify the pattern>
- Source: <PR/comment URL or short historical note>
```

`candidate` 用于一两个例子。多次真实 dismiss 之后使用 `recurring`。只有当模式范围窄、经过反复验证且低风险时才使用 `strong`。

## 可复用的跳过候选

### 有意的 UI 或设计系统视觉改动

- Confidence: candidate
- Skip when: PR 描述、截图、设计评审或附近代码明确说明了该视觉改动，且 Bugbot 评论只是复述某个共享视觉默认值发生了变化。
- Do not skip when: 评论指向无障碍、焦点可见性、键盘导航、颜色对比度，或 PR 并未有意改动的组件 API 契约。
- Example signal: 关于焦点轮廓、按钮尺寸、间距或共享组件视觉默认值的评论，且代码所有者回复 "intentional" 或 "intended"。

### Bugbot 看不到的上层栈或栈内用法

- Confidence: candidate
- Skip when: Bugbot 将某个 export、组件、辅助函数或文件标记为未使用，但当前 forge 的 PR 列表和 diff、上层栈 diff 或 PR 上下文显示它被栈中后续 PR 使用。
- Do not skip when: 当前 PR 不属于栈、该符号是公开 API，或所谓的上层栈用法无法验证。
- Example signal: “Exported component is never used”，而人类回复类似 “used upstack”。

### 并行实现期间的临时重复

- Confidence: candidate
- Skip when: PR 有意重复少量代码，以便让新路径与正在删除、替换或持续验证的旧路径并行存在。
- Do not skip when: 重复代码会改变安全、计费、数据访问、API 行为，或一个长期共享抽象显然会降低风险。
- Example signal: “Significant duplication” 或 “duplicated validation logic”，而所有者解释旧路径将被删除，或重复逻辑是有意保持局部的。

### 现有框架或组件不变式已覆盖该警告

- Confidence: candidate
- Skip when: 该关切已经由当前 diff 或附近代码中可见的共享组件、框架契约、类型不变式或单一事实来源保证。
- Do not skip when: 该不变式只是假设而未被强制、依赖时序，或跨越异步/状态边界且值可能发生分歧。
- Example signal: 关于内部 popover 缺少 max-height 的评论，而共享 popover 已强制视口边界；或可空值场景中本地检查的值与传入的值来自同一来源。

### 所有者声明的后续工作或延迟清理

- Confidence: candidate
- Skip when: PR 所有者明确表示该问题是已知后续工作，当前 PR 没有使行为变差，且评论不涉及高风险区域。
- Do not skip when: 智能体在缺少所有者输入时行动、该问题是中/高严重性的产品行为，或延迟会导致新的回归被合并。
- Example signal: “I'll worry about that later” 或 “we'll delete this eventually”。

### 自行撤回或明确判为误报的规则评论

- Confidence: recurring
- Skip when: 评论正文或 Bugbot 后续回复明确表示该发现已撤回、已符合要求或为误报，且智能体能在本地验证相关规则。
- Do not skip when: 唯一证据是人类在高风险问题上说“误报”而没有解释。
- Example signal: 一条文件命名规则评论，其正文说该文件已经符合规则。

## 默认询问

不要自动跳过这些类别，即使此前 PR 忽略过类似问题：

- 安全、隐私、认证、计费、数据保留、训练数据和权限边界相关的发现。
- 高严重性的发现。
- 迁移、schema、幂等性、并发和跨系统行为相关的发现。
- 建议修复很小、且明显降低风险而不改变产品意图的评论。

历史数据显示人类有时会忽略安全/数据流评论。把它们视为所有者的判断，而不是团队级的跳过规则。

## 近期 babysit 中积累的候选经验

在 babysit 期间或之后，如发现对团队有用但尚未成熟的新候选经验，追加到这里。若多个 PR 确认了某个模式，优先把 recurring 候选提升到上面的章节。

### 手动重新实现原生浏览器行为

- Confidence: candidate
- Skip when: 几乎不要跳过。当 diff 用等价手动实现替换原生浏览器行为时（原生 sticky → JS 定位克隆、原生滚动定位 → 转发 wheel/touch 事件、paint-order 遮挡 → masks/clip-path），Bugbot 针对该代码提出的逻辑 bug 发现一直属实。
- Do not skip when: 发现涉及事件转发的缺口（wheel deltaMode、触摸平移、边缘滚动链、tap slop）、mask/clip 命中测试分歧，或此类代码中的 observer 与 React 状态更新时序竞态。默认修复。
- Example signal: “masks 不影响命中测试”、“overlay 阻塞滚轮滚动”、“忽略 deltaMode”、“在 IntersectionObserver 回调中先于 React 应用状态运行”。
- Source: 一个 sticky 遮挡 PR：六轮 Bugbot 检查，约十八个发现，全部修复而非忽略。

### 契约测试漂移声明可以廉价验证——先运行测试

- Confidence: candidate
- Skip when: 绝不要跳过验证本身；它只需一条命令。当某个 PR
  提交了固定协议或文档文本的契约测试（对
  SKILL.md 的 regex，或文档措辞的快照），而 Bugbot 声称“测试不再
  匹配文档”（或反过来）时，先在该 PR 最新提交上运行该测试，
  再分类。失败的运行从经验上确认了该说法；通过的运行则是
  用于 dismiss 回复的具体反证。
- Do not skip when: 不适用——这是验证捷径，不是 dismiss
  模式。注意，重复轮次中的精简 dismiss 启发式在这里会误判：
  固定散文的测试发生漂移，恰恰是因为此前修复轮次编辑了散文。
- Example signal: “Contract test omits the pre-fix wait”，出现在一个此前
  修复提交改写了被固定段落的 PR 中；在最新提交上运行该测试，恰好
  在所指断言上失败。
- Source: 一个固定散文的 PR，经历了八轮 Bugbot；该说法在第 7 轮
  仍然属实，尽管此前每一轮都已修复并解决。

### 过期安全评审发现已在同一 PR 后续修复

- Confidence: candidate
- Skip when: 自动化安全评审（或类似机制）声称缺少 authz/validation 调用，而当前 PR 最新提交明显已包含该确切门禁（并带有测试），通常是在评审运行之后的后续加固提交中添加的。
- Do not skip when: 所指的辅助函数对当前讨论的主体是空操作，检查在它守护的副作用之后才运行，或缺少对所述主体的覆盖。
- Example signal: 一个 HIGH 级“缺少授权检查”发现，而最新提交上在副作用之前已经调用了确切守卫。
- Source: 一个 webhook 端点 PR，其加固提交晚于评审运行。

### 扩大故意收窄的错误条件会掩盖真正的错误

- Confidence: candidate
- Skip when: 该发现要求把一个窄错误条件（特定的
  `errno`、错误码或状态类别）扩大为 catch-all，而这种窄性
  编码了真实区别。典型形态是依赖降级回退
  以 `ENOENT` 为门禁：“binary is not installed”与
  “the command ran and failed”是不同情况。对任何非零退出都重试，会
  针对回退路径重新运行一次合法失败（未找到、认证过期、网络），
  然后报告回退的错误，从而掩盖真正的错误。
- Do not skip when: 窄条件漏掉了同一类别中的情况
  （另一种“binary unusable”errno，例如 `EACCES`，另一种传输层
  失败），未处理的路径会丢失数据或留下部分状态，或重试
  是幂等的 AND 原始错误仍然被暴露。
- Example signal: “only retries when X fails with ENOENT … never tries the
  fallback even when a working Y exists”，指向的代码中回退是为了
  缺失依赖而存在，而不是为了失败的操作。
- Source: 一个 CLI 重命名 PR，其回退是为了缺失的二进制而存在，而不是
  为了失败的命令。
