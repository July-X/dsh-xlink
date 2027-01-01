# 对话建议（Prompt suggestions）

更新于 2027-01-01。Windows 隔离 DSH Web 工作台已验证模型选择、取消、接力后建议、Tab 填入和版本退避。模型回复来自本地端点。桌面壳管理面板的多实例开关和真实厂商调用尚未验收。

## 行为

- 每轮助手回复成功结束后，宿主用当前对话模型或用户指定的模型生成一条建议。自动接力后内核可能保留上一轮的错误，宿主以最新的 `turn/end` 为准，仅在 `completed` 时请求模型。
- 客户端在空输入框内以 placeholder 的浅色 caption 样式显示幽灵文字，长文本完整换行、不省略；全文末尾显示 `Tab` 键帽。
- 按 Tab（光标在空输入框内）把整条建议填入草稿，由用户修改后自行发送；插件不会自动发送。键入内容后幽灵文字隐藏，建议保留到接受或清空输入。
- 失败静默降级，不影响对话。输出上限 160 tokens，尽量取模型最低推理档位。取消或超时后不再回退请求其他模型。

## 生成模型选择

- 默认：跟随当前对话模型（读取会话最近一条 `request/header` 的 provider/model）。
- 自定义：在 DSH「插件 → 对话建议」卡片里从当前可路由（已配置）模型中选择；列表来自宿主 `modelController.catalog()`，缺失时回退 `llm.listProviders/listModels`。
- 选择经宿主 `/api/xlink-prompt-suggestion/settings` 持久化到当前 profile 目录的 `xlink-prompt-suggestion.json`（`{ model: { provider, model } | null }`）；清空则恢复跟随当前对话模型。不写 row config、不触发插件重启，切换内核版本后仍保留。
- 自定义模型不可用或请求失败时回退当前对话模型；仍失败则返回空建议。
- 设置卡片注册在 DSH 的 `plugins.item` 槽位（id `prompt-suggestion`），由启用后的客户端模块提供；写入失败或响应丢失时客户端会回读确认。

## 智能避让

- 客户端与宿主都探测官方同类能力：`@deepseek-ai/` 下名称匹配 suggestion/ghost/autocomplete/tab-complete/next-prompt/follow-up/quick-reply 的活跃插件行、客户端服务、槽位/槽位条目；命中则卸载 UI 且不发模型请求。
- 宿主还核对内核版本：优先取 `profileContext.runtimeVersion`，否则 `pluginManager.listBundles()` 的 `@deepseek-ai/dsh-base` 版本或 `DSH_INSTALL_DIR/package.json`；只信任已验证的 `0.4.1-alpha.1`，其他版本保守退避。升级内核后确认官方仍无该能力，再提高 `host/index.js` 的 `VERIFIED_RUNTIME_VERSION`。

## 外部管理与多内核

- 插件作为 xlink 内置插件登记在 `src-tauri/src/plugins/builtin/builtins.rs` 的 `BUILTINS`（id `prompt-suggestion`，row_id/包名 `xlink-prompt-suggestion`）与 `scripts/prepare-builtin-plugins.mjs`，默认关闭。
- dsh-xlink 管理面板「插件 → 内置插件」显示「对话建议」开关；启用按实例/壳模式持久化，内核未运行时物化到当前内核并写入实例接线行；切换内核版本后启动前刷新自动维护接线。
- 仅支持 DeepSeek 工作台（与侧边对话一致）；host 无 `@deepseek-ai` 静态 import，`peers` 为空。

## 源码与验证

- Windows 隔离验证使用 Edge 加载真实工作台，在浅色和深色、760×748 与 1040×748 下检查输入框。关闭插件接线后接口返回 404。恢复接线并切至 `0.4.0-rc.2` 后插件退避，未触发模型调用。切回 `0.4.1-alpha.1` 后原选择保留。
- 源码：`plugins/prompt-suggestion/`（`host/index.js`、`client/client.js`、`locale/`、`icon.svg`、`README.md`、`test/`）。
- 断言：`node --test plugins/prompt-suggestion/test/*.test.mjs`，覆盖自身条目识别、长回复结尾、接力、取消和迟到的错误。
- 登记表一致性：`node --test scripts/dev-builtin.test.mjs`；资源：`node scripts/prepare-builtin-plugins.mjs`。
