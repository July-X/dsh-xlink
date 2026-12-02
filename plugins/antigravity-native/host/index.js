import { LlmAdapter, LlmError } from "@deepseek-ai/dsh-llm";
import { readFileSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";
import { Readable } from "node:stream";
import { userText } from "./user-text.js";

export const name = "xlink-antigravity-native";
export const inject = ["llm", "agentPresets", "connection", "sessionController"];
const label = "Gemini · Antigravity";
const catalogFile = new URL("./catalog.json", import.meta.url);
const modePath = "/api/xlink-antigravity-mode";

export function apply(ctx) {
  const url = URL.parse(process.env.DSH_XLINK_BUILTIN_BRIDGE_URL ?? "");
  const token = process.env.DSH_XLINK_BUILTIN_BRIDGE_TOKEN;
  if (!url || url.protocol !== "http:" || url.hostname !== "127.0.0.1" || !url.port || url.username || url.password || !token) return;
  const agents = new Map();
  // 侧聊的父会话快照是侧聊自己的输入；普通会话不读这个服务。
  const adapter = new AntigravityAdapter(url, token, agents,
    (session) => ctx.get?.("xlinkSideChatParentContext")?.(session));
  /** 恢复的会话可能在插件加载前就已创建，agent/created 会漏；pre-step 里按需补绑。 */
  const bind = (agent) => {
    const existing = agents.get(agent.session.id);
    if (existing) return existing;
    const binding = { agent, input: undefined, mode: undefined };
    agents.set(agent.session.id, binding);
    try {
      agent.ctx.tools.restrict({ allow: [] });
    } catch {}
    return binding;
  };
  ctx.llm.registerAdapter([name], adapter);
  ctx.effect(() => ctx.connection.fetch.register({
    kind: "exact", path: modePath, methods: ["POST"], requestBody: "buffered",
    fetch: (request) => handleMode(request, ctx, adapter, agents),
  }));
  ctx.effect(() => ctx.agentPresets.register({
    id: name, name: label, description: "使用已确认的官方 Antigravity CLI 和个人登录；仅支持文本。", plugins: [],
  }));
  ctx.on("agent/created", ({ agent }) => {
    if (ctx.agentPresets.presetForSession(agent.session) !== name) return;
    bind(agent);
    const selection = () => (agent.session.snapshotEvents?.() ?? [])
      .filter((event) => event.type === "model/selection").at(-1)?.data;
    // 恢复的会话保留具体模型；旧版本留下的 "agy"（原「自动」）也必须换成目录里的真实模型。
    const needsModel = () => {
      const current = selection();
      return !current || current.model === "agy";
    };
    const chooseModel = () => {
      if (!needsModel() || adapter.catalog.models.length === 0) return;
      const preferred = ctx.get?.("agentDefaultModel")?.currentSelection?.();
      const id = preferred?.provider === name
        && adapter.catalog.models.some((model) => model.id === preferred.model)
        ? preferred.model : adapter.catalog.models[0].id;
      agent.model.select({ provider: name, model: id });
    };
    // 目录已有缓存时先同步选一个具体模型，别让首轮落到别的 provider。
    if (needsModel() && adapter.catalog.models.length > 0) chooseModel();
    // 新会话仍自动刷新目录；刷新完再兜底一次。
    if (!selection() || adapter.catalog.models.length === 0) {
      adapter.refreshCatalog(agent.session).then(() => {
        chooseModel();
        ctx.emit?.("llm/models-updated", name);
      }, (error) => ctx.logger?.warn?.(`${name}: 拉取 Gemini 模型失败：${error?.message ?? error}`));
    } else {
      chooseModel();
    }
  });
  ctx.on("agent/disposed", ({ agent }) => {
    if (agents.get(agent.session.id)?.agent === agent) agents.delete(agent.session.id);
  });
  ctx.on("agent/pre-step", async ({ agent, messages, step, modelSelection }, next) => {
    let binding = agents.get(agent.session.id);
    if (!binding) {
      // 普通会话切到 Gemini、或预置切换重建 Agent 时，agent/created 不会再触发；
      // 以本轮实际选中的模型为准补绑，不能只认创建时的预置投影。
      if (modelSelection.provider !== name) return next();
      binding = bind(agent);
      if (adapter.catalog.models.length === 0) {
        await adapter.refreshCatalog(agent.session).catch(() => {});
        ctx.emit?.("llm/models-updated", name);
      }
    }
    // 侧聊（origin: side）和转正会话也可能是用户主动选的 Gemini；
    // 原生入口只转发当前文本，不因为会话来源拒绝整轮。
    if (modelSelection.provider !== name) return { kind: "reject" };
    const entry = userText(messages);
    binding.input = step === 1 && entry ? entry : undefined;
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
  };
}

function readCatalog() {
  const empty = { models: [], thoughts: [], modes: [], mode: "" };
  try {
    const parsed = JSON.parse(readFileSync(catalogFile, "utf8"));
    if (!Array.isArray(parsed?.models)) return empty;
    return {
      models: parsed.models,
      thoughts: Array.isArray(parsed.thoughts) ? parsed.thoughts : [],
      modes: Array.isArray(parsed.modes) ? parsed.modes : [],
      mode: typeof parsed.mode === "string" ? parsed.mode : "",
    };
  } catch {
    return empty;
  }
}

async function handleMode(request, ctx, adapter, agents) {
  try {
    const body = await request.json();
    if (typeof body?.sessionId !== "string" || !body.sessionId || body.sessionId.length > 128
        || (body.action !== "modes" && body.action !== "set")) {
      return Response.json({ error: "请求无效" }, { status: 400 });
    }
    const { agent } = await ctx.sessionController.resolveAgent(body.sessionId);
    if (!agent || ctx.agentPresets.presetForSession(agent.session) !== name
        || agent.session.header.origin || agent.session.header.isSeeded) {
      return Response.json({ error: "只支持原生 Gemini 主会话" }, { status: 403 });
    }
    const binding = agents.get(agent.session.id);
    if (!binding) return Response.json({ error: "Gemini 会话尚未绑定" }, { status: 409 });
    if (body.action === "set") {
      if (typeof body.mode !== "string" || !body.mode || body.mode.length > 64) {
        return Response.json({ error: "模式无效" }, { status: 400 });
      }
      binding.mode = body.mode;
    }
    return Response.json({
      modes: adapter.catalog.modes ?? [],
      mode: binding.mode ?? adapter.catalog.mode ?? "",
    });
  } catch {
    return Response.json({ error: "无法读取 Gemini 模式" }, { status: 500 });
  }
}

class AntigravityAdapter extends LlmAdapter {
  constructor(url, token, agents, parentContext) {
    super();
    this.url = new URL("/v1/acp/native-turn", url);
    this.token = token;
    this.agents = agents;
    this.parentContext = parentContext;
    this.catalog = readCatalog();
  }

  providerInfo() { return { id: name, name: label }; }

  /** 原生模型选择器：只列 CLI 目录里的具体模型，没有「自动」项。 */
  listModels(provider) {
    return this.catalog.models.map((model) => ({
      provider, id: model.id, name: model.name, inputModalities: ["text"],
    }));
  }

  async resolveModel(provider, model) {
    const entry = this.catalog.models.find((item) => item.id === model);
    if (entry === undefined && model !== "agy") {
      throw new LlmError("请先在模型菜单选择一个具体的 Gemini 模型", "INVALID_MODEL_INFO");
    }
    // 旧会话存的是已删除的 "agy"；先让它能打开，agent/created 会换成目录里的具体模型。
    if (entry === undefined) {
      return { provider, id: model, name: "请选择具体模型", inputModalities: ["text"] };
    }
    const efforts = this.catalog.thoughts;
    return {
      provider, id: model, name: entry.name, inputModalities: ["text"],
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
    if (!binding || options.purpose || !binding.input
        || !options.messages.some(message => message.id === binding.input.id)) {
      throw new LlmError("Antigravity 仅接收单条新文本，不支持附件、后台请求和自动重发", "INVALID_REQUEST");
    }
    if (options.temperature !== undefined || options.maxTokens !== undefined || options.stop?.length) {
      throw new LlmError("Antigravity 不支持 DSH 生成参数；模型和思考等级请在会话的模型菜单里选择", "INVALID_REQUEST");
    }
    const { text } = binding.input;
    binding.input = undefined;
    const sideContext = binding.agent.session.header.origin === "side"
      ? this.parentContext?.(binding.agent.session) : null;
    const prompt = typeof sideContext === "string" && sideContext.trim() ? `${sideContext}\n\n${text}` : text;
    const response = await this.request(binding.agent.session, "prompt",
      { text: prompt, model: options.model, thought: options.reasoningEffort, mode: binding.mode }, options.signal, options.messages);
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
            if (!textSoFar) {
              throw new LlmError(
                "Antigravity 本轮没有返回文本；模型可能只发起了工具或编排调用，而原生入口只转发文本。请换用文本模型或直接粘贴相关内容后重试。",
                "INVALID_REQUEST");
            }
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
