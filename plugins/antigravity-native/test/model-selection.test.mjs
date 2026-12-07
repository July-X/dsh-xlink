import assert from "node:assert/strict";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { registerHooks } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { setImmediate } from "node:timers/promises";
import { captureTextSurface, contextForModel, fitRenderedParentContext } from "../../side-chat/host/context.js";

const host = new URL("../host/index.js", import.meta.url);
const sessionRecord = new URL("../host/session-record.js", import.meta.url);
// 壳侧只读缓存响应。
const cachedCatalog = {
  models: [{ id: "cached" }, { id: "explicit" }], modes: [{ id: "plan" }, { id: "auto" }], mode: "default",
};

function presetRegistry(entries) {
  const definitions = new Map(entries.map(({ id, name, persona }) => [id, {
    config: {
      id,
      ...(name ? { name } : {}),
      plugins: persona ? [{ id: "persona", name: "@deepseek-ai/dsh-persona", config: { prefix: persona } }] : [],
    },
  }]));
  return {
    defaultId: entries[0]?.id,
    definitions,
    register: () => {},
    presetForSession: (session) => session.preset,
  };
}
const mocks = {
  "@deepseek-ai/dsh-llm": "export class LlmAdapter { imageRequestTarget(provider, model, attachment) { return { provider, model, id: attachment?.id }; } } export class LlmError extends Error { constructor(message, code) { super(message); this.code = code; } }",
  "@deepseek-ai/dsh-session": "export const appendPluginRecord = (session, type, data) => session.record(type, data)",
};
const hook = registerHooks({ resolve(specifier, context, next) {
  if ((context.parentURL === host.href || context.parentURL === sessionRecord.href)
    && Object.hasOwn(mocks, specifier)) {
    return { url: `data:text/javascript,${encodeURIComponent(mocks[specifier])}`, shortCircuit: true };
  }
  return next(specifier, context);
} });
const { apply, name } = await import(host.href).finally(() => hook.deregister());

const input = { id: "message", source: { kind: "user", rpcId: "r1" }, content: [{ type: "text", text: "你好" }] };

function agent(id, preset, cwd = id) {
  const events = [];
  const result = {
    session: { id, preset, header: { cwd }, deriveMessages: () => [], snapshotEvents: () => events },
    ctx: { tools: { restrict: () => { result.toolsAvailable = false; } } },
    model: { select: (data) => events.push({ type: "model/selection", data }), current: () => result.selection() },
    selection: () => events.at(-1)?.data,
    events,
    toolsAvailable: true,
  };
  return result;
}

function harness(t, fetch, cached = cachedCatalog, sideModeAccess, services = {}) {
  t.mock.method(globalThis, "fetch", async (url, request) => {
    const body = JSON.parse(request.body);
    if (String(url).endsWith("/v1/acp-preset-applied")) return services.presetApplied(body);
    if (body.action.action === "catalog") return Promise.resolve(Response.json(cached));
    return fetch(body);
  });
  t.mock.method(URL, "parse", () => new URL("http://127.0.0.1:15123"));
  const previous = process.env.DSH_XLINK_BUILTIN_BRIDGE_TOKEN;
  process.env.DSH_XLINK_BUILTIN_BRIDGE_TOKEN = "test";
  const events = {};
  const prompts = [];
  const live = new Map();
  const effects = [];
  let adapter, route, current;
  try {
    apply({
      llm: { registerAdapter: (_ids, value) => { adapter = value; } },
      sessions: { get: (id) => live.get(id) },
      connection: { fetch: { register: (entry) => { route = entry.fetch; } } },
      sessionController: { resolveAgent: async () => ({ agent: current }), prompt: async (request) => prompts.push(request) },
      agentPresets: services.agentPresets ?? {
        register: services.registerPreset ?? (() => {}),
        presetForSession: (session) => session.preset,
      },
      get: (service) => service === "xlinkSideChatModeAccess" ? sideModeAccess : services[service],
      attachments: services.attachments,
      logger: services.logger,
      effect: (register) => {
        const dispose = register();
        if (typeof dispose === "function") effects.push(dispose);
        return dispose;
      },
      on: (event, fn) => { events[event] = fn; },
    }, services.config);
  } finally {
    if (previous === undefined) delete process.env.DSH_XLINK_BUILTIN_BRIDGE_TOKEN;
    else process.env.DSH_XLINK_BUILTIN_BRIDGE_TOKEN = previous;
  }
  return {
    events, adapter, prompts, live, effects,
    route(agent, action, remember = true) {
      current = agent;
      if (remember) live.set(agent.session.id, agent.session);
      return route({ json: async () => ({ sessionId: agent.session.id, ...action }) });
    },
    step: (agent, provider = name, signal, messages = [input]) => events["agent/pre-step"]({
      agent, messages, step: 1, modelSelection: { provider }, signal,
    }, () => ({ kind: "enter" })),
    stream: (agent, model = "cached", messages = [input]) => adapter.stream({ sessionId: agent.session.id, model, messages }),
  };
}

const reply = (...frames) => new Response(frames.map((frame) => JSON.stringify(frame)).join("\n"), {
  headers: { "content-type": "application/x-ndjson" },
});

const withoutContextPrefix = (text) => text.replace(/^(?:\[Gemini 上下文 · [^\n]+\]\n[\s\S]*?\n\[Gemini 上下文结束\]\n\n)+/u, "");

test("retains the same applied preset digest when acknowledgement is temporarily unavailable", async (t) => {
  const reports = [];
  let ready;
  let completed;
  const accepted = new Promise(resolve => { completed = resolve; });
  const old = process.env.DSH_PROFILE;
  process.env.DSH_PROFILE = "fixture";
  let effects;
  try {
    ({ effects } = harness(t, () => assert.fail("unexpected request"), cachedCatalog, undefined, {
      config: { role: "ready", workspaceRead: true },
      appReady: { onReady(callback) { ready = callback; return () => { ready = undefined; }; } },
      presetApplied(payload) {
        reports.push(payload);
        if (reports.length === 1) return new Response(null, { status: 503 });
        completed();
        return new Response(null, { status: 200 });
      },
    }));
  } finally {
    if (old === undefined) delete process.env.DSH_PROFILE;
    else process.env.DSH_PROFILE = old;
  }
  ready();
  await accepted;
  assert.equal(reports.length, 2);
  assert.deepEqual(reports[0], reports[1]);
  assert.equal(reports[1].profile, "fixture");
  assert.match(reports[1].digest, /^[a-f0-9]{64}$/u);
  effects.at(-1)();
  assert.equal(ready, undefined);
});

async function fixtureGoalPackage(t) {
  const root = await mkdtemp(join(tmpdir(), "gemini-goal-guard-"));
  const pkg = join(root, "node_modules/@deepseek-ai/dsh-tool-goal");
  await mkdir(pkg, { recursive: true });
  await writeFile(join(pkg, "index.js"), "");
  const previous = process.argv[1];
  process.argv[1] = join(root, "fixture.js");
  t.after(async () => {
    process.argv[1] = previous;
    await rm(root, { recursive: true, force: true });
  });
}

test("只在明确开启的 Gemini 预设里把当前目标委托给 DSH 调度器", async (t) => {
  await fixtureGoalPackage(t);
  const config = { goalTool: true };
  const fetchLocal = globalThis.fetch;
  const requests = [];
  const executions = [];
  let guard;
  let registered;
  const { step, stream, effects } = harness(t, async ({ action, goalTool }) => {
    if (action.action === "models") return Response.json(cachedCatalog);
    requests.push(goalTool);
    if (goalTool) {
      const endpoint = `http://127.0.0.1:${goalTool.port}/goal`;
      const options = { method: "POST", signal: AbortSignal.timeout(2_000) };
      assert.equal((await fetchLocal(endpoint, options)).status, 403);
      const allowed = await fetchLocal(endpoint, {
        ...options, headers: { authorization: `Bearer ${goalTool.secret}` },
      });
      assert.deepEqual(await allowed.json(), { isError: false, content: [{ type: "text", text: "本会话目标" }] });
      effects[0]();
      const expired = await fetchLocal(endpoint, {
        ...options, headers: { authorization: `Bearer ${goalTool.secret}` },
      });
      assert.equal((await expired.json()).isError, true);
    }
    return reply({ text: "OK" }, { stop: "end_turn" });
  }, cachedCatalog, undefined, {
    config,
    registerPreset: value => { registered = value; },
    goals: {},
    tools: { guard: check => { guard = check; return () => { guard = undefined; }; } },
  });
  const current = agent("with-goal", name);
  const ordinary = agent("ordinary", "default");
  const definition = { name: "get_goal" };
  const tools = {
    get: (name) => name === definition.name ? definition : undefined,
    execute: async (request) => {
      const { id: callId, name } = request.calls[0];
      if (callId) {
        assert.match(guard({ callId, name, definition }), /current Agent and session/u);
        assert.equal(guard({ name, definition }), undefined);
      }
      const denial = guard?.({ agent: request.agent, name, callId, definition });
      if (denial) return { results: [{ result: { isError: true, content: [{ type: "text", text: denial }] } }] };
      executions.push(request);
      return { results: [{ result: { isError: false, content: [{ type: "text", text: "本会话目标" }] } }] };
    },
  };
  assert.equal(registered.plugins.some(plugin => plugin.id === "tool-goal"), true);
  const admitted = async (actor, tool) => {
    const outcome = await tools.execute({ agent: actor, calls: [{ name: tool }] });
    return outcome.results[0].result.isError === false;
  };
  for (const tool of ["create_goal", "update_goal", "terminal", "read_workspace_file", "search_workspace"]) {
    assert.equal(await admitted(current, tool), false);
    assert.equal(await admitted(ordinary, tool), true);
  }
  config.workspaceRead = config.workspaceSearch = true;
  for (const tool of ["get_goal", "read_workspace_file", "search_workspace"]) {
    assert.equal(await admitted(current, tool), true);
  }
  config.goalTool = false;
  assert.equal(await admitted(current, "get_goal"), false);
  assert.equal(await admitted(current, "update_goal"), false);
  config.workspaceRead = config.workspaceSearch = false;
  assert.equal(await admitted(current, "update_goal"), true);
  config.goalTool = true;
  executions.length = 0;
  current.ctx.tools = ordinary.ctx.tools = tools;
  async function send(session) {
    await step(session);
    await Array.fromAsync(stream(session));
  }
  await send(current);
  await send(ordinary);
  config.goalTool = false;
  await send(current);
  config.goalTool = true;
  await send(current);
  current.ctx.tools = {};
  await send(current);
  assert.equal(executions.length, 1);
  assert.equal(executions[0].agent, current);
  assert.equal(executions[0].calls[0].name, "get_goal");
  assert.equal(executions[0].calls[0].arguments, "{}");
  assert.deepEqual(requests.slice(1), [undefined, undefined, undefined, undefined]);
  assert.equal(executions[0].signal.aborted, true);
});

test("只读开关全关时仍阻止 Gemini 调用宿主终端工具", async t => {
  const terminalNames = ["terminal", "bash", "pwsh", "terminal_open", "terminal_send", "terminal_read",
    "terminal_signal", "terminal_close", "terminal_list", "user_terminal_list", "user_terminal_read"];
  const executed = [];
  const definitions = new Map([...terminalNames, "other_tool"].map(name => [name, {
    name, execute: actor => { executed.push([actor?.session.id ?? "host", name]); },
  }]));
  let guard;
  const { events } = harness(t, () => Response.json(cachedCatalog), cachedCatalog, undefined, {
    config: { goalTool: false, workspaceRead: false, workspaceSearch: false },
    tools: { guard: check => { guard = check; return () => { guard = undefined; }; } },
  });
  const gemini = agent("gemini", name);
  const ordinary = agent("ordinary", "standard");
  events["agent/created"]({ agent: gemini });
  events["agent/created"]({ agent: ordinary });
  assert.equal(gemini.toolsAvailable, true);
  const dispatch = (actor, name) => {
    const definition = definitions.get(name);
    const denial = guard?.({ agent: actor, name, definition });
    if (denial) return denial;
    definition.execute(actor);
  };
  for (const tool of terminalNames) {
    assert.match(dispatch(gemini, tool), /terminal tools are unavailable/u, tool);
    assert.equal(dispatch(ordinary, tool), undefined);
    assert.equal(dispatch(undefined, tool), undefined);
  }
  assert.equal(dispatch(gemini, "other_tool"), undefined);
  assert.deepEqual(executed, [
    ...terminalNames.flatMap(tool => [["ordinary", tool], ["host", tool]]),
    ["gemini", "other_tool"],
  ]);
});

test("现成的目标工具在 DSH 未实际装上守卫时不进入预设或 MCP", async t => {
  await fixtureGoalPackage(t);
  const requests = [];
  let registered;
  let unprovenGuard;
  const { step, stream } = harness(t, ({ action, goalTool }) => {
    if (action.action === "models") return Response.json(cachedCatalog);
    requests.push(goalTool);
    return reply({ text: "OK" }, { stop: "end_turn" });
  }, cachedCatalog, undefined, {
    config: { goalTool: true },
    registerPreset: value => { registered = value; },
    goals: {},
    tools: { guard(check) { unprovenGuard = check; } },
  });
  const current = agent("no-guard", name);
  current.ctx.tools = {
    get: () => ({ name: "get_goal" }),
    execute: () => assert.fail("unprotected host tool must not execute"),
  };
  assert.equal(registered.plugins.some(plugin => plugin.id === "tool-goal"), false);
  assert.equal(unprovenGuard({ agent: current, name: "update_goal" }), undefined);
  await step(current);
  await Array.fromAsync(stream(current));
  assert.deepEqual(requests, [undefined]);
});

test("发送路径将规则、角色和时间计入 64 KiB，原文与 ACP 命令保持完整", async (t) => {
  const cwd = await mkdtemp(join(tmpdir(), "gemini-context-stream-"));
  t.after(() => rm(cwd, { recursive: true, force: true }));
  await writeFile(join(cwd, "AGENTS.md"), "RULE_STAYS");
  const sent = [];
  const { step, stream } = harness(t, ({ action }) => {
    if (action.action === "models") return Response.json(cachedCatalog);
    sent.push(action.text);
    return reply({ text: "OK" }, { stop: "end_turn" });
  }, cachedCatalog, undefined, {
    config: { role: "OLD_ROLE_MUST_NOT_BE_SENT" },
    agentPresets: presetRegistry([{ id: "ptc", name: "PTC", persona: "ROLE_STAYS" }]),
  });
  const current = agent("context", name, cwd);
  const send = async (text) => {
    const messages = [{ ...input, content: [{ type: "text", text }] }];
    await step(current, name, undefined, messages);
    return Array.fromAsync(stream(current, "cached", messages));
  };

  await send("当前问题");
  assert.match(sent[0], /^\[Gemini 上下文 · 项目规则\]\nRULE_STAYS\n\[Gemini 上下文结束\]/u);
  assert.match(sent[0], /\[Gemini 上下文 · 角色\]\nROLE_STAYS/u);
  assert.doesNotMatch(sent[0], /OLD_ROLE_MUST_NOT_BE_SENT/u, "旧 config.role 不再发送");
  assert.match(sent[0], /\[Gemini 上下文 · 时间\]/u);
  assert.equal(withoutContextPrefix(sent[0]), "当前问题");
  const nearLimit = "问".repeat(21800);
  await send(nearLimit);
  assert.ok(Buffer.byteLength(sent[1]) <= 65536);
  assert.match(sent[1], /已截断，共 \d+ 字节/u);
  assert.equal(withoutContextPrefix(sent[1]), nearLimit);
  const exactLimit = "x".repeat(65536);
  await send(exactLimit);
  assert.equal(sent[2], exactLimit);
  await assert.rejects(send(exactLimit + "x"), { bridgeCode: "text_too_large" });
  await send("/compact");
  assert.deepEqual(sent.slice(3), ["/compact"]);
});

test("角色每轮跟随 DSH 当前预设，切换后下一轮生效，无 persona 时不注入", async (t) => {
  const sent = [];
  const registry = presetRegistry([{ id: "ptc", name: "PTC", persona: "PERSONA_PTC" }]);
  const { step, stream } = harness(t, ({ action }) => {
    if (action.action === "models") return Response.json(cachedCatalog);
    sent.push(action.text);
    return reply({ text: "OK" }, { stop: "end_turn" });
  }, cachedCatalog, undefined, {
    config: { role: "CONFIG_ROLE_MUST_NOT_WIN" },
    agentPresets: registry,
  });
  const current = agent("follow", name);
  const send = async () => {
    await step(current);
    await Array.fromAsync(stream(current, "cached", [input]));
  };

  await send();
  assert.match(sent[0], /\[Gemini 上下文 · 角色\]\nPERSONA_PTC/u);
  assert.doesNotMatch(sent[0], /CONFIG_ROLE_MUST_NOT_WIN/u);

  registry.definitions.set("standard", { config: {
    id: "standard", name: "STANDARD",
    plugins: [{ id: "persona", name: "@deepseek-ai/dsh-persona", config: { prefix: "PERSONA_STANDARD" } }],
  } });
  registry.defaultId = "standard";
  await send();
  assert.match(sent[1], /\[Gemini 上下文 · 角色\]\nPERSONA_STANDARD/u);
  assert.doesNotMatch(sent[1], /PERSONA_PTC/u);

  registry.definitions.set("minimal", { config: { id: "minimal", name: "MINIMAL", plugins: [] } });
  registry.defaultId = "minimal";
  await send();
  assert.doesNotMatch(sent[2], /Gemini 上下文 · 角色/u);
});

test("角色跟随处理模型变量、空白 persona、缺失或抛错的注册表", async (t) => {
  const sent = [];
  const warnings = [];
  const registry = presetRegistry([{ id: "ptc", name: "PTC", persona: "MODEL={{model}}" }]);
  const { step, stream } = harness(t, ({ action }) => {
    if (action.action === "models") return Response.json(cachedCatalog);
    sent.push(action.text);
    return reply({ text: "OK" }, { stop: "end_turn" });
  }, cachedCatalog, undefined, {
    agentPresets: registry,
    logger: { warn: (message) => warnings.push(message) },
  });
  const current = agent("persona-edges", name);
  const send = async () => {
    await step(current);
    await Array.fromAsync(stream(current, "cached", [input]));
  };

  await send();
  assert.match(sent[0], /\[Gemini 上下文 · 角色\]\nMODEL=cached/u);

  registry.definitions.get("ptc").config.plugins[0].config.prefix = " \n\t ";
  await send();
  assert.doesNotMatch(sent[1], /Gemini 上下文 · 角色/u);

  registry.defaultId = undefined;
  await send();
  assert.doesNotMatch(sent[2], /Gemini 上下文 · 角色/u);

  Object.defineProperty(registry, "defaultId", {
    configurable: true,
    get() { throw new Error("registry exploded"); },
  });
  await send();
  assert.doesNotMatch(sent[3], /Gemini 上下文 · 角色/u);
  assert.equal(sent.length, 4, "注册表抛错不能中断发送");
  assert.match(warnings.at(-1), /无法读取 DSH 当前预设人设.*registry exploded/u);
});

test("超长 persona 超过前缀预算时不注入角色块且不阻塞发送", async (t) => {
  const sent = [];
  const registry = presetRegistry([{ id: "ptc", name: "PTC", persona: "P".repeat(40_000) }]);
  const { step, stream } = harness(t, ({ action }) => {
    if (action.action === "models") return Response.json(cachedCatalog);
    sent.push(action.text);
    return reply({ text: "OK" }, { stop: "end_turn" });
  }, cachedCatalog, undefined, { agentPresets: registry });
  const current = agent("persona-huge", name);
  await step(current);
  await Array.fromAsync(stream(current, "cached", [input]));
  assert.equal(sent.length, 1);
  assert.doesNotMatch(sent[0], /Gemini 上下文 · 角色/u);
  assert.equal(sent[0], "你好", "超长 persona 只丢弃角色块，用户原文照发");
});

test("显式技能按当前会话查找，受 UTF-8 预算约束并保留 ACP 命令", async (t) => {
  const sent = [];
  const lookups = [];
  const warnings = [];
  const current = agent("skills", name, "/work");
  const catalog = { ...cachedCatalog, commands: [{ name: "compact", description: "ACP compact" }] };
  const { step, stream } = harness(t, ({ action }) => {
    if (action.action === "models") return Response.json(catalog);
    sent.push(action.text);
    return reply({ text: "OK" }, { stop: "end_turn" });
  }, catalog, undefined, {
    logger: { warn: (message) => warnings.push(message) },
    skills: { async list() { return [{ name: "broken", invocation: { userInvocable: true } }]; }, async get(name, { cwd, scope }) {
      assert.equal(cwd, "/work");
      assert.equal(scope, current);
      lookups.push(name);
      if (name === "broken") throw new Error("provider failure");
      if (name === "hidden") return { invocation: { userInvocable: false }, content: "PRIVATE" };
      if (name === "review") return { invocation: { userInvocable: true }, content: "SKILL_MARKER\n" + "汉🙂".repeat(4000) };
      if (name === "large") return { invocation: { userInvocable: true }, content: "x".repeat(8175) };
      if (name === "small") return { invocation: { userInvocable: true }, content: "SECOND_SKILL" };
    } },
  });
  const send = async (text) => {
    const messages = [{ ...input, content: [{ type: "text", text }] }];
    await step(current, name, undefined, messages);
    await Array.fromAsync(stream(current, "cached", messages));
  };

  await send("/review 检查 /review");
  assert.deepEqual(lookups, ["review"]);
  const skill = /\[Gemini 上下文 · 技能\]\n([\s\S]*?)\n\[Gemini 上下文结束\]/u.exec(sent[0])[1];
  assert.ok(Buffer.byteLength(skill) <= 8192);
  assert.match(skill, /^\/review\nSKILL_MARKER[\s\S]*\[技能已截断，共 \d+ 字节\]$/u);
  assert.doesNotMatch(skill, /\ufffd/u);
  assert.equal(withoutContextPrefix(sent[0]), "/review 检查 /review");

  await send("本轮没引用 review，路径 /usr/bin");
  await send("/compact /review");
  await send("/unknown /review");
  await send("检查 /broken /hidden");
  await send("[引用材料 1]\n/review\n[/引用材料]\n\n总结");
  assert.deepEqual(lookups, ["review", "unknown", "broken", "hidden"]);
  assert.deepEqual(sent.slice(2, 4), ["/compact /review", "/unknown /review"]);
  assert.ok(sent.slice(1).every(prompt => !/SKILL_MARKER|PRIVATE|上下文 · 技能/u.test(prompt)));
  assert.deepEqual(warnings, ["Antigravity 无法加载技能 /broken"]);
  await send("/broken /small");
  assert.match(sent.at(-1), /\/small\nSECOND_SKILL/u);
  assert.match(sent.at(-1), /上下文 · 时间/u);
  await send("/large /small");
  assert.doesNotMatch(sent.at(-1), /SECOND_SKILL/u);
  assert.match(warnings.at(-1), /8 KiB.*跳过 \/small/u);
});

test("已启用的 Gemini 预设只转发记忆插件为本轮输入提供的召回", async (t) => {
  const sent = [];
  const config = { role: "旧角色必须忽略" };
  const current = agent("memory-on", name);
  const regular = agent("memory-off", "standard");
  const lookups = [];
  let recalledFor = input.id;
  let acknowledged = 0;
  let stop = "end_turn";
  const { step, stream } = harness(t, ({ action }) => {
    if (action.action === "models") return Response.json(cachedCatalog);
    sent.push(action.text);
    if (stop === "connection_timeout") return Response.json({ error: stop }, { status: 409 });
    return reply({ text: "OK" }, { stop });
  }, cachedCatalog, undefined, {
    config,
    agentPresets: presetRegistry([{ id: "ptc", name: "PTC", persona: "记忆测试人设" }]),
    xlinkMemoryRecallForInput(agent, id) {
    lookups.push([agent, id]);
    if (id === recalledFor) return { text: "RECALLED_MEMORY", acknowledge() { acknowledged++; recalledFor = undefined; } };
  } });
  const snapshot = { id: "snapshot", source: { kind: "runtime-context", form: "snapshot",
    sections: [{ name: "xlink.memory", text: "HISTORY_MEMORY" }] } };
  const send = async (agent, text) => {
    const message = text ? { ...input, content: [{ type: "text", text }] } : input;
    await step(agent, name, undefined, [message]);
    await Array.fromAsync(stream(agent, "cached", [message, snapshot]));
  };

  await send(current);
  assert.match(sent[0], /记忆测试人设/u);
  assert.doesNotMatch(sent[0], /旧角色必须忽略/u);
  config.recallMemory = true;
  const exactLimit = "x".repeat(65536);
  await send(current, exactLimit);
  assert.equal(sent[1], exactLimit);
  assert.equal(acknowledged, 0, "未进入预算的记忆不应确认送达");
  stop = "connection_timeout";
  await assert.rejects(send(current), { bridgeCode: "connection_timeout" });
  stop = "cancelled";
  await send(current);
  assert.equal(acknowledged, 0);
  stop = "end_turn";
  await send(current);
  assert.equal(acknowledged, 1);
  await send(current);
  await send(regular);
  assert.deepEqual(lookups, Array.from({ length: 5 }, () => [current, input.id]));
  assert.ok(sent.every(prompt => !prompt.includes("HISTORY_MEMORY")));
  assert.deepEqual(sent.map(prompt => prompt.includes("RECALLED_MEMORY")),
    // 连接失败的那一轮没有正文，适配器按设计自动重连一次，因此多一次请求。
    [false, false, true, true, true, true, false, false]);
  assert.ok(sent.filter((_, index) => index !== 1).every(prompt => withoutContextPrefix(prompt) === "你好"));
});

test("ACP 用量折叠保留最后样本与有效解码累计，取消、缺样本及压缩口径保持不变", async (t) => {
  let now = 1000;
  t.mock.method(Date, "now", () => now);
  const frames = [];
  const projections = [];
  const services = { sessionProjections: { async register(definition) { projections.push(definition); } } };
  const { adapter, step, stream } = harness(t, ({ action }) => action.action === "models"
    ? Response.json(cachedCatalog) : reply(...frames), cachedCatalog, undefined, services);
  const current = agent("meter", name);
  const events = [];
  current.session.record = (type, data) => events.push({ type, data, ignorable: true });
  const usage = { contextWindow: 1048576, inputTokens: 2881, outputTokens: 38, cacheReadTokens: 8719, cacheWriteTokens: 0 };
  const sample = { v: 2, type: "usage", used: 11638, usage };
  const run = async (stop, ...meterFrames) => {
    frames.splice(0, frames.length, { type: "reasoning", text: "think" }, { text: "OK" }, ...meterFrames, { stop });
    await step(current);
    const chunks = [];
    for await (const chunk of stream(current)) {
      chunks.push(chunk);
      if (chunk.type === "reasoning-delta") now += 100;
      if (chunk.type === "text-delta") now += 200;
    }
    assert.equal(chunks.some(({ type }) => type === "usage"), false);
    assert.equal(chunks.at(-1).type, "finish");
  };
  await run("end_turn", sample, { ...sample, used: 1048577 });
  const [projection] = projections;
  assert.equal(projection.stateVersion, 3);
  const initial = projection.init();
  const first = projection.apply(initial, events[0]);
  assert.deepEqual(first, { last: { model: "cached", used: 11638, ...usage }, decodeMs: 300, decodeTokens: 38,
    totals: { inputTokens: 2881, outputTokens: 38, cacheReadTokens: 8719, cacheWriteTokens: 0 } });
  assert.deepEqual(projection.wire.viewSchema.parse(first), first);
  assert.equal((await adapter.resolveModel(name, "cached")).context.contextWindow, 131072);
  await run("cancelled", { ...sample, used: 40000 });
  assert.equal(events.length, 1);
  await run("end_turn", { ...sample, usage: { contextWindow: 1048576, inputTokens: 2881 } });
  const missingOutput = projection.apply(first, events[1]);
  assert.equal(missingOutput.last.cacheReadTokens, undefined);
  assert.equal(missingOutput.decodeMs, 300);
  assert.equal(missingOutput.decodeTokens, 38);
  assert.deepEqual(missingOutput.totals, { inputTokens: 5762, outputTokens: 38, cacheReadTokens: 8719, cacheWriteTokens: 0 });
  await run("end_turn");
  assert.equal(events.length, 2);
  await run("max_tokens", sample);
  const final = projection.apply(missingOutput, events[2]);
  assert.deepEqual(final, { ...first, decodeMs: 600, decodeTokens: 76,
    totals: { inputTokens: 8643, outputTokens: 76, cacheReadTokens: 17438, cacheWriteTokens: 0 } });
  const oldRecord = { ...events[0], data: first.last };
  assert.deepEqual(projection.apply(initial, oldRecord), { ...initial, last: first.last, totals: first.totals });
  assert.equal(projection.apply(final, { ...events[0], ignorable: false }), final);
  assert.deepEqual(projection.apply(final, { ...events[0], data: null }), initial);
});

test("普通工作台自动发现公开完整 ACP 模型集合，保留用户原选模", async (t) => {
  const ids = [
    "gemini-4-neon", "gemini-4-carbon", "gemini-4-hydrogen",
    "gemini-pro-orchestrator-neon", "gemini-pro-orchestrator", "gemini-pro-orchestrator-argon",
    "claude-opus-5-5", "claude-sonnet-5-5", "new-unbranded-model",
  ];
  const models = ids.map((id) => ({ id, name: id }));
  let reads = 0;
  const { route, adapter } = harness(t, ({ action }) => {
    assert.equal(action.action, "models");
    reads++;
    return Response.json({ ...cachedCatalog, models });
  }, { models: [] });
  const session = agent("regular", "standard");
  const selected = { provider: "deepseek", model: "existing" };
  session.model.select(selected);
  const action = { action: "discover", automatic: true };
  assert.deepEqual(await (await route(agent("no-project", "standard", ""), action)).json(), { models: [] });
  const side = agent("side", "standard");
  side.session.header.origin = "side";
  assert.deepEqual(await (await route(side, action)).json(), { models: [] });
  assert.equal(reads, 0);
  assert.deepEqual(await (await route(session, action)).json(), { models });
  assert.deepEqual(adapter.listModels(name).map(({ id }) => id), ids);
  assert.deepEqual(session.selection(), selected);
});

test("历史切换与冷目录回退都提供内核可用的 contextWindow", async (t) => {
  const { adapter } = harness(t, () => { throw new Error("metadata must not start CLI"); });
  await settle();
  for (const model of ["cached", "not-yet-loaded", "agy"]) {
    const { context } = await adapter.resolveModel(name, model);
    assert.ok(Number.isSafeInteger(context.contextWindow) && context.contextWindow > 65536);
  }
});

test("未创建的侧聊可用预留侧聊 ID 加载目录", async (t) => {
  const { route } = harness(t, (request) => {
    assert.equal(request.sessionId, "reserved-side");
    assert.equal(request.resume, false);
    return Response.json(cachedCatalog);
  }, cachedCatalog, undefined, {
    xlinkSideChatSetupSession: (parent, id) => {
      assert.equal(parent, "parent");
      return { id, header: { origin: "side", cwd: "project" } };
    },
  });
  const side = agent("reserved-side");
  assert.equal((await route(side, { action: "discover", parentSessionId: "parent" }, false)).status, 200);
});

test("转正继承原绑定，普通 fork 须显式创建绑定，首发都只传本轮", async (t) => {
  const seen = [];
  const { route, step, stream, prompts } = harness(t, (request) => {
    seen.push(request);
    if (request.sessionId === "forked" && !request.resume
      && seen.filter((item) => item.sessionId === "forked" && !item.resume).length === 1) {
      return Response.json({ error: "confirmation_required", confirmation: { id: "once" } }, { status: 409 });
    }
    if (request.sessionId === "forked" && request.resume && request.action.action === "models"
      && !seen.some((item) => item.sessionId === "forked" && !item.resume)) {
      return Response.json({ error: "binding_missing" }, { status: 409 });
    }
    return request.action.action !== "prompt" ? Response.json(cachedCatalog)
      : reply({ text: "OK" }, { stop: "end_turn" });
  }, cachedCatalog, undefined, {
    xlinkSideChatPromotionSource: (session) => session.id === "formal" ? "archived-side" : undefined,
  });
  for (const id of ["formal", "forked"]) {
    const child = agent(id);
    child.session.header.isSeeded = true;
    child.events.push({ type: "assistant/message", data: { message: { source: { provider: name } } } },
      { type: "session/end-seed", data: { inherited: true } });
    child.model.select({ provider: name, model: "cached" });
    const response = await route(child, { action: "modes" });
    if (id === "forked") {
      assert.equal((await response.json()).code, "binding_missing");
      const needsConsent = await route(child, { action: "new_binding" });
      assert.equal((await needsConsent.json()).code, "confirmation_required");
      assert.equal((await route(child, { action: "new_binding" })).status, 200);
      assert.equal((await (await route(child, { action: "new_binding" })).json()).code, "rebind_not_needed");
    } else {
      assert.equal(response.status, 200);
    }
    assert.equal((await step(child)).kind, "enter");
    await Array.fromAsync(stream(child));
    const sent = seen.at(-1);
    assert.equal(sent.resume, true);
    assert.equal(sent.promotionSource, id === "formal" ? "archived-side" : undefined);
    assert.equal(withoutContextPrefix(sent.action.text), input.content[0].text);
  }
  assert.deepEqual(prompts, []);
});

for (const code of ["binding_missing", "resume_failed"]) test(`CLI 恢复失败 ${code} 时保留历史，只在明确重绑后发送本轮`, async (t) => {
  const requests = [];
  let recovered = false;
  const { events, route, step, stream } = harness(t, (request) => {
    requests.push(request);
    if (request.action.action === "new_binding") {
      assert.equal(request.resume, false);
      recovered = true;
      return Response.json(cachedCatalog);
    }
    if (request.action.action === "models") {
      return requests.length === 1 || recovered ? Response.json(cachedCatalog)
        : Response.json({ error: code }, { status: 409 });
    }
    return recovered ? reply({ text: "OK" }, { stop: "end_turn" }) : reply({ stop: code });
  });
  let current = agent("remote-lost");
  current.events.push({ type: "assistant/message", data: { message: { source: { provider: name } } } });
  current.model.select({ provider: name, model: "cached" });
  assert.equal((await route(current, { action: "modes" })).status, 200);
  await step(current);
  await assert.rejects(Array.fromAsync(stream(current)), { bridgeCode: code });
  assert.equal((await (await route(current, { action: "modes" })).json()).code, code);
  assert.ok(requests.every(({ resume, sessionId }) => resume && sessionId === "remote-lost"));
  const beforeDisposal = current;
  events["agent/disposed"]({ agent: beforeDisposal });
  current = agent("remote-lost");
  current.events.push(...beforeDisposal.events);
  assert.equal((await route(current, { action: "new_binding" })).status, 200);
  assert.deepEqual(requests.map(({ action }) => action.action), ["models", "prompt", "models", "new_binding"]);
  await step(current);
  await Array.fromAsync(stream(current));
  assert.equal(withoutContextPrefix(requests.at(-1).action.text), input.content[0].text);
  assert.equal(requests.at(-1).resume, true);
});

test("冻结的 50 KiB DSH 父快照切 Gemini 时按预算保留摘要和最近轮次", async (t) => {
  const parent = captureTextSurface({
    events: [
      ["compact-checkpoint", "<compacted-summary>SUMMARY_KEEP</compacted-summary>"],
      ["user", "OLDER_" + "a".repeat(26_000)],
      ["user", "RECENT_" + "航😀".repeat(3_500)],
    ].map(([kind, text]) => ({
      type: "user/message", data: { source: { kind }, content: [{ type: "text", text }] },
    })),
    capturedThroughSeq: 3,
  });
  const recent = parent.turns.at(-1);
  const snapshot = contextForModel(parent, 1_000_000, 0).text;
  const question = "q".repeat(20_000);
  assert.ok(Buffer.byteLength(snapshot) > 50_000);
  const { step, stream } = harness(t, ({ action }) => {
    if (action.action === "models") return Response.json(cachedCatalog);
    assert.ok(Buffer.byteLength(action.text) <= 65536);
    assert.match(action.text, /主会话已有摘要：\nSUMMARY_KEEP/u);
    assert.ok(action.text.endsWith(recent + "\n\n" + question));
    assert.doesNotMatch(action.text, /OLDER_|\ufffd/u);
    return reply({ text: "OK" }, { stop: "end_turn" });
  }, cachedCatalog, undefined, {
    xlinkSideChatParentContext: (_session, budget) => {
      assert.equal(budget, 65536 - Buffer.byteLength(question) - 2);
      return fitRenderedParentContext(snapshot, budget);
    },
  });
  const side = agent("frozen-dsh-side");
  side.session.header.origin = "side";
  side.events.push({ type: "assistant/message", data: { message: { source: { provider: "dsh" } } } });
  side.model.select({ provider: name, model: "cached" });
  const messages = [{ ...input, content: [{ type: "text", text: question }] }];
  await step(side, name, undefined, messages);
  await Array.fromAsync(stream(side, "cached", messages));
  assert.equal(fitRenderedParentContext(snapshot, 65536), snapshot);
});

test("DSH 已冻结的父快照在 Gemini 收到显式引用时跳过，后续仍可读取", async (t) => {
  const snapshot = "frozen DSH parent";
  const { step, stream } = harness(t, ({ action }) => {
    if (action.action === "models") return Response.json(cachedCatalog);
    assert.equal(withoutContextPrefix(action.text), "[引用材料 1]\nexplicit quote\n[/引用材料]\n\ncurrent question");
    return reply({ text: "OK" }, { stop: "end_turn" });
  }, cachedCatalog, undefined, { xlinkSideChatParentContext: () => snapshot });
  const side = agent("dsh-side");
  side.session.header.origin = "side";
  side.events.push({ type: "assistant/message", data: { message: { source: { provider: "dsh" } } } });
  side.model.select({ provider: name, model: "cached" });
  const messages = [{ ...input, content: [{ type: "text", text: "[引用材料 1]\nexplicit quote\n[/引用材料]\n\ncurrent question" }] }];
  await step(side, name, undefined, messages);
  await Array.fromAsync(stream(side, "cached", messages));
});

test("侧聊父快照按 UTF-8 限长，失败后重试仍携带，成功后不重复", async (t) => {
  const sent = [];
  const original = input.content[0].text;
  let snapshot;
  const { adapter, step, stream } = harness(t, ({ action }) => {
    if (action.action === "models") return Response.json(cachedCatalog);
    sent.push(action.text);
    return sent.length === 1 ? reply({ stop: "needs_login" }) : reply({ text: "OK" }, { stop: "end_turn" });
  }, cachedCatalog, undefined, { xlinkSideChatParentContext: () => snapshot });
  const { context: { contextWindow } } = await adapter.resolveModel(name, "cached");
  assert.equal(contextWindow, 131072);
  const turns = ["最旧轮次" + "旧".repeat(23000), "最新轮次" + "亲😀".repeat(1000)];
  const parent = { turns, summary: "", truncated: false };
  const makeInput = (text) => [{ ...input, content: [{ type: "text", text }] }];
  const question = "问".repeat(10922) + "ab";
  const messages = makeInput(question);
  const requestBytes = Buffer.byteLength(question);
  assert.equal(requestBytes, 32768);
  const fitted = contextForModel(parent, contextWindow, requestBytes, undefined, 65536 - requestBytes - 2);
  assert.equal(fitted.truncated, true);
  assert.equal(fitted.turns, 1);
  snapshot = fitted.text;
  const side = agent("side");
  side.session.header.origin = "side";
  side.model.select({ provider: name, model: "cached" });
  await step(side, name, undefined, messages);
  await assert.rejects(Array.fromAsync(stream(side, "cached", messages)), { bridgeCode: "needs_login" });
  side.events.push({ type: "turn/end", data: { turn: 1, reason: { kind: "error" } } });
  await step(side, name, undefined, messages);
  await Array.fromAsync(stream(side, "cached", messages));
  const boundary = "a".repeat(65450);
  const boundaryInput = makeInput(boundary);
  assert.equal(contextForModel(parent, contextWindow, 65450, undefined, 65536 - 65450 - 2), null);
  await step(side, name, undefined, boundaryInput);
  await Array.fromAsync(stream(side, "cached", boundaryInput));
  side.events.push(
    { type: "assistant/message", data: { turn: 2, message: { source: { provider: name } } } },
    { type: "turn/end", data: { turn: 2, reason: { kind: "completed" } } },
  );
  await step(side);
  await Array.fromAsync(stream(side));
  assert.equal(withoutContextPrefix(sent[0]), withoutContextPrefix(sent[1]));
  assert.ok(Buffer.byteLength(sent[0]) <= 65536);
  assert.doesNotMatch(sent[0], /\ufffd/u);
  assert.ok(sent[0].endsWith(`${turns[1]}\n\n${question}`));
  assert.doesNotMatch(sent[0], /最旧轮次/u);
  assert.ok(Buffer.byteLength(sent[2]) <= 65536);
  assert.equal(withoutContextPrefix(sent[2]), boundary);
  assert.equal(withoutContextPrefix(sent[3]), original);
});

test("桥返回的细分开会话错误保留各自机器码", async (t) => {
  let code;
  const { route } = harness(t, () => Response.json({ error: code }, { status: 409 }));
  const messages = new Set();
  for (code of ["binding_missing", "session_limit", "project_changed", "session_in_use", "session_promoted", "unrecognized"]) {
    const current = agent(code);
    const data = await (await route(current, { action: "discover" })).json();
    assert.equal(data.code, code === "unrecognized" ? "cannot_open" : code);
    messages.add(data.error);
  }
  assert.equal(messages.size, 6);
});

test("续发只提交一次，由壳等待停止收尾，停止超时与并发文案分开", async (t) => {
  let respond;
  let calls = 0;
  const { step, stream } = harness(t, ({ action }) => {
    if (action.action === "models") return Response.json(cachedCatalog);
    calls++;
    return new Promise((resolve) => { respond = resolve; });
  });
  const session = agent("stop-and-next");
  session.model.select({ provider: name, model: "cached" });
  await step(session);
  const next = Array.fromAsync(stream(session));
  await settle();
  assert.equal(calls, 1);
  respond(reply({ text: "OK" }, { stop: "end_turn" }));
  assert.deepEqual((await next).at(-1), { type: "finish", reason: { kind: "stop" } });
  assert.equal(calls, 1);

  for (const [code, message] of [
    ["stopping", /正在停止上一轮/u],
    ["session_in_use", /占用|使用|运行/u],
    ["busy", /正在等待确认/u],
  ]) {
    await step(session);
    const result = Array.fromAsync(stream(session));
    await settle();
    respond(Response.json({ error: code }, { status: 409 }));
    await assert.rejects(result, { bridgeCode: code, message });
  }
  assert.equal(calls, 4);
});

test("连接类失败且本轮没有正文时自动重连一次，第二次成功", async (t) => {
  let prompts = 0;
  const { step, stream } = harness(t, ({ action }) => {
    if (action.action === "models") return Response.json(cachedCatalog);
    prompts += 1;
    return prompts === 1
      ? Response.json({ error: "connection_timeout" }, { status: 502 })
      : reply({ text: "补上了" }, { stop: "end_turn" });
  });
  const session = agent("retry-once");
  session.model.select({ provider: name, model: "cached" });
  await step(session);
  const chunks = await Array.fromAsync(stream(session));
  assert.equal(prompts, 2, "自动重连只做一次");
  assert.deepEqual(chunks.at(-1), { type: "finish", reason: { kind: "stop" } });
  assert.ok(chunks.some((chunk) => chunk.type === "text-delta" && chunk.text === "补上了"));
});

test("连接断开但已经产生正文时不自动重试，保留已有输出", async (t) => {
  let prompts = 0;
  const encoder = new TextEncoder();
  const { step, stream } = harness(t, ({ action }) => {
    if (action.action === "models") return Response.json(cachedCatalog);
    prompts += 1;
    const body = new ReadableStream({
      start(controller) {
        controller.enqueue(encoder.encode(`${JSON.stringify({ text: "半句" })}\n`));
        controller.close();
      },
    });
    return new Response(body, { headers: { "content-type": "application/x-ndjson" } });
  });
  const session = agent("no-retry-after-body");
  session.model.select({ provider: name, model: "cached" });
  await step(session);
  const chunks = [];
  await assert.rejects(async () => {
    for await (const chunk of stream(session)) chunks.push(chunk);
  }, (error) => error.bridgeCode === "connection_lost" && error.code === "TRANSPORT");
  assert.equal(prompts, 1, "已有正文后不能自动重发");
  assert.ok(chunks.some((chunk) => chunk.type === "text-delta" && chunk.text === "半句"));
});

test("停止行里的脱敏 CLI 摘要也进入提示", async (t) => {
  const { step, stream } = harness(t, ({ action }) => action.action === "models"
    ? Response.json(cachedCatalog)
    : reply({ stop: "connection_lost", message: "connection reset by peer" }));
  const session = agent("stop-detail");
  session.model.select({ provider: name, model: "cached" });
  await step(session);
  await assert.rejects(stream(session).next(), (error) => error.bridgeCode === "connection_lost"
    && error.message.includes("连接中断")
    && error.message.includes("connection reset by peer"));
});

test("开会话失败的脱敏摘要进入 cannot_open 提示", async (t) => {
  const { step, stream } = harness(t, ({ action }) => action.action === "models"
    ? Response.json(cachedCatalog)
    : Response.json({ error: "cannot_open", message: "CLI 退出码 1" }, { status: 409 }));
  const session = agent("cannot-open-detail");
  session.model.select({ provider: name, model: "cached" });
  await step(session);
  await assert.rejects(stream(session).next(), (error) => error.bridgeCode === "cannot_open"
    && error.message.includes("无法打开 Antigravity 会话")
    && error.message.includes("CLI 退出码 1"));
});

test("工具进展后断连不自动重放，避免重复工具副作用", async (t) => {
  let prompts = 0;
  const encoder = new TextEncoder();
  const { step, stream } = harness(t, ({ action }) => {
    if (action.action === "models") return Response.json(cachedCatalog);
    prompts += 1;
    const body = new ReadableStream({
      start(controller) {
        controller.enqueue(encoder.encode(`${JSON.stringify({
          v: 2, type: "tool", tool: { callId: "call-1", phase: "start", title: "执行命令" },
        })}\n`));
        controller.close();
      },
    });
    return new Response(body, { headers: { "content-type": "application/x-ndjson" } });
  });
  const session = agent("tool-then-disconnect");
  session.session.record = () => {};
  session.model.select({ provider: name, model: "cached" });
  await step(session);
  await assert.rejects(stream(session).next(), { bridgeCode: "connection_lost" });
  assert.equal(prompts, 1, "已产生工具进展后不能再自动重发");
});

test("失败帧的脱敏 CLI 原文透传到工作台提示", async (t) => {
  const { step, stream } = harness(t, ({ action }) => action.action === "models"
    ? Response.json(cachedCatalog)
    : reply(
      { v: 2, type: "failure", failure: {
        code: "rate_limit", at: 1_700_000_000, message: "RESOURCE_EXHAUSTED: 10 rpm",
      } },
      { stop: "error" },
    ));
  const session = agent("failure-detail");
  session.model.select({ provider: name, model: "cached" });
  await step(session);
  await assert.rejects(stream(session).next(), (error) => error.bridgeCode === "rate_limit"
    && error.message.includes("请求受到限流")
    && error.message.includes("RESOURCE_EXHAUSTED: 10 rpm"));
});

test("手动继续生成复用上一轮的图片", async (t) => {
  const texts = [];
  const images = [];
  let reads = 0;
  const { step, stream } = harness(t, ({ action }) => {
    if (action.action === "models") return Response.json(cachedCatalog);
    texts.push(action.text);
    images.push(action.images);
    return texts.length <= 2
      ? Response.json({ error: "connection_timeout" }, { status: 502 })
      : reply({ text: "看图完成" }, { stop: "end_turn" });
  }, cachedCatalog, undefined, {
    attachments: {
      readImageRequest: async (attachment) => {
        reads += 1;
        assert.equal(attachment.id, "image-1");
        return { mediaType: "image/png", data: Buffer.from("png") };
      },
    },
  });
  const imageInput = {
    id: "image-message",
    source: { kind: "user", rpcId: "r1" },
    content: [{ type: "text", text: "看图" }, { type: "image", attachment: { id: "image-1" } }],
  };
  const session = agent("image-retry");
  session.model.select({ provider: name, model: "cached" });
  await step(session, name, undefined, [imageInput]);
  await assert.rejects(stream(session, "cached", [imageInput]).next(), { bridgeCode: "connection_timeout" });
  assert.equal(reads, 1, "自动重连复用已读取的图片，不再读第二次");
  const retry = { id: "retry-image", source: { kind: "retry", rpcId: "r2" }, content: [] };
  await step(session, name, undefined, [retry]);
  await Array.fromAsync(stream(session, "cached", [retry]));
  assert.equal(reads, 2);
  assert.equal(texts.length, 3);
  assert.ok(texts.every((text) => withoutContextPrefix(text) === "看图"));
  assert.ok(images.every((list) => list?.length === 1
    && list[0].mimeType === "image/png"
    && list[0].data === Buffer.from("png").toString("base64")));
});

test("成功轮次后不保留可继续的旧输入", async (t) => {
  const { step, stream } = harness(t, ({ action }) => action.action === "models"
    ? Response.json(cachedCatalog)
    : reply({ text: "完成" }, { stop: "end_turn" }));
  const session = agent("success-clears-retry");
  session.model.select({ provider: name, model: "cached" });
  await step(session);
  await Array.fromAsync(stream(session));
  const retry = { id: "retry-after-success", source: { kind: "retry", rpcId: "r2" }, content: [] };
  await assert.rejects(step(session, name, undefined, [retry]), /没有可继续的 Gemini 输入/);
});

test("切到其他模型后不保留 Gemini 继续输入", async (t) => {
  const { events, step } = harness(t, ({ action }) => {
    if (action.action === "models") return Response.json(cachedCatalog);
    throw new Error("模型切换不应访问桥");
  });
  const session = agent("model-switch-clears");
  session.model.select({ provider: name, model: "cached" });
  await step(session);
  await events["agent/pre-step"]({
    agent: session, messages: [input], step: 1, modelSelection: { provider: "dsh" },
  }, () => ({ kind: "enter" }));
  const retry = { id: "retry-after-switch", source: { kind: "retry", rpcId: "r2" }, content: [] };
  await assert.rejects(step(session, name, undefined, [retry]), /没有可继续的 Gemini 输入/);
});

test("桥报告的失败帧保留具体分类，未知错误才落到通用失败", async (t) => {
  for (const [code, expected] of [["quota", "quota"], ["rate_limit", "rate_limit"], ["content_refused", "content_refused"]]) {
    const { step, stream } = harness(t, ({ action }) => action.action === "models"
      ? Response.json(cachedCatalog)
      : reply(
        { v: 2, type: "failure", failure: { code, at: 1_700_000_000 } },
        { stop: "error" },
      ));
    const session = agent(`failure-frame-${code}`);
    session.model.select({ provider: name, model: "cached" });
    await step(session);
    await assert.rejects(stream(session).next(), (error) => error.bridgeCode === expected);
  }
});

test("手动继续生成复用上一轮输入，不要求重新输入", async (t) => {
  const texts = [];
  const { step, stream } = harness(t, ({ action }) => {
    if (action.action === "models") return Response.json(cachedCatalog);
    texts.push(action.text);
    return texts.length <= 2
      ? Response.json({ error: "connection_timeout" }, { status: 502 })
      : reply({ text: "好" }, { stop: "end_turn" });
  });
  const session = agent("manual-retry");
  session.model.select({ provider: name, model: "cached" });
  await step(session);
  await assert.rejects(stream(session).next(), { bridgeCode: "connection_timeout" });
  assert.equal(texts.length, 2, "首次发送已经自动重连一次");
  const retry = { id: "retry-message", source: { kind: "retry", rpcId: "retry-rpc" }, content: [] };
  assert.equal((await step(session, name, undefined, [retry])).kind, "enter");
  await Array.fromAsync(stream(session, "cached", [retry]));
  assert.equal(texts.length, 3);
  assert.equal(withoutContextPrefix(texts[0]), "你好");
  assert.equal(withoutContextPrefix(texts[1]), "你好");
  assert.equal(withoutContextPrefix(texts[2]), "你好");
});

test("拒绝审批后无正文时保留已有输出，并正常结束本轮", async (t) => {
  let progress = [];
  const { step, stream } = harness(t, ({ action }) => action.action === "models"
    ? Response.json(cachedCatalog)
    : reply(...progress, { stop: "permission_rejected" }));
  const session = agent("reject");
  session.model.select({ provider: name, model: "cached" });
  const notice = "已拒绝工具操作，Antigravity 未返回后续回复。";
  for (const prefix of ["", "工具请求"]) {
    progress = prefix ? [{ text: prefix }] : [];
    assert.equal((await step(session)).kind, "enter");
    const text = prefix ? `${prefix}\n\n${notice}` : notice;
    assert.deepEqual(await Array.fromAsync(stream(session)), [
      { type: "block-start", index: 0, blockType: "text" },
      ...progress.map(({ text }) => ({ type: "text-delta", index: 0, text })),
      { type: "text-delta", index: 0, text: prefix ? `\n\n${notice}` : notice },
      { type: "block-end", index: 0, block: { type: "text", text } },
      { type: "finish", reason: { kind: "stop" } },
    ]);
  }
});

test("结构化流保留思考，按工具 ID 落盘并结算未完成工具", async (t) => {
  const { step, stream, events } = harness(t, ({ action, protocol }) => {
    if (action.action === "models") return Response.json(cachedCatalog);
    assert.equal(protocol, 2);
    return reply(
      { v: 2, type: "reasoning", text: "先" },
      { v: 2, type: "reasoning", text: "思考" },
      { v: 2, type: "text", text: "正在读取" },
      { v: 2, type: "tool", tool: { callId: "read", phase: "update", title: "读文件", status: "in_progress" } },
      { v: 2, type: "tool", tool: { callId: "read", phase: "start", status: "completed", result: { text: "结果" } } },
      { v: 2, type: "tool", tool: { callId: "pending", phase: "start" } },
      { v: 2, type: "text", text: "正文" },
      { stop: "cancelled" },
    );
  });
  const current = agent("structured");
  const records = [];
  current.session.record = (type, data) => records.push({ type, ...data });
  await step(current);
  events["session/event"](current.session, { type: "step/start", data: { turn: 2, step: 1 } });
  const chunks = await Array.fromAsync(stream(current));
  assert.deepEqual(chunks.filter(({ type }) => type === "block-end").map(({ index, block }) => [index, block]), [
    [0, { type: "reasoning", text: "先思考" }],
    [1, { type: "text", text: "正在读取" }],
    [2, { type: "text", text: "正文" }],
  ]);
  assert.equal(chunks.at(-1).reason.kind, "aborted");
  assert.deepEqual(records.map(({ phase, status }) => [phase, status]), [
    ["start", "in_progress"], ["update", "completed"], ["start", "pending"], ["update", "cancelled"],
  ]);
  assert.ok(records.every(({ type, turn, step }) => type === "plugin:antigravity/tool" && turn === 2 && step === 1));
  assert.equal(records[0].callId, records[1].callId);
  assert.equal(records[1].result.text, "结果");
  assert.equal(records[2].callId, records[3].callId);
  assert.notEqual(records[0].callId, records[2].callId);
});

test("纯思考正常完成，首条工具记录保存失败只回退到文本", async (t) => {
  const { step, stream } = harness(t, ({ action }) => action.action === "models"
    ? Response.json(cachedCatalog) : reply(
      { v: 2, type: "reasoning", text: "思考" },
      { v: 2, type: "tool", tool: { callId: "failed-write", phase: "start", title: "工具回退" } },
      { stop: "end_turn" },
    ));
  const current = agent("fallback");
  let attempted = 0;
  current.session.record = () => { attempted++; throw new Error("write failure"); };
  await step(current);
  const chunks = await Array.fromAsync(stream(current));
  assert.equal(chunks[1].type, "reasoning-delta");
  assert.equal(attempted, 1);
  assert.equal(chunks.filter(({ type, text }) => type === "text-delta" && text.includes("工具回退")).length, 1);
  assert.equal(chunks.at(-1).reason.kind, "stop");
});

test("完全访问要求壳侧确认，重检从该绑定读取真实模式", async (t) => {
  const catalog = { ...cachedCatalog, modes: [{ id: "default" }, { id: "accept-edits" }] };
  let confirmed = false;
  const { route } = harness(t, ({ action }) => {
    if (action.action === "models") return Response.json({ ...catalog, ...(confirmed ? { modeOverride: "full-access" } : {}) });
    assert.deepEqual(action, { action: "save_mode", value: "full-access" });
    return Response.json({ error: "confirmation_required", confirmation: { kind: "full_access", id: "risk" } }, { status: 409 });
  }, catalog);
  const current = agent("full-access");
  current.model.select({ provider: name, model: "cached" });
  const asked = await route(current, { action: "set", mode: "full-access" });
  assert.equal(asked.status, 409);
  assert.equal((await asked.json()).confirmation.id, "risk");
  assert.equal((await (await route(current, { action: "modes" })).json()).mode, "");
  confirmed = true;
  assert.equal((await (await route(current, { action: "recover" })).json()).mode, "full-access");
});

async function settle() { await setImmediate(); await setImmediate(); }

test("选到 Gemini 预设就先把模型目录拉好，菜单不必等首轮", async (t) => {
  const requests = [];
  const { events, adapter, live } = harness(t, (request) => {
    requests.push(request.action.action);
    return Response.json({ models: [{ id: "gemini-3-pro", name: "Gemini 3 Pro" }] });
  }, { models: [] });
  const session = { id: "warm", preset: name, header: { cwd: "E:\\xlink" }, deriveMessages: () => [] };
  live.set(session.id, session);
  events["agent-preset/selected"](session.id, name);
  await settle();
  assert.deepEqual(requests, ["models"]);
  assert.deepEqual((await adapter.listModels(name)).map(({ id }) => id), ["gemini-3-pro"]);
  events["agent-preset/selected"](session.id, name);
  await settle();
  assert.deepEqual(requests, ["models"], "目录已有就不再打 CLI");
});

test("恢复的 Gemini 会话一创建就补齐模型目录", async (t) => {
  const { events, adapter } = harness(t, () =>
    Response.json({ models: [{ id: "gemini-3-flash", name: "Gemini 3 Flash" }] }), { models: [] });
  events["session/created"]({ id: "restored", preset: name, header: { cwd: "E:\\xlink" }, deriveMessages: () => [] });
  await settle();
  assert.deepEqual((await adapter.listModels(name)).map(({ id }) => id), ["gemini-3-flash"]);
});

test("普通会话切回其他模型时首轮工具还在，旧输入不能误发给 Gemini", async (t) => {
  const { step, stream } = harness(t, (request) => {
    assert.equal(request.action.action, "models");
    return Response.json(cachedCatalog);
  });
  const plain = agent("plain");
  assert.equal((await step(plain)).kind, "enter");
  assert.equal(plain.toolsAvailable, true, "内核在 pre-step 前捕获工具");
  assert.equal((await step(plain, "deepseek")).kind, "enter");
  await assert.rejects(stream(plain).next(), /仅接收单条新文本/);
});

test("新会话热缓存仍刷新一次，首轮等待，显式选模不被覆盖", async (t) => {
  const requests = [];
  const models = Promise.withResolvers();
  const { events, step, stream } = harness(t, (request) => {
    requests.push(request.action);
    if (request.action.action === "models") return models.promise;
    return reply({ text: "好" }, { stop: "end_turn" });
  });
  const fresh = agent("fresh", name);
  await settle();
  events["agent/created"]({ agent: fresh, source: "startup" });
  assert.equal(fresh.selection()?.model, "cached");
  fresh.model.select({ provider: name, model: "explicit" });
  let reached = false;
  const first = step(fresh).then(async () => {
    reached = true;
    for await (const _frame of stream(fresh, "explicit")) {}
  });
  await setImmediate();
  assert.equal(reached, false);
  assert.deepEqual(requests.map(({ action }) => action), ["models"]);
  models.resolve(Response.json({ models: [{ id: "new-default" }, { id: "explicit" }] }));
  await first;
  assert.equal(fresh.selection()?.model, "explicit");
  assert.deepEqual(requests.map(({ action }) => action), ["models", "prompt"]);
  assert.equal(requests[1].model, "explicit");
});

test("同一会话换 Agent 后保留模式但不保留旧输入", async (t) => {
  const { events, route, step, stream } = harness(t, (request) => {
    assert.equal(request.cwd, "project");
    if (request.action.action === "models") return Response.json(cachedCatalog);
    if (request.action.action === "save_mode") {
      assert.equal(request.action.value, "plan");
      return Response.json({ ok: true });
    }
    assert.equal(request.action.mode, "plan");
    return reply({ text: "工具回显" }, { stop: "no_text" });
  });
  const old = agent("session", name, "project");
  old.model.select({ provider: name, model: "cached" });
  assert.equal((await route(old, { action: "set", mode: "plan" })).status, 200);
  assert.equal((await route(old, { action: "set", mode: "invalid" })).status, 400);
  await step(old);
  const fresh = agent("session", name, "project");
  fresh.model.select({ provider: name, model: "cached" });
  events["agent/created"]({ agent: fresh, source: "resume" });
  events["agent/disposed"]({ agent: old });
  await assert.rejects(stream(fresh).next(), /仅接收单条新文本/);
  assert.equal((await step(fresh)).kind, "enter");
  await assert.rejects(async () => {
    for await (const _frame of stream(fresh)) {}
  }, /本轮没有返回正文或思考内容/);
});

test("等待模型目录时可以停止首轮，目录返回也不会发送旧消息", async (t) => {
  const models = Promise.withResolvers();
  const { events, step, stream } = harness(t, ({ action }) => {
    assert.equal(action.action, "models");
    return models.promise;
  });
  const fresh = agent("cancel", name);
  const stop = new AbortController();
  events["agent/created"]({ agent: fresh, source: "startup" });
  const stopped = step(fresh, name, stop.signal);
  stop.abort();
  await assert.rejects(stopped, { name: "AbortError" });
  models.resolve(Response.json({ models: [{ id: "cached" }] }));
  await setImmediate();
  await assert.rejects(stream(fresh).next(), /仅接收单条新文本/);
});

test("命令目录等待正在加载的首份结果，命令入队及执行前都核对模型", async (t) => {
  const pending = Promise.withResolvers();
  const { events, route, step, prompts } = harness(t, () => pending.promise);
  const fresh = agent("first", name);
  events["agent/created"]({ agent: fresh, source: "startup" });
  let loaded = false;
  const catalog = route(fresh, { action: "modes" }).then((response) => { loaded = true; return response.json(); });
  await setImmediate();
  assert.equal(loaded, false);
  const commands = [{ name: "compact", description: "压缩" }];
  pending.resolve(Response.json({ models: [{ id: "cached" }], commands }));
  assert.deepEqual((await catalog).commands, commands);
  await settle();
  assert.equal((await route(fresh, { action: "run", command: "compact" })).status, 200);
  fresh.model.select({ provider: "deepseek", model: "deepseek-chat" });
  assert.equal((await route(fresh, { action: "run", command: "compact" })).status, 409);
  assert.equal(prompts.length, 1);
  assert.equal((await step(fresh, "deepseek", undefined, [{ source: { rpcId: prompts[0].requestId } }])).kind, "reject");
  assert.equal((await step(fresh, "deepseek")).kind, "enter");
});

test("普通会话首次加载失败可原地重试，两个会话各自运行自己的命令", async (t) => {
  let first = true;
  const { route, prompts } = harness(t, ({ sessionId, action }) => {
    assert.equal(action.action, "models");
    if (sessionId === "a" && first) {
      first = false;
      return Response.json({ error: "needs_login" });
    }
    return Response.json({ models: [{ id: "actual" }], commands: [{ name: sessionId }] });
  }, { models: [] });
  const a = agent("a");
  const b = agent("b");
  const failure = await route(a, { action: "discover" });
  assert.equal((await failure.json()).code, "needs_login");
  assert.equal((await route(a, { action: "discover" })).status, 200);
  assert.equal((await route(b, { action: "discover" })).status, 200);
  assert.equal(prompts.length, 0);
  a.model.select({ provider: name, model: "actual" });
  assert.equal((await route(a, { action: "run", command: "b" })).status, 400);
  assert.equal((await route(a, { action: "run", command: "a" })).status, 200);
  assert.deepEqual(prompts.map(({ sessionId, content }) => [sessionId, content[0].text]), [["a", "/a"]]);
});

test("B 刷新目录后 A 仍按会话选模，确实不在 A 目录的模型拒绝", async (t) => {
  const requests = [];
  const { route, adapter, events, stream } = harness(t, (request) => {
    requests.push(request);
    const id = request.sessionId === "A" ? "a-model" : "b-model";
    return request.action.action === "models"
      ? Response.json({ models: [{ id }] })
      : reply({ text: "好" }, { stop: "end_turn" });
  }, { models: [] });
  const A = agent("A"), B = agent("B");
  for (const current of [A, B]) {
    assert.equal((await route(current, { action: "discover" })).status, 200);
  }
  assert.equal((await adapter.resolveModel(name, "a-model")).id, "a-model");
  const step = (model) => events["agent/pre-step"]({
    agent: A, messages: [input], step: 1, modelSelection: { provider: name, model },
  }, () => ({ kind: "enter" }));
  assert.equal((await step("a-model")).kind, "enter");
  for await (const _ of stream(A, "a-model")) {}
  await assert.rejects(step("b-model"), /所选 Gemini 模型已失效/);
  assert.deepEqual(requests.filter(({ action }) => action.action === "prompt")
    .map(({ sessionId, action }) => [sessionId, action.model]), [["A", "a-model"]]);
});

test("登录过期只阻塞原会话，重检不会重发旧消息", async (t) => {
  const requests = [];
  let signedIn = false;
  const { route, step, stream } = harness(t, (request) => {
    requests.push(request);
    if (request.action.action === "models") {
      return request.sessionId === "A" && requests.some(({ action }) => action.action === "prompt") && !signedIn
        ? Response.json({ error: "needs_login" }, { status: 409 })
        : Response.json(cachedCatalog);
    }
    if (request.sessionId === "A" && !signedIn) return reply({ stop: "needs_login" });
    return reply({ text: "好" }, { stop: "end_turn" });
  });
  const A = agent("A"), B = agent("B");
  for (const current of [A, B]) current.model.select({ provider: name, model: "cached" });
  await step(A);
  await assert.rejects(stream(A).next(), /请先在官方 agy 登录/);
  const before = requests.length;
  assert.equal((await (await route(A, { action: "modes" })).json()).code, "needs_login");
  await assert.rejects(step(A), /请先在官方 agy 登录/);
  assert.equal(requests.length, before, "状态检查和被拦发送均不访问桥");
  assert.equal((await route(B, { action: "modes" })).status, 200);
  assert.equal((await (await route(A, { action: "recover" })).json()).code, "needs_login");
  signedIn = true;
  assert.equal((await route(A, { action: "recover" })).status, 200);
  assert.equal(requests.filter(({ action }) => action.action === "prompt").length, 1);
  await step(A);
  for await (const _ of stream(A)) {}
  assert.equal(requests.filter(({ action }) => action.action === "prompt").length, 2);
});

test("侧聊和转正会话各自保存 Gemini 权限并恢复登录，保留命令限制", async (t) => {
  const requests = [];
  const signedIn = new Set();
  const { route, step, stream, events } = harness(t, (request) => {
    requests.push(request);
    if (request.action.action === "models") return Response.json({ ...cachedCatalog, commands: [{ name: "compact" }] });
    if (request.action.action === "save_mode") return Response.json({ ok: true });
    return signedIn.has(request.sessionId)
      ? reply({ text: "好" }, { stop: "end_turn" })
      : reply({ stop: "needs_login" });
  }, cachedCatalog, (sessionId, applyMode) => sessionId === "origin" ? applyMode() : null);
  const inactive = agent("inactive");
  inactive.session.header.origin = "side";
  const modes = await route(inactive, { action: "modes" });
  assert.deepEqual(await modes.json(), { modes: [], mode: "", currentMode: "", commands: [] });
  assert.equal((await route(inactive, { action: "set", mode: "auto" })).status, 403);
  assert.equal(requests.length, 0);
  for (const header of [{ origin: "side" }, { isSeeded: true }]) {
    let current = agent(Object.keys(header)[0]);
    Object.assign(current.session.header, header);
    current.model.select({ provider: name, model: "cached" });
    const before = requests.length;
    const modes = await route(current, { action: "modes" });
    assert.equal(modes.status, 200);
    const options = await modes.json();
    assert.equal(options.modes.some(({ id }) => id === "auto"), true);
    assert.deepEqual(options.commands, []);
    assert.equal((await route(current, { action: "run", command: "compact" })).status, 403);
    assert.equal((await (await route(current, { action: "set", mode: "auto" })).json()).mode, "auto");

    await step(current);
    await assert.rejects(stream(current).next(), /请先在官方 agy 登录/);
    events["agent/disposed"]({ agent: current });
    const id = current.session.id;
    current = agent(id);
    Object.assign(current.session.header, header);
    current.model.select({ provider: name, model: "cached" });
    signedIn.add(id);
    await step(current);
    assert.deepEqual(requests.slice(before).map(({ action }) => action.action), ["models", "save_mode", "prompt", "models"]);
    for await (const _ of stream(current)) {}
    assert.equal(requests.at(-1).action.action, "prompt");
  }
});

test("侧聊 fork 同时传本轮正文和有界快照回退，显式引用时不派生", async (t) => {
  const requests = [];
  const { step, stream } = harness(t, (body) => {
    if (body.action.action === "models") return Response.json(cachedCatalog);
    requests.push(body);
    return reply({ text: "OK" }, { stop: "end_turn" });
  }, cachedCatalog, undefined, {
    xlinkSideChatParentContext: () => "frozen parent snapshot",
    xlinkSideChatForkSource: async () => "parent",
  });
  const side = agent("session-xlink-side-00000000-0000-4000-8000-000000000001");
  side.session.header.origin = "side";
  side.model.select({ provider: name, model: "cached" });
  const quote = "[引用材料 1]\nexplicit quote\n[/引用材料]\n\ncurrent question";
  for (const text of ["current question", quote]) {
    const messages = [{ ...input, content: [{ type: "text", text }] }];
    await step(side, name, undefined, messages);
    await Array.fromAsync(stream(side, "cached", messages));
  }
  assert.equal(requests[0].sideFork.parentId, "parent");
  assert.equal(withoutContextPrefix(requests[0].sideFork.text), "current question");
  assert.equal(withoutContextPrefix(requests[0].action.text), "frozen parent snapshot\n\ncurrent question");
  assert.equal(requests[1].sideFork, undefined);
  assert.equal(withoutContextPrefix(requests[1].action.text), quote);
});

test("共享 ACP 前端退出时无可见正文也不重发", async (t) => {
  let prompts = 0;
  const { step, stream } = harness(t, ({ action }) => {
    if (action.action === "models") return Response.json(cachedCatalog);
    prompts += 1;
    return reply({ stop: "shared_frontend_lost" });
  });
  const session = agent("shared-front-no-retry");
  session.model.select({ provider: name, model: "cached" });
  await step(session);
  await assert.rejects(Array.fromAsync(stream(session)), {
    bridgeCode: "shared_frontend_lost",
    code: "SERVER",
  });
  assert.equal(prompts, 1);
});
