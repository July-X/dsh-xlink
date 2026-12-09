import assert from "node:assert/strict";
import { setImmediate } from "node:timers/promises";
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

test("organization starts overlap without bypassing spacing, quotas or cooldown", async (t) => {
  t.mock.timers.enable({ apis: ["Date", "setTimeout"], now: new Date("2026-03-31T23:00:00Z") });
  const handlers = createHandlers(makeCtx());
  const accounts = [];
  for (const label of ["slow", "fast", "third", "fourth", "fifth"]) {
    const { accountId } = await handlers.addAccount({ label });
    await handlers.setAdminKey({ accountId, key: `sk-admin-test-${label}` });
    accounts.push(accountId);
  }
  const [slow, fast, third, fourth, fifth] = accounts;
  const calls = [];
  let releaseSlow;
  const slowResponse = new Promise((resolve) => { releaseSlow = resolve; });
  let rateLimited = false;
  t.mock.method(globalThis, "fetch", async (url, options) => {
    const label = options.headers.authorization.slice("Bearer sk-admin-test-".length);
    if (url.includes("/costs?")) calls.push(label);
    if (label === "slow") await slowResponse;
    if (rateLimited && label === "fast") {
      return Response.json({ error: { message: "rate limited" } }, { status: 429, headers: { "retry-after": "60" } });
    }
    return Response.json({ data: url.includes("/costs?") ? [{ results: [{ amount: { value: 5, currency: "usd" } }] }] : [] });
  });
  const bill = (accountId) => handlers.billing({ accountId });
  const snapshots = async () => (await handlers.state({ billingSnapshots: true })).billingSnapshots;
  async function tick(ms) {
    t.mock.timers.tick(ms);
    await setImmediate();
  }
  const first = bill(slow);
  const duplicate = bill(slow);
  const second = bill(fast);
  const pendingThird = bill(third);
  const pendingFourth = bill(fourth);
  const pendingFifth = bill(fifth);
  await setImmediate();
  assert.deepEqual(calls, ["slow"]);
  await tick(1499);
  assert.deepEqual(calls, ["slow"]);
  await tick(1);
  assert.equal((await second).totalCost, 5);
  assert.deepEqual(calls, ["slow", "fast"]);
  assert.equal((await snapshots())[fast].stale, false);
  assert.equal((await snapshots())[slow], undefined);
  await tick(1500);
  await tick(1500);
  await Promise.all([pendingThird, pendingFourth]);
  await tick(1500);
  assert.equal((await pendingFifth).error.code, "local_rate_limited");
  assert.deepEqual(calls, ["slow", "fast", "third", "fourth"]);

  // Clearing a credential while its old request is running cannot refill the cache.
  await handlers.clearAdminKey({ accountId: slow });
  releaseSlow();
  assert.equal((await first).available, false);
  assert.equal((await duplicate).available, false);
  assert.equal((await snapshots())[slow], undefined);

  await tick(5 * 60_000);
  assert.equal((await snapshots())[fast].stale, true);
  rateLimited = true;
  const providerLimited = bill(fast);
  const queuedBefore429 = bill(fifth);
  assert.equal((await providerLimited).error.code, "rate_limited");
  await tick(1500);
  assert.equal((await queuedBefore429).error.code, "rate_limited");
  assert.deepEqual(calls, ["slow", "fast", "third", "fourth", "fast"]);
  const saved = (await snapshots())[fast];
  assert.equal(saved.totalCost, 5);
  assert.equal(saved.stale, true);
  await tick(60 * 60_000);
  assert.deepEqual(await snapshots(), {});
});
