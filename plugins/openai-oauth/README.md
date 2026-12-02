# 内嵌 OpenAI OAuth 插件

授权、加密凭据、目录、推理桥接、工作台账户卡与常用模型选择均已有实现。下列保留各版本验证记录；完整双平台、支持窗口与逐模型验收仍需按[开发计划](../../docs/features/extensions/openai-oauth-development-plan.md)和[实机清单](../../docs/features/extensions/openai-oauth-acceptance-checklist.md)执行，不能把早期“P1 骨架”当成当前状态。

## 布局

```text
host/index.js      入口：registerAdapter + 偏好文件变更通知
host/adapter.js    LlmAdapter 子类：目录/解析转发桥接 + listModels 按常用模型过滤
host/bridge.js     本地桥接客户端（握手 /v1/handshake、目录 /v1/models）
host/constants.js  稳定标识与环境变量契约
client/client.js   设置页提供方卡插槽（keyed by settingsNs，自包含束）
locales/{zh,en}.js 文案源（client.js 内联孪生，构建步骤落地前手工同步）
test/smoke.mjs     端到端冒烟：物化+接线+启动内核+桩桥接+断言
test/fixtures.mjs  测试夹具：host/ 副本 + 桩 peer（dsh-llm / schemastery）
test/adapter-catalog.test.mjs 目录 → 会话列表的映射（selected 过滤）
test/selection-watch.test.mjs 偏好文件变更通知（含 env 接线）
```

## 标识契约

| 标识 | 值 | 用途 |
| --- | --- | --- |
| 包名 = loader 行 id = settingsNs | `xlink-openai-oauth` | 接线行 id 经 `ctx.fiber.entry?.options.id` 成为设置命名空间，client 卡片同 key |
| 提供方路由 | `xlink-openai-chatgpt` | dsh 会话与配置 |
| 桥接 env | `DSH_XLINK_OPENAI_BRIDGE_URL` / `…_TOKEN` | 仅经子进程环境传入（开发计划 §5） |
| 偏好文件 env | `DSH_XLINK_OPENAI_SELECTION_FILE` | 常用模型偏好文件的路径；Host 只用它做变更通知 |
| 冒烟标记 env | `DSH_XLINK_OPENAI_TEST_MARKER` | 设置后 Host 写状态文件；生产不设、不写 |

## 常用模型（2026-10-13）

账号目录的模型默认全都进会话选择器，几十条里混着实验模型。设置页的卡片下半部分让用户勾出常用的那几条：

- **整块默认收起成一行**（2026-10-13 用户反馈「占用过大」）：标题 + 「已选 N 项」+ 「选择模型」；展开才画列表与说明文字，保存成功后自动收起。收起时未保存 / 读取失败 / 空态照常显示，只有列表被折起来；未保存时不许收起（另有「放弃改动」作为出口）；
- **那一行只说数量、不列模型名**（2026-10-13 用户要求「不需要显示已经勾选的模型」）：目录几十条时，「已选 4 项：A、B、C…」既占宽度又挤掉同一排的动作按钮。完整清单保留在那一行的 `title`（悬停可见），收起时想核对选了哪几条不必展开整个列表；
- **勾选只改界面上的草稿，点「保存」才写盘**（2026-10-13 用户要求：不要每勾一下写一次）；「恢复默认」同一条路径，未保存时显示「未保存的更改」；
- 偏好落 `<xlink_home>/shell/<mode>/openai-oauth/model-selection.json`（壳侧写入，`atomic_write`）；
- 桥接 `/v1/models` 的载荷带 `selected`（生效集合 = 偏好 ∩ 当前目录，默认集合见 `src-tauri/src/openai/selection.rs`）；
- **只有 `listModels` 被过滤**：`resolveModel` / 推理走完整目录；
- 保存后不必刷新页面：Host 观察偏好文件，stat 一变就 `replace` 一次适配器注册，内核随即广播 `llm/adapters-updated` 让已打开的页面重拉目录。通知失败只写日志，刷新页面照样生效。

## 模型能力与新型号

Rust 目录优先读取账号响应的 `context_window` 和 `supported_reasoning_levels[].effort`，Host 仍接收既有 `{contextWindow, efforts: [{id, name}]}` 形状。缺少或为 null 的字段才用精确本地表兜底；显式空档位不补回，非法字段拒绝并保留成功缓存。GPT-6.2 Sol / Astra 已补精确兜底（low / medium / high / xhigh / max；Codex 的 ultra 自动委派不作为 Responses 档位补录）。

后续新模型带有这份能力元数据时，只需刷新目录并重新打开工作台窗口，不必逐型号更新插件；官方不提供字段时仍需随壳更新兜底。新型号仍受常用模型勾选控制，双方均无元数据时保留 unknown、不猜等级。目录 revision 包含最终能力摘要，档位变化会使旧请求快照失效；本地能力版本提升也会跳过旧缓存的新鲜窗口。

## 接线形状（Rust 侧接线器按此生成）

```yaml
- insert:
    - id: xlink-openai-oauth
      name: '<到本包 host/index.js 的相对路径，锚定在 cordis.patch.yml 所在目录>'
```

要点（P0 调查 §5）：`name` **必须直指入口 JS 文件**（ESM 无目录导入）；
插件物化目录按「插件版本 + 内核依赖指纹 + 兼容层」区分，其内
`node_modules/@deepseek-ai/dsh-llm` 符号链接指向目标内核树同一包。

## 验证

v0.1.21 修掉 ChatGPT OAuth **发图片必失败**：插件给内核的请求图目标还带着旧键名 `maxBytes`，内核自 0.2.2-rc.5 起读的是 `maxImageBytes`（编码后硬上限）与 `imageTargetBytes`（软目标）。键名对不上，内核在读图前就抛 `INVALID_ATTACHMENT_REF：Image request maxImageBytes must be a positive integer`——症状是「本轮运行失败」，图片压根没发出去，**0.2.2-rc.5 之后的内核必现**。现在三个键一起给：旧内核读 `maxBytes`，新内核读 `maxImageBytes`/`imageTargetBytes`，两代内核都拿到合法目标（内核按字段名取值，多余的键被忽略）。真内核（0.2.3-alpha.3）复验：旧目标抛同一条错误，新目标正常出图；单测钉住三个键的取值。

2026-12-02 修掉 gpt-6.2-sol 在 `run_code` 调用里固定填 `sandbox_permissions` + 空 `justification` 导致会话连续失败的问题：内核 `validateEscalationArgs` 把空理由当整条调用非法，模型却把这两个可选字段当成必填（现场会话 session-3b8cbd37，连续三次）。流转换在工具块收尾时丢弃「请求升级但没给理由」的这一对字段，调用按会话当前策略执行；非空理由原样交给内核走审批。单测钉住「空理由清理、非空理由保留」。

v0.1.20 把缓存亲和性**发两处**：请求体的 `prompt_cache_key` 之外，再发一个同值的 `session-id` 头。原生 Codex 就是这么发的——它的请求体字段与这个头取的是**同一个会话身份**（`codex-rs/core/src/client.rs` 的 `prompt_cache_key` 与 `responses_session_id`，根代理下两者相等），而它自己的注释写着「ChatGPT derives cache affinity from the Responses session-id header」：亲和性是**从头**推出来的。v0.1.18 只抄了请求体那一半。桥接从载荷里取这个键（单一事实源，两处不会漂），没有会话身份时**不发**空头（空值不是「没有身份」）。Rust 单测钉住「头与请求体同值」与「无键不发头」。

顺带把基线换成实测值：先前写的「同账号原生 Codex 96–97%」从本机落盘日志里**复现不出来**——`~/.codex/sessions` 与 `archived_sessions` 共 8 次调用全部命中，单次 67%–89%、合计 79.0%（`npm run analyze:prompt-cache` 现在也能读原生 Codex 的落盘日志：同一把尺子量两侧）。修完后的命中率要等下一次真实账号会话复核。

v0.1.19 把「命中率到底为什么低」变成可测量的，并修掉压缩调用那一处：内核的压缩调用**故意重放同一段对话前缀**（`dsh-compaction-basic` 明写「保留提供方的热前缀」），它必须和主对话落在同一个缓存分片才吃得到那次命中——它是整轮会话里最贵的一次调用。v0.1.18 把所有带 `purpose` 的辅助调用都排除在缓存键之外，那正好排除了压缩；现在**压缩带同一个键，会话标题这类一次性小请求不带**（前缀与主对话无关，共用分片没有收益；未知的 `purpose` 一律不带）。单测钉住「压缩与主对话同键、标题不带、未知 purpose 不带」。

同时把复核口径换成**上游响应里真有的字段**。这条路线**没有** `prompt_cache_diagnostics`（2026-10-19 逐条响应确认），所以「这次为什么没命中」只能从 `usage.attribution.request_fields` 推：它分字段给出 `instructions` / `tools` 各自的缓存量——前缀整体命中时这两个字段等于各自的 token 数，整体未命中时都是 0。为此加了 `npm run analyze:prompt-cache`（[scripts/analyze-prompt-cache.mjs](../../scripts/analyze-prompt-cache.mjs)）：读内核会话日志（只读），逐次调用印出 `prompt_cache_key`、`cached_tokens` 占比、`instructions` / `tools` 指纹与分字段缓存量，并给出判读——**键每次都不同**是路由亲和性没建立，**前缀中途变过**是改写，两者都不是就查保留期与分片。

v0.1.19 实测（2026-10-19 事故会话，`gpt-6.1-sol`，26 次调用）：`instructions`（1707 token）与 `tools`（7181 token）**逐字不变**，上游给的保留期是 **24h**，而 26 次调用回显了 26 个互不相同的随机 `prompt_cache_key`，命中 6 次 / 未命中 20 次（合计 16.9%）。前缀既没被改写也没过期，丢的**不是缓存内容，是「落到哪台机器」**——这与 v0.1.18 的修法（发一个稳定的会话键）指向同一处。

v0.1.18 修掉前缀缓存命中率过低：请求从来没带过稳定的 `prompt_cache_key`，上游给每次请求各生成一个随机键，同一会话的缓存只能在分片间碰运气（2026-10-19 实测 58 次请求平均命中 33%，0% 与 98% 成段交替；同账号原生 Codex 的落盘日志实测 8 次调用全部命中、合计 79.0%）。现在 Host 把内核的 `GenerateOptions.sessionId` 清洗成 `[A-Za-z0-9._:-]{1,128}` 后写进载荷，桥接白名单放行并校验同一形状（[inference.rs](../../src-tauri/src/openai/inference.rs)）；压缩/会话标题这类前缀不同的辅助调用不带该键，避免挤占主对话的缓存分片。单测钉住「同一会话同键、跨会话不同键、无身份不发、辅助调用不发、非法字符/超长清洗」，反向验过（把键换成随机值或去掉校验时对应用例变红）。命中率是否真的升上去需要下一次真实账号会话复核——**复核用 `npm run analyze:prompt-cache`**（v0.1.19 补的口径与工具，v0.1.20 起也能读原生 Codex 的落盘日志做基线对照）。

v0.1.17 修掉两条额度相关缺陷（2026-10-19 一条真实会话实测暴露：单轮 58 次调用、463 万输入 token、9 分钟打满一个 Plus 5 小时窗口）：① `pumpStream` 按内核的**互斥桶**口径上报用量——`inputTokens` 减掉 `input_tokens_details.cached_tokens`，缓存另报 `cacheReadTokens`，思考另报 `reasoningTokens`；此前该会话 152.6 万缓存命中被记成未缓存输入。② 上游「Subscription Sharing usage limit」这类额度终局失败在适配器层翻成内核 `LlmError(code=QUOTA)`；此前普通 `Error` 被内核 `normalizeLlmFailure` 记成 `UNKNOWN`，UI 拿不到额度提示与用量入口。单测钉住「三桶之和 == total - output」（内核 `normalizeUsage` 会**整条丢弃**不一致的用量）、缓存减法、reasoning 越界省略，以及额度与限流两类文本的区分（限流不能当额度，否则用户去等一个没被用掉的窗口）。

v0.1.16 把常用模型收起行的摘要改成只说「已选 N 项」（用户要求：不需要显示已经勾选的模型），完整清单移到该行的 `title`。判据钉中文字面量而不是 STRINGS 表——第一版拿 `strings.modelsSummary(...)` 比渲染结果，两次反向验都被它放过。

v0.1.15 把常用模型整块默认收起成一行（用户反馈「占用过大」），展开才画列表。

v0.1.14 把常用模型改成「勾选只改草稿、点保存才落盘」（用户要求：不要每勾一次写一次）。

v0.1.13 增加常用模型选择（`selected` 过滤 + 偏好文件变更通知），并补两条不依赖内核的测试。

v0.1.12 修正套餐路线的函数工具分组：`tools` 中使用 `type: "namespace"` 容器，函数定义放入其 `tools` 数组，不在函数定义上附加 `namespace`。工具调用历史与结果按 `call_id` 配对，名称转换和回映射保持一致。

```sh
node --test test/*.test.mjs                                     # 单测（无需内核）
node test/smoke.mjs --kernel <内核安装根> [--port 3130] [--keep]  # 端到端冒烟
```

单测里 `adapter-catalog.test.mjs` / `selection-watch.test.mjs` 用
`test/fixtures.mjs` 把 `host/` 复制进临时目录并摆两个桩 peer（`dsh-llm`、
`schemastery`）：它们验的是「载荷 → 会话列表」的映射与偏好变更通知，与内核
语义无关，所以不需要真的装内核。内核兼容性仍由 `adapter-images.test.mjs`
（需 `DSH_OAUTH_TEST_KERNEL`）与冒烟覆盖。

冒烟自建临时 DSH home（不触碰用户数据），起桩桥接，断言：目录行注册、
settingsNs 取行 id、桥接握手、目录拉取、常用模型过滤（桩载荷带 `selected`，
会话选择器只拿到勾选的条目）、未勾选模型仍可解析、boot 图含 client 条目。
退出码非 0 即失败。窗口内三版本（`0.2.1-alpha.1` / `0.2.0-rc.2` / `0.2.0-rc.1`）
均已通过（2026-10-08）；`0.2.1-alpha.2` 于 2026-10-13 复跑通过（含常用模型那两条）。

## 门禁与预算

重复检测的扫描范围以 `scripts/check-code-duplicates.mjs` 为准。内嵌资源已有 `prep:builtin` / `check:builtin`、摘要清单与体积检查，不能按早期计划重复建立一套资源管线。

## 后续验证

授权与流、工具、回放转换已有实现，后续重点是当次支持窗口、两平台与真实模型验收。独立测试连接、删除本地数据及退出时取消该账户在途推理仍未实现；具体边界见[联调指南](../../docs/features/extensions/openai-oauth-bringup.md)。
