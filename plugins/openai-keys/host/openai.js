/**
 * OpenAI Admin API 的只读取数层。
 *
 * 只有传了某个组织自己的 Admin key 才会走到这里；没有 Admin key 的组织
 * 在 RPC 层直接返回 `no_admin_key`，不会发任何请求。这里不创建、删除或
 * 修改任何 OpenAI 资源，只读 costs / usage / project keys。
 */

import { buildBilling, fail, monthRange, parseCosts, parseUsage } from "./core.js";

const API_BASE = "https://api.openai.com/v1";
const REQUEST_TIMEOUT_MS = 20_000;
// OpenAI 文档里的 429 额度类错误码：和限流一样是 429，但重试不会恢复。
const QUOTA_CODES = new Set([
  "insufficient_quota",
  "credit_balance_exhausted",
  "organization_usage_limit_exceeded",
  "organization_spend_limit_exceeded",
]);
// OpenAI 组织管理员接口是 30 次/分钟；一次账单刷新会打 costs + usage，再补项目 Key
// 元数据。项目 Key 只用于把 api_key_id 对回用户备注，不值得为它把额度打满：
// 最多 1 个项目、10 把 Key（各 1 页），单次刷新最多 4 发。
const MAX_PROJECTS = 1;
const MAX_PROJECT_KEYS = 10;

function safeMessage(error) {
  return String(error?.message ?? error);
}

async function requestJson(url, adminKey, fetchImpl) {
  let response;
  try {
    response = await fetchImpl(url, {
      headers: {
        authorization: `Bearer ${adminKey}`,
        accept: "application/json",
      },
      signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
    });
  } catch (error) {
    if (error?.name === "AbortError" || error?.name === "TimeoutError") {
      throw fail("network_timeout", "请求 OpenAI 超时，请检查网络或代理");
    }
    throw fail("network_error", `无法连接 OpenAI：${safeMessage(error)}`);
  }
  const text = await response.text();
  let body = null;
  try {
    body = text.length > 0 ? JSON.parse(text) : null;
  } catch {
    body = null;
  }
  if (!response.ok) {
    if (response.status === 429) {
      // 只认 insufficient_quota 会把额度/用量/余额上限全说成「等 60 秒再试」，
      // 用户于是永远重试、永远失败。错误原文要带出来，否则没人知道是哪种 429。
      const providerCode = body?.error?.code;
      const providerMessage = body?.error?.message;
      const quotaExceeded = QUOTA_CODES.has(providerCode)
        || (typeof providerMessage === "string" && /insufficient quota|exceeded your current quota|credit balance|spend limit|usage limit exceeded/i.test(providerMessage));
      const detail = typeof providerMessage === "string"
        ? String(providerMessage).split(adminKey).join("[redacted]").slice(0, 200)
        : null;
      const providerDetail = [providerCode, detail].filter(Boolean).join(": ");
      if (quotaExceeded) {
        throw fail(
          "insufficient_quota",
          `OpenAI 返回 429：组织额度或余额不足${providerDetail === "" ? "" : `（${providerDetail}）`}；这不是接口限流，重试不会恢复。请检查 Billing 余额/额度后再刷新。`,
        );
      }
      const header = Number(response.headers.get("retry-after"));
      const wait = Number.isFinite(header) && header > 0 ? Math.min(Math.ceil(header), 300) : 60;
      const error = fail(
        "rate_limited",
        `OpenAI 管理接口限流（每分钟 30 次请求，额度由组织内所有管理接口客户端共用）。这不是组织余额或费用不足；请等待约 ${wait} 秒后再刷新用量。${detail === null ? "" : ` OpenAI 原文：${detail}`}`,
      );
      error.retryAfterSeconds = wait;
      throw error;
    }
    const detail = body?.error?.message;
    const safeDetail = detail === undefined
      ? null
      : String(detail).split(adminKey).join("[redacted]");
    const code = response.status === 401 || response.status === 403
      ? "admin_key_invalid"
      : `openai_${response.status}`;
    throw fail(
      code,
      safeDetail === null
        ? `OpenAI 请求失败（HTTP ${response.status}）`
        : `OpenAI HTTP ${response.status}: ${safeDetail}`,
    );
  }
  return body;
}

async function getAllPages(path, adminKey, fetchImpl) {
  const data = [];
  let page;
  do {
    const url = `${API_BASE}${path}${page === undefined ? "" : `&page=${encodeURIComponent(page)}`}`;
    const body = await requestJson(url, adminKey, fetchImpl);
    if (Array.isArray(body?.data)) data.push(...body.data);
    page = body?.has_more === true && typeof body.next_page === "string" ? body.next_page : undefined;
  } while (page !== undefined);
  return data;
}

async function fetchCosts(adminKey, range, fetchImpl) {
  const path = `/organization/costs?start_time=${range.startTime}&end_time=${range.endTime}`
    + "&bucket_width=1d&limit=31&group_by=api_key_id";
  const data = await getAllPages(path, adminKey, fetchImpl);
  return parseCosts({ data });
}

async function fetchUsage(adminKey, range, fetchImpl) {
  const path = `/organization/usage/completions?start_time=${range.startTime}&end_time=${range.endTime}`
    + "&bucket_width=1d&limit=31&group_by=api_key_id";
  const data = await getAllPages(path, adminKey, fetchImpl);
  return parseUsage({ data });
}

async function listProjects(adminKey, fetchImpl) {
  const projects = [];
  let after;
  for (let page = 0; page < 1; page += 1) {
    const suffix = after === undefined ? "" : `&after=${encodeURIComponent(after)}`;
    const body = await requestJson(`${API_BASE}/organization/projects?limit=100${suffix}`, adminKey, fetchImpl);
    if (Array.isArray(body?.data)) projects.push(...body.data);
    if (body?.has_more !== true || typeof body.last_id !== "string") break;
    after = body.last_id;
  }
  return projects.slice(0, MAX_PROJECTS);
}

/**
 * 列出组织内项目 Key 的元数据，用于把 costs 的 api_key_id 对回用户存的 Key。
 * 只取 redacted_value / name / spend_limit / last_used_at，不读取完整 Key。
 */
async function listProjectKeys(adminKey, fetchImpl) {
  const projects = await listProjects(adminKey, fetchImpl);
  const keys = [];
  for (const project of projects) {
    if (typeof project?.id !== "string" || keys.length >= MAX_PROJECT_KEYS) break;
    let after;
    for (let page = 0; page < 1 && keys.length < MAX_PROJECT_KEYS; page += 1) {
      const suffix = after === undefined ? "" : `&after=${encodeURIComponent(after)}`;
      const body = await requestJson(
        `${API_BASE}/organization/projects/${encodeURIComponent(project.id)}/api_keys?limit=100${suffix}`,
        adminKey,
        fetchImpl,
      );
      if (Array.isArray(body?.data)) {
        keys.push(...body.data.map((key) => ({ ...key, project_id: project.id })));
      }
      if (body?.has_more !== true || typeof body.last_id !== "string") break;
      after = body.last_id;
    }
  }
  return keys.slice(0, MAX_PROJECT_KEYS);
}

/**
 * 拉取一个组织本月的费用与 completions 用量，并合并项目 Key 元数据。
 * costs/usage 任一失败则整体失败；项目 Key 列表失败只降级为“未匹配”，
 * 不影响已经拿到的组织级数字。
 */
export async function fetchBilling({ adminKey, storedKeys, fetchImpl = globalThis.fetch, now = new Date() }) {
  if (typeof fetchImpl !== "function") throw fail("network_error", "当前环境没有 fetch");
  const range = monthRange(now);
  const [costs, usage] = await Promise.all([
    fetchCosts(adminKey, range, fetchImpl),
    fetchUsage(adminKey, range, fetchImpl),
  ]);
  let projectKeys = [];
  let mappingError = null;
  try {
    projectKeys = await listProjectKeys(adminKey, fetchImpl);
  } catch (error) {
    mappingError = safeMessage(error);
  }
  return {
    fetchedAt: new Date().toISOString(),
    month: range.month,
    ...buildBilling({ costs, usage, storedKeys, projectKeys }),
    ...(mappingError === null ? {} : { mappingError }),
  };
}
