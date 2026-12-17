import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { setImmediate } from "node:timers/promises";
import vm from "node:vm";

const source = readFileSync(new URL("../client/client.js", import.meta.url), "utf8");

function loadRegistration(fetchImpl) {
  let registration;
  const context = {
    window: {
      __ModuleLoader__: {
        load(value) {
          registration = value;
        },
      },
    },
    navigator: { language: "zh-CN" },
    console,
    fetch: fetchImpl ?? (async () => {
      throw new Error("fetch must not run during registration");
    }),
    setTimeout,
    clearTimeout,
  };
  vm.createContext(context);
  vm.runInContext(source, context);
  // client-hmr re-evaluates this file in the page's global lexical scope; a
  // second pass must not throw a duplicate top-level declaration.
  vm.runInContext(source, context);
  return registration;
}

test("client registers one settings section and keeps declarations scoped", () => {
  const registration = loadRegistration();
  assert.equal(registration.id, "xlink-openai-keys");
  assert.equal(typeof registration.factory, "function");

  const React = {
    createElement() { return null; },
    Fragment: {},
    useState() { return [undefined, () => {}]; },
    useEffect() {},
    useCallback(value) { return value; },
  };
  const plugin = registration.factory((name) => {
    assert.equal(name, "react");
    return React;
  });
  assert.equal(plugin.inject.length, 1);
  assert.equal(plugin.inject[0], "slots");

  let options;
  let component;
  plugin.apply({
    slots: {
      inject(name, register) {
        assert.equal(name, "settings.section");
        register();
      },
      register(next, view) {
        options = next;
        component = view;
        return () => {};
      },
    },
  });
  assert.equal(options.name, "settings.section");
  assert.equal(options.id, "xlink-openai-keys");
  assert.equal(typeof options.label, "function");
  assert.equal(typeof component, "function");
});

test("workbench client switches keys and reads usage; management stays in the shell panel", () => {
  assert.match(source, /call\("activateKey"/);
  assert.match(source, /call\("state"/);
  assert.match(source, /call\("billing"/);
  assert.match(source, /第三方模型提供商」选择 openai/);
  assert.match(source, /在本页切换已绑定的 Key，回到会话选择 OpenAI 模型/);
  assert.doesNotMatch(source, /call\("addAccount"/);
  assert.doesNotMatch(source, /call\("addKey"/);
  assert.doesNotMatch(source, /call\("setAdminKey"/);
  assert.doesNotMatch(source, /call\("removeKey"/);
  assert.doesNotMatch(source, /call\("setTargetRef"/);
});

test("workbench section cannot push the settings modal into horizontal scrolling", () => {
  assert.match(source, /max-width:100%/);
  assert.match(source, /overflow-wrap:anywhere/);
  assert.match(source, /function shortMask\(/);
  assert.match(source, /shortMask\(state\.target\.masked\)/);
  assert.match(source, /local_rate_limited/);
});

test("workbench keeps usage on the organization heading row and key rows compact", () => {
  assert.match(source, /\.xok-orgHead\{[^}]*display:flex[^}]*flex-wrap:wrap/);
  assert.match(source, /\.xok-usage\{[^}]*flex:1 1 280px/);
  assert.match(source, /\.xok-key\{[^}]*padding:4px 8px/);
  const start = source.indexOf('e("div", { className: "xok-orgHead" }');
  const end = source.indexOf('list.length === 0', start);
  assert.ok(start >= 0 && end > start, "organization heading should precede its key list");
  const heading = source.slice(start, end);
  assert.match(source, /const usageSummary = usageText\(usage\);/);
  assert.match(heading, /className: "xok-usage"[\s\S]*usageSummary/);
  assert.match(heading, /L\.usageUpdated[\s\S]*usageSummary\]/);
});

test("workbench scrolls a bounded organization list when keys outgrow the panel", () => {
  assert.match(source, /\.xok-section\{[^}]*display:flex[^}]*height:100%/);
  assert.match(source, /\.xok-orgCard\{[^}]*min-height:180px/);
  assert.match(source, /\.xok-orgs\{[^}]*overflow-y:auto[^}]*overscroll-behavior:contain/);
  assert.match(source, /accounts\.length === 0 \? "xok-card" : "xok-card xok-orgCard"/);
  assert.match(source, /className: "xok-orgs"[\s\S]*accounts\.map\(/);
});

test("workbench shows old usage while requests run and keeps it on a rate limit", async () => {
  const started = new Map();
  const registration = loadRegistration(async (_, init) => {
    const { method, payload, rpcId } = JSON.parse(init.body);
    const wrap = (value) => ({ ok: true, json: async () => ({ type: "server-response", rpcId, result: { ok: true, value } }) });
    if (method === "state") {
      assert.equal(payload.billingSnapshots, true);
      return wrap({
        accounts: ["a", "b", "c"].map((id) => ({ id, adminKeyConfigured: true })),
        billingSnapshots: { a: { stale: true, totalCost: 1, fetchedAt: "2026-03-01T00:00:00Z" }, c: { stale: false, totalCost: 4 } },
      });
    }
    assert.equal(method, "billing");
    return new Promise((resolve) => started.set(payload.accountId, (value) => resolve(wrap(value))));
  });
  const state = [];
  const usage = [];
  let reference;
  let hook = 0;
  let mount;
  let Section;
  const { apply } = registration.factory(() => ({
    createElement(_tag, props, text) {
      if (props?.className === "xok-usage") usage.push({ text, title: props.title });
    },
    useState(initial) {
      const i = hook++;
      if (i === state.length) state.push(initial);
      return [state[i], (next) => { state[i] = typeof next === "function" ? next(state[i]) : next; }];
    },
    useRef(current) { return (reference ??= { current }); },
    useEffect(effect) { mount ??= effect; },
  }));
  apply({ slots: {
    inject(_name, register) { register(); },
    register(_options, view) { Section = view; },
  } });
  const render = () => { hook = 0; usage.length = 0; Section(); };
  render();
  const unmount = mount();
  await setImmediate();
  assert.deepEqual([...started.keys()], ["a", "b"]);
  render();
  assert.equal(usage[0].text, "本月 $1.00 · 0 tok · 0 次 · 更新中…");
  assert.ok(usage[0].title.startsWith("上次更新："));
  assert.equal(usage[1].text, "用量读取中…");
  assert.equal(usage[2].text, "本月 $4.00 · 0 tok · 0 次");
  started.get("b")({ available: true, totalCost: 2, currency: "usd" });
  await setImmediate();
  render();
  assert.equal(usage[1].text, "本月 $2.00 · 0 tok · 0 次");
  assert.ok(usage[0].text.endsWith("更新中…"));
  started.get("a")({ available: true, error: { code: "local_rate_limited" } });
  await setImmediate();
  render();
  assert.equal(usage[0].text, "本月 $1.00 · 0 tok · 0 次 · 刷新受限，显示上次数据");
  unmount();
});
