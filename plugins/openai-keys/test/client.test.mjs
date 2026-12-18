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

function textOf(node) {
  if (node === null || node === undefined || node === false) return "";
  if (typeof node === "string" || typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(textOf).join("");
  if (node.type === "style") return "";
  return (node.children || []).map(textOf).join("");
}

function walk(node, visit) {
  if (!node || typeof node !== "object") return;
  if (Array.isArray(node)) {
    for (const child of node) walk(child, visit);
    return;
  }
  if (typeof node.type === "string") visit(node);
  for (const child of node.children || []) walk(child, visit);
}

function nodes(tree, predicate) {
  const found = [];
  walk(tree, (node) => { if (predicate(node)) found.push(node); });
  return found;
}

function byClass(tree, className) {
  return nodes(tree, (node) => String(node.props.className || "").split(/\s+/).includes(className));
}

function byText(tree, text, tag) {
  return nodes(tree, (node) => (!tag || node.type === tag) && textOf(node).trim() === text);
}

function button(tree, text) {
  return byText(tree, text, "button")[0];
}

function byAria(tree, label, tag) {
  return nodes(tree, (node) => (!tag || node.type === tag) && node.props["aria-label"] === label);
}

function makeState(overrides = {}) {
  return {
    targetRef: "OPENAI_API_KEY",
    target: { ref: "OPENAI_API_KEY", configured: true, writable: true, source: "credentials", masked: "••••••TEST" },
    accounts: [],
    keys: [],
    original: null,
    billingSnapshots: {},
    ...overrides,
  };
}

function makeBackend(initialState, handlers = {}) {
  const calls = [];
  let state = initialState;
  async function responder(method, payload) {
    calls.push({ method, payload });
    if (handlers[method]) return handlers[method](payload, { get state() { return state; }, setState(next) { state = next; } });
    if (method === "state") return state;
    throw new Error("unexpected RPC " + method);
  }
  async function fetchMock(url, init) {
    assert.equal(url, "/api/xlink-openai-keys");
    const { rpcId, method, payload, type } = JSON.parse(init.body);
    assert.equal(type, "client-request");
    assert.equal(init.method, "POST");
    assert.equal(init.credentials, "same-origin");
    try {
      const value = await responder(method, payload);
      return { ok: true, json: async () => ({ type: "server-response", rpcId, result: { ok: true, value } }) };
    } catch (error) {
      return {
        ok: true,
        json: async () => ({
          type: "server-response",
          rpcId,
          result: { ok: false, error: { code: error.code || "internal", message: String(error.message || error) } },
        }),
      };
    }
  }
  return { calls, fetch: fetchMock, names: () => calls.map((entry) => entry.method) };
}

function createHarness(fetchImpl) {
  const registration = loadRegistration(fetchImpl);
  const states = [];
  const refs = [];
  const pendingEffects = [];
  const cleanups = [];
  let hook = 0;
  let mounted = false;
  const React = {
    createElement(type, props, ...children) {
      return { type, props: props || {}, children: children.flat(Infinity).filter((child) => child !== null && child !== undefined && child !== false) };
    },
    useState(initial) {
      const index = hook++;
      if (!(index in states)) states[index] = typeof initial === "function" ? initial() : initial;
      const set = (next) => { states[index] = typeof next === "function" ? next(states[index]) : next; };
      return [states[index], set];
    },
    useRef(initial) {
      const index = hook++;
      if (!(index in refs)) refs[index] = { current: initial };
      return refs[index];
    },
    useEffect(effect) {
      pendingEffects.push(effect);
    },
  };
  assert.equal(registration.id, "xlink-openai-keys");
  const plugin = registration.factory((name) => {
    assert.equal(name, "react");
    return React;
  });
  assert.equal(plugin.inject.length, 1);
  assert.equal(plugin.inject[0], "slots");
  let Section;
  let options;
  plugin.apply({
    slots: {
      inject(name, register) {
        assert.equal(name, "settings.section");
        register();
      },
      register(next, view) {
        options = next;
        Section = view;
        return () => {};
      },
    },
  });
  assert.equal(options.name, "settings.section");
  assert.equal(options.id, "xlink-openai-keys");
  assert.equal(options.order, 30);
  assert.equal(options.label(), "OpenAI API Key");
  function render() {
    hook = 0;
    pendingEffects.length = 0;
    const tree = Section();
    if (!mounted) {
      mounted = true;
      for (const effect of pendingEffects) {
        const cleanup = effect();
        if (typeof cleanup === "function") cleanups.push(cleanup);
      }
    }
    return tree;
  }
  async function settle() {
    for (let i = 0; i < 12; i++) await setImmediate();
    return render();
  }
  function unmount() {
    for (const cleanup of cleanups.splice(0)) cleanup();
  }
  return { render, settle, unmount };
}

test("设置页可完整管理组织、业务 Key、Admin key 与用量，不依赖壳的转发", () => {
  assert.match(source, /id: "xlink-openai-keys"/);
  for (const method of ["state", "billing", "addAccount", "renameAccount", "removeAccount", "addKey", "removeKey", "activateKey", "restoreOriginal", "setAdminKey", "clearAdminKey"]) {
    assert.ok(source.includes('call("' + method + '"'), "缺少 " + method);
  }
  assert.match(source, /billingSnapshots: true/);
  assert.match(source, /autoComplete: "new-password"/);
  assert.match(source, /type: "password"/);
  assert.doesNotMatch(source, /localStorage|sessionStorage/);
  assert.doesNotMatch(source, /open_openai_keys_manager|__TAURI__/);
  assert.doesNotMatch(source, /call\("setTargetRef"/);
  assert.match(source, /function shortMask\(/);
  assert.match(source, /shortMask\(target\.masked\)/);
  assert.match(source, /shortMask\(account\.adminKeyMasked\)/);
});

test("布局用固定头部和可滚动管理区，窄窗收成单列且表格只在自己容器内滚动", () => {
  assert.match(source, /\.xok-section\{[^}]*display:flex[^}]*height:100%/);
  assert.match(source, /\.xok-title\{[^}]*font-size:18px/);
  assert.match(source, /\.xok-viewport\{[^}]*overflow-y:auto[^}]*overscroll-behavior:contain/);
  assert.match(source, /\.xok-card\{[^}]*flex:none[^}]*min-width:0/);
  assert.match(source, /\.xok-card,\.xok-viewport,\.xok-block,\.xok-billing,\.xok-keys,\.xok-formBox\{grid-template-columns:minmax\(0,1fr\)\}/);
  assert.match(source, /\.xok-tabs\{[^}]*overflow-x:auto[^}]*overflow-y:hidden[^}]*scrollbar-width:none/);
  assert.match(source, /\.xok-tableWrap\{overflow-x:auto;overflow-y:hidden/);
  assert.match(source, /\.xok-formRow\{[^}]*grid-template-columns:minmax\(110px,\.75fr\) minmax\(170px,1\.25fr\) auto/);
  assert.match(source, /@media \(max-width:640px\)\{[^}]*\.xok-formRow[^}]*grid-template-columns:minmax\(0,1fr\)/);
  assert.match(source, /\.xok-metrics\{[^}]*grid-template-columns:repeat\(3,minmax\(0,1fr\)\)/);
  assert.match(source, /\.xok-details\{[^}]*overflow:hidden/);
  assert.match(source, /\.xok-tableWrap\{[^}]*overflow-x:auto/);
  assert.match(source, /@media \(prefers-reduced-motion:reduce\)/);
  assert.match(source, /\.xok-code\{[^}]*overflow-wrap:anywhere[^}]*word-break:break-all/);
  assert.match(source, /role: "tablist"/);
  assert.match(source, /role: "tabpanel"/);
  assert.match(source, /onKeyDown: onOrgTabKeydown/);
  assert.match(source, /function onOrgTabKeydown\(/);
});

test("空态先添加组织，绑定第一把 Key 后自动生效且不在页面残留完整 Key", async () => {
  let current = makeState();
  const backend = makeBackend(current, {
    state: () => current,
    addAccount(payload, ctx) {
      assert.equal(payload.label, "团队 A");
      current = makeState({ accounts: [{ id: "acct-a", label: "团队 A", adminKeyConfigured: false, adminKeyMasked: null }] });
      return { state: current, accountId: "acct-a" };
    },
    addKey(payload, ctx) {
      assert.equal(payload.accountId, "acct-a");
      assert.equal(payload.label, "日常");
      assert.equal(payload.key, "sk-test-first-12345678");
      current = makeState({
        accounts: [{ id: "acct-a", label: "团队 A", adminKeyConfigured: false, adminKeyMasked: null }],
        keys: [{ id: "key-a", accountId: "acct-a", label: "日常", last4: "5678", active: false }],
      });
      return { state: current, keyId: "key-a" };
    },
    activateKey(payload) {
      assert.equal(payload.keyId, "key-a");
      current = makeState({
        accounts: current.accounts,
        keys: [{ ...current.keys[0], active: true }],
      });
      return current;
    },
  });
  const app = createHarness(backend.fetch);
  let tree = app.render();
  tree = await app.settle();
  assert.match(textOf(tree), /按组织管理多把 Key/);
  assert.equal(byAria(tree, "Key 备注", "input").length, 0);

  let input = byAria(tree, "组织", "input")[0];
  assert.ok(input, "空态应有组织名输入框");
  input.props.onChange({ target: { value: "团队 A" } });
  tree = app.render();
  const orgForm = nodes(tree, (node) => node.type === "form")[0];
  orgForm.props.onSubmit({ preventDefault() {} });
  tree = await app.settle();
  assert.deepEqual(backend.names(), ["state", "addAccount"]);
  assert.match(textOf(tree), /已添加组织，接下来绑定对话 API Key/);
  assert.equal(byAria(tree, "对话 API Key", "input").length, 1, "空组织自动展开第一把 Key 表单");

  byAria(tree, "Key 备注", "input")[0].props.onChange({ target: { value: "日常" } });
  tree = app.render();
  byAria(tree, "对话 API Key", "input")[0].props.onChange({ target: { value: "sk-test-first-12345678" } });
  tree = app.render();
  nodes(tree, (node) => node.type === "form")[0].props.onSubmit({ preventDefault() {} });
  tree = await app.settle();
  assert.deepEqual(backend.names(), ["state", "addAccount", "addKey", "activateKey"]);
  assert.match(textOf(tree), /已绑定并设为当前生效的对话 API Key/);
  assert.doesNotMatch(textOf(tree), /sk-test-first-12345678/);
  const radios = nodes(tree, (node) => node.type === "input" && node.props.type === "radio");
  assert.equal(radios.length, 1);
  assert.equal(radios[0].props.checked, true);
  assert.equal(byAria(tree, "对话 API Key", "input").length, 0, "绑定成功后清空并收起 Key 表单");
  app.unmount();
});

test("两把 Key 用单选切换；非当前 Key 删除需在行内二次确认", async () => {
  const accounts = [{ id: "acct-a", label: "团队 A", adminKeyConfigured: false, adminKeyMasked: null }];
  let current = makeState({
    accounts,
    keys: [
      { id: "key-a", accountId: "acct-a", label: "主力", last4: "AAAA", active: true },
      { id: "key-b", accountId: "acct-a", label: "备用", last4: "BBBB", active: false },
    ],
  });
  const backend = makeBackend(current, {
    state: () => current,
    activateKey(payload) {
      current = makeState({ accounts, keys: current.keys.map((key) => ({ ...key, active: key.id === payload.keyId })) });
      return current;
    },
    removeKey(payload) {
      current = makeState({ accounts, keys: current.keys.filter((key) => key.id !== payload.keyId) });
      return current;
    },
  });
  const app = createHarness(backend.fetch);
  let tree = app.render();
  tree = await app.settle();
  let radios = nodes(tree, (node) => node.type === "input" && node.props.type === "radio");
  assert.deepEqual(radios.map((radio) => radio.props.checked), [true, false]);
  radios[1].props.onChange();
  tree = await app.settle();
  assert.deepEqual(backend.names(), ["state", "activateKey"]);
  assert.match(textOf(tree), /已切换生效 Key：备用/);
  radios = nodes(tree, (node) => node.type === "input" && node.props.type === "radio");
  assert.deepEqual(radios.map((radio) => radio.props.checked), [false, true]);

  let keyRows = byClass(tree, "xok-key");
  assert.equal(keyRows.length, 2);
  const deleteButtons = nodes(keyRows[0], (node) => node.type === "button");
  assert.equal(textOf(deleteButtons[0]).trim(), "删除");
  deleteButtons[0].props.onClick();
  tree = app.render();
  assert.deepEqual(backend.names(), ["state", "activateKey"], "第一次点击只展开确认，不发删除请求");
  const confirmGroup = nodes(tree, (node) => node.props.role === "group" && /删除这把对话 Key/.test(node.props["aria-label"] || ""))[0];
  assert.ok(confirmGroup, "应显示行内删除确认");
  assert.match(textOf(confirmGroup), /主力/);
  const confirmButton = nodes(confirmGroup, (node) => node.type === "button" && textOf(node).trim() === "删除")[0];
  confirmButton.props.onClick();
  tree = await app.settle();
  assert.deepEqual(backend.names(), ["state", "activateKey", "removeKey"]);
  assert.equal(backend.calls.at(-1).payload.keyId, "key-a");
  keyRows = byClass(tree, "xok-key");
  assert.equal(keyRows.length, 1);
  assert.equal(nodes(keyRows[0], (node) => node.type === "button")[0].props.disabled, true, "当前生效 Key 不能直接删除");
  assert.equal(byAria(tree, "设为当前生效：备用", "input").length, 1);
  app.unmount();
});

test("重命名组织和删除空组织走同一页管理；删除前确认", async () => {
  let current = makeState({ accounts: [{ id: "acct-a", label: "旧名称", adminKeyConfigured: false, adminKeyMasked: null }] });
  const backend = makeBackend(current, {
    state: () => current,
    renameAccount(payload) {
      assert.equal(payload.accountId, "acct-a");
      assert.equal(payload.label, "新名称");
      current = makeState({ accounts: [{ id: "acct-a", label: "新名称", adminKeyConfigured: false, adminKeyMasked: null }] });
      return current;
    },
    removeAccount(payload) {
      assert.equal(payload.accountId, "acct-a");
      current = makeState();
      return current;
    },
  });
  const app = createHarness(backend.fetch);
  let tree = app.render();
  tree = await app.settle();
  assert.ok(byText(tree, "旧名称", "button").length > 0, "组织以页签呈现");
  button(tree, "重命名").props.onClick();
  tree = app.render();
  const nameInput = byAria(tree, "组织", "input")[0];
  assert.equal(nameInput.props.value, "旧名称");
  nameInput.props.onChange({ target: { value: "新名称" } });
  tree = app.render();
  nodes(tree, (node) => node.type === "form")[0].props.onSubmit({ preventDefault() {} });
  tree = await app.settle();
  assert.deepEqual(backend.names(), ["state", "renameAccount"]);
  assert.match(textOf(tree), /已修改组织名称/);
  assert.ok(byText(tree, "新名称", "button").length > 0);

  button(tree, "删除组织").props.onClick();
  tree = app.render();
  assert.deepEqual(backend.names(), ["state", "renameAccount"], "删除前不自动提交");
  const group = nodes(tree, (node) => node.props.role === "group" && /删除组织/.test(node.props["aria-label"] || ""))[0];
  assert.ok(group);
  nodes(group, (node) => node.type === "button" && textOf(node).trim() === "删除")[0].props.onClick();
  tree = await app.settle();
  assert.deepEqual(backend.names(), ["state", "renameAccount", "removeAccount"]);
  assert.match(textOf(tree), /已删除组织/);
  assert.match(textOf(tree), /按组织管理多把 Key/);
  app.unmount();
});

test("绑定 Admin key 后立即读取用量；刷新被限流时保留旧数字并在用量区显示原因", async () => {
  const accounts = [{ id: "acct-a", label: "主力组织", adminKeyConfigured: false, adminKeyMasked: null }];
  let current = makeState({
    accounts,
    keys: [{ id: "key-a", accountId: "acct-a", label: "日常", last4: "AAAA", active: true }],
  });
  let billingCount = 0;
  const backend = makeBackend(current, {
    state: () => current,
    setAdminKey(payload) {
      assert.equal(payload.accountId, "acct-a");
      assert.equal(payload.key, "sk-admin-secret-9876");
      current = makeState({
        accounts: [{ id: "acct-a", label: "主力组织", adminKeyConfigured: true, adminKeyMasked: "••••••9876" }],
        keys: current.keys,
      });
      return current;
    },
    billing(payload) {
      assert.equal(payload.accountId, "acct-a");
      billingCount++;
      assert.equal(payload.refresh, true);
      if (billingCount === 1) {
        return {
          available: true,
          totalCost: 12.5,
          currency: "usd",
          inputTokens: 1000,
          outputTokens: 500,
          requests: 8,
          fetchedAt: "2026-12-18T02:00:00.000Z",
          rows: [{ storedKeyId: "key-a", label: "日常", match: "matched", cost: 12.5, inputTokens: 1000, outputTokens: 500, spendLimit: null, lastUsedAt: 1797559200 }],
        };
      }
      return { available: false, error: { code: "rate_limited", message: "Too many requests" } };
    },
  });
  const app = createHarness(backend.fetch);
  let tree = app.render();
  tree = await app.settle();
  assert.match(textOf(tree), /只读该组织本月的费用/);
  button(tree, "绑定 Admin key").props.onClick();
  tree = app.render();
  byAria(tree, "Admin key", "input")[0].props.onChange({ target: { value: "sk-admin-secret-9876" } });
  tree = app.render();
  nodes(tree, (node) => node.type === "form")[0].props.onSubmit({ preventDefault() {} });
  tree = await app.settle();
  assert.deepEqual(backend.names(), ["state", "setAdminKey", "billing"]);
  assert.equal(backend.calls[2].payload.refresh, true);
  assert.match(textOf(tree), /已绑定 Admin key/);
  assert.doesNotMatch(textOf(tree), /sk-admin-secret-9876/);
  assert.deepEqual(byClass(tree, "xok-metricValue").map((node) => textOf(node)), ["$12.50", "1,500", "8"]);
  assert.match(textOf(tree), /本月费用/);
  const details = nodes(tree, (node) => node.type === "details")[0];
  assert.ok(details, "明细默认折叠但仍可展开");
  assert.equal(details.props.open, undefined);
  assert.match(textOf(details), /Key 明细（1）/);
  assert.match(textOf(details), /日常/);

  button(tree, "刷新用量").props.onClick();
  tree = await app.settle();
  assert.equal(billingCount, 2);
  assert.match(textOf(tree), /OpenAI 管理接口暂时限流/);
  assert.match(textOf(tree), /Too many requests/);
  assert.deepEqual(byClass(tree, "xok-metricValue").map((node) => textOf(node)), ["$12.50", "1,500", "8"], "限流后不能把旧用量清零");
  app.unmount();
});

test("恢复原 Key 与清除 Admin key 都先确认再调用 Host", async () => {
  const accounts = [{ id: "acct-a", label: "主力组织", adminKeyConfigured: true, adminKeyMasked: "••••••9876" }];
  const keys = [{ id: "key-a", accountId: "acct-a", label: "日常", last4: "AAAA", active: true }];
  let current = makeState({ accounts, keys, original: { configured: true, masked: "••••••OLD1" } });
  const backend = makeBackend(current, {
    state: () => current,
    billing: () => ({ available: true, totalCost: 0, currency: "usd", inputTokens: 0, outputTokens: 0, requests: 0, rows: [], fetchedAt: "2026-12-18T02:00:00.000Z" }),
    restoreOriginal() {
      current = makeState({ accounts, keys, original: null });
      return current;
    },
    clearAdminKey(payload) {
      assert.equal(payload.accountId, "acct-a");
      current = makeState({ accounts: [{ id: "acct-a", label: "主力组织", adminKeyConfigured: false, adminKeyMasked: null }], keys });
      return current;
    },
  });
  const app = createHarness(backend.fetch);
  let tree = app.render();
  tree = await app.settle();
  button(tree, "恢复原 Key").props.onClick();
  tree = app.render();
  assert.deepEqual(backend.names(), ["state", "billing"], "恢复前不自动提交");
  let group = nodes(tree, (node) => node.props.role === "group" && /恢复接入前的原 Key/.test(node.props["aria-label"] || ""))[0];
  assert.ok(group);
  nodes(group, (node) => node.type === "button" && textOf(node).trim() === "恢复原 Key")[0].props.onClick();
  tree = await app.settle();
  assert.deepEqual(backend.names(), ["state", "billing", "restoreOriginal"]);
  assert.match(textOf(tree), /已恢复接入前的原 Key/);
  assert.equal(byText(tree, "恢复原 Key", "button").length, 0, "恢复后不再提供同一个入口");

  button(tree, "清除").props.onClick();
  tree = app.render();
  assert.deepEqual(backend.names(), ["state", "billing", "restoreOriginal"], "清除前不自动提交");
  group = nodes(tree, (node) => node.props.role === "group" && /清除该组织的 Admin key/.test(node.props["aria-label"] || ""))[0];
  assert.ok(group);
  nodes(group, (node) => node.type === "button" && textOf(node).trim() === "清除 Admin key")[0].props.onClick();
  tree = await app.settle();
  assert.deepEqual(backend.names(), ["state", "billing", "restoreOriginal", "clearAdminKey"]);
  assert.match(textOf(tree), /已清除 Admin key，账单不再查询/);
  assert.equal(byText(tree, "清除", "button").length, 0);
  assert.ok(button(tree, "绑定 Admin key"));
  app.unmount();
});
