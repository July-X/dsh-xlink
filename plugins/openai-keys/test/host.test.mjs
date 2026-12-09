import assert from "node:assert/strict";
import test from "node:test";

import { createFetchHandler, createHandlers } from "../host/index.js";

function makeCredentials() {
  const refs = new Map();
  const records = new Map();
  return {
    refs,
    records,
    async readRecord(key) {
      return records.get(key);
    },
    async modifyRecord(key, mutate) {
      const next = mutate(records.get(key));
      if (next !== undefined) records.set(key, next);
      return records.get(key);
    },
    async describe(ref) {
      const value = refs.get(ref);
      return {
        configured: value !== undefined,
        writable: true,
        source: "file",
        ...(value === undefined ? {} : { masked: "••••••" + value.slice(-4) }),
      };
    },
    async resolve(ref) {
      return refs.has(ref) ? { value: refs.get(ref), source: "file" } : undefined;
    },
    async set(ref, value) {
      refs.set(ref, value);
    },
  };
}

function makeCtx() {
  const credentials = makeCredentials();
  return {
    credentials,
    connection: { fetch: { register() { return () => {}; } } },
  };
}

test("activateKey writes the selected key and preserves the original value", async () => {
  const ctx = makeCtx();
  const handlers = createHandlers(ctx);
  ctx.credentials.refs.set("OPENAI_API_KEY", "sk-old-original-0000");
  const addedAccount = await handlers.addAccount({ label: "Personal" });
  const addedKey = await handlers.addKey({
    accountId: addedAccount.accountId,
    label: "main",
    key: "sk-new-selected-1111",
  });

  const state = await handlers.activateKey({ keyId: addedKey.keyId });
  assert.equal(ctx.credentials.refs.get("OPENAI_API_KEY"), "sk-new-selected-1111");
  assert.equal(state.activeKeyId, addedKey.keyId);
  assert.equal(state.original.masked, "••••••0000");
  assert.equal(JSON.stringify(state).includes("sk-new-selected-1111"), false);

  const restored = await handlers.restoreOriginal({});
  assert.equal(ctx.credentials.refs.get("OPENAI_API_KEY"), "sk-old-original-0000");
  assert.equal(restored.activeKeyId, null);
  assert.equal(restored.original, null);
});

test("active key cannot be removed and a non-empty account cannot be removed", async () => {
  const ctx = makeCtx();
  const handlers = createHandlers(ctx);
  const addedAccount = await handlers.addAccount({ label: "Team" });
  const addedKey = await handlers.addKey({
    accountId: addedAccount.accountId,
    label: "main",
    key: "sk-team-selected-2222",
  });
  await handlers.activateKey({ keyId: addedKey.keyId });
  await assert.rejects(handlers.removeKey({ keyId: addedKey.keyId }), { code: "active_key" });
  await assert.rejects(handlers.removeAccount({ accountId: addedAccount.accountId }), { code: "account_not_empty" });
});

test("changing the target reference clears active and original", async () => {
  const ctx = makeCtx();
  const handlers = createHandlers(ctx);
  ctx.credentials.refs.set("OPENAI_API_KEY", "sk-old-original-3333");
  const account = await handlers.addAccount({ label: "A" });
  const key = await handlers.addKey({ accountId: account.accountId, label: "k", key: "sk-new-4444" });
  await handlers.activateKey({ keyId: key.keyId });
  const state = await handlers.setTargetRef({ ref: "OPENAI_OTHER_KEY" });
  assert.equal(state.targetRef, "OPENAI_OTHER_KEY");
  assert.equal(state.activeKeyId, null);
  assert.equal(state.original, null);
});

test("billing stays blank without an Admin key", async () => {
  const ctx = makeCtx();
  const handlers = createHandlers(ctx);
  const account = await handlers.addAccount({ label: "No admin" });
  const result = await handlers.billing({ accountId: account.accountId });
  assert.deepEqual(result, { available: false, reason: "no_admin_key" });
});

test("RPC state response is masked and unknown methods fail cleanly", async () => {
  const ctx = makeCtx();
  const handlers = createHandlers(ctx);
  const account = await handlers.addAccount({ label: "RPC" });
  await handlers.addKey({ accountId: account.accountId, label: "main", key: "sk-rpc-secret-5555" });
  const handler = createFetchHandler(ctx);
  const stateResponse = await handler(new Request("http://localhost/api/xlink-openai-keys", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ type: "client-request", rpcId: "r1", method: "state", payload: {} }),
  }));
  assert.equal(stateResponse.status, 200);
  const stateBody = await stateResponse.json();
  assert.equal(stateBody.result.ok, true);
  assert.equal(stateBody.result.value.keys[0].last4, "5555");
  assert.equal(JSON.stringify(stateBody).includes("sk-rpc-secret-5555"), false);

  const unknownResponse = await handler(new Request("http://localhost/api/xlink-openai-keys", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ type: "client-request", rpcId: "r2", method: "nope", payload: {} }),
  }));
  const unknownBody = await unknownResponse.json();
  assert.equal(unknownBody.result.ok, false);
  assert.equal(unknownBody.result.error.code, "unknown_method");

  const badResponse = await handler(new Request("http://localhost/api/xlink-openai-keys", {
    method: "POST",
    body: "not json",
  }));
  assert.equal(badResponse.status, 400);
});
