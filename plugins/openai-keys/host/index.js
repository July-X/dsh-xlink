/**
 * xlink-openai-keys Host 半边。
 *
 * 三条纪律：
 * 1. 完整 Key / Admin key 只在本进程和 DSH 凭据记录里；RPC 响应只给掩码。
 * 2. 切换 Key 只写目标凭据引用，不改模型配置；下一次模型请求生效。
 * 3. 没有 Admin key 的组织不发任何账单请求；有也只读 costs/usage/项目 Key。
 */

import { randomUUID } from "node:crypto";

import {
  BILLING_TTL_MS,
  TARGET_REF,
  cleanLabel,
  fail,
  normalizeState,
  publicState,
  validateSecret,
} from "./core.js";
import { fetchBilling } from "./openai.js";

export const name = "xlink-openai-keys";
export const inject = ["credentials", "connection"];

const ROUTE_PATH = "/api/xlink-openai-keys";
const STATE_KEY = "xlink-openai-keys/state";
const METHOD_PATTERN = /^[A-Za-z0-9_$.-]+$/;

/** 账单缓存只在内存里；财务数据不落盘。 */
const billingCache = new Map();
const billingInflight = new Map();
const billingCooldown = new Map();
// 同一个进程里可能同时有管理面板与工作台设置页在查用量。所有真正发网的
// 账单查询串行化，并在两次查询之间留出间隔：每次查询本身最多 4 发
// （costs + usage + 1 个项目 + 1 页 Key），30 次/分钟的上限下 1.5s 间隔
// 仍能留出余量，也不会因为多个组织同时打开而瞬间打满。
const BILLING_GAP_MS = 1_500;
// 每次 fetchBilling 最多 6 发管理接口请求；一分钟最多起 4 次组织刷新
// （4 × 6 = 24），给 costs/usage 的分页和并发留余量。超出的在本地
// 直接返回限频错误，不再拿 OpenAI 的 429 当第一道闸。
const BILLING_MAX_FETCHES_PER_MINUTE = 4;
let billingChain = Promise.resolve();
let billingLastFinishedAt = 0;
let billingGlobalCooldown = null;
const billingStarts = [];

function delay(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function queueBilling(task) {
  const run = billingChain.then(async () => {
    const wait = Math.max(0, billingLastFinishedAt + BILLING_GAP_MS - Date.now());
    if (wait > 0) await delay(wait);
    return task();
  });
  billingChain = run.then(
    () => { billingLastFinishedAt = Date.now(); },
    () => { billingLastFinishedAt = Date.now(); },
  );
  return run;
}

function safeMessage(error) {
  return String(error?.message ?? error);
}

async function readState(ctx) {
  const record = await ctx.credentials.readRecord(STATE_KEY);
  return normalizeState(record?.kind === "grant" ? record.payload : undefined);
}

async function updateState(ctx, mutate) {
  let result;
  await ctx.credentials.modifyRecord(STATE_KEY, (record) => {
    const state = normalizeState(record?.kind === "grant" ? record.payload : undefined);
    result = mutate(state);
    return { kind: "grant", payload: state };
  });
  return result;
}

async function describeTarget(ctx) {
  try {
    const info = await ctx.credentials.describe(TARGET_REF);
    return {
      ref: TARGET_REF,
      configured: info?.configured === true,
      writable: info?.writable === true,
      source: typeof info?.source === "string" ? info.source : null,
      masked: typeof info?.masked === "string" ? info.masked : null,
    };
  } catch (error) {
    return { ref: TARGET_REF, configured: false, writable: false, source: null, masked: null, error: safeMessage(error) };
  }
}

async function stateView(ctx) {
  const state = await readState(ctx);
  const target = await describeTarget(ctx);
  // 内核「模型」页也能写凭据；上次选过的 Key 不一定仍在生效。
  const selected = state.keys.find((key) => key.id === state.activeKeyId);
  if (selected !== undefined) {
    const current = await ctx.credentials.resolve(TARGET_REF).catch(() => undefined);
    if (current?.value !== selected.secret) state.activeKeyId = null;
  }
  return publicState(state, target);
}

function findAccount(state, id) {
  const account = state.accounts.find((entry) => entry.id === id);
  if (account === undefined) throw fail("account_not_found", "组织不存在，可能已被删除");
  return account;
}

function findKey(state, id) {
  const key = state.keys.find((entry) => entry.id === id);
  if (key === undefined) throw fail("key_not_found", "Key 不存在，可能已被删除");
  return key;
}

async function writeCredential(ctx, secret) {
  try {
    await ctx.credentials.set(TARGET_REF, secret);
  } catch {
    // 底层错误可能把写入的值带进 message；这里只给稳定事实，不把值外发。
    throw fail("credential_write_failed", `写入凭据 ${TARGET_REF} 失败；请检查本地 DSH 凭据库的写入权限后重试`);
  }
}

async function addAccount(ctx, payload) {
  const label = cleanLabel(payload.label, "OpenAI organization");
  const account = { id: `acct-${randomUUID()}`, label, adminKeyAddedAt: null };
  await updateState(ctx, (state) => {
    state.accounts.push(account);
  });
  return { state: await stateView(ctx), accountId: account.id };
}

async function renameAccount(ctx, payload) {
  const label = typeof payload.label === "string" ? cleanLabel(payload.label, "") : "";
  if (label === "") throw fail("invalid_label", "请输入组织名称");
  await updateState(ctx, (state) => {
    findAccount(state, payload.accountId).label = label;
  });
  return stateView(ctx);
}

async function removeAccount(ctx, payload) {
  await updateState(ctx, (state) => {
    const account = findAccount(state, payload.accountId);
    if (state.keys.some((key) => key.accountId === account.id)) {
      throw fail("account_not_empty", "先删除或移走这个组织下的 Key");
    }
    state.accounts = state.accounts.filter((entry) => entry.id !== account.id);
  });
  billingCache.delete(payload.accountId);
  billingInflight.delete(payload.accountId);
  billingCooldown.delete(payload.accountId);
  return stateView(ctx);
}

async function addKey(ctx, payload) {
  const secret = validateSecret(payload.key);
  const keyId = `key-${randomUUID()}`;
  let label = "OpenAI key";
  await updateState(ctx, (state) => {
    findAccount(state, payload.accountId);
    if (state.keys.some((key) => key.secret === secret)) {
      throw fail("duplicate_key", "这把 Key 已经在列表里");
    }
    label = cleanLabel(payload.label, `Key ${state.keys.length + 1}`);
    state.keys.push({
      id: keyId,
      accountId: payload.accountId,
      label,
      secret,
      last4: secret.slice(-4),
      addedAt: new Date().toISOString(),
    });
  });
  billingCache.delete(payload.accountId);
  billingCooldown.delete(payload.accountId);
  return { state: await stateView(ctx), keyId };
}

async function renameKey(ctx, payload) {
  const label = cleanLabel(payload.label, "OpenAI key");
  let accountId = "";
  await updateState(ctx, (state) => {
    const key = findKey(state, payload.keyId);
    accountId = key.accountId;
    key.label = label;
  });
  billingCache.delete(accountId);
  billingCooldown.delete(accountId);
  return stateView(ctx);
}

async function removeKey(ctx, payload) {
  let accountId = "";
  await updateState(ctx, (state) => {
    const key = findKey(state, payload.keyId);
    if (state.activeKeyId === key.id) {
      throw fail("active_key", "这是当前生效的 Key；先切换到另一把再删除");
    }
    accountId = key.accountId;
    state.keys = state.keys.filter((entry) => entry.id !== key.id);
  });
  billingCache.delete(accountId);
  billingCooldown.delete(accountId);
  return stateView(ctx);
}

async function activateKey(ctx, payload) {
  const state = await readState(ctx);
  const key = findKey(state, payload.keyId);
  const target = await describeTarget(ctx);
  if (!target.writable) {
    throw fail("target_read_only", `凭据 ${TARGET_REF} 当前不可写；请检查工作台「设置 → 模型」中的 OpenAI 凭据后重试`);
  }
  if (state.original === undefined) {
    try {
      const current = await ctx.credentials.resolve(TARGET_REF);
      if (target.configured && !current?.value) throw fail("missing_credential", "凭据状态已变化");
      if (current?.value && current.value !== key.secret) {
        // 先持久化原值，备份失败时不覆盖凭据。
        await updateState(ctx, (next) => {
          next.original ??= { key: current.value, ref: TARGET_REF, savedAt: new Date().toISOString() };
        });
      }
    } catch {
      throw fail("credential_backup_failed", `无法备份 ${TARGET_REF} 的原值，未切换 Key；请检查 DSH 凭据库后重试`);
    }
  }
  await writeCredential(ctx, key.secret);
  await updateState(ctx, (next) => {
    next.activeKeyId = key.id;
  });
  return stateView(ctx);
}

async function restoreOriginal(ctx) {
  const state = await readState(ctx);
  if (state.original === undefined) throw fail("no_original", "没有可恢复的原 Key");
  await writeCredential(ctx, state.original.key);
  await updateState(ctx, (next) => {
    next.activeKeyId = null;
    delete next.original;
  });
  return stateView(ctx);
}

async function setAdminKey(ctx, payload) {
  const adminKey = validateSecret(payload.key, "Admin key");
  await updateState(ctx, (state) => {
    const account = findAccount(state, payload.accountId);
    account.adminKey = adminKey;
    account.adminKeyAddedAt = new Date().toISOString();
  });
  billingCache.delete(payload.accountId);
  billingInflight.delete(payload.accountId);
  billingCooldown.delete(payload.accountId);
  billingGlobalCooldown = null;
  return stateView(ctx);
}

async function clearAdminKey(ctx, payload) {
  await updateState(ctx, (state) => {
    const account = findAccount(state, payload.accountId);
    delete account.adminKey;
    account.adminKeyAddedAt = null;
  });
  billingCache.delete(payload.accountId);
  billingInflight.delete(payload.accountId);
  billingCooldown.delete(payload.accountId);
  billingGlobalCooldown = null;
  return stateView(ctx);
}

async function billing(ctx, payload) {
  const state = await readState(ctx);
  const account = findAccount(state, payload.accountId);
  const storedKeys = state.keys.filter((key) => key.accountId === account.id);
  if (typeof account.adminKey !== "string") {
    return { available: false, reason: "no_admin_key" };
  }
  const cached = billingCache.get(account.id);
  if (payload.refresh !== true && cached !== undefined && Date.now() - cached.cachedAt < BILLING_TTL_MS) {
    return cached.value;
  }
  const cooldown = billingCooldown.get(account.id);
  if (cooldown !== undefined && cooldown.until > Date.now()) return cooldown.value;
  if (billingGlobalCooldown !== null && billingGlobalCooldown.until > Date.now()) {
    return billingGlobalCooldown.value;
  }
  const running = billingInflight.get(account.id);
  if (running !== undefined) return running;
  const now = Date.now();
  while (billingStarts.length > 0 && now - billingStarts[0] >= 60_000) billingStarts.shift();
  if (billingStarts.length >= BILLING_MAX_FETCHES_PER_MINUTE) {
    const wait = Math.max(1, Math.ceil((60_000 - (now - billingStarts[0])) / 1000));
    return {
      available: true,
      fetchedAt: new Date().toISOString(),
      error: {
        code: "local_rate_limited",
        message: `用量查询已自动限频（每分钟最多 ${BILLING_MAX_FETCHES_PER_MINUTE} 次组织刷新），请等待约 ${wait} 秒后再试。这不是组织余额或费用不足。`,
        retryAfterSeconds: wait,
        retryAt: new Date(now + wait * 1000).toISOString(),
      },
    };
  }
  billingStarts.push(now);
  const pending = queueBilling(() => fetchBilling({ adminKey: account.adminKey, storedKeys }))
    .then((value) => {
      const result = { available: true, ...value };
      billingCache.set(account.id, { cachedAt: Date.now(), value: result });
      billingCooldown.delete(account.id);
      return result;
    })
    .catch((error) => {
      const retryAfterSeconds = Number(error?.retryAfterSeconds);
      const value = {
        available: true,
        fetchedAt: new Date().toISOString(),
        error: {
          code: error?.code ?? "billing_failed",
          message: safeMessage(error),
          ...(Number.isFinite(retryAfterSeconds) && retryAfterSeconds > 0
            ? { retryAfterSeconds, retryAt: new Date(Date.now() + retryAfterSeconds * 1000).toISOString() }
            : {}),
        },
      };
      if (error?.code === "rate_limited" && Number.isFinite(retryAfterSeconds) && retryAfterSeconds > 0) {
        billingCooldown.set(account.id, { until: Date.now() + retryAfterSeconds * 1000, value });
        billingGlobalCooldown = { until: Date.now() + retryAfterSeconds * 1000, value };
      }
      return value;
    })
    .finally(() => {
      billingInflight.delete(account.id);
    });
  billingInflight.set(account.id, pending);
  return pending;
}

export function createHandlers(ctx) {
  return {
    state: () => stateView(ctx),
    addAccount: (payload) => addAccount(ctx, payload),
    renameAccount: (payload) => renameAccount(ctx, payload),
    removeAccount: (payload) => removeAccount(ctx, payload),
    addKey: (payload) => addKey(ctx, payload),
    renameKey: (payload) => renameKey(ctx, payload),
    removeKey: (payload) => removeKey(ctx, payload),
    activateKey: (payload) => activateKey(ctx, payload),
    restoreOriginal: () => restoreOriginal(ctx),
    setAdminKey: (payload) => setAdminKey(ctx, payload),
    clearAdminKey: (payload) => clearAdminKey(ctx, payload),
    billing: (payload) => billing(ctx, payload),
  };
}

function badRequest(rpcId, message) {
  return Response.json(
    { type: "server-response", rpcId, result: { ok: false, error: { code: "bad_request", message } } },
    { status: 400 },
  );
}

/** exact fetch route 的信封层；业务逻辑在 createHandlers。 */
export function createFetchHandler(ctx) {
  const handlers = createHandlers(ctx);
  return async function handle(request) {
    let message = null;
    try {
      message = await request.json();
    } catch {
      return badRequest("invalid-request", "body 不是合法 JSON");
    }
    if (message === null || typeof message !== "object" || Array.isArray(message)) {
      return badRequest("invalid-request", "body 不是对象");
    }
    const rpcId = typeof message.rpcId === "string" ? message.rpcId : "";
    const method = typeof message.method === "string" ? message.method : "";
    if (message.type !== "client-request" || rpcId.length === 0 || !METHOD_PATTERN.test(method)) {
      return badRequest(rpcId, "请求信封不合法");
    }
    let result;
    try {
      const handler = handlers[method];
      if (typeof handler !== "function") throw fail("unknown_method", `未知命令：${method}`);
      const payload = message.payload !== null && typeof message.payload === "object" ? message.payload : {};
      result = { ok: true, value: await handler(payload) };
    } catch (error) {
      result = { ok: false, error: { code: error?.code ?? "internal", message: safeMessage(error) } };
    }
    return Response.json({ type: "server-response", rpcId, result });
  };
}

export function apply(ctx) {
  ctx.effect(
    () => ctx.connection.fetch.register({
      kind: "exact",
      path: ROUTE_PATH,
      methods: ["POST"],
      requestBody: "buffered",
      fetch: createFetchHandler(ctx),
    }),
    `${name}: ${ROUTE_PATH} exact fetch route`,
  );
}
