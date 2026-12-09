import assert from "node:assert/strict";
import test from "node:test";

import { fetchBilling } from "../host/openai.js";

function json(body, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function fakeOpenAI({ status = 200 } = {}) {
  const calls = [];
  async function fetchImpl(url, init) {
    calls.push({ url, auth: init.headers.authorization });
    if (status !== 200) {
      return json({ error: { message: "denied" } }, status);
    }
    if (url.includes("/organization/costs")) {
      return json({
        data: [{ results: [{ amount: { value: 1.25, currency: "usd" }, api_key_id: "key_1" }] }],
        has_more: false,
      });
    }
    if (url.includes("/organization/usage/completions")) {
      return json({
        data: [{ results: [{ api_key_id: "key_1", input_tokens: 100, output_tokens: 20, num_model_requests: 2 }] }],
        has_more: false,
      });
    }
    if (url.includes("/organization/projects/")) {
      return json({
        data: [{
          id: "key_1",
          redacted_value: "sk-proj-...abcd",
          name: "main",
          spend_limit: { amount: 10, currency: "usd" },
          last_used_at: 1_800_000_000,
        }],
        has_more: false,
      });
    }
    if (url.includes("/organization/projects")) {
      return json({ data: [{ id: "proj_1" }], has_more: false });
    }
    return json({ data: [], has_more: false });
  }
  return { fetchImpl, calls };
}

test("fetchBilling uses the account's Admin key and merges per-key rows", async () => {
  const { fetchImpl, calls } = fakeOpenAI();
  const storedKeys = [{ id: "k1", accountId: "a", label: "main", last4: "abcd" }];
  const result = await fetchBilling({
    adminKey: "admin-A-secret",
    storedKeys,
    fetchImpl,
    now: new Date("2026-12-09T00:00:00.000Z"),
  });
  assert.equal(result.month, "2026-12");
  assert.equal(result.totalCost, 1.25);
  assert.equal(result.inputTokens, 100);
  assert.equal(result.outputTokens, 20);
  assert.equal(result.requests, 2);
  assert.equal(result.rows[0].storedKeyId, "k1");
  assert.equal(result.rows[0].spendLimit.amount, 10);
  assert.equal(calls.length > 0, true);
  assert.equal(calls.every((call) => call.auth === "Bearer admin-A-secret"), true);
  assert.equal(JSON.stringify(result).includes("admin-A-secret"), false);
});

test("fetchBilling surfaces a 403 as admin_key_invalid", async () => {
  const { fetchImpl } = fakeOpenAI({ status: 403 });
  await assert.rejects(
    fetchBilling({ adminKey: "bad-admin", storedKeys: [], fetchImpl }),
    { code: "admin_key_invalid" },
  );
});

test("two organizations never share the Admin key header", async () => {
  const first = fakeOpenAI();
  const second = fakeOpenAI();
  await fetchBilling({ adminKey: "admin-A", storedKeys: [], fetchImpl: first.fetchImpl });
  await fetchBilling({ adminKey: "admin-B", storedKeys: [], fetchImpl: second.fetchImpl });
  assert.equal(first.calls.every((call) => call.auth === "Bearer admin-A"), true);
  assert.equal(second.calls.every((call) => call.auth === "Bearer admin-B"), true);
});
