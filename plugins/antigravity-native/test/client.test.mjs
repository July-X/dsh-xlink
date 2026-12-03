import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { setImmediate } from "node:timers/promises";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("../client/client.js", import.meta.url), "utf8");
const preset = "xlink-antigravity-native";

test("模式保存期间锁定当前输入栏，失败保留旧值，成功才更新", async () => {
  const states = [];
  let effect, hook = 0, picker, block;
  let provider = preset;
  let result = Promise.withResolvers();
  let loadedMode = "auto", reads = 0;
  const mode = (id) => Response.json({ modes: [{ id: "auto" }, { id: "accept-edits" }], mode: id });
  const react = {
    createElement: (type, props, ...children) => ({ type, props, children }),
    useEffect: (callback) => { effect = callback; },
    useState(initial) {
      const i = hook++;
      if (i >= states.length) states[i] = initial;
      return [states[i], (value) => { states[i] = value; }];
    },
  };
  const blocks = {
    storeFor(id) { assert.equal(id, "session"); return { getSnapshot: () => block }; },
    set(id, value) { assert.equal(id, "session"); block = value; },
  };
  const ctx = {
    conversation: { blocks },
    effect: (fn) => fn(),
    slots: { inject: (_name, fn) => fn(), register: (_info, fn) => { picker = fn; } },
  };
  runInNewContext(source, {
    window: { __ModuleLoader__: { load: (module) => module.factory(() => react).apply(ctx) } },
    AbortController,
    fetch: (_url, { body }) => {
      if (JSON.parse(body).action !== "modes") return result.promise;
      reads += 1;
      return Promise.resolve(mode(loadedMode));
    },
  });
  const props = {
    sessionId: "session",
    useProjection: (key, select) => key === "agentPreset" ? preset : select({ next: { provider } }),
    useSession: (select) => select({ running: false, pendingSubmissions: [] }),
  };
  const render = () => {
    hook = 0;
    const entry = picker(props);
    const child = entry.type(entry.props);
    return child && child.type(child.props);
  };
  const select = () => render().children[0].children[1].props;
  render();
  const cleanup = effect();
  await setImmediate();
  const change = () => select().onChange({ target: { value: "accept-edits" } });
  const failed = change();
  assert.ok(block, "等待保存期间必须锁定宿主 composer");
  assert.equal(select().value, "auto");
  assert.equal(select().disabled, true);
  result.resolve(Response.json({ error: "未保存" }, { status: 409 }));
  await failed;
  assert.equal(block, undefined);
  assert.equal(select().value, "auto");
  assert.ok(render().children.some((node) => node?.props?.role === "alert"));
  result = Promise.withResolvers();
  const saved = change();
  provider = "deepseek";
  assert.equal(render(), null);
  cleanup();
  states.length = 0;
  provider = preset;
  render();
  const cleanupRemount = effect();
  await setImmediate();
  assert.equal(reads, 1, "切回时先等待尚未完成的保存");
  loadedMode = "accept-edits";
  result.resolve(mode("accept-edits"));
  await saved;
  await setImmediate();
  assert.equal(block, undefined);
  assert.equal(select().value, "accept-edits");
  assert.equal(reads, 2);
  cleanupRemount();
});

test("工具审批在发起会话通过专用工作台命令作答", async () => {
  const slots = new Map();
  const states = [];
  let hook = 0, effect;
  const requests = [];
  const react = {
    createElement: (type, props, ...children) => ({ type, props, children }),
    useEffect: (callback) => { effect = callback; },
    useState(initial) {
      const i = hook++;
      if (i >= states.length) states[i] = initial;
      return [states[i], (value) => { states[i] = value; }];
    },
  };
  const invoke = async (command, data) => {
    requests.push([command, data]);
    if (data.decision === "inspect") return { id: "one", title: "运行工具", directory: "/demo", target: "tool" };
    return { ok: true };
  };
  runInNewContext(source, {
    window: {
      __TAURI_INTERNALS__: { invoke },
      __ModuleLoader__: { load: ({ factory }) => factory((id) => id === "react" ? react : { Button: "button" }).apply({
        conversation: { blocks: {} },
        effect: (callback) => callback(),
        slots: { inject: (_name, cb) => cb(), register: ({ name }, render) => slots.set(name, render) },
      }) },
    },
    setTimeout,
    clearTimeout,
  });
  const dock = slots.get("conversation.input.dock")({
    sessionId: "current",
    useProjection: (_key, select) => select({ lastUsed: { provider: preset } }),
    useSession: (select) => select({ running: true }),
  });
  const render = () => { hook = 0; return dock.type(dock.props); };
  assert.equal(render(), null);
  const cleanup = effect();
  try {
    await setImmediate();
    const card = render();
    assert.equal(card.props["aria-label"], "Antigravity 审批");
    const allow = card.children.at(-1).children.at(-1);
    assert.equal(allow.children[0], "允许一次");
    allow.props.onClick();
    await setImmediate();
    assert.deepEqual(JSON.parse(JSON.stringify(requests)), [
      ["acp_workbench_confirmation", { sessionId: "current", requestId: "", decision: "inspect" }],
      ["acp_workbench_confirmation", { sessionId: "current", requestId: "one", decision: "allow" }],
    ]);
    assert.equal(render(), null);
  } finally {
    cleanup();
  }
});

test("失效会话提供官方登录入口和原位重检，不触发发送", async () => {
  const slots = new Map();
  const states = [];
  let hook = 0, effect, block;
  const calls = [];
  const copied = [];
  const react = {
    createElement: (type, props, ...children) => ({ type, props, children }),
    useEffect: (callback) => { effect = callback; },
    useState(initial) {
      const i = hook++;
      if (i >= states.length) states[i] = initial;
      return [states[i], (value) => { states[i] = typeof value === "function" ? value(states[i]) : value; }];
    },
  };
  runInNewContext(source, {
    window: { __ModuleLoader__: { load: ({ factory }) => factory((id) => id === "react" ? react : { Button: "button" }).apply({
      conversation: { blocks: { storeFor: () => ({ getSnapshot: () => block }), set: (_id, value) => { block = value; } } },
      effect: (callback) => callback(),
      slots: { inject: (_name, cb) => cb(), register: ({ name }, render) => slots.set(name, render) },
    }) } },
    AbortController,
    navigator: { clipboard: { writeText: async (value) => copied.push(value) } },
    fetch: async (_url, { body }) => {
      const payload = JSON.parse(body);
      calls.push(payload);
      if (payload.action === "modes") {
        return Response.json({ code: "needs_login", error: "请先登录" }, { status: 502 });
      }
      return Response.json({ modes: [], mode: "", commands: [] });
    },
  });
  const picker = slots.get("conversation.input.right");
  const props = {
    sessionId: "original",
    useProjection: (_key, select) => select({ next: { provider: preset } }),
    useSession: (select) => select({ running: false, pendingSubmissions: [] }),
  };
  const mode = () => {
    hook = 0;
    const entry = picker(props);
    const node = entry.type(entry.props);
    return node.type(node.props);
  };
  mode();
  const cleanup = effect();
  await setImmediate();
  assert.ok(block, "未登录时不能直接继续发送");
  const item = mode().children.find((node) => node?.type?.name === "LoginRecovery");
  const actions = item.type(item.props).children;
  const find = (label) => actions.find((node) => node?.children?.[0] === label);
  assert.equal(new URL(find("官方登录说明").props.href).hostname, "antigravity.google");
  await find("复制登录命令").props.onClick();
  assert.deepEqual(copied, ["agy acp --login"]);
  await find("登录后重检").props.onClick();
  assert.deepEqual(calls, [
    { sessionId: "original", action: "modes" },
    { sessionId: "original", action: "recover" },
  ]);
  cleanup();
});
