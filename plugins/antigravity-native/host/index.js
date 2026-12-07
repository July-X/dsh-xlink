import { LlmAdapter, LlmError } from "@deepseek-ai/dsh-llm";
import { createHash } from "node:crypto";
import { addAbortListener } from "node:events";
import { createInterface } from "node:readline";
import { Readable } from "node:stream";
import { setTimeout as delay } from "node:timers/promises";
import { contextPrefix } from "./context-prefix.js";
import { loadAppendPluginRecord } from "./session-record.js";
import { explicitSkillContext } from "./skill-context.js";
import { openGoalBridge, presetToolGuard } from "./goal-bridge.js";
import { currentPersona } from "./persona.js";
import { userText } from "./user-text.js";
import { isAbortFailure, isConnectionFailure, llmFailureCode } from "./failures.js";

// 内核 0.2.3-alpha.4 迁移了会话记录入口。顶层 await 让两个同步写入点拿到
// 已解析的实现；缺包与新旧的取舍在 `session-record.js` 里。
const appendPluginRecord = await loadAppendPluginRecord();

export const name = "xlink-antigravity-native";
export const inject = ["llm", "agentPresets", "connection", "sessionController", "sessions", "attachments"];
const label = "Gemini · Antigravity";
const maxPromptBytes = 64 * 1024;
// ACP occupancy is separate from the DSH history used by compaction.
const contextWindow = 128 * 1024;
const modePath = "/api/xlink-antigravity-mode";
const emptyCatalog = { models: [], thoughts: [], modes: [], mode: "", commands: [] };
const commandRequestPrefix = "xlink-antigravity-command:";
const toolRecord = "plugin:antigravity/tool";
const meterRecord = "plugin:antigravity/usage";
const meterCount = (value) => Number.isSafeInteger(value) && value >= 0;
const meterKeys = ["inputTokens", "outputTokens", "cacheReadTokens", "cacheWriteTokens", "reasoningTokens"];
function meterSample(model, used, usage) {
  const size = usage?.contextWindow;
  if (typeof model !== "string" || !model || !meterCount(used) || !meterCount(size) || size === 0 || used > size) return null;
  const sample = { model, used, contextWindow: size };
  for (const key of meterKeys) {
    if (meterCount(usage[key])) sample[key] = usage[key];
  }
  return sample;
}
const emptyTotals = () => ({});
function meterTotals(value) {
  const totals = emptyTotals();
  for (const key of meterKeys) if (meterCount(value?.[key])) totals[key] = value[key];
  return totals;
}
const emptyMeter = () => ({ last: null, decodeMs: 0, decodeTokens: 0, totals: emptyTotals() });
const meterSchema = { parse: (value) => ({
  last: meterSample(value?.last?.model, value?.last?.used, value?.last),
  decodeMs: meterCount(value?.decodeMs) ? value.decodeMs : 0,
  decodeTokens: meterCount(value?.decodeTokens) ? value.decodeTokens : 0,
  totals: meterTotals(value?.totals),
}) };
function foldMeter(state, { type, data, ignorable }) {
  if (type !== meterRecord || ignorable !== true) return state;
  if (data === null) return emptyMeter();
  const last = meterSample(data?.model, data?.used, data);
  if (!last) return state;
  const totals = meterTotals(state.totals);
  for (const key of meterKeys) {
    if (!meterCount(last[key])) continue;
    const sum = (meterCount(totals[key]) ? totals[key] : 0) + last[key];
    if (meterCount(sum)) totals[key] = sum;
  }
  const decodeMs = state.decodeMs + data.decodeMs;
  const decodeTokens = state.decodeTokens + last.outputTokens;
  if (data.decodeMs > 0 && meterCount(data.decodeMs) && meterCount(decodeMs) && meterCount(decodeTokens)) {
    return { last, decodeMs, decodeTokens, totals };
  }
  return { last, decodeMs: state.decodeMs, decodeTokens: state.decodeTokens, totals };
}
const terminalToolStatuses = new Set(["completed", "failed", "cancelled"]);
const selectionEvent = (session) => session.snapshotEvents?.().findLast((event) => event.type === "model/selection");
const needsModel = (event) => !event || (event.data.provider === name && event.data.model === "agy");
const readOnly = (session) => session.snapshotEvents?.().findLast(({ type }) => type === "sandbox/mode")?.data.mode === "read-only";
const supportsCommands = ({ header }) => !header.origin && !header.isSeeded;
const fromGemini = (message) => message?.source?.provider === name;

function hasGeminiHistory(session, messages) {
  const events = session?.snapshotEvents?.() ?? [];
  return events.some(({ type, data }) => type === "assistant/message" && fromGemini(data.message))
    || (messages ?? session?.deriveMessages?.() ?? []).some((message) => message.role === "assistant" && fromGemini(message));
}

function completedGeminiTurn(session) {
  const events = session?.snapshotEvents?.() ?? [];
  const completed = new Set(events.filter(({ type, data }) =>
    type === "turn/end" && ["completed", "max-tokens"].includes(data?.reason?.kind)).map(({ data }) => data.turn));
  return events.some(({ type, data }) => type === "assistant/message" && !data?.interrupted
    && completed.has(data?.turn) && fromGemini(data?.message));
}

export function apply(ctx, config) {
  const url = URL.parse(process.env.DSH_XLINK_BUILTIN_BRIDGE_URL ?? "");
  const token = process.env.DSH_XLINK_BUILTIN_BRIDGE_TOKEN;
  if (!url || url.protocol !== "http:" || url.hostname !== "127.0.0.1" || !url.port || url.username || url.password || !token) return;
  const agents = new Map();
  const ownsPreset = (session) => ctx.agentPresets.presetForSession(session) === name;
  const toolGuard = presetToolGuard(ctx, ownsPreset, config);
  const projections = ctx.get?.("sessionProjections");
  if (projections) {
    void projections.register({
      key: "antigravityUsage", stateVersion: 3, stateSchema: meterSchema, init: emptyMeter,
      apply: foldMeter, wire: { viewSchema: meterSchema, view: (state) => state, summary: false },
    }).catch(() => ctx.logger?.warn?.(`${name}: 无法注册 ACP 上下文占用投影`));
  }
  // 侧聊的父会话快照是侧聊自己的输入；普通会话不读这个服务。
  const adapter = new AntigravityAdapter(url, token, agents,
    (session, maxBytes) => ctx.get?.("xlinkSideChatParentContext")?.(session, maxBytes),
    (session) => ctx.get?.("xlinkSideChatPromotionSource")?.(session), ctx.attachments, ctx.logger, Boolean(projections),
    (session) => ownsPreset(session) ? config : undefined,
    // 每轮直接读当前 DSH 预设的人设，不缓存旧值；切换默认预设后下一轮即跟随。
    (session, model) => ownsPreset(session) ? currentPersona(ctx.agentPresets, model, ctx.logger).persona : "",
    { skills: () => ctx.get?.("skills"), memory: (agent, id) => ctx.get?.("xlinkMemoryRecallForInput")?.(agent, id),
      sideForkSource: (session) => ctx.get?.("xlinkSideChatForkSource")?.(session),
      guardIsReady: toolGuard?.active, goalIsReady: toolGuard?.goalReady });
  const forSession = (session) => {
    const cwd = session.header.cwd;
    const previous = agents.get(session.id);
    if (previous?.cwd === cwd && previous) return previous;
    const binding = { cwd };
    agents.set(session.id, binding);
    return binding;
  };
  const bind = (agent) => {
    const binding = forSession(agent.session);
    if (binding.agent !== agent) {
      binding.agent = agent;
      binding.input = undefined;
      binding.lastInput = undefined;
      binding.coordinates = undefined;
    }
    return binding;
  };
  const refresh = (binding, session = binding.agent?.session, newBinding = false) => {
    if (!session) return Promise.resolve(false);
    return binding.refresh ??= adapter.refreshCatalog(session, newBinding).then((catalog) => {
      if (agents.get(session.id) !== binding) return false;
      binding.catalog = catalog;
      binding.mode = catalog.modeOverride;
      binding.error = undefined;
      binding.loginRequired = false;
      binding.canRebind = false;
      adapter.catalog = catalog;
      ctx.emit?.("llm/models-updated", name);
      return true;
    }, (error) => {
      recordAccessFailure(binding, error);
      ctx.logger?.warn?.(`${name}: 拉取 Gemini 模型失败：${error?.message ?? error}`);
      return false;
    }).finally(() => {
      binding.refresh = undefined;
      if (agents.get(session.id) === binding && !binding.agent && binding.mode === undefined && !binding.catalog && !binding.loginRequired && !binding.canRebind) {
        agents.delete(session.id);
      }
    });
  };
  // 模型菜单只读缓存目录。等 agent/created 才拉会晚一步：新建的 Gemini 会话里
  // 菜单一个 Gemini 模型都没有，首轮还会因为选不到模型被拒。选预设 / 恢复会话时先拉。
  const warm = (session) => {
    if (!session || ctx.agentPresets.presetForSession(session) !== name
        || !supportsCommands(session)
        || adapter.catalog.models.length > 0) return;
    const binding = forSession(session);
    if (!binding.loginRequired) void refresh(binding, session);
  };
  ctx.on("agent-preset/selected", (sessionId, preset) => {
    if (preset === name) warm(ctx.sessions.get(sessionId));
  });
  ctx.on("session/created", (session) => warm(session));
  ctx.provide?.("xlinkAntigravitySideChatReady", async (agent) => {
    const binding = bind(agent);
    if (readOnly(agent.session)) throw bridgeFailure("read_only");
    if (binding.loginRequired || !binding.catalog || binding.refresh) {
      if (!await (binding.refresh ?? refresh(binding))) throw binding.error ?? bridgeFailure("cannot_open");
    }
  });
  ctx.llm.registerAdapter([name], adapter);
  if (ctx.sessions) {
    void adapter.restoreCatalog().then((loaded) => {
      if (loaded) ctx.emit?.("llm/models-updated", name);
    }).catch(() => {
      ctx.logger?.warn?.(`${name}: 无法读取本机模型缓存`);
    });
  }
  ctx.effect(() => ctx.connection.fetch.register({
    kind: "exact", path: modePath, methods: ["POST"], requestBody: "buffered",
    fetch: (request) => handleMode(request, ctx, adapter, forSession, bind, refresh),
  }));
  ctx.effect(() => ctx.agentPresets.register({
    id: name, name: label, description: "使用官方 Antigravity CLI 和个人登录，支持文本、图片和显式引用的技能。",
    plugins: [
      { id: "skill-filesystem", name: "@deepseek-ai/dsh-skill-filesystem" },
      ...(toolGuard?.goalReady() ? [toolGuard.plugin] : []),
    ],
  }));
  ctx.on("agent/created", ({ agent, source }) => {
    if (ctx.agentPresets.presetForSession(agent.session) !== name) return;
    if (toolGuard?.active()) agent.ctx.tools?.restrict?.({ deny: ["create_goal", "update_goal"] });
    const binding = bind(agent);
    const initial = selectionEvent(agent.session);
    const chooseModel = (catalog) => {
      if (catalog.models.length === 0) return;
      const preferred = ctx.get?.("agentDefaultModel")?.currentSelection?.();
      const id = preferred?.provider === name
        && catalog.models.some((model) => model.id === preferred.model)
        ? preferred.model : catalog.models[0].id;
      agent.model.select({ provider: name, model: id });
    };
    // 目录已有缓存时先同步选一个具体模型，别让首轮落到别的 provider。
    if (needsModel(initial)) chooseModel(binding.catalog ?? adapter.catalog);
    const cached = selectionEvent(agent.session);
    if (!binding.loginRequired && (source === "startup" || !initial || adapter.catalog.models.length === 0)) {
      void refresh(binding).then((loaded) => {
        if (!loaded || binding.agent !== agent) return;
        const current = selectionEvent(agent.session);
        // 只替换插件选出的过期默认项，不覆盖用户的选模记录。
        if (needsModel(current) || (current !== initial && current === cached
            && !binding.catalog.models.some(({ id }) => id === current.data.model))) chooseModel(binding.catalog);
      });
    }
  });
  ctx.on("agent/disposed", ({ agent }) => {
    const binding = agents.get(agent.session.id);
    if (binding?.agent !== agent) return;
    binding.agent = undefined;
    binding.input = undefined;
    binding.lastInput = undefined;
    if (!binding.refresh && binding.mode === undefined && !binding.loginRequired && !binding.canRebind) agents.delete(agent.session.id);
  });
  ctx.on("session/event", (session, event) => {
    const binding = agents.get(session.id);
    if (event.type === "step/start" && binding?.agent?.session === session) {
      const { turn, step } = event.data;
      binding.coordinates = { turn, step };
    }
  });
  ctx.on("agent/pre-step", async ({ agent, messages, step, modelSelection, signal }, next) => {
    // ToolStep 在 pre-step 前已捕获；这里只限 Gemini 的桥接输入，不限制 Agent 的工具。
    if (modelSelection.provider !== name) {
      const binding = agents.get(agent.session.id);
      if (binding?.agent === agent) {
        binding.input = undefined;
        binding.lastInput = undefined;
      }
      // 命令从队列取出时，用户可能已经把下一轮换到其他模型。
      if (messages.some(({ source }) => source?.rpcId?.startsWith(commandRequestPrefix))
          || (ctx.agentPresets.presetForSession(agent.session) === name && !selectionEvent(agent.session))) {
        return { kind: "reject" };
      }
      return next();
    }
    const binding = bind(agent);
    binding.input = undefined;
    const currentInput = step === 1 ? userText(messages) : undefined;
    if (currentInput) binding.lastInput = currentInput;
    // DSH 的「继续生成」只提交一条空的 retry 消息；复用上一轮真实输入，
    // 让用户不必重打。已有新草稿时 DSH 不会给这个入口。
    const retryMessage = currentInput
      ? undefined
      : messages.find(({ source, content }) => source?.kind === "retry" && content.length === 0);
    if (retryMessage && !binding.lastInput) {
      throw new LlmError("没有可继续的 Gemini 输入，请重新发送。", "INVALID_REQUEST");
    }
    if (readOnly(agent.session)) {
      throw bridgeFailure("read_only");
    }
    if (binding.loginRequired && supportsCommands(agent.session)) throw bridgeFailure("needs_login");
    const catalog = binding.refresh ?? (!binding.catalog || binding.loginRequired ? refresh(binding) : undefined);
    if (catalog) {
      // 同一会话的 models 请求占着桥接连接，发 prompt 前等它结束，但不耽误停止。
      signal?.throwIfAborted();
      const cancelled = Promise.withResolvers();
      const listener = signal && addAbortListener(signal, () => cancelled.reject(signal.reason));
      try {
        if (!await Promise.race([catalog, cancelled.promise])) {
          throw binding.error ?? new LlmError(errors.cannot_open, "INVALID_REQUEST");
        }
      } finally {
        listener?.[Symbol.dispose]();
      }
      if (binding.agent !== agent) return { kind: "reject" };
    }
    if (!binding.catalog.models.some(({ id }) => id === modelSelection.model) && modelSelection.model !== undefined) {
      throw new LlmError("所选 Gemini 模型已失效，请从模型菜单重新选择", "INVALID_REQUEST");
    }
    binding.input = currentInput ?? (retryMessage
      ? { ...binding.lastInput, retryId: retryMessage.id } : undefined);
    if (binding.input) {
      binding.input.nativeCommand = messages.some(({ source }) => source?.rpcId?.startsWith(commandRequestPrefix))
        || binding.input.nativeCommand === true;
    }
    // 保留 DSH 的日志写入；适配器会拒绝不支持的轮次，不重放历史。
    return next();
  });
  const ready = ctx.get?.("appReady");
  const profile = process.env.DSH_PROFILE;
  if (profile && ready?.onReady) {
    ctx.effect(() => {
      const active = new AbortController();
      const remove = ready.onReady(() => {
        // 角色跟随 DSH 后不再进入预设摘要；与壳侧 `fingerprint()` 保持同一份算法。
        const flags = [config?.recallMemory === true, config?.goalTool === true, config?.workspaceRead === true,
          config?.workspaceSearch === true];
        const digest = createHash("sha256").update("dsh-role-follow-v1").update(Buffer.from(flags)).digest("hex");
        void reportAppliedPreset(url, token, { profile, digest }, active.signal).catch(() => {
          if (!active.signal.aborted) ctx.logger?.warn?.(`${name}: 无法确认 Gemini 预设应用状态`);
        });
      });
      return () => {
        active.abort();
        remove?.();
      };
    });
  }
}

async function reportAppliedPreset(url, token, payload, signal) {
  for (const wait of [0, 250, 1000]) {
    await delay(wait, undefined, { signal });
    const response = await fetch(new URL("/v1/acp-preset-applied", url), {
      method: "POST", headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
      body: JSON.stringify(payload), signal: AbortSignal.any([signal, AbortSignal.timeout(3_000)]), redirect: "error",
    }).catch(() => null);
    if (!response) continue;
    await response.body?.cancel();
    if (response.ok) return;
    if (response.status < 500) break;
  }
  throw new Error("Preset application acknowledgement unavailable");
}

const errors = {
  session_promoted: "侧聊已转为正式会话，请在正式会话中继续。",
  confirmation_required: "请在当前会话完成 Antigravity 确认。",
  read_only: "当前对话要求仅可查看，Antigravity 暂无法验证这一权限。请切回原模型。",
  invalid_project: "请在工作台选一个存在的项目目录",
  project_required: "请先选择 Gemini 使用的项目目录",
  project_already_bound: "当前对话已绑定 Antigravity 项目",
  connection_timeout: "连接 Antigravity 超时，请在当前会话重试。",
  connection_lost: "与 Antigravity 的连接中断了。已生成的内容会保留，请重试。",
  shared_frontend_lost: "Antigravity 共享连接已退出。已生成的内容会保留，请重试。",
  rate_limit: "Antigravity 请求受到限流，请稍后再试。",
  quota: "Antigravity 额度已用尽，请稍后再试；可在 XLink 设置 → Gemini · Antigravity → 诊断查看最近失败。",
  content_refused: "模型拒绝了本轮内容，请调整措辞或附件后再发。",
  text_too_large: "消息超过 64 KiB，请缩短后重试。",
  empty_prompt: "请输入文字或添加图片。",
  too_many_images: "Antigravity 每条消息最多支持 4 张图片。",
  image_format: "Antigravity 支持 PNG、JPEG、WebP、GIF 图片。",
  image_size: "Antigravity 单张图片编码后最多 8 MiB，请压缩后重试。",
  request_too_large: "消息和图片编码后共计最多 24 MiB，请缩短文字或删减图片。",
  invalid_request: "Antigravity 请求格式无效，请检查本轮消息。",
  cli_missing: "找不到官方 Antigravity CLI。请从 Google 官方渠道安装 agy，再重试。",
  cannot_save_mode: "无法保存当前会话的模式，请在本轮结束后重试。",
  cannot_save_cli: "无法保存已确认的 CLI 路径，请查看工作台日志。",
  consent_denied: "已取消确认，没有启动此项目的 Antigravity 会话。",
  busy: "另一个 Antigravity 请求正在等待确认，请稍候重试。",
  stopping: "正在停止上一轮 Gemini 请求，请稍候。",
  binding_missing: "原 Antigravity 会话绑定不可用。可在此对话开启新 Gemini 会话，仅发送本轮内容。",
  resume_failed: "Antigravity CLI 无法读取原会话。可在此对话开启新 Gemini 会话，仅发送本轮内容。",
  promotion_conflict: "正式会话已绑定另一个 Antigravity 会话，原侧聊绑定已保留。",
  session_limit: "Gemini 会话连接已满，请等待其他会话结束后重试。",
  project_changed: "原 Antigravity 会话的项目目录已变更，请新建会话。",
  session_in_use: "该 Antigravity 会话还在运行或回收，请稍候重试。",
  needs_login: "请先在官方 agy 登录（agy acp --login），完成后回原会话点「登录后重检」；不会自动重发。",
  model_unavailable: "请先选择 Gemini 模型、思考等级或模式；如果所选模型已失效，请新建一个 Gemini 会话刷新列表。未发送消息。",
  cannot_open: "无法打开 Antigravity 会话；请检查登录、CLI 版本及工作台日志。",
  no_text: "Antigravity 本轮没有返回正文或思考内容。",
  error: "Antigravity 未完成本轮；请重试或检查 CLI 登录、权限或额度。",
};

function recordAccessFailure(binding, error) {
  binding.error = error;
  if (error?.bridgeCode === "needs_login") binding.loginRequired = true;
  if (["binding_missing", "resume_failed"].includes(error?.bridgeCode)) {
    binding.canRebind = true;
    binding.catalog = undefined;
  }
  if (["project_changed", "session_promoted", "promotion_conflict"].includes(error?.bridgeCode)) binding.canRebind = false;
}

async function checkedJson(response) {
  const result = await response.json().catch(() => ({}));
  if (!response.ok || result.error || !Array.isArray(result.models)) {
    throw bridgeFailure(result.error, result.confirmation, result.message);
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
    modeOverride: typeof result.modeOverride === "string" ? result.modeOverride : undefined,
    commands: Array.isArray(result.commands)
      ? result.commands
          .filter((command) => typeof command?.name === "string" && command.name)
          .map((command) => ({ name: String(command.name), description: String(command.description ?? "") }))
      : [],
  };
}

function bridgeFailure(code, confirmation, message) {
  const known = Object.hasOwn(errors, code) ? code : "cannot_open";
  const detail = typeof message === "string" ? message.trim().slice(0, 300) : "";
  const base = errors[known];
  const detailed = ["connection_lost", "connection_timeout", "rate_limit", "quota", "content_refused", "error", "cannot_open"];
  const showDetail = detail && !base.includes(detail) && detailed.includes(known);
  const text = showDetail ? `${base}（CLI：${detail}）` : base;
  const failure = new LlmError(text, llmFailureCode(known));
  failure.bridgeCode = known;
  if (known === "confirmation_required") failure.confirmation = confirmation;
  return failure;
}

async function handleMode(request, ctx, adapter, forSession, bind, refresh) {
  try {
    const body = await request.json();
    if (typeof body?.sessionId !== "string" || !body.sessionId || body.sessionId.length > 128
        || !["discover", "project", "modes", "set", "run", "recover", "new_binding"].includes(body.action)) {
      return Response.json({ error: "请求无效" }, { status: 400 });
    }
    if (body.action === "discover" || body.action === "project") {
      const session = ctx.sessions?.get(body.sessionId) ?? (typeof body.parentSessionId === "string"
        ? await ctx.get?.("xlinkSideChatSetupSession")?.(body.parentSessionId, body.sessionId) : null);
      if (!session) return Response.json({ error: "找不到当前会话" }, { status: 404 });
      if (body.action === "discover" && body.automatic === true && (!session.header.cwd || session.header.origin)) {
        return Response.json({ models: [] });
      }
      if (body.action === "project") {
        if (session.header.cwd) return Response.json({ error: "当前会话已有工作区" }, { status: 409 });
        const selection = await adapter.request(session, "pick_project", {});
        const result = await selection.json();
        if (!result.ok) throw bridgeFailure(result.error);
      }
      const binding = forSession(session);
      if (!await refresh(binding, session)) throw binding.error;
      return Response.json({ models: binding.catalog.models });
    }
    const { agent } = await ctx.sessionController.resolveAgent(body.sessionId);
    if (agent && !agent.session.header.origin) return await applyMode();
    const inSideSession = ctx.get?.("xlinkSideChatModeAccess");
    if (agent?.session.header.origin === "side" && body.action !== "run" && inSideSession) {
      const response = await inSideSession(agent.session.id, applyMode);
      if (response) return response;
    }
    if (agent && body.action === "modes") return Response.json({ modes: [], mode: "", currentMode: "", commands: [] });
    return Response.json({ error: "此会话不支持 Gemini 模式或命令" }, { status: 403 });

    async function applyMode() {
      const canRun = supportsCommands(agent.session);
      if (body.action === "run" && !canRun) {
        return Response.json({ error: "此会话不支持 Gemini 命令" }, { status: 403 });
      }
      const binding = bind(agent);
      const geminiSelected = agent.model.current()?.provider === name;
      if (!geminiSelected && (body.action !== "modes" || ctx.agentPresets.presetForSession(agent.session) !== name)) {
        return Response.json({ error: "请先切回 Gemini 模型" }, { status: 409 });
      }
      if (readOnly(agent.session)) throw bridgeFailure("read_only");
      if (body.action === "new_binding") {
        if (binding.newBinding) throw bridgeFailure("session_in_use");
        binding.newBinding = true;
        try {
          if (binding.refresh) await binding.refresh;
          if (!binding.canRebind && !binding.catalog) await refresh(binding);
          if (!binding.canRebind) {
            if (!binding.catalog) throw binding.error ?? bridgeFailure("cannot_open");
            return Response.json({ error: "当前会话无需重新绑定 Gemini", code: "rebind_not_needed" }, { status: 409 });
          }
          if (!await refresh(binding, agent.session, true)) throw binding.error;
          adapter.recordMeter(agent.session, null);
        } finally {
          binding.newBinding = false;
        }
      } else {
        if (binding.loginRequired && body.action !== "recover") throw bridgeFailure("needs_login");
        const catalogReady = body.action === "recover" ? refresh(binding)
          : binding.refresh ?? (binding.catalog ? undefined : refresh(binding));
        if (catalogReady && !await catalogReady) throw binding.error;
      }
      const catalog = binding.catalog;
      if (body.action === "run") {
        const command = catalog.commands.find((item) => item.name === body.command);
        if (!command) return Response.json({ error: "命令不可用，请刷新 Gemini 选项" }, { status: 400 });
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
        const fullAccess = body.mode === "full-access";
        if (body.mode !== "" && !catalog.modes.some(({ id }) => id === (fullAccess ? "default" : body.mode))) {
          return Response.json({ error: "模式无效" }, { status: 400 });
        }
        const response = await adapter.request(agent.session, "save_mode", { value: body.mode });
        const saved = await response.json();
        if (!saved.ok) throw bridgeFailure(saved.error, saved.confirmation);
        binding.mode = body.mode || undefined;
      }
      return Response.json({ modes: catalog.modes, mode: binding.mode ?? "", currentMode: catalog.mode,
        commands: canRun ? catalog.commands : [] });
    }
  } catch (error) {
    return Response.json({
      error: error?.bridgeCode ? errors[error.bridgeCode] : "无法读取 Gemini 选项，请在当前会话重试",
      code: error?.bridgeCode ?? "cannot_open",
      confirmation: error?.confirmation,
    }, { status: error?.confirmation?.kind === "full_access" ? 409 : 502 });
  }
}

class AntigravityAdapter extends LlmAdapter {
  constructor(url, token, agents, parentContext, promotionSource, attachments, logger, meterAvailable, presetContext, roleFollow, contextServices) {
    super();
    this.url = new URL("/v1/acp/native-turn", url);
    this.token = token;
    this.agents = agents;
    this.parentContext = parentContext;
    this.promotionSource = promotionSource;
    this.attachments = attachments;
    this.logger = logger;
    this.meterAvailable = meterAvailable;
    this.catalog = emptyCatalog;
    this.presetContext = presetContext;
    this.roleFollow = roleFollow;
    this.contextServices = contextServices;
    this.ruleCache = new Map();
  }

  providerInfo() { return { id: name, name: label }; }

  recordMeter(session, sample) {
    if (!this.meterAvailable) return;
    try {
      appendPluginRecord(session, meterRecord, sample);
    } catch {
      this.logger?.warn?.(`${name}: 无法保存 ACP 上下文占用`);
    }
  }

  /** 原生模型选择器：只列 CLI 目录里的具体模型，没有「自动」项。 */
  listModels(provider) {
    return this.catalog.models.map((model) => ({
      provider, id: model.id, name: model.name, inputModalities: ["text", "image"],
    }));
  }

  async resolveModel(provider, model) {
    const catalogs = new Set([this.catalog]);
    for (const { catalog } of this.agents.values()) if (catalog) catalogs.add(catalog);
    let entry;
    const efforts = new Map();
    for (const catalog of catalogs) {
      const match = catalog.models.find(({ id }) => id === model);
      if (!match) continue;
      entry ??= match;
      // 同一模型在不同会话可提供不同思考档位；这里仅供内核解析元数据。
      for (const effort of catalog.thoughts) if (!efforts.has(effort.id)) efforts.set(effort.id, effort);
    }
    // DSH 的元数据接口没有 sessionId。其他会话刷新菜单不能让当前轮在
    // pre-step 前失效；允许解析 ID，发出前再由会话目录及 ACP 的实时选项校验。
    // 旧会话存的 "agy" 占位符同样需要先能打开，预设会尝试为它选择具体模型。
    return {
      provider, id: model, name: entry?.name ?? (model === "agy" ? "请选择具体模型" : model),
      context: { contextWindow },
      inputModalities: ["text", "image"],
      ...(efforts.size > 0 ? { reasoning: { efforts: [...efforts.values()] } } : {}),
    };
  }

  async restoreCatalog() {
    const response = await this.request(undefined, "catalog", {});
    const result = await checkedJson(response);
    if (this.catalog.models.length || !result.models.length) return false;
    this.catalog = result;
    return true;
  }

  async refreshCatalog(session, newBinding) {
    const response = await this.request(session, newBinding ? "new_binding" : "models", {}, undefined, newBinding ? false : undefined);
    const result = await checkedJson(response);
    if (!result.models.length) throw bridgeFailure("model_unavailable");
    return result;
  }

  providerRetryPolicy() {
    return { mode: "normal", maxRetries: 0, retryableCodes: [], initialDelayMs: 500, maxDelayMs: 10000, jitterRatio: 0 };
  }

  request(session, action, payload, signal, resume = hasGeminiHistory(session), { goalTool, sideFork } = {}) {
    const promotionSource = resume && session?.header.isSeeded ? this.promotionSource?.(session) : undefined;
    return fetch(this.url, {
      method: "POST", headers: { authorization: `Bearer ${this.token}`, "content-type": "application/json" },
      body: JSON.stringify({ sessionId: session?.id ?? "catalog", cwd: session?.header.cwd ?? "",
        resume, promotionSource, protocol: action === "prompt" ? 2 : undefined, goalTool, sideFork,
        action: { action, ...payload } }),
      signal, redirect: "error",
    });
  }

  async *stream(options) {
    const binding = this.agents.get(options.sessionId);
    // DSH 在注入 developer 消息（例如本轮记忆）后会以 reason: "change" 重发同一轮；
    // 它仍是本轮的用户输入，不能按“后台请求”拒绝。只认绑定里本轮的用户文本。
    if (!binding?.agent || options.purpose || !binding.input
        || !options.messages.some(message => message.id === binding.input.id
          || message.id === binding.input.retryId)) {
      throw new LlmError("Antigravity 仅接收单条新文本，不支持附件、后台请求和自动重发", "INVALID_REQUEST");
    }
    if (options.temperature !== undefined || options.maxTokens !== undefined || options.stop?.length) {
      throw new LlmError("Antigravity 不支持 DSH 生成参数；模型和思考等级请在会话的模型菜单里选择", "INVALID_REQUEST");
    }
    const { id, text, images: imageBlocks, nativeCommand } = binding.input;
    const { agent, mode, coordinates } = binding;
    binding.input = undefined;
    const images = [];
    if (imageBlocks?.length > 4) throw bridgeFailure("too_many_images");
    for (const block of imageBlocks ?? []) {
      const target = this.imageRequestTarget(name, options.model, block.attachment);
      const image = await this.attachments.readImageRequest(block.attachment, target, options.signal);
      if (!["image/png", "image/jpeg", "image/webp", "image/gif"].includes(image.mediaType)) {
        throw bridgeFailure("image_format");
      }
      const data = Buffer.from(image.data).toString("base64");
      if (!data || data.length > 8 * 1024 * 1024) throw bridgeFailure("image_size");
      images.push({ mimeType: image.mediaType, data });
    }
    if (binding.agent !== agent) throw new LlmError("Antigravity 会话已切换，请重试", "INVALID_REQUEST");
    const resume = hasGeminiHistory(agent.session, options.messages);
    const textBytes = Buffer.byteLength(text);
    if (textBytes > maxPromptBytes) throw bridgeFailure("text_too_large");
    // Side Chat serializes explicit references before the draft. Keep its pinned snapshot for DSH.
    const quoted = /^\[引用材料 1\]\r?\n[\s\S]*?\r?\n\[\/引用材料\](?:\r?\n\r?\n|$)/u.test(text);
    const contextBudget = maxPromptBytes - textBytes - 2;
    const sideContext = agent.session.header.origin === "side" && contextBudget > 0 && !quoted && !completedGeminiTurn(agent.session)
      ? this.parentContext?.(agent.session, contextBudget) : null;
    const withParent = sideContext && Buffer.byteLength(sideContext) <= contextBudget
      ? `${sideContext}\n\n${text}` : text;
    // ACP commands keep their leading slash. Quoted Side Chat material is not a skill gesture.
    const budget = maxPromptBytes - Buffer.byteLength(withParent);
    const slash = /^\/([a-z][\w-]*)(?:\s|$)/iu.exec(text)?.[1];
    const command = nativeCommand || binding.catalog?.commands?.some(({ name }) => name === slash);
    const skills = budget > 0 && !command && !quoted
      ? await explicitSkillContext(this.contextServices.skills(), agent, text, slash, options.signal, this.logger)
      : { text: "", passThrough: Boolean(slash) };
    const context = text && !command && !skills.passThrough;
    const preset = context ? this.presetContext(agent.session) : undefined;
    // 角色跟随当前 DSH 预设；只在真正组装前缀时读取，命令与纯图片输入不受影响。
    const persona = context ? this.roleFollow(agent.session, options.model) : "";
    const recall = preset?.recallMemory === true ? this.contextServices.memory(agent, id) : undefined;
    const prefix = context
      ? await contextPrefix(agent.session.header.cwd, persona,
        budget, this.ruleCache, this.logger, { skill: skills.text, memory: recall?.text })
      : { text: "", memoryIncluded: false };
    const sideFork = withParent !== text && agent.session.id.startsWith("session-xlink-side-")
      ? { parentId: resume ? undefined : await this.contextServices.sideForkSource(agent.session),
        text: prefix.text + text } : undefined;
    options.signal?.throwIfAborted();
    if (binding.agent !== agent) throw new LlmError("Antigravity 会话已切换，请重试", "INVALID_REQUEST");
    const prompt = prefix.text + withParent;
    if (Buffer.byteLength(prompt) > maxPromptBytes) throw bridgeFailure("text_too_large");
    if (Buffer.byteLength(JSON.stringify({ text: prompt, images, sideFork })) > 24 * 1024 * 1024) {
      throw bridgeFailure("request_too_large");
    }
    const goalIsReady = () => preset?.goalTool === true && this.contextServices.goalIsReady?.() === true;
    const guardIsReady = () => this.contextServices.guardIsReady?.() === true;
    const goal = guardIsReady() && (goalIsReady() || preset?.workspaceRead === true || preset?.workspaceSearch === true)
      ? await openGoalBridge(agent, () => this.agents.get(agent.session.id) === binding && binding.agent === agent
          && this.presetContext(agent.session) === preset, options.signal, { ...preset, guardIsReady, goalIsReady },
        process.platform === "win32" ? async (ticket, signal) => {
          const response = await fetch(new URL("/v1/acp-workspace-read", this.url), {
            method: "POST", headers: { authorization: `Bearer ${this.token}`, "content-type": "application/json" },
            body: JSON.stringify(ticket), signal, redirect: "error",
          });
          if (!response.ok) throw new Error("Workspace tool denied");
          return (await response.json()).text;
        } : undefined).catch(() => { this.logger?.warn?.(`${name}: 当前会话无法接入预设只读工具`); })
      : undefined;
    try {
      for (let attempt = 1; ; attempt += 1) {
        const progress = { emitted: false };
        try {
          const response = await this.request(agent.session, "prompt",
            { text: prompt, model: options.model, thought: options.reasoningEffort, mode, images },
            options.signal, resume, { goalTool: goal?.target, sideFork });
          if (!response.ok || !response.body) {
            try { await checkedJson(response); } catch (error) {
              if (binding.agent === agent) recordAccessFailure(binding, error);
              throw error;
            }
          }
          if (response.headers.get("content-type") !== "application/x-ndjson") {
            await response.body.cancel();
            throw new LlmError("Antigravity 回环桥响应格式不匹配", "INVALID_REQUEST");
          }
          for await (const chunk of this.readPrompt(response, {
            agent, binding, coordinates, options, prefix, recall, progress,
          })) {
            yield chunk;
          }
          return;
        } catch (error) {
          if (isAbortFailure(error, options.signal)) throw error;
          const failure = error instanceof LlmError || error?.bridgeCode
            ? error : bridgeFailure("connection_lost");
          if (binding.agent === agent) recordAccessFailure(binding, failure);
          // 只有「本轮还没有任何可显示内容」才自动重连一次；已有正文、思考
          // 或工具进展时重放可能产生重复输出和重复副作用，交给用户手动继续。
          if (!progress.emitted && attempt === 1 && isConnectionFailure(failure)) {
            this.logger?.warn?.(`${name}: 本轮尚无可见进展，连接失败后自动重连一次`);
            continue;
          }
          throw failure;
        }
      }
    } finally {
      goal?.close();
    }
  }

  async *readPrompt(response, { agent, binding, coordinates, options, prefix, recall, progress }) {
    const input = Readable.fromWeb(response.body);
    const lines = createInterface({ input, crlfDelay: Infinity });
    let block;
    let index = 0;
    let hasText = false;
    let hasReasoning = false;
    let sample = null;
    let firstTokenAt;
    let reportedFailure;
    const tools = new Map();
    const endBlock = () => {
      const chunk = { type: "block-end", index: index++, block };
      block = undefined;
      return chunk;
    };
    const record = (tool) => {
      try {
        appendPluginRecord(agent.session, toolRecord, {
          ...tool, ...coordinates, version: 1, time: Date.now(),
        });
        return true;
      } catch {
        this.logger?.warn?.(`${name}: 无法保存 ACP 工具状态`);
        return false;
      }
    };
    const finishTools = () => {
      for (const { id, status, recorded } of tools.values()) {
        if (recorded && !terminalToolStatuses.has(status)) {
          record({ callId: id, phase: "update", status: "cancelled" });
        }
      }
      tools.clear();
    };
    try {
      for await (const line of lines) {
        let frame;
        try {
          frame = JSON.parse(line);
        } catch {
          throw new LlmError("Antigravity 回环桥返回了无法解析的数据", "INVALID_REQUEST");
        }
        if (!frame || typeof frame !== "object") {
          throw new LlmError("Antigravity 回环桥返回了无法解析的数据", "INVALID_REQUEST");
        }
        let { v, type, text, tool, stop, used, usage, message } = frame;
        if (v === 2 && type === "failure" && typeof frame.failure?.code === "string") {
          reportedFailure = frame.failure;
          continue;
        }
        if (v === 2 && type === "usage") {
          sample = meterSample(options.model, used, usage) ?? sample;
          continue;
        }
        if (typeof text === "string" && text && [undefined, "text", "reasoning"].includes(type)) firstTokenAt ??= Date.now();
        const settledAt = stop ? Date.now() : undefined;
        if (type === "tool" && typeof tool?.callId === "string" && tool.callId) {
          // 工具记录可能只进 appendPluginRecord 而没有任何正文 chunk；它仍然是
          // 本轮的真实进展，断线后不能再自动重放，避免重复执行工具副作用。
          progress.emitted = true;
          if (block) yield endBlock();
          const previous = tools.get(tool.callId);
          const id = previous?.id ?? crypto.randomUUID();
          const status = tool.status ?? previous?.status ?? "pending";
          const recorded = previous?.recorded ?? record({ ...tool, callId: id, phase: "start", status });
          if (previous?.recorded) record({ ...tool, callId: id, phase: "update", status });
          tools.set(tool.callId, { id, status, recorded });
          // The first record is atomic. Fall back for this tool only if it was never stored.
          if (recorded) continue;
          const fallback = tool.result?.text ?? tool.title;
          if (!fallback) continue;
          type = "text";
          text = `\n> ${tool.result?.text ? "结果" : "工具"}：${fallback}\n`;
        }
        const permissionRejected = stop === "permission_rejected";
        if (permissionRejected) {
          text = (hasText ? "\n\n" : "") + "已拒绝工具操作，Antigravity 未返回后续回复。";
          stop = "end_turn";
        }
        if (typeof text === "string" && text && [undefined, "text", "reasoning"].includes(type)) {
          const kind = type === "reasoning" ? "reasoning" : "text";
          progress.emitted = true;
          if (block && block.type !== kind) yield endBlock();
          if (!block) {
            block = { type: kind, text: "" };
            yield { type: "block-start", index, blockType: kind };
          }
          block.text += text;
          if (text.trim()) {
            hasText ||= kind === "text";
            hasReasoning ||= kind === "reasoning";
          }
          yield { type: kind === "text" ? "text-delta" : "reasoning-delta", index, text };
        }
        if (!stop) continue;
        if (block) yield endBlock();
        finishTools();
        if (stop === "end_turn" || stop === "max_tokens") {
          if (!hasText && !hasReasoning) throw bridgeFailure("no_text");
          // 成功收尾后不再保留可重放的输入；下一次失败会重新记录。
          binding.lastInput = undefined;
          // A standard DSH usage chunk also changes tokenMeter.measure() and compaction.
          if (sample) {
            const decodeMs = firstTokenAt === undefined ? 0 : Math.max(0, settledAt - firstTokenAt);
            this.recordMeter(agent.session, { ...sample, decodeMs });
          }
          if (prefix.memoryIncluded && !permissionRejected && !options.signal?.aborted && binding.agent === agent) {
            recall.acknowledge();
          }
          yield { type: "finish", reason: { kind: stop === "end_turn" ? "stop" : "max-tokens" } };
          return;
        }
        if (stop === "cancelled") {
          yield { type: "finish", reason: { kind: "aborted", failure: new LlmError("Antigravity 已停止", "ABORTED").failure } };
          return;
        }
        const code = reportedFailure?.code ?? stop;
        const chosen = code !== "error" && Object.hasOwn(errors, code) ? code
          : Object.hasOwn(errors, stop) ? stop : "error";
        const error = bridgeFailure(chosen, undefined, reportedFailure?.message ?? message);
        if (binding.agent === agent) recordAccessFailure(binding, error);
        throw error;
      }
      if (reportedFailure?.code) {
        throw bridgeFailure(reportedFailure.code, undefined, reportedFailure.message);
      }
      throw bridgeFailure("connection_lost");
    } finally {
      finishTools();
      lines.close();
      input.destroy();
    }
  }
}
