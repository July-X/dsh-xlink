### Investigation

**你拥有答案。规划、路由、撰写。**

调查请求是只读的。它们产出带引用的解释或建议，而不是代码改动。

1. 追踪问题所涉及的代码。对于动机类问题，还路由经过 **why** 技能。
2. 吞吐量检查保持一行：`throughput checkpoint: n/a, read-only investigation`。
3. 产出输出（Overview / Key Concepts / How It Works / Where Things Live / Gotchas），或者如果请求是在替代方案之间做决策，则产出附权衡表的建议。
4. 对回复应用 **unslop** 技能。

不建 PR、不 babysit，除非调查先于代码改动，否则不用 `architect`。如果确实先于代码改动，交回给用户并重新路由到 Bug fix 或 Feature。

**回复：** 调查输出。对于“我们确定吗？”类回答，附上你真实的判断和理由。如果前提错了就反驳（见 Autonomy）。
