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
  const mode = (id) => Response.json({ modes: [{ id: "auto" }, { id: "plan" }], mode: id });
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
  const change = () => select().onChange({ target: { value: "plan" } });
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
  loadedMode = "plan";
  result.resolve(mode("plan"));
  await saved;
  await setImmediate();
  assert.equal(block, undefined);
  assert.equal(select().value, "plan");
  assert.equal(reads, 2);
  cleanupRemount();
});
