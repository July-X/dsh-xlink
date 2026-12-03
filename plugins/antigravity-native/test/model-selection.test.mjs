import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";
import { setImmediate } from "node:timers/promises";

const host = new URL("../host/index.js", import.meta.url);
// 壳侧只读缓存响应。
const cachedCatalog = {
  models: [{ id: "cached" }, { id: "explicit" }], modes: [{ id: "plan" }, { id: "auto" }], mode: "default",
};
const mocks = {
  "@deepseek-ai/dsh-llm": "export class LlmAdapter {} export class LlmError extends Error {}",
};
const hook = registerHooks({ resolve(specifier, context, next) {
  if (context.parentURL === host.href && Object.hasOwn(mocks, specifier)) {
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
    toolsAvailable: true,
  };
  return result;
}

function harness(t, fetch, cached = cachedCatalog, sideModeAccess) {
  t.mock.method(globalThis, "fetch", async (_url, request) => {
    const body = JSON.parse(request.body);
    if (body.action.action === "catalog") return Promise.resolve(Response.json(cached));
    return fetch(body);
  });
  t.mock.method(URL, "parse", () => new URL("http://127.0.0.1:15123"));
  const previous = process.env.DSH_XLINK_BUILTIN_BRIDGE_TOKEN;
  process.env.DSH_XLINK_BUILTIN_BRIDGE_TOKEN = "test";
  const events = {};
  const prompts = [];
  const live = new Map();
  let adapter, route, current;
  try {
    apply({
      llm: { registerAdapter: (_ids, value) => { adapter = value; } },
      sessions: { get: (id) => live.get(id) },
      connection: { fetch: { register: (entry) => { route = entry.fetch; } } },
      sessionController: { resolveAgent: async () => ({ agent: current }), prompt: async (request) => prompts.push(request) },
      agentPresets: { register() {}, presetForSession: (session) => session.preset },
      get: (service) => service === "xlinkSideChatModeAccess" ? sideModeAccess : undefined,
      effect: (register) => register(),
      on: (event, fn) => { events[event] = fn; },
    });
  } finally {
    if (previous === undefined) delete process.env.DSH_XLINK_BUILTIN_BRIDGE_TOKEN;
    else process.env.DSH_XLINK_BUILTIN_BRIDGE_TOKEN = previous;
  }
  return {
    events, adapter, prompts, live,
    route(agent, action) {
      current = agent;
      live.set(agent.session.id, agent.session);
      return route({ json: async () => ({ sessionId: agent.session.id, ...action }) });
    },
    step: (agent, provider = name, signal, messages = [input]) => events["agent/pre-step"]({
      agent, messages, step: 1, modelSelection: { provider }, signal,
    }, () => ({ kind: "enter" })),
    stream: (agent, model = "cached") => adapter.stream({ sessionId: agent.session.id, model, messages: [input] }),
  };
}

const reply = (...frames) => new Response(frames.map((frame) => JSON.stringify(frame)).join("\n"), {
  headers: { "content-type": "application/x-ndjson" },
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
  }, /本轮没有返回文本/);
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
