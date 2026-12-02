import { LlmAdapter, LlmError } from "@deepseek-ai/dsh-llm";
import { addAbortListener } from "node:events";
import { readFileSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";
import { Readable } from "node:stream";
import { userText } from "./user-text.js";

export const name = "xlink-antigravity-native";
export const inject = ["llm", "agentPresets", "connection", "sessionController", "sessions", "attachments"];
const label = "Gemini · Antigravity";
const catalogFile = new URL("./catalog.json", import.meta.url);
const modePath = "/api/xlink-antigravity-mode";
const commandRequestPrefix = "xlink-antigravity-command:";
const selectionEvent = (session) => session.snapshotEvents?.().findLast((event) => event.type === "model/selection");
const needsModel = (event) => !event || (event.data.provider === name && event.data.model === "agy");

export function apply(ctx) {
  const url = URL.parse(process.env.DSH_XLINK_BUILTIN_BRIDGE_URL ?? "");
  const token = process.env.DSH_XLINK_BUILTIN_BRIDGE_TOKEN;
  if (!url || url.protocol !== "http:" || url.hostname !== "127.0.0.1" || !url.port || url.username || url.password || !token) return;
  const agents = new Map();
  // 侧聊的父会话快照是侧聊自己的输入；普通会话不读这个服务。
  const adapter = new AntigravityAdapter(url, token, agents,
    (session) => ctx.get?.("xlinkSideChatParentContext")?.(session), ctx.attachments);
  const bind = (agent) => {
    const binding = agents.get(agent.session.id) ?? {};
    if (binding.agent !== agent) {
      binding.agent = agent;
      binding.input = undefined;
      agents.set(agent.session.id, binding);
    }
    return binding;
  };
  const refresh = (binding, session = binding.agent?.session) => {
    if (!session) return Promise.resolve(false);
    return binding.refresh ??= adapter.refreshCatalog(session).then(() => {
      ctx.emit?.("llm/models-updated", name);
      return true;
    }, (error) => {
      ctx.logger?.warn?.(`${name}: 拉取 Gemini 模型失败：${error?.message ?? error}`);
      return false;
    }).finally(() => {
      binding.refresh = undefined;
      if (!binding.agent && binding.mode === undefined) agents.delete(session.id);
    });
  };
  // 模型菜单只读缓存目录。等 agent/created 才拉会晚一步：新建的 Gemini 会话里
  // 菜单一个 Gemini 模型都没有，首轮还会因为选不到模型被拒。选预设 / 恢复会话时先拉。
  const warm = (session) => {
    if (!session || ctx.agentPresets.presetForSession(session) !== name
        || session.header.origin || session.header.isSeeded
        || adapter.catalog.models.length > 0) return;
    const binding = agents.get(session.id) ?? {};
    agents.set(session.id, binding);
    void refresh(binding, session);
  };
  ctx.on("agent-preset/selected", (sessionId, preset) => {
    if (preset === name) warm(ctx.sessions.get(sessionId));
  });
  ctx.on("session/created", (session) => warm(session));
  ctx.llm.registerAdapter([name], adapter);
  ctx.effect(() => ctx.connection.fetch.register({
    kind: "exact", path: modePath, methods: ["POST"], requestBody: "buffered",
    fetch: (request) => handleMode(request, ctx, adapter, bind, refresh),
  }));
  ctx.effect(() => ctx.agentPresets.register({
    id: name, name: label, description: "使用已确认的官方 Antigravity CLI 和个人登录；仅支持文本。", plugins: [],
  }));
  ctx.on("agent/created", ({ agent, source }) => {
    if (ctx.agentPresets.presetForSession(agent.session) !== name) return;
    const binding = bind(agent);
    const initial = selectionEvent(agent.session);
    const chooseModel = () => {
      if (adapter.catalog.models.length === 0) return;
      const preferred = ctx.get?.("agentDefaultModel")?.currentSelection?.();
      const id = preferred?.provider === name
        && adapter.catalog.models.some((model) => model.id === preferred.model)
        ? preferred.model : adapter.catalog.models[0].id;
      agent.model.select({ provider: name, model: id });
    };
    // 目录已有缓存时先同步选一个具体模型，别让首轮落到别的 provider。
    if (needsModel(initial)) chooseModel();
    const cached = selectionEvent(agent.session);
    if (source === "startup" || !initial || adapter.catalog.models.length === 0) {
      void refresh(binding).then((loaded) => {
        if (!loaded || binding.agent !== agent) return;
        const current = selectionEvent(agent.session);
        // 只替换插件选出的过期默认项，不覆盖用户的选模记录。
        if (needsModel(current) || (current !== initial && current === cached
            && !adapter.catalog.models.some(({ id }) => id === current.data.model))) chooseModel();
      });
    }
  });
  ctx.on("agent/disposed", ({ agent }) => {
    const binding = agents.get(agent.session.id);
    if (binding?.agent !== agent) return;
    binding.agent = undefined;
    binding.input = undefined;
    if (!binding.refresh && binding.mode === undefined) agents.delete(agent.session.id);
  });
  ctx.on("agent/pre-step", async ({ agent, messages, step, modelSelection, signal }, next) => {
    // ToolStep 在 pre-step 前已捕获；这里只限 Gemini 的桥接输入，不限制 Agent 的工具。
    if (modelSelection.provider !== name) {
      const binding = agents.get(agent.session.id);
      if (binding?.agent === agent) binding.input = undefined;
      // 命令从队列取出时，用户可能已经把下一轮换到其他模型。
      if (messages.some(({ source }) => source?.rpcId?.startsWith(commandRequestPrefix))
          || (ctx.agentPresets.presetForSession(agent.session) === name && !selectionEvent(agent.session))) {
        return { kind: "reject" };
      }
      return next();
    }
    const binding = bind(agent);
    const catalog = binding.refresh ?? (adapter.catalog.models.length === 0 ? refresh(binding) : undefined);
    if (catalog) {
      // 同一会话的 models 请求占着桥接连接，发 prompt 前等它结束，但不耽误停止。
      signal?.throwIfAborted();
      const cancelled = Promise.withResolvers();
      const listener = signal && addAbortListener(signal, () => cancelled.reject(signal.reason));
      try {
        await Promise.race([catalog, cancelled.promise]);
      } finally {
        listener?.[Symbol.dispose]();
      }
      if (binding.agent !== agent) return { kind: "reject" };
    }
    binding.input = step === 1 ? userText(messages) : undefined;
    // 保留 DSH 的日志写入；适配器会拒绝不支持的轮次，不重放历史。
    return next();
  });
}

const errors = {
  invalid_project: "请在工作台选一个存在的项目目录",
  cli_missing: "找不到官方 Antigravity CLI。请从 Google 官方渠道安装 agy，再重试。",
  cannot_save_cli: "无法保存已确认的 CLI 路径，请查看工作台日志。",
  consent_denied: "已取消确认，没有启动此项目的 Antigravity 会话。",
  busy: "另一个 Antigravity 请求正在等待确认，请稍候重试。",
  needs_login: "请先在官方 agy 登录，再重试。",
  model_unavailable: "请先选择 Gemini 模型、思考等级或模式；如果所选模型已失效，请新建一个 Gemini 会话刷新列表。未发送消息。",
  cannot_open: "无法打开 Antigravity 会话；请检查登录、CLI 版本及工作台日志。",
  no_text: "Antigravity 本轮没有返回文本；工具或思考输出不算最终回复。",
};

async function checkedJson(response) {
  const result = await response.json().catch(() => ({}));
  if (!response.ok || result.error || !Array.isArray(result.models)) {
    throw new LlmError(Object.hasOwn(errors, result.error) ? errors[result.error] : errors.cannot_open,
      result.error === "needs_login" ? "AUTH" : "INVALID_REQUEST");
  }
  return {
    models: result.models.map((model) => ({ id: String(model.id), name: String(model.name ?? model.id) })),
    thoughts: Array.isArray(result.thoughts)
      ? result.thoughts.map((thought) => ({ id: String(thought.id), name: String(thought.name ?? thought.id) }))
      : [],
    modes: Array.isArray(result.modes)
      ? result.modes.map((mode) => ({ id: String(mode.id), name: String(mode.name ?? mode.id) }))
      : [],
    mode: typeof result.mode === "string" ? result.mode : "",
    commands: Array.isArray(result.commands)
      ? result.commands
          .filter((command) => typeof command?.name === "string" && command.name)
          .map((command) => ({ name: String(command.name), description: String(command.description ?? "") }))
      : [],
  };
}

function readCatalog() {
  const empty = { models: [], thoughts: [], modes: [], mode: "", commands: [] };
  try {
    const parsed = JSON.parse(readFileSync(catalogFile, "utf8"));
    if (!Array.isArray(parsed?.models)) return empty;
    return {
      models: parsed.models,
      thoughts: Array.isArray(parsed.thoughts) ? parsed.thoughts : [],
      modes: Array.isArray(parsed.modes) ? parsed.modes : [],
      mode: typeof parsed.mode === "string" ? parsed.mode : "",
      commands: Array.isArray(parsed.commands) ? parsed.commands : [],
    };
  } catch {
    return empty;
  }
}

async function handleMode(request, ctx, adapter, bind, refresh) {
  try {
    const body = await request.json();
    if (typeof body?.sessionId !== "string" || !body.sessionId || body.sessionId.length > 128
        || !["modes", "set", "run"].includes(body.action)) {
      return Response.json({ error: "请求无效" }, { status: 400 });
    }
    const { agent } = await ctx.sessionController.resolveAgent(body.sessionId);
    if (!agent || ctx.agentPresets.presetForSession(agent.session) !== name
        || agent.session.header.origin || agent.session.header.isSeeded) {
      return Response.json({ error: "只支持原生 Gemini 主会话" }, { status: 403 });
    }
    const binding = bind(agent);
    if (body.action === "modes") {
      const pending = binding.refresh ?? (adapter.catalog.models.length === 0 ? refresh(binding) : undefined);
      if (pending && !await pending && adapter.catalog.models.length === 0) {
        return Response.json({ error: "未能加载 Gemini CLI 选项，请检查授权和登录" }, { status: 502 });
      }
    } else if (agent.model.current()?.provider !== name) {
      return Response.json({ error: "请先切回 Gemini 模型" }, { status: 409 });
    }
    if (body.action === "run") {
      const command = (adapter.catalog.commands ?? []).find((item) => item.name === body.command);
      if (!command) return Response.json({ error: "命令不可用" }, { status: 400 });
      try {
        await ctx.sessionController.prompt({
          requestId: commandRequestPrefix + crypto.randomUUID(),
          sessionId: agent.session.id,
          mode: "queue",
          content: [{ type: "text", text: `/${command.name}` }],
        }, new AbortController().signal);
      } catch {
        return Response.json({ error: "命令启动失败" }, { status: 502 });
      }
      return Response.json({ ok: true });
    }
    if (body.action === "set") {
      if (!adapter.catalog.modes.some(({ id }) => id === body.mode)) {
        return Response.json({ error: "模式无效" }, { status: 400 });
      }
      binding.mode = body.mode;
    }
    return Response.json({
      modes: adapter.catalog.modes ?? [],
      mode: binding.mode ?? "",
      commands: adapter.catalog.commands ?? [],
    });
  } catch {
    return Response.json({ error: "无法读取 Gemini 模式" }, { status: 500 });
  }
}

class AntigravityAdapter extends LlmAdapter {
  constructor(url, token, agents, parentContext, attachments) {
    super();
    this.url = new URL("/v1/acp/native-turn", url);
    this.token = token;
    this.agents = agents;
    this.parentContext = parentContext;
    this.attachments = attachments;
    this.catalog = readCatalog();
  }

  providerInfo() { return { id: name, name: label }; }

  /** 原生模型选择器：只列 CLI 目录里的具体模型，没有「自动」项。 */
  listModels(provider) {
    return this.catalog.models.map((model) => ({
      provider, id: model.id, name: model.name, inputModalities: ["text", "image"],
    }));
  }

  async resolveModel(provider, model) {
    const entry = this.catalog.models.find((item) => item.id === model);
    if (entry === undefined && model !== "agy") {
      throw new LlmError("请先在模型菜单选择一个具体的 Gemini 模型", "INVALID_MODEL_INFO");
    }
    // 旧会话存的是已删除的 "agy"；先让它能打开，agent/created 会换成目录里的具体模型。
    if (entry === undefined) {
      return { provider, id: model, name: "请选择具体模型", inputModalities: ["text", "image"] };
    }
    const efforts = this.catalog.thoughts;
    return {
      provider, id: model, name: entry.name, inputModalities: ["text", "image"],
      ...(efforts.length > 0
        ? { reasoning: { efforts: efforts.map((effort) => ({ id: effort.id, name: effort.name })) } }
        : {}),
    };
  }

  /** 用当前会话的项目拉一次 CLI 目录，落盘后供后续会话和重启复用。 */
  async refreshCatalog(session, signal) {
    const response = await this.request(session, "models", {}, signal);
    const result = await checkedJson(response);
    this.catalog = result;
    try {
      writeFileSync(catalogFile, JSON.stringify(result));
    } catch {
      // 目录只是提示信息；写不进去不影响选模与发送。
    }
  }

  providerRetryPolicy() {
    return { mode: "normal", maxRetries: 0, retryableCodes: [], initialDelayMs: 500, maxDelayMs: 10000, jitterRatio: 0 };
  }

  request(session, action, payload, signal, messages) {
    const history = messages ?? session.deriveMessages();
    return fetch(this.url, {
      method: "POST", headers: { authorization: `Bearer ${this.token}`, "content-type": "application/json" },
      body: JSON.stringify({ sessionId: session.id, cwd: session.header.cwd,
        resume: history.some(message => message.role === "assistant" && message.source?.provider === name),
        action: { action, ...payload } }),
      signal, redirect: "error",
    });
  }

  async *stream(options) {
    const binding = this.agents.get(options.sessionId);
    // DSH 在注入 developer 消息（例如本轮记忆）后会以 reason: "change" 重发同一轮；
    // 它仍是本轮的用户输入，不能按“后台请求”拒绝。只认绑定里本轮的用户文本。
    if (!binding?.agent || options.purpose || !binding.input
        || !options.messages.some(message => message.id === binding.input.id)) {
      throw new LlmError("Antigravity 仅接收单条新文本，不支持附件、后台请求和自动重发", "INVALID_REQUEST");
    }
    if (options.temperature !== undefined || options.maxTokens !== undefined || options.stop?.length) {
      throw new LlmError("Antigravity 不支持 DSH 生成参数；模型和思考等级请在会话的模型菜单里选择", "INVALID_REQUEST");
    }
    const { text, images: imageBlocks } = binding.input;
    const { agent, mode } = binding;
    binding.input = undefined;
    const images = [];
    for (const block of imageBlocks ?? []) {
      const target = this.imageRequestTarget(name, options.model, block.attachment);
      const image = await this.attachments.readImageRequest(block.attachment, target, options.signal);
      images.push({
        mimeType: image.mediaType,
        data: Buffer.from(image.data).toString("base64"),
      });
    }
    if (binding.agent !== agent) throw new LlmError("Antigravity 会话已切换，请重试", "INVALID_REQUEST");
    const sideContext = agent.session.header.origin === "side"
      ? this.parentContext?.(agent.session) : null;
    const prompt = typeof sideContext === "string" && sideContext.trim() ? `${sideContext}\n\n${text}` : text;
    const response = await this.request(agent.session, "prompt",
      { text: prompt, model: options.model, thought: options.reasoningEffort, mode, images }, options.signal, options.messages);
    if (!response.ok || !response.body) await checkedJson(response);
    if (response.headers.get("content-type") !== "application/x-ndjson") {
      await response.body.cancel();
      throw new LlmError("Antigravity 回环桥响应格式不匹配", "INVALID_REQUEST");
    }
    const input = Readable.fromWeb(response.body);
    const lines = createInterface({ input, crlfDelay: Infinity });
    let textSoFar = "";
    try {
      for await (const line of lines) {
        const event = JSON.parse(line);
        if (typeof event.text === "string" && event.text) {
          if (!textSoFar) yield { type: "block-start", index: 0, blockType: "text" };
          textSoFar += event.text;
          yield { type: "text-delta", index: 0, text: event.text };
        } else if (event.stop) {
          if (event.stop === "end_turn" || event.stop === "max_tokens") {
            if (!textSoFar) throw new LlmError(errors.no_text, "INVALID_REQUEST");
            yield { type: "block-end", index: 0, block: { type: "text", text: textSoFar } };
            yield { type: "finish", reason: { kind: event.stop === "end_turn" ? "stop" : "max-tokens" } };
            return;
          }
          if (textSoFar) yield { type: "block-end", index: 0, block: { type: "text", text: textSoFar } };
          if (event.stop === "cancelled") {
            yield { type: "finish", reason: { kind: "aborted", failure: new LlmError("Antigravity 已停止", "ABORTED").failure } };
            return;
          }
          if (Object.hasOwn(errors, event.stop)) throw new LlmError(errors[event.stop], event.stop === "needs_login" ? "AUTH" : "INVALID_REQUEST");
          throw new LlmError("Antigravity 未完成本轮；没有自动重发，请检查 CLI 登录、权限或额度", "INVALID_REQUEST");
        }
      }
      throw new LlmError("Antigravity 连接已中断；请检查工作台日志后手动继续", "INVALID_REQUEST");
    } finally {
      lines.close();
      input.destroy();
    }
  }
}
