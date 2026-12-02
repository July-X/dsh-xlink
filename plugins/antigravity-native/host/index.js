import { LlmAdapter, LlmError, isAgentLoopRequest } from "@deepseek-ai/dsh-llm";
import { createInterface } from "node:readline";
import { Readable } from "node:stream";

export const name = "xlink-antigravity-native";
export const inject = ["llm", "agentPresets"];
const route = { provider: name, model: "agy" };
const label = "Gemini · Antigravity（原生实验）";

export function apply(ctx) {
  if (process.env.DSH_XLINK_ACP_NATIVE !== "1") return;
  const url = URL.parse(process.env.DSH_XLINK_BUILTIN_BRIDGE_URL ?? "");
  const token = process.env.DSH_XLINK_BUILTIN_BRIDGE_TOKEN;
  if (!url || url.protocol !== "http:" || url.hostname !== "127.0.0.1" || !url.port || url.username || url.password || !token) return;
  const agents = new Map();
  ctx.llm.registerAdapter([name], new AntigravityAdapter(url, token, agents));
  ctx.effect(() => ctx.agentPresets.register({
    id: name, name: label, description: "只在实验目录使用；由官方 agy 选择模型并执行。", plugins: [],
  }));
  ctx.on("agent/created", ({ agent }) => {
    const { id } = agent.session;
    if (ctx.agentPresets.presetForSession(agent.session) !== name) return;
    agents.set(id, { agent, input: undefined });
    agent.ctx.tools.restrict({ allow: [] });
    agent.model.select(route);
  });
  ctx.on("agent/disposed", ({ agent }) => {
    if (agents.get(agent.session.id)?.agent === agent) agents.delete(agent.session.id);
  });
  ctx.on("agent/pre-step", async ({ agent, messages, step, modelSelection }, next) => {
    const binding = agents.get(agent.session.id);
    if (!binding) return next();
    if (agent.session.header.origin || agent.session.header.isSeeded
        || modelSelection.provider !== name || modelSelection.model !== route.model) return { kind: "reject" };
    const text = userText(messages);
    binding.input = step === 1 && text !== undefined
      ? { id: messages[0].id, text } : undefined;
    // 保留 DSH 的日志写入；适配器会拒绝不支持的轮次，不重放历史。
    return next();
  });
}

function userText(messages) {
  if (messages.length !== 1) return;
  const message = messages[0];
  if (message.source?.kind !== "user" || !message.source.rpcId || message.source.principal
      || message.content.some(block => block.type !== "text")) return;
  return message.content.map(block => block.text).join("").trim() || undefined;
}

class AntigravityAdapter extends LlmAdapter {
  constructor(url, token, agents) {
    super();
    this.url = new URL("/v1/acp/native-turn", url);
    this.token = token;
    this.agents = agents;
  }

  providerInfo() { return { id: name, name: label }; }
  async resolveModel(provider, model) {
    if (model !== route.model) throw new LlmError("原型只使用 agy 的原生默认模型", "INVALID_MODEL_INFO");
    return { provider, id: model, name: label };
  }
  providerRetryPolicy() {
    return { mode: "normal", maxRetries: 0, retryableCodes: [], initialDelayMs: 500, maxDelayMs: 10000, jitterRatio: 0 };
  }

  async *stream(options) {
    const binding = this.agents.get(options.sessionId);
    if (!binding || options.purpose || !isAgentLoopRequest(options) || !binding.input
        || !options.messages.some(message => message.id === binding.input.id)) {
      throw new LlmError("Antigravity 原型仅接收专属预设中的单条新文本，不支持附件、后台请求和自动重发", "INVALID_REQUEST");
    }
    if (options.temperature !== undefined || options.maxTokens !== undefined || options.stop?.length || options.reasoningEffort) {
      throw new LlmError("Antigravity 原型不支持 DSH 生成参数，请保持 agy 默认值", "INVALID_REQUEST");
    }
    const { text } = binding.input;
    binding.input = undefined;
    const resume = options.messages.some(message => message.role === "assistant" && message.source?.provider === name);
    const response = await fetch(this.url, {
      method: "POST", headers: { authorization: `Bearer ${this.token}`, "content-type": "application/json" },
      body: JSON.stringify({ sessionId: options.sessionId, cwd: binding.agent.session.header.cwd, text, resume }),
      signal: options.signal, redirect: "error",
    });
    if (!response.ok || !response.body) {
      const { error } = await response.json().catch(() => ({}));
      if (error === "project_not_allowed") {
        throw new LlmError("请选择启动开发壳时指定的 Antigravity 实验目录", "INVALID_REQUEST");
      }
      if (error === "busy") throw new LlmError("上一轮仍在回收，请稍候再发", "INVALID_REQUEST");
      throw new LlmError("Antigravity 原型不可用，请检查实验开关、CLI 路径与工作台日志", "INVALID_REQUEST");
    }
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
          if (textSoFar) yield { type: "block-end", index: 0, block: { type: "text", text: textSoFar } };
          if (event.stop === "end_turn" || event.stop === "max_tokens") {
            yield { type: "finish", reason: { kind: event.stop === "end_turn" ? "stop" : "max-tokens" } };
            return;
          }
          if (event.stop === "cancelled") {
            yield { type: "finish", reason: { kind: "aborted", failure: new LlmError("Antigravity 已停止", "ABORTED").failure } };
            return;
          }
          if (event.stop === "needs_login") throw new LlmError("请先在官方 agy 登录后，再手动发送新消息", "AUTH");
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
