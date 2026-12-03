import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { setImmediate } from "node:timers/promises";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("../client/client.js", import.meta.url), "utf8");
const preset = "xlink-antigravity-native";
const permission = "conversation.input.permission";

function sendBlocks() {
  let current;
  const listeners = new Set();
  return {
    storeFor: () => ({
      getSnapshot: () => current,
      subscribe(listener) { listeners.add(listener); return () => listeners.delete(listener); },
    }),
    set(_id, value) { current = value; for (const listener of listeners) listener(); },
  };
}

function hooks() {
  let current;
  const react = {
    createElement: (type, props, ...children) => ({ type, props, children }),
    useSyncExternalStore: (_subscribe, getSnapshot) => getSnapshot(),
    useEffect: (callback, deps) => {
      const index = current.effectIndex++;
      const previous = current.effects[index];
      if (previous?.deps.every((dep, i) => Object.is(dep, deps[i]))) return;
      current.effects[index] = { deps, callback, cleanup: previous?.cleanup };
    },
    useState(initial) {
      const view = current;
      const i = view.hook++;
      if (i >= view.states.length) view.states[i] = initial;
      return [view.states[i], (value) => {
        view.states[i] = typeof value === "function" ? value(view.states[i]) : value;
      }];
    },
  };
  return {
    react,
    mount(entry) {
      const view = { states: [], effects: [] };
      return {
        render() {
          current = view;
          view.hook = 0;
          view.effectIndex = 0;
          const result = entry();
          for (const effect of view.effects) {
            if (!effect.callback) continue;
            effect.cleanup?.();
            effect.cleanup = effect.callback();
            effect.callback = undefined;
          }
          return result;
        },
        close() { for (const effect of view.effects) effect.cleanup?.(); },
      };
    },
  };
}

function client({ react, conversation, fetch, invoke, modelDirectories, navigator, nativePermission, sessions, timers = {} }) {
  const slots = new Map();
  const permissionEntries = [];
  runInNewContext(source, {
    window: {
      __TAURI_INTERNALS__: invoke && { invoke },
      __ModuleLoader__: { load: ({ factory }) => factory((id) => id === "react" ? react : { Button: "button" }).apply({
        conversation, modelDirectories, sessions, locale: { bind: () => (key) => key },
        effect: (callback) => callback(),
        slots: {
          inject: (_name, cb) => cb(),
          register: ({ name, id, priority }, render) => {
            if (name === permission) {
              permissionEntries.push({ options: { id, priority }, component: render });
              slots.set(name, render);
            } else slots.set(id ? name + ":" + id : name, render);
          },
          entries: nativePermission ? () => permissionEntries : undefined,
          subscribe: () => () => {},
        },
      }) },
    },
    AbortController, EventTarget, Event, TextEncoder, fetch, navigator, setTimeout, clearTimeout, ...timers,
  });
  if (nativePermission) permissionEntries.push(nativePermission);
  return slots;
}

const props = {
  sessionId: "session",
  locked: false,
  useProjection: (_key, select) => select({ next: { provider: preset } }),
  useSession: (select) => select({ running: false, pendingSubmissions: [] }),
};
const nativePermission = { component: "native-permission", options: { priority: 0 },
  inject: (sessionId) => ({ select: () => sessionId, hooks: { permissionCatalog: {} } }) };
const children = (view, type) => view.children.flat().filter((node) => node?.type === type);
const button = (view, title) => children(view, "button").find((node) => node.children[0] === title);
const component = (view, name) => view.children.find((node) => node?.type?.name === name);

test("切到 Gemini 的普通历史会话显示发送范围，空会话和侧聊不显示", () => {
  const react = hooks();
  const slots = client({
    react: react.react, conversation: {},
    sessions: { list: { subscribe: () => () => {}, getSnapshot: () => ({ byId: { side: { origin: "side" } } }) } },
  });
  const render = slots.get("conversation.input.dock:" + preset + "-history-switch");
  const gemini = { provider: preset };
  const dsh = { provider: "deepseek" };
  const hint = (sessionId, next, lastUsed) => render({ sessionId, useProjection: (_, select) => select({ next, lastUsed }) });
  assert.deepEqual(hint("history", gemini, dsh).children, ["本轮发送当前消息，可引用前文"]);
  assert.equal(hint("history", gemini, null), false);
  assert.equal(hint("history", gemini, gemini), false);
  assert.equal(hint("history", dsh, gemini), false);
  assert.equal(hint("side", gemini, dsh), false);
});
const catalog = (mode = "auto") => Response.json({
  modes: [{ id: "auto" }, { id: "accept-edits" }], mode, commands: [{ name: "compact" }],
});
const failure = (code, confirmation) => Response.json({ error: code, code, confirmation }, { status: 409 });

test("生产权限槽保留原控件回退，草稿超限也能保存模式且各自解除发送锁", async () => {
  const { react, mount } = hooks();
  const blocks = sendBlocks();
  const snapshot = blocks.storeFor(props.sessionId).getSnapshot;
  let result, reads = 0, loaded = "auto";
  const attachmentIds = [1, 2, 3, 4, 5];
  const slots = client({
    react, nativePermission,
    conversation: {
      blocks, resolveDraftAttachments: () => [], serializeDraftAttachments: async () => ({ attachments: [] }),
    },
    fetch: async (_url, { body }) => {
      if (JSON.parse(body).action === "modes") { reads++; return catalog(loaded); }
      result = Promise.withResolvers();
      return result.promise;
    },
  });
  const permissionSlot = slots.get(permission);
  assert.equal(permissionSlot({ ...props, sessionId: undefined }).type, "native-permission");
  assert.equal(permissionSlot({ ...props, useProjection: (_key, pick) => pick({ next: { provider: "deepseek" } }) }).type, "native-permission");
  const readOnly = permissionSlot({ ...props, useProjection: (key, pick) => pick(key === "permissions"
    ? { currentValue: "read-only" } : { next: { provider: preset } }) });
  assert.equal(readOnly.type, "native-permission");
  assert.equal(readOnly.props.select(), props.sessionId);
  const draft = slots.get("conversation.input.dock:" + preset + "-draft-limits")({
    ...props, useInput: (pick) => pick({ draft: "", attachmentIds }),
  });
  const draftView = mount(() => draft.type(draft.props));
  assert.match(draftView.render().children[0], /4 张图片/);
  const draftBlock = snapshot();
  const renderMode = () => {
    const entry = permissionSlot({ ...props, locked: Boolean(snapshot()) });
    return entry.type(entry.props);
  };
  const mode = mount(renderMode);
  let active = mode;
  mode.render();
  await setImmediate();
  const select = () => component(active.render(), "ToolbarMenu").props;
  const change = () => {
    const control = select();
    assert.equal(control.disabled, false);
    return control.onSelect("accept-edits");
  };
  const failed = change();
  assert.equal(snapshot(), draftBlock, "草稿的锁仍归草稿");
  draftView.close();
  assert.ok(snapshot(), "保存尚未结束，仍须阻塞发送");
  assert.equal(select().disabled, true);
  result.resolve(failure("未保存"));
  await failed;
  assert.equal(snapshot(), undefined);
  assert.equal(select().selectedId, "auto");
  assert.ok(mode.render().children.some((node) => node?.props?.role === "alert"));

  const saved = change();
  mode.close();
  active = mount(renderMode);
  active.render();
  await setImmediate();
  assert.equal(reads, 1, "切回 Gemini 时先等待未完成的保存");
  loaded = "accept-edits";
  result.resolve(catalog(loaded));
  await saved;
  await setImmediate();
  assert.equal(select().selectedId, "accept-edits");
  assert.equal(snapshot(), undefined);
  assert.equal(reads, 2);
  active.close();
});

test("工具审批只回复发起会话，超时错误保留到关闭或下一张审批", async () => {
  const { react, mount } = hooks();
  const requests = [];
  let pending = { id: "one", title: "运行工具", directory: "/demo", target: "tool" };
  let poll;
  const slots = client({
    react, conversation: { blocks: {} },
    async invoke(command, data) {
      requests.push([command, { ...data }]);
      if (data.decision === "inspect") return pending;
      if (data.requestId === "one") throw new Error("审批已超时");
      return { ok: true };
    },
    timers: { setTimeout: (callback) => { poll = callback; }, clearTimeout() {} },
  });
  const dock = slots.get("conversation.input.dock:" + preset)({ ...props,
    useSession: (select) => select({ running: true }),
    renderFactorySlot: (type, props) => ({ type, props }),
  });
  const view = mount(() => dock.type(dock.props));
  assert.equal(view.render(), null);
  await setImmediate();
  const card = view.render();
  assert.equal(card.props["aria-label"], "Antigravity 审批");
  const nativeCard = card.children[0];
  assert.equal(nativeCard.type, "conversation.approval.card");
  assert.equal(nativeCard.props.description, "/demo\ntool");
  await assert.rejects(nativeCard.props.onAllow(), /审批已超时/);
  pending = null;
  await poll();
  assert.match(view.render().children[1].children[0].children[0], /审批已超时/);
  pending = { id: "two", title: "下一次审批" };
  await poll();
  assert.equal(view.render().children[1], "", "新审批不继承旧报错");
  await view.render().children[0].props.onReject();
  assert.equal(view.render(), null);
  assert.deepEqual(requests.filter(([, data]) => data.decision !== "inspect"), [
    ["acp_workbench_confirmation", { sessionId: "session", requestId: "one", decision: "allow" }],
    ["acp_workbench_confirmation", { sessionId: "session", requestId: "two", decision: "reject" }],
  ]);
  view.close();
});

test("已有缓存的无工作区会话可选目录、取消重选，选模面板成功后同步输入栏", async () => {
  const { react, mount } = hooks();
  const blocks = sendBlocks();
  const calls = [];
  const selected = [];
  let running = false, ready = false, dismissed = false;
  const slots = client({
    react, nativePermission, conversation: { blocks },
    modelDirectories: { directoryFor: () => ({ select: async (model) => { selected.push(model); return { ok: true }; } }) },
    fetch: async (_url, { body }) => {
      const { action } = JSON.parse(body);
      calls.push(action);
      if (action === "project") return failure("confirmation_required", { id: "project", kind: "project" });
      if (action === "discover") {
        ready = true;
        return Response.json({ models: [{ id: "fast", name: "Gemini Fast" }] });
      }
      return ready ? catalog() : failure("project_required");
    },
    invoke: async (_command, { decision }) => {
      if (decision === "cancel") return { ok: true, projectRequired: true };
      ready = true;
      return { ok: true };
    },
  });
  const entry = slots.get(permission)({ ...props, useSession: (select) => select({ running, pendingSubmissions: [] }) });
  const mode = mount(() => entry.type(entry.props));
  mode.render();
  await setImmediate();
  await button(mode.render(), "选择项目目录").props.onClick();
  await component(mode.render(), "SetupConfirmation").props.onDecision("cancel");
  await button(mode.render(), "选择项目目录").props.onClick();
  await component(mode.render(), "SetupConfirmation").props.onDecision("once");
  mode.render();
  await setImmediate();
  assert.equal(blocks.storeFor(props.sessionId).getSnapshot(), undefined);
  assert.deepEqual(calls, ["modes", "project", "project", "modes"]);

  ready = false;
  running = true;
  mode.render();
  running = false;
  mode.render();
  await setImmediate();
  assert.ok(blocks.storeFor(props.sessionId).getSnapshot());
  const pane = slots.get("conversation.input.model.pane")({ ...props, dismiss: () => { dismissed = true; } });
  const setup = mount(() => pane.type(pane.props));
  setup.render();
  await setImmediate();
  button(setup.render(), "Gemini Fast").props.onClick();
  await setImmediate();
  assert.deepEqual(selected.map(({ provider, model }) => [provider, model]), [[preset, "fast"]]);
  assert.equal(dismissed, true);
  mode.render();
  await setImmediate();
  assert.equal(blocks.storeFor(props.sessionId).getSnapshot(), undefined);
  setup.close();
  mode.close();
});

test("登录重检的项目确认过期后仍可重检，授权后解除锁定且不重发", async () => {
  const { react, mount } = hooks();
  const blocks = sendBlocks();
  const calls = [];
  const copied = [];
  let expired = false, confirmed = false, running = false;
  let offered = 0;
  const slots = client({
    react, conversation: { blocks }, navigator: { clipboard: { writeText: async (value) => copied.push(value) } },
    async fetch(_url, { body }) {
      const { action } = JSON.parse(body);
      calls.push(action);
      if (action === "recover") {
        if (!confirmed) return failure("confirmation_required", { id: "project-" + ++offered, kind: "project" });
        expired = false;
      }
      return expired ? failure("needs_login") : catalog();
    },
    invoke: async (_command, { requestId }) => {
      if (requestId === "project-1") throw "确认请求已过期，请重新加载 Gemini 模型";
      assert.equal(requestId, "project-2");
      confirmed = true;
      return { ok: true };
    },
  });
  const entry = slots.get("conversation.input.right:" + preset)({ ...props,
    useSession: (select) => select({ running, pendingSubmissions: [] }),
  });
  const picker = entry.type(entry.props);
  const mode = mount(() => picker.type(picker.props));
  mode.render();
  await setImmediate();
  expired = true;
  running = true;
  mode.render();
  running = false;
  mode.render();
  await setImmediate();
  const invalid = mode.render();
  assert.ok(blocks.storeFor(props.sessionId).getSnapshot());
  for (const label of children(invalid, "label")) assert.equal(label.children[1].props.disabled, true);
  const item = component(invalid, "LoginRecovery");
  const login = mount(() => item.type(item.props)).render();
  assert.equal(new URL(children(login, "a")[0].props.href).hostname, "antigravity.google");
  await button(login, "复制登录命令").props.onClick();
  assert.deepEqual(copied, ["agy acp --login"]);
  await button(login, "登录后重检").props.onClick();
  await component(mode.render(), "SetupConfirmation").props.onDecision("once");
  const timedOut = mode.render();
  assert.ok(timedOut.children.some((node) => node?.props?.role === "alert" && node.children[0].includes("确认请求已过期")));
  assert.ok(blocks.storeFor(props.sessionId).getSnapshot());
  await button(timedOut, "重试连接").props.onClick();
  await component(mode.render(), "SetupConfirmation").props.onDecision("once");
  assert.deepEqual(calls, ["modes", "modes", "recover", "recover", "recover"]);
  mode.render();
  await setImmediate();
  assert.equal(blocks.storeFor(props.sessionId).getSnapshot(), undefined);
  assert.ok(!component(mode.render(), "ToolbarMenu").props.disabled);
  mode.close();
});

test("新建绑定在取消和确认超时后仍重试原操作", async () => {
  const { react, mount } = hooks();
  const actions = [];
  let offers = 0;
  let ready = false;
  const slots = client({
    react, conversation: { blocks: sendBlocks() },
    async fetch(_url, { body }) {
      const { action } = JSON.parse(body);
      actions.push(action);
      if (action === "new_binding" && !ready) {
        return failure("confirmation_required", { id: String(++offers), kind: "project" });
      }
      return ready ? catalog() : failure("binding_missing");
    },
    async invoke(_command, { requestId, decision }) {
      if (requestId === "1") {
        assert.equal(decision, "cancel");
        return { projectRequired: false };
      }
      if (requestId === "2") throw "确认已过期";
      ready = true;
      return {};
    },
  });
  const entry = slots.get("conversation.input.right:" + preset)(props);
  const picker = entry.type(entry.props);
  const mode = mount(() => picker.type(picker.props));
  mode.render();
  await setImmediate();
  await button(mode.render(), "以新 Gemini 会话继续（仅发送本轮）").props.onClick();
  await component(mode.render(), "SetupConfirmation").props.onDecision("cancel");
  await button(mode.render(), "重试连接").props.onClick();
  await component(mode.render(), "SetupConfirmation").props.onDecision("once");
  await button(mode.render(), "重试连接").props.onClick();
  await component(mode.render(), "SetupConfirmation").props.onDecision("once");
  mode.render();
  await setImmediate();
  assert.deepEqual(actions, ["modes", "new_binding", "new_binding", "new_binding", "new_binding", "modes"]);
  mode.close();
});

test("模式栏按开会话失败原因提供对应动作", async () => {
  for (const [code, action] of [
    ["binding_missing", "以新 Gemini 会话继续（仅发送本轮）"],
    ["session_limit", "重试连接"], ["session_in_use", "重试连接"],
    ["project_changed", null], ["session_promoted", null],
  ]) {
    const { react, mount } = hooks();
    const slots = client({ react, conversation: { blocks: sendBlocks() }, fetch: async () => failure(code) });
    const entry = slots.get("conversation.input.right:" + preset)(props);
    const picker = entry.type(entry.props);
    const mode = mount(() => picker.type(picker.props));
    mode.render();
    await setImmediate();
    const view = mode.render();
    assert.ok(view.children.some((node) => node?.props?.role === "alert"));
    assert.deepEqual(children(view, "button").map((item) => item.children[0]), action ? [action] : []);
    mode.close();
  }
});
