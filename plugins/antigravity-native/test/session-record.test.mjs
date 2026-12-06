import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { after, test } from "node:test";
import { loadAppendPluginRecord } from "../host/session-record.js";

const store = "@deepseek-ai/dsh-session-store";
const session = "@deepseek-ai/dsh-session";
const record = () => {};

test("优先使用 dsh-session-store 的 appendPluginRecord", async () => {
  const loaded = [];
  const append = await loadAppendPluginRecord(async (specifier) => {
    loaded.push(specifier);
    return { appendPluginRecord: record };
  });
  assert.equal(append, record);
  assert.deepEqual(loaded, [store], "新布局命中后不该再加载旧包");
});

test("dsh-session-store 缺包时回退 dsh-session", async () => {
  const loaded = [];
  const append = await loadAppendPluginRecord(async (specifier) => {
    loaded.push(specifier);
    if (specifier === store) throw new Error("Cannot find module '@deepseek-ai/dsh-session-store'");
    return { appendPluginRecord: record };
  });
  assert.equal(append, record);
  assert.deepEqual(loaded, [store, session]);
});

test("dsh-session-store 存在但不导出 appendPluginRecord 时回退 dsh-session", async () => {
  const loaded = [];
  const append = await loadAppendPluginRecord(async (specifier) => {
    loaded.push(specifier);
    return specifier === store ? { storeOnly: true } : { appendPluginRecord: record };
  });
  assert.equal(append, record);
  assert.deepEqual(loaded, [store, session]);
});

test("两个包都不可用时点名两个包与原因", async () => {
  await assert.rejects(
    loadAppendPluginRecord(async (specifier) => {
      if (specifier === store) throw new Error("Cannot find module");
      return { sessionOnly: true };
    }),
    (error) => {
      for (const needle of [store, session, "appendPluginRecord"]) {
        assert.match(error.message, new RegExp(needle, "u"));
      }
      return true;
    },
  );
});

// 真机布局：动态 import 的解析结果来自物化目录里的 peer 链接，不是注入的
// 假模块。alpha.3 只有 dsh-session，alpha.4 的 dsh-session 不再导出。
const host = new URL("../host/index.js", import.meta.url);
let layout = "alpha3";
const mocked = new Map([
  [
    "@deepseek-ai/dsh-llm",
    "export class LlmAdapter {} export class LlmError extends Error {}",
  ],
]);
const hook = registerHooks({
  resolve(specifier, context, next) {
    if (mocked.has(specifier)) {
      return {
        url: `data:text/javascript,${encodeURIComponent(mocked.get(specifier))}`,
        shortCircuit: true,
      };
    }
    if (specifier === store) {
      if (layout === "alpha4") {
        return {
          url: `data:text/javascript,${encodeURIComponent("export const appendPluginRecord = () => {};")}`,
          shortCircuit: true,
        };
      }
      return next(specifier, context);
    }
    if (specifier === session) {
      const source = layout === "alpha3"
        ? "export const appendPluginRecord = () => {};"
        : "export const sessionTypes = {};";
      return {
        url: `data:text/javascript,${encodeURIComponent(source)}`,
        shortCircuit: true,
      };
    }
    return next(specifier, context);
  },
});
after(() => hook.deregister());

test("host 在 alpha.3 布局（appendPluginRecord 在 dsh-session）加载", async () => {
  layout = "alpha3";
  const module = await import(`${host.href}?kernel-layout=alpha3`);
  assert.equal(module.name, "xlink-antigravity-native");
});

test("host 在 alpha.4 布局（appendPluginRecord 在 dsh-session-store）加载", async () => {
  layout = "alpha4";
  const module = await import(`${host.href}?kernel-layout=alpha4`);
  assert.equal(module.name, "xlink-antigravity-native");
});
