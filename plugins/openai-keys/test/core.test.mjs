import assert from "node:assert/strict";
import test from "node:test";

import {
  buildBilling,
  maskKey,
  matchProjectKeys,
  monthRange,
  normalizeState,
  parseCosts,
  parseUsage,
  publicState,
  validateRef,
  validateSecret,
} from "../host/core.js";

test("publicState never exposes stored secrets", () => {
  const state = normalizeState({
    targetRef: "OPENAI_API_KEY",
    accounts: [{ id: "a", label: "A", adminKey: "sk-admin-secret-9999" }],
    keys: [{
      id: "k",
      accountId: "a",
      label: "main",
      secret: "sk-proj-secret-abcd",
      last4: "abcd",
      addedAt: "2026-12-09T00:00:00.000Z",
    }],
    activeKeyId: "k",
    original: { key: "sk-old-secret-wxyz", ref: "OPENAI_API_KEY", savedAt: "2026-12-09T00:00:00.000Z" },
  });
  const view = publicState(state, { ref: "OPENAI_API_KEY", configured: true, writable: true, source: "file", masked: "sk-...abcd" });
  const text = JSON.stringify(view);
  assert.equal(text.includes("sk-proj-secret-abcd"), false);
  assert.equal(text.includes("sk-admin-secret-9999"), false);
  assert.equal(text.includes("sk-old-secret-wxyz"), false);
  assert.equal(view.keys[0].last4, "abcd");
  assert.equal(view.accounts[0].adminKeyMasked, "••••••9999");
  assert.equal(view.original.masked, "••••••wxyz");
});

test("normalizeState drops keys with an unknown account", () => {
  const state = normalizeState({
    accounts: [{ id: "a", label: "A" }],
    keys: [
      { id: "good", accountId: "a", label: "ok", secret: "sk-ok-1234", last4: "1234" },
      { id: "bad", accountId: "missing", label: "bad", secret: "sk-bad-5678", last4: "5678" },
    ],
    activeKeyId: "good",
  });
  assert.deepEqual(state.keys.map((key) => key.id), ["good"]);
  assert.equal(state.activeKeyId, "good");
});

test("validation rejects header-breaking secrets and bad references", () => {
  assert.throws(() => validateSecret("short"), { code: "invalid_key" });
  assert.throws(() => validateSecret("sk-ok\r\nX-Injected: 1"), { code: "invalid_key" });
  assert.throws(() => validateRef("not a ref"), { code: "invalid_ref" });
  assert.equal(validateRef("OPENAI_API_KEY"), "OPENAI_API_KEY");
});

test("maskKey keeps only the final four code points", () => {
  assert.equal(maskKey("sk-1234567890abcd"), "••••••abcd");
  assert.equal(maskKey("short"), "••••••••");
});

test("monthRange uses UTC month boundaries", () => {
  const range = monthRange(new Date("2026-12-09T12:00:00.000Z"));
  assert.equal(range.month, "2026-12");
  assert.equal(range.startTime, Date.UTC(2026, 11, 1) / 1000);
  assert.equal(range.endTime, Date.UTC(2027, 0, 1) / 1000);
});

test("parseCosts sums buckets and groups by api_key_id", () => {
  const parsed = parseCosts({
    data: [
      { results: [{ amount: { value: 1.5, currency: "usd" }, api_key_id: "key_a" }] },
      { results: [{ amount: { value: 2, currency: "usd" }, api_key_id: "key_a" }, { amount: { value: 3, currency: "usd" }, api_key_id: "key_b" }] },
    ],
  });
  assert.equal(parsed.total, 6.5);
  assert.equal(parsed.byKey.get("key_a"), 3.5);
  assert.equal(parsed.byKey.get("key_b"), 3);
  assert.equal(parsed.currency, "usd");
});

test("parseUsage sums tokens and requests per key", () => {
  const parsed = parseUsage({
    data: [{
      results: [
        { api_key_id: "key_a", input_tokens: 10, output_tokens: 2, num_model_requests: 1 },
        { api_key_id: "key_a", input_tokens: 5, output_tokens: 3, num_model_requests: 1 },
      ],
    }],
  });
  assert.equal(parsed.inputTokens, 15);
  assert.equal(parsed.outputTokens, 5);
  assert.equal(parsed.requests, 2);
  assert.equal(parsed.byKey.get("key_a").inputTokens, 15);
});

test("matching by redacted suffix refuses to guess duplicates", () => {
  const stored = [
    { id: "k1", accountId: "a", label: "one", last4: "abcd" },
    { id: "k2", accountId: "a", label: "two", last4: "wxyz" },
  ];
  const projectKeys = [
    { id: "p1", redacted_value: "sk-...abcd", name: "one" },
    { id: "p2", redacted_value: "sk-...wxyz", name: "two-a" },
    { id: "p3", redacted_value: "sk-...wxyz", name: "two-b" },
  ];
  const matched = matchProjectKeys(stored, projectKeys);
  assert.equal(matched.get("k1").match, "matched");
  assert.equal(matched.get("k2").match, "ambiguous");
  assert.equal(matched.get("k2").apiKeyId, null);
});

test("buildBilling keeps zero-usage and unmatched stored keys visible", () => {
  const billing = buildBilling({
    costs: { total: 3, byKey: new Map([["p1", 3]]), currency: "usd" },
    usage: { inputTokens: 0, outputTokens: 0, requests: 0, byKey: new Map() },
    storedKeys: [
      { id: "k1", accountId: "a", label: "one", last4: "abcd" },
      { id: "k2", accountId: "a", label: "two", last4: "none" },
    ],
    projectKeys: [{ id: "p1", redacted_value: "sk-...abcd", name: "one" }],
  });
  assert.equal(billing.totalCost, 3);
  assert.equal(billing.rows.find((row) => row.storedKeyId === "k1").cost, 3);
  assert.ok(billing.rows.some((row) => row.storedKeyId === "k2" && row.match === "unmatched"));
});
