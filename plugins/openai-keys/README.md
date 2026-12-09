# OpenAI API Key 管理

按 OpenAI 组织分组管理多条 API Key，并把选中的 Key 写入当前模型使用的凭据引用，下一次模型请求生效。

## 能做什么

- 多个组织、每个组织多条 Key；全局只有一条 active Key。
- 切换 active Key 时只改 DSH 凭据存储里的值，不改模型 provider/model/baseURL。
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

1. 在 **dsh-xlink 管理面板 → 插件 → OpenAI API Key 管理 → 管理** 里先添加自定义组织名。
2. 给这个组织绑定用于模型对话的 API Key；第一把会自动成为当前生效的 Key。
3. 需要查看该组织 token 用量时，再绑定它自己的 Admin key；不绑定就留空。
4. **DSH 工作台的「设置 → OpenAI API Key」只做一件事：切换生效的组织/Key**，不再重复添加/编辑表单。
5. 确认管理面板里的“当前模型引用”与 Models 页对应 provider 的 `apiKeyEnv` 一致（默认 `OPENAI_API_KEY`）。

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
