import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const source = readFileSync(new URL("../client/client.js", import.meta.url), "utf8");

function loadRegistration() {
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
    fetch: async () => {
      throw new Error("fetch must not run during registration");
    },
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
