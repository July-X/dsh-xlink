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
  monthRange,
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
// 管理面板和工作台共用发起间隔与额度；慢组织不阻塞其他组织。
const BILLING_GAP_MS = 1_500;
const BILLING_MAX_FETCHES_PER_MINUTE = 10;
let billingChain = Promise.resolve();
// 限频额度按组织算；一个组织被限流不该让其他组织也读不到用量。
const billingCooldowns = new Map();
const billingStarts = [];

function delay(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function queueBilling(task) {
  const run = billingChain.then(async () => {
    const wait = (billingStarts.at(-1) ?? -Infinity) + BILLING_GAP_MS - Date.now();
    if (wait > 0) await delay(wait);
    return { result: task() };
  });
  // The queue waits for admission, not for the nested network promise.
  billingChain = run.then(() => {}, () => {});
  return run.then(({ result }) => result);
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

async function currentTargetValue(ctx) {
  try {
    return (await ctx.credentials.resolve(TARGET_REF))?.value;
  } catch {
    throw fail("credential_read_failed", `无法确认 ${TARGET_REF} 的当前值，未修改凭据；请检查 DSH 凭据库后重试`);
  }
}

function managesTarget(state, value) {
  const selected = state.keys.find((key) => key.id === state.activeKeyId);
  return selected !== undefined && selected.secret === value;
}

async function stateView(ctx, includeSnapshots = false) {
  const state = await readState(ctx);
  const target = await describeTarget(ctx);
  // 内核「模型」页也能写凭据；上次选过的 Key 不一定仍在生效。
  if (state.activeKeyId === null || !managesTarget(state, await currentTargetValue(ctx).catch(() => undefined))) {
    state.activeKeyId = null;
    delete state.original;
  }
  const snapshots = [];
  if (includeSnapshots) {
    const now = Date.now();
    const { month } = monthRange(new Date(now));
    for (const account of state.accounts) {
      const cached = billingCache.get(account.id);
      if (!account.adminKey || cached?.value.month !== month) continue;
      const { fetchedAt, totalCost, currency, inputTokens, outputTokens, requests, rows } = cached.value;
      // rows 一并带上：管理页先显示上次成功快照，再按 stale 决定是否后台刷新。
      snapshots.push([account.id, {
        fetchedAt, totalCost, currency, inputTokens, outputTokens, requests, rows,
        spendLimit: rows.find((row) => row.spendLimit)?.spendLimit,
        stale: now - cached.cachedAt >= BILLING_TTL_MS,
      }]);
    }
  }
  const view = publicState(state, target);
  return includeSnapshots ? { ...view, billingSnapshots: Object.fromEntries(snapshots) } : view;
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
  billingCooldowns.delete(payload.accountId);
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
  billingInflight.delete(payload.accountId);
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
  billingInflight.delete(accountId);
  return stateView(ctx);
}

async function removeKey(ctx, payload) {
  const current = await currentTargetValue(ctx);
  let accountId = "";
  await updateState(ctx, (state) => {
    const key = findKey(state, payload.keyId);
    if (state.activeKeyId === key.id) {
      if (managesTarget(state, current)) throw fail("active_key", "这是当前生效的 Key；先切换到另一把再删除");
      state.activeKeyId = null;
    }
    accountId = key.accountId;
    state.keys = state.keys.filter((entry) => entry.id !== key.id);
  });
  billingCache.delete(accountId);
  billingInflight.delete(accountId);
  return stateView(ctx);
}

async function activateKey(ctx, payload) {
  const state = await readState(ctx);
  const key = findKey(state, payload.keyId);
  const target = await describeTarget(ctx);
  if (!target.writable) {
    throw fail("target_read_only", `凭据 ${TARGET_REF} 当前不可写；请检查工作台「设置 → 模型」中的 OpenAI 凭据后重试`);
  }
  // 读当前值与「凭据状态已变化」各有各的说明：**不能**被下面那个 catch 吞成
  // 「无法备份原值」——那会把用户引到错的地方（读失败不是备份失败，状态变化也不是）。
  const current = await currentTargetValue(ctx);
  if (target.configured && !current) throw fail("missing_credential", "凭据状态已变化");
  if (!managesTarget(state, current) && (state.original || (current && current !== key.secret))) {
    // 接管外部新值时，要备份这一次的原值，不是上一次的。
    try {
      await updateState(ctx, (next) => {
        if (current && current !== key.secret) next.original = { key: current, ref: TARGET_REF, savedAt: new Date().toISOString() };
        else delete next.original;
      });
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
  // shortcut: 凭据服务没有条件写入，若提供该接口，再把核对和恢复合成原子操作。
  if (!managesTarget(state, await currentTargetValue(ctx))) {
    throw fail("credential_changed", `${TARGET_REF} 已在其他位置更改，未恢复旧 Key；请刷新 Key 状态`);
  }
  await writeCredential(ctx, state.original.key);
  await updateState(ctx, (next) => {
    next.activeKeyId = null;
    delete next.original;
  });
  return stateView(ctx);
}

async function setAdminKey(ctx, payload) {
  const adminKey = validateSecret(payload.key, "Admin key");
  const changed = await updateState(ctx, (state) => {
    const account = findAccount(state, payload.accountId);
    const changed = account.adminKey !== adminKey;
    account.adminKey = adminKey;
    account.adminKeyAddedAt = new Date().toISOString();
    return changed;
  });
  if (changed) {
    billingCache.delete(payload.accountId);
    billingInflight.delete(payload.accountId);
    billingCooldowns.delete(payload.accountId);
  }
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
  billingCooldowns.delete(payload.accountId);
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
  const now = new Date();
  if (payload.refresh !== true && cached?.value.month === monthRange(now).month && +now - cached.cachedAt < BILLING_TTL_MS) {
    return cached.value;
  }
  const running = billingInflight.get(account.id);
  if (running !== undefined) return running;
  const cooling = billingCooldowns.get(account.id);
  if (cooling?.until > +now) return cooling.value;

  // 组织配置在查询期间变了（换 Admin key、增删 Key）：这次结果作废。
  // **要带 error**：只给 `reason` 的话界面分不出「没查到」和「这次作废」，
  // 只能显示成「还没有读取这个组织的用量」，把原因吞掉。
  const invalidated = {
    available: false,
    reason: "billing_changed",
    error: {
      code: "billing_changed",
      message: "组织配置在查询期间变了，这次结果已作废；请重新点「刷新用量」",
    },
  };
  const pending = queueBilling(() => {
    if (billingInflight.get(account.id) !== pending) return invalidated;
    const start = Date.now();
    const cooling = billingCooldowns.get(account.id);
    if (cooling?.until > start) return cooling.value;
    while (billingStarts.length > 0 && start - billingStarts[0] >= 60_000) billingStarts.shift();
    if (billingStarts.length >= BILLING_MAX_FETCHES_PER_MINUTE) {
      const wait = Math.ceil((billingStarts[0] + 60_000 - start) / 1000);
      const error = fail("local_rate_limited", `用量查询已自动限频（每分钟最多 ${BILLING_MAX_FETCHES_PER_MINUTE} 次组织刷新），请等待约 ${wait} 秒后再试。这不是组织余额或费用不足。`);
      error.retryAfterSeconds = wait;
      throw error;
    }
    billingStarts.push(start);
    return fetchBilling({ adminKey: account.adminKey, storedKeys }).then((value) => {
      if (billingInflight.get(account.id) !== pending) return invalidated;
      const result = { available: true, ...value };
      billingCache.set(account.id, { cachedAt: Date.now(), value: result });
      return result;
    });
  }).catch((error) => {
    if (billingInflight.get(account.id) !== pending) return invalidated;
    const now = Date.now();
    const retryAfterSeconds = Number(error?.retryAfterSeconds);
    const until = Number.isFinite(retryAfterSeconds) && retryAfterSeconds > 0
      ? now + retryAfterSeconds * 1000 : 0;
    const value = {
      // 读取失败不是「读到 0 美元」：available 保持 false，界面才不会把没有数据
      // 画成「本月费用 0.00 美元 / 更新于失败时刻」。
      available: false,
      fetchedAt: new Date(now).toISOString(),
      error: {
        code: error?.code ?? "billing_failed",
        message: safeMessage(error),
        ...(until > 0 ? { retryAfterSeconds, retryAt: new Date(until).toISOString() } : {}),
      },
    };
    if (error?.code === "rate_limited" && until > (billingCooldowns.get(account.id)?.until ?? 0)) {
      billingCooldowns.set(account.id, { until, value });
    }
    return value;
  }).finally(() => {
    if (billingInflight.get(account.id) === pending) billingInflight.delete(account.id);
  });
  billingInflight.set(account.id, pending);
  return pending;
}

export function createHandlers(ctx) {
  return {
    state: (payload) => stateView(ctx, payload?.billingSnapshots === true),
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
