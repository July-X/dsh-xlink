# OpenAI API Key 管理

按 OpenAI 组织分组管理多条 API Key。选中的 Key 写入固定凭据引用 `OPENAI_API_KEY`，供 DSH 的 OpenAI 提供商在下一次模型请求时使用。

## 能做什么

- 多个组织、每个组织多条 Key；全局只有一条 active Key。
- 切换 Key 只更新 DSH 凭据库中的 `OPENAI_API_KEY`，不能修改引用，也不改提供商、模型或 API 地址。
- 接管前会备份当前值。只有插件选中的 Key 仍在生效时才可恢复备份；在工作台「设置 → 模型」手动更换后，不会用旧备份覆盖新值。之后重新接管，会备份这次的当前值。
- 每个组织可选填自己的 Admin key；填了才查询该组织的 costs/usage，没填就留空。
- 显示每把 Key 的 `spend_limit`、`last_used_at`，以及本月费用与 token 用量。
- 所有请求只发往 `api.openai.com`，Key 不下发到浏览器。

## 不能做什么

- **读不到 Credit grants 余额。** OpenAI 官方 API 没有这个端点；旧 dashboard 端点只接受浏览器 session key，本插件不读取 cookie/session token。页面只提供官方 Billing 链接。
- 不自动切换 Key，不自动绕过额度或限流。
- 不创建/删除 OpenAI Key，不改 spend limit，不购买 credit。
- 不处理 ChatGPT OAuth 凭据；API key 与 ChatGPT 订阅是两套。

## 使用

1. 在 **dsh-xlink 管理面板 → 插件** 的通用 DeepSeek 复选框启用该内置插件；该行不再提供独立的启用并配置、启动并打开等操作按钮。启动工作台后，在 **DSH 工作台 → 设置 → OpenAI API Key** 管理。
2. 需要让 OpenAI 提供商可用时，在 **DSH 工作台 → 设置 → 模型 → 添加模型提供商 → 第三方模型提供商** 选择 `openai`。首次填入有效的对话 API Key，配置要用的模型并保存。内核会记录 `apiKeyEnv: OPENAI_API_KEY`。只用一把 Key 时，保存后即可在会话选择 OpenAI 模型，不需要再绑定。
3. 组织、对话 Key、Admin key 与用量都在 **DSH 工作台 → 设置 → OpenAI API Key** 管理：添加组织并绑定对话 Key；这个组织的第一把会自动设为当前生效。随时切到其他已绑定 Key，从下一次模型请求生效，无需重启。需要查看组织费用时才绑定 Admin key。

工作台设置页的组织与 Key 列表超过可用高度时只滚动列表区域，标题和固定引用说明保持可见。

在管理页中切到对应组织，点组织标题旁的「重命名」，输入新名称并保存。删除或清除动作先在行内二次确认；此操作只改本地分组名称与列表，不改 OpenAI 上的组织名称或已绑定的 Key。页面固定标题、引用状态与组织页签，只滚动下方管理区；窄窗下表单与用量卡收为单列，明细表仅在自身容器内横向滚动。

旧版用过其他引用时，升级保留组织、Key 和旧引用的备份，不改旧引用的值，也不会把旧 Key 自动切到 `OPENAI_API_KEY`。请确认会话使用的 `openai` 提供商引用 `OPENAI_API_KEY`，然后重新选择 Key。插件的「恢复原 Key」只恢复 `OPENAI_API_KEY` 先前的值；其他引用不参与切换或恢复。

## 用量读取与 429

- 一次组织刷新会读取费用和用量（可能分页），并补充最多 1 个项目、10 把 Key 的元数据。成功结果在 5 分钟内直接复用。
- 同一插件的页面会话共享限频：不同组织错峰并行，发起时间至少间隔 1.5 秒，不必等上一个组织查完。滚动一分钟最多发起 10 次组织刷新，超出后返回本地限频提示。
- 打开管理页先显示这个组织上次成功的数据；没有快照或超过 5 分钟的数据会在后台更新，也可点「刷新用量」。刷新失败或限流保留上次数据，错误单独显示；快照仅在内存中，重启后不保留。
- 上游返回限流时，只有命中的组织进入冷却（其他组织照常查询）；按 OpenAI 返回的 `Retry-After` 等待即可。换绑另一把 Admin key 后不复用旧 Key 的冷却，但仍受本地刷新上限和 OpenAI 组织限流约束。**限流不是组织余额不足，也不是这个月没费用。**
- 429 不只有限流：`insufficient_quota`、`credit_balance_exhausted`、`organization_usage_limit_exceeded`、`organization_spend_limit_exceeded` 是额度/用量/余额上限，面板会单独显示「组织额度或余额不足」并附上 OpenAI 原文，不会混成限流，重试也不会恢复。真正的限流也会附上 OpenAI 原文，便于判断是谁占满了额度。
- 401/403 是 Admin key 无效或权限不足。

## 安全边界

- 完整 Key 只存在 Host 进程和 DSH 本地凭据库；前端只拿掩码。
- DSH 本地凭据库是当前用户可读的文件，不是系统钥匙串或硬件密钥库。
- Admin key 是组织级高权限凭据；建议专用、带过期时间、定期轮换。
