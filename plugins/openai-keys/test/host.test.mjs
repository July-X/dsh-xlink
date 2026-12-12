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

test("renameAccount persists only the organization label", async () => {
  const ctx = makeCtx();
  const handlers = createHandlers(ctx);
  const { accountId } = await handlers.addAccount({ label: "Team" });
  const { keyId } = await handlers.addKey({ accountId, key: "sk-team-selected-2222" });
  await handlers.setAdminKey({ accountId, key: "sk-admin-team-3333" });
  await handlers.activateKey({ keyId });
  const before = await handlers.state();

  await assert.rejects(handlers.renameAccount({ accountId, label: "  " }), { code: "invalid_label" });
  await assert.rejects(handlers.renameAccount({ accountId, label: {} }), { code: "invalid_label" });
  await assert.rejects(handlers.renameAccount({ accountId: "missing", label: "新名称" }), { code: "account_not_found" });
  assert.deepEqual(await handlers.state(), before);

  before.accounts[0].label = "新名称";
  assert.deepEqual(await handlers.renameAccount({ accountId, label: "  新名称  " }), before);
  assert.deepEqual(await createHandlers(ctx).state(), before);
  assert.equal(ctx.credentials.refs.get("OPENAI_API_KEY"), "sk-team-selected-2222");
});

test("a Models-page credential change allows selecting the previously active key again", async () => {
  const ctx = makeCtx();
  const handlers = createHandlers(ctx);
  const account = await handlers.addAccount({ label: "A" });
  const key = await handlers.addKey({ accountId: account.accountId, key: "sk-selected-4444" });
  await handlers.activateKey({ keyId: key.keyId });
  await ctx.credentials.set("OPENAI_API_KEY", "sk-from-models-4444");
  assert.equal((await handlers.state()).keys[0].active, false);
  const reapplied = await handlers.activateKey({ keyId: key.keyId });
  assert.equal(reapplied.keys[0].active, true);
  assert.equal(ctx.credentials.refs.get("OPENAI_API_KEY"), "sk-selected-4444");
});

test("legacy keys can switch only the fixed ref and keep the old backup private", async () => {
  const ctx = makeCtx();
  const handlers = createHandlers(ctx);
  const oldRef = "OPENAI_OTHER_KEY";
  const fixedRef = "OPENAI_API_KEY";
  const recordKey = "xlink-openai-keys/state";
  const oldBackup = { ref: oldRef, key: "legacy", savedAt: null };
  ctx.credentials.refs.set(oldRef, "sk-legacy-selected-4444");
  ctx.credentials.refs.set(fixedRef, "sk-fixed-original-3333");
  ctx.credentials.records.set(recordKey, { kind: "grant", payload: {
    targetRef: oldRef,
    activeKeyId: "k",
    accounts: [{ id: "a", label: "A" }],
    keys: [{ id: "k", accountId: "a", label: "K", secret: "sk-legacy-selected-4444" }],
    original: oldBackup,
  } });
  const state = await handlers.state();
  assert.equal(state.targetRef, fixedRef);
  assert.equal(state.target.ref, fixedRef);
  assert.equal(state.activeKeyId, null);
  assert.equal(state.original, null);
  assert.equal(state.keys[0].id, "k");
  assert.equal(state.legacyOriginal, undefined);
  assert.equal(ctx.credentials.records.get(recordKey).payload.targetRef, oldRef);
  await assert.rejects(handlers.restoreOriginal({}), { code: "no_original" });

  const switched = await handlers.activateKey({ keyId: "k", ref: oldRef });
  assert.equal(switched.activeKeyId, "k");
  assert.equal(ctx.credentials.refs.get(fixedRef), "sk-legacy-selected-4444");
  await handlers.restoreOriginal({});
  assert.equal(ctx.credentials.refs.get(fixedRef), "sk-fixed-original-3333");
  assert.equal(ctx.credentials.refs.get(oldRef), "sk-legacy-selected-4444");
  assert.deepEqual(ctx.credentials.records.get(recordKey).payload.legacyOriginal, oldBackup);
});

test("restore refuses to overwrite a key saved in Models and the old key can be removed", async () => {
  const ctx = makeCtx();
  const handlers = createHandlers(ctx);
  const ref = "OPENAI_API_KEY";
  await ctx.credentials.set(ref, "sk-original-1111");
  const { accountId } = await handlers.addAccount({ label: "Team" });
  const { keyId } = await handlers.addKey({ accountId, key: "sk-managed-2222" });
  await handlers.activateKey({ keyId });

  const current = "sk-models-3333";
  await ctx.credentials.set(ref, current);
  await assert.rejects(handlers.restoreOriginal({}), { code: "credential_changed" });
  assert.equal(ctx.credentials.refs.get(ref), current);
  assert.equal((await handlers.state()).original, null);
  assert.deepEqual((await handlers.removeKey({ keyId })).keys, []);
  assert.equal(ctx.credentials.refs.get(ref), current);
});

test("taking over again backs up the new Models-page key, not the prior original", async () => {
  const ctx = makeCtx();
  const handlers = createHandlers(ctx);
  const ref = "OPENAI_API_KEY";
  await ctx.credentials.set(ref, "sk-original-1111");
  const { accountId } = await handlers.addAccount({ label: "Team" });
  const { keyId } = await handlers.addKey({ accountId, key: "sk-managed-2222" });
  await handlers.activateKey({ keyId });
  await ctx.credentials.set(ref, "sk-models-3333");
  await handlers.activateKey({ keyId });
  await handlers.restoreOriginal({});
  assert.equal(ctx.credentials.refs.get(ref), "sk-models-3333");
});

test("activation leaves the original credential untouched when backup fails", async () => {
  const ctx = makeCtx();
  const handlers = createHandlers(ctx);
  ctx.credentials.refs.set("OPENAI_API_KEY", "sk-original-3333");
  const account = await handlers.addAccount({ label: "A" });
  const key = await handlers.addKey({ accountId: account.accountId, key: "sk-selected-4444" });
  ctx.credentials.modifyRecord = async () => { throw new Error("disk full"); };
  await assert.rejects(handlers.activateKey({ keyId: key.keyId }), { code: "credential_backup_failed" });
  assert.equal(ctx.credentials.refs.get("OPENAI_API_KEY"), "sk-original-3333");
  assert.equal((await handlers.state()).activeKeyId, null);
});

test("billing stays blank without an Admin key", async () => {
  const ctx = makeCtx();
  const handlers = createHandlers(ctx);
  const account = await handlers.addAccount({ label: "No admin" });
  const result = await handlers.billing({ accountId: account.accountId });
  assert.deepEqual(result, { available: false, reason: "no_admin_key" });
});

test("switching a key keeps the real reason: a read failure is not a backup failure", async () => {
  const ctx = makeCtx();
  const handlers = createHandlers(ctx);
  ctx.credentials.refs.set("OPENAI_API_KEY", "sk-original-3333");
  const account = await handlers.addAccount({ label: "A" });
  const key = await handlers.addKey({ accountId: account.accountId, key: "sk-selected-4444" });
  ctx.credentials.resolve = async () => {
    throw new Error("钥匙串锁着");
  };
  await assert.rejects(handlers.activateKey({ keyId: key.keyId }), { code: "credential_read_failed" });
  assert.equal(ctx.credentials.refs.get("OPENAI_API_KEY"), "sk-original-3333");
});

test("switching a key keeps the real reason: a changed credential is not a backup failure", async () => {
  const ctx = makeCtx();
  const handlers = createHandlers(ctx);
  ctx.credentials.refs.set("OPENAI_API_KEY", "sk-original-3333");
  const account = await handlers.addAccount({ label: "A" });
  const key = await handlers.addKey({ accountId: account.accountId, key: "sk-selected-4444" });
  // 引用还在（describe 说已配置），但当前值读出来是空的：状态变了。
  ctx.credentials.resolve = async () => ({ value: "", source: "file" });
  await assert.rejects(handlers.activateKey({ keyId: key.keyId }), { code: "missing_credential" });
  assert.equal(ctx.credentials.refs.get("OPENAI_API_KEY"), "sk-original-3333");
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
    body: JSON.stringify({ type: "client-request", rpcId: "r2", method: "setTargetRef", payload: { ref: "OTHER_KEY" } }),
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

test("organization starts overlap; rate limiting cools down only the limited organization", async (t) => {
  t.mock.timers.enable({ apis: ["Date", "setTimeout"], now: new Date("2026-03-31T23:00:00Z") });
  const handlers = createHandlers(makeCtx());
  const labels = ["slow", "fast", ...Array.from({ length: 9 }, (_, i) => `org-${i + 3}`)];
  const accounts = [];
  for (const label of labels) {
    const { accountId } = await handlers.addAccount({ label });
    await handlers.setAdminKey({ accountId, key: `sk-admin-test-${label}` });
    accounts.push(accountId);
  }
  const [slow, fast, ...queued] = accounts;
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
  const pending = queued.map(bill);
  await setImmediate();
  assert.deepEqual(calls, ["slow"]);
  await tick(1499);
  assert.deepEqual(calls, ["slow"]);
  await tick(1);
  assert.equal((await second).totalCost, 5);
  assert.deepEqual(calls, ["slow", "fast"]);
  assert.equal((await snapshots())[fast].stale, false);
  assert.equal((await snapshots())[slow], undefined);
  for (const refresh of pending.slice(0, -1)) {
    await tick(1500);
    assert.equal((await refresh).totalCost, 5);
  }
  await tick(1500);
  const { error } = await pending.at(-1);
  assert.equal(error.code, "local_rate_limited");
  assert.match(error.message, /每分钟最多 10 次组织刷新/);
  assert.equal(error.retryAfterSeconds, 45);
  assert.deepEqual(calls, labels.slice(0, 10));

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
  const queuedBefore429 = bill(queued.at(-1));
  assert.equal((await providerLimited).error.code, "rate_limited");
  // 同一个组织在冷却期内直接拿到同一条限流错误，不再发请求。
  assert.equal((await bill(fast)).error.code, "rate_limited");
  await tick(1500);
  await setImmediate();
  assert.equal((await queuedBefore429).totalCost, 5);
  assert.deepEqual(calls, [...labels.slice(0, 10), "fast", labels.at(-1)]);
  const saved = (await snapshots())[fast];
  assert.equal(saved.totalCost, 5);
  assert.equal(saved.rows.length, 1, "快照要带明细，管理弹窗才能不查询就显示上次数据");
  assert.equal(saved.stale, true);
  await tick(60 * 60_000);
  assert.deepEqual(await snapshots(), {});
});

test("replacing an Admin key clears its cooldown and ignores a late 429", async (t) => {
  t.mock.timers.enable({ apis: ["Date", "setTimeout"], now: new Date("2027-01-01T00:00:00Z") });
  const handlers = createHandlers(makeCtx());
  const { accountId } = await handlers.addAccount({ label: "Team" });
  const bind = (name) => handlers.setAdminKey({ accountId, key: `sk-admin-test-${name}` });
  const bill = () => handlers.billing({ accountId, refresh: true });
  const limited = () => Response.json({ error: { message: "rate limited" } }, {
    status: 429, headers: { "retry-after": "120" },
  });
  let release;
  const wait = new Promise((resolve) => { release = resolve; });
  const calls = [];
  t.mock.method(globalThis, "fetch", async (url, options) => {
    const name = options.headers.authorization.slice("Bearer sk-admin-test-".length);
    if (url.includes("/costs?")) calls.push(name);
    if (name === "old") await wait;
    return name === "working" ? Response.json({ data: [] }) : limited();
  });

  await bind("old");
  const old = bill();
  await setImmediate();
  assert.deepEqual(calls, ["old"]);
  await bind("limited");
  release();
  assert.equal((await old).reason, "billing_changed");
  assert.equal(
    (await old).error?.code,
    "billing_changed",
    "作废的原因要能被界面看到，否则只能显示成「还没有读取这个组织的用量」"
  );
  const replacement = bill();
  await setImmediate();
  t.mock.timers.tick(1500);
  assert.equal((await replacement).error.code, "rate_limited");
  assert.equal(
    (await replacement).available,
    false,
    "读取失败不是「读到 0 美元」：available 必须为 false，否则界面画成 0.00 美元"
  );
  assert.deepEqual(calls, ["old", "limited"]);
  await bind("limited");
  assert.equal((await bill()).error.code, "rate_limited");

  await bind("working");
  const working = bill();
  await setImmediate();
  t.mock.timers.tick(1500);
  assert.equal((await working).error, undefined);
  assert.deepEqual(calls, ["old", "limited", "working"]);
});
