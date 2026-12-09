# OpenAI API Key 管理

按 OpenAI 组织分组管理多条 API Key。选中的 Key 写入固定凭据引用 `OPENAI_API_KEY`，供 DSH 的 OpenAI 提供商在下一次模型请求时使用。

## 能做什么

- 多个组织、每个组织多条 Key；全局只有一条 active Key。
- 切换 Key 只更新 DSH 凭据库中的 `OPENAI_API_KEY`，不能修改引用，也不改提供商、模型或 API 地址。
- 首次接管前把目标引用当前的值备份为“原 Key”，可一键恢复。
- 每个组织可选填自己的 Admin key；填了才查询该组织的 costs/usage，没填就留空。
- 显示每把 Key 的 `spend_limit`、`last_used_at`，以及本月费用与 token 用量。
- 所有请求只发往 `api.openai.com`，Key 不下发到浏览器。

## 不能做什么

- **读不到 Credit grants 余额。** OpenAI 官方 API 没有这个端点；旧 dashboard 端点只接受浏览器 session key，本插件不读取 cookie/session token。页面只提供官方 Billing 链接。
- 不自动切换 Key，不自动绕过额度或限流。
- 不创建/删除 OpenAI Key，不改 spend limit，不购买 credit。
- 不处理 ChatGPT OAuth 凭据；API key 与 ChatGPT 订阅是两套。

## 使用

1. 在 **dsh-xlink 管理面板 → 插件 → OpenAI API Key 管理** 点「启用并配置」。工作台已启动时，确认后会重启一次；未启动时直接后台启动，不用手动来回切页。已启用但未启动时，点「启动并配置」即可。
2. 弹窗中点「去工作台配置 OpenAI 模型」，在 **DSH 工作台 → 设置 → 模型 → 添加模型提供商 → 第三方模型提供商** 选择 `openai`。首次填入有效的对话 API Key，配置要用的模型并保存。内核会记录 `apiKeyEnv: OPENAI_API_KEY`。只用一把 Key 时，保存后即可在会话选择 OpenAI 模型，不需要再绑定。
3. 需要切换多把 Key 时，在「管理」里添加组织并绑定更多对话 Key，再到 **工作台 → 设置 → OpenAI API Key** 切换；从下一次请求生效，无需重启。需要组织用量时才绑定 Admin key。

在管理弹窗中切到对应组织，点组织标题旁的「重命名」，输入新名称并保存。此操作只改本地分组名称，不改 OpenAI 上的组织名称、已绑定的 Key 或当前生效的 Key。弹窗尺寸随窗口大小适配，不随表单、账单或明细的展开而变化；内容超出时在弹窗内部滚动。

旧版用过其他引用时，升级保留组织、Key 和旧引用的备份，不改旧引用的值，也不会把旧 Key 自动切到 `OPENAI_API_KEY`。请确认会话使用的 `openai` 提供商引用 `OPENAI_API_KEY`，然后重新选择 Key。插件的「恢复原 Key」只恢复 `OPENAI_API_KEY` 先前的值；其他引用不参与切换或恢复。

## 用量读取与 429

- OpenAI 组织管理员接口限制为 **30 次/分钟**。插件一次用量刷新会打 costs + usage，再补最多 1 个项目 / 10 把 Key 的元数据（最多 6 发），成功结果缓存 5 分钟。
- 管理面板与 DSH 工作台的查询共用同一把锁：实际查询串行执行，两次组织刷新之间至少间隔 1.5 秒；每分钟最多发起 4 次组织刷新（4 × 6 = 24 发），超出的直接返回「用量查询已自动限频」，不再拿 OpenAI 的 429 当第一道闸。
- 任意组织命中 OpenAI 429 后会进入全局冷却，冷却期间其他组织也直接返回同一条限流提示；按 OpenAI 返回的 `Retry-After` 等待即可。**这不是组织余额不足，也不是这个月没费用。**
- 如果 429 里带 `insufficient_quota`，那才是额度/余额不足，面板会单独显示「组织额度或余额不足」，不会混成限流。
- 401/403 是 Admin key 无效或权限不足。

## 安全边界

- 完整 Key 只存在 Host 进程和 DSH 本地凭据库；前端只拿掩码。
- DSH 本地凭据库是当前用户可读的文件，不是系统钥匙串或硬件密钥库。
- Admin key 是组织级高权限凭据；建议专用、带过期时间、定期轮换。
