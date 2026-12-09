/**
 * 纯函数：状态归一化、对外脱敏、账单解析与 Key 匹配。
 *
 * 这一层不碰 ctx、不发请求，单测直接 import。凡是会把 Key 或 Admin key
 * 带出去的形状都必须在 `publicState` 里被裁掉。
 */

export const DEFAULT_REF = "OPENAI_API_KEY";
export const STATE_VERSION = 1;
export const BILLING_TTL_MS = 5 * 60 * 1000;

const REF_PATTERN = /^[A-Za-z_][A-Za-z0-9_]*$/;
const SECRET_PATTERN = /^[\x21-\x7e]+$/;
const MAX_SECRET_LENGTH = 4096;
const MAX_LABEL_LENGTH = 80;

/** 带稳定错误码的失败；Host 的 RPC 层只把 code + message 外发。 */
export function fail(code, message) {
  const error = new Error(message);
  error.code = code;
  return error;
}

/** 只保留末四位；短值整个遮掉。 */
export function maskKey(value) {
  const chars = Array.from(String(value ?? ""));
  if (chars.length <= 8) return "••••••••";
  return `••••••${chars.slice(-4).join("")}`;
}

export function validateRef(raw) {
  const value = String(raw ?? "").trim();
  if (!REF_PATTERN.test(value) || value.length > 128) {
    throw fail("invalid_ref", "凭据引用必须是 POSIX 变量名，例如 OPENAI_API_KEY");
  }
  return value;
}

export function validateSecret(raw, label = "API key") {
  const value = String(raw ?? "").trim();
  if (value.length < 8 || value.length > MAX_SECRET_LENGTH || !SECRET_PATTERN.test(value)) {
    throw fail("invalid_key", `${label} 为空、过长或包含不能放进 HTTP 头的字符`);
  }
  return value;
}

export function cleanLabel(raw, fallback) {
  const value = String(raw ?? "").trim().slice(0, MAX_LABEL_LENGTH);
  return value.length > 0 ? value : fallback;
}

function isObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function normalizeAccount(raw) {
  if (!isObject(raw) || typeof raw.id !== "string" || raw.id.length === 0) return null;
  return {
    id: raw.id,
    label: cleanLabel(raw.label, "OpenAI organization"),
    ...(typeof raw.adminKey === "string" && raw.adminKey.length > 0
      ? { adminKey: raw.adminKey, adminKeyAddedAt: raw.adminKeyAddedAt ?? null }
      : {}),
  };
}

function normalizeKey(raw, accountIds) {
  if (!isObject(raw) || typeof raw.id !== "string" || raw.id.length === 0) return null;
  if (typeof raw.accountId !== "string" || !accountIds.has(raw.accountId)) return null;
  if (typeof raw.secret !== "string" || raw.secret.length < 8 || raw.secret.length > MAX_SECRET_LENGTH
    || !SECRET_PATTERN.test(raw.secret)) return null;
  return {
    id: raw.id,
    accountId: raw.accountId,
    label: cleanLabel(raw.label, "OpenAI key"),
    secret: raw.secret,
    last4: typeof raw.last4 === "string" ? raw.last4.slice(-4) : raw.secret.slice(-4),
    addedAt: typeof raw.addedAt === "string" ? raw.addedAt : null,
  };
}

/** 把磁盘上的记录收成可用的状态；坏字段丢掉，不让一条脏数据拖垮整页。 */
export function normalizeState(raw) {
  const source = isObject(raw) ? raw : {};
  const accounts = Array.isArray(source.accounts)
    ? source.accounts.map(normalizeAccount).filter(Boolean)
    : [];
  const accountIds = new Set(accounts.map((account) => account.id));
  const keys = Array.isArray(source.keys)
    ? source.keys.map((key) => normalizeKey(key, accountIds)).filter(Boolean)
    : [];
  const activeKeyId = keys.some((key) => key.id === source.activeKeyId) ? source.activeKeyId : null;
  const original = isObject(source.original)
    && typeof source.original.key === "string"
    && source.original.key.length >= 8
    && source.original.key.length <= MAX_SECRET_LENGTH
    && SECRET_PATTERN.test(source.original.key)
    && typeof source.original.ref === "string"
    && REF_PATTERN.test(source.original.ref)
    ? {
        key: source.original.key,
        ref: source.original.ref,
        savedAt: typeof source.original.savedAt === "string" ? source.original.savedAt : null,
      }
    : null;
  return {
    version: STATE_VERSION,
    targetRef: typeof source.targetRef === "string" && REF_PATTERN.test(source.targetRef)
      ? source.targetRef
      : DEFAULT_REF,
    accounts,
    keys,
    activeKeyId,
    ...(original ? { original } : {}),
  };
}

/** 给浏览器的视图：没有任何完整 Key 或 Admin key。 */
export function publicState(state, target) {
  return {
    version: state.version,
    targetRef: state.targetRef,
    target,
    accounts: state.accounts.map((account) => ({
      id: account.id,
      label: account.label,
      adminKeyConfigured: typeof account.adminKey === "string",
      adminKeyMasked: typeof account.adminKey === "string" ? maskKey(account.adminKey) : null,
    })),
    keys: state.keys.map((key) => ({
      id: key.id,
      accountId: key.accountId,
      label: key.label,
      last4: key.last4,
      addedAt: key.addedAt,
      active: key.id === state.activeKeyId,
    })),
    activeKeyId: state.activeKeyId,
    original: state.original
      ? { configured: true, masked: maskKey(state.original.key), savedAt: state.original.savedAt }
      : null,
  };
}

/** 本月 UTC 边界；OpenAI 的 costs/usage 桶按 UTC。 */
export function monthRange(now = new Date()) {
  const start = Date.UTC(now.getUTCFullYear(), now.getUTCMonth(), 1) / 1000;
  const end = Date.UTC(now.getUTCFullYear(), now.getUTCMonth() + 1, 1) / 1000;
  const month = `${now.getUTCFullYear()}-${String(now.getUTCMonth() + 1).padStart(2, "0")}`;
  return { startTime: start, endTime: end, month };
}

function numberOrZero(value) {
  const number = Number(value);
  return Number.isFinite(number) ? number : 0;
}

/** 汇总 costs 的所有 bucket 与 line item；按 api_key_id 分组。 */
export function parseCosts(payload) {
  const byKey = new Map();
  let total = 0;
  let currency = "usd";
  for (const bucket of Array.isArray(payload?.data) ? payload.data : []) {
    for (const result of Array.isArray(bucket?.results) ? bucket.results : []) {
      const value = numberOrZero(result?.amount?.value);
      const id = typeof result?.api_key_id === "string" && result.api_key_id.length > 0
        ? result.api_key_id
        : "unattributed";
      total += value;
      byKey.set(id, (byKey.get(id) ?? 0) + value);
      if (typeof result?.amount?.currency === "string") currency = result.amount.currency;
    }
  }
  return { total, byKey, currency };
}

/** 汇总 completions usage；按 api_key_id 分组。 */
export function parseUsage(payload) {
  const byKey = new Map();
  const total = { inputTokens: 0, outputTokens: 0, requests: 0 };
  for (const bucket of Array.isArray(payload?.data) ? payload.data : []) {
    for (const result of Array.isArray(bucket?.results) ? bucket.results : []) {
      const id = typeof result?.api_key_id === "string" && result.api_key_id.length > 0
        ? result.api_key_id
        : "unattributed";
      const row = byKey.get(id) ?? { inputTokens: 0, outputTokens: 0, requests: 0 };
      row.inputTokens += numberOrZero(result?.input_tokens);
      row.outputTokens += numberOrZero(result?.output_tokens);
      row.requests += numberOrZero(result?.num_model_requests);
      byKey.set(id, row);
      total.inputTokens += numberOrZero(result?.input_tokens);
      total.outputTokens += numberOrZero(result?.output_tokens);
      total.requests += numberOrZero(result?.num_model_requests);
    }
  }
  return { ...total, byKey };
}

function spendLimitOf(projectKey) {
  const limit = projectKey?.spend_limit;
  if (!isObject(limit)) return null;
  const amount = Number(limit.amount);
  if (!Number.isFinite(amount)) return null;
  return { amount, currency: typeof limit.currency === "string" ? limit.currency : "usd" };
}

/**
 * 用 redacted_value 的末四位把项目 Key 对到用户存的 Key。
 * 后缀重复时不猜，标记 ambiguous；匹配不到标记 unmatched。
 */
export function matchProjectKeys(storedKeys, projectKeys) {
  const matches = new Map();
  for (const stored of storedKeys) {
    const candidates = projectKeys.filter((projectKey) =>
      typeof projectKey?.redacted_value === "string"
      && projectKey.redacted_value.endsWith(stored.last4));
    const match = candidates.length === 1 ? "matched" : candidates.length > 1 ? "ambiguous" : "unmatched";
    const projectKey = candidates.length === 1 ? candidates[0] : null;
    matches.set(stored.id, {
      storedKeyId: stored.id,
      label: stored.label,
      accountId: stored.accountId,
      match,
      apiKeyId: projectKey?.id ?? null,
      projectKeyName: projectKey?.name ?? null,
      redactedValue: projectKey?.redacted_value ?? null,
      spendLimit: spendLimitOf(projectKey),
      lastUsedAt: projectKey?.last_used_at ?? null,
    });
  }
  return matches;
}

/** 把 costs、usage、项目 Key 元数据合并成界面要的每 Key 行。 */
export function buildBilling({ costs, usage, storedKeys, projectKeys }) {
  const matched = matchProjectKeys(storedKeys, projectKeys);
  const byApiKeyId = new Map();
  for (const [keyId, match] of matched) {
    if (match.apiKeyId !== null) byApiKeyId.set(match.apiKeyId, match);
  }
  const ids = new Set([...costs.byKey.keys(), ...usage.byKey.keys()]);
  for (const match of matched.values()) {
    if (match.apiKeyId !== null) ids.add(match.apiKeyId);
  }
  const rows = [];
  for (const apiKeyId of ids) {
    const match = byApiKeyId.get(apiKeyId) ?? null;
    const cost = costs.byKey.get(apiKeyId) ?? 0;
    const use = usage.byKey.get(apiKeyId) ?? { inputTokens: 0, outputTokens: 0, requests: 0 };
    rows.push({
      apiKeyId: apiKeyId === "unattributed" ? null : apiKeyId,
      storedKeyId: match?.storedKeyId ?? null,
      label: match?.label ?? null,
      match: match?.match ?? "unmatched",
      redactedValue: match?.redactedValue ?? null,
      spendLimit: match?.spendLimit ?? null,
      lastUsedAt: match?.lastUsedAt ?? null,
      cost,
      inputTokens: use.inputTokens,
      outputTokens: use.outputTokens,
      requests: use.requests,
    });
  }
  // 有余额/限额但本月零消耗的 Key、以及没能匹配到项目 Key 的存储 Key，
  // 也要留在表里，避免“没出现=不存在”。
  for (const match of matched.values()) {
    if (rows.some((row) => row.storedKeyId === match.storedKeyId)) continue;
    rows.push({
      apiKeyId: match.apiKeyId,
      storedKeyId: match.storedKeyId,
      label: match.label,
      match: match.match,
      redactedValue: match.redactedValue,
      spendLimit: match.spendLimit,
      lastUsedAt: match.lastUsedAt,
      cost: 0,
      inputTokens: 0,
      outputTokens: 0,
      requests: 0,
    });
  }
  return {
    currency: costs.currency,
    totalCost: costs.total,
    inputTokens: usage.inputTokens,
    outputTokens: usage.outputTokens,
    requests: usage.requests,
    rows,
  };
}
