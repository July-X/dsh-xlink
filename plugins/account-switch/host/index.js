// AI 账号自动切换（壳内置插件，零 peer 依赖，全程 fail-open）。
// 只做三件事：
// 1. 启动时通过回环桥上报 credentials 与 pre-step 能力；
// 2. OpenCode / MiniMax 国内站版本变化或引用指纹偏离当前账号时同步 API Key 到 ctx.credentials；
// 3. agent/request-finish：仅接管 QUOTA，问壳侧 broker 后返回 { kind: 'retry', beforeResend }。

import { createHash } from 'node:crypto';

export const name = 'xlink-account-switch';

const MANAGED_CHATGPT = new Set(['xlink-openai-chatgpt']);
const KEY_POOLS = {
  opencode: {
    poolKey: 'opencode',
    handshakeKey: 'opencode',
    routes: ['opencode', 'opencode-go'],
    label: 'OpenCode',
  },
  minimax_cn: {
    poolKey: 'minimax_cn',
    handshakeKey: 'minimaxCn',
    routes: ['minimax-cn'],
    label: 'MiniMax-CN',
    // 只有 MiniMax 把套餐额度用尽报成 429 且正文写明（2067 用量上限、2056 用量达到上限、1008 余额不足）；
    // 1002 / 2062 这类临时限流不含这些词。别的账号池不套用这条判断，仍按用量读数确认。
    quotaExhaustedText: /用量上限|用量达到上限|余额不足/,
  },
};
const POOL_BY_ROUTE = new Map();
for (const pool of Object.values(KEY_POOLS)) {
  for (const route of pool.routes) POOL_BY_ROUTE.set(route, pool);
}

function isManaged(provider) {
  return MANAGED_CHATGPT.has(provider) || POOL_BY_ROUTE.has(provider);
}

const BRIDGE_TIMEOUT_MS = 10_000;

function readBridgeConfig(env = process.env) {
  const rawUrl = env.DSH_XLINK_BUILTIN_BRIDGE_URL || '';
  const token = env.DSH_XLINK_BUILTIN_BRIDGE_TOKEN || '';
  const instance = env.XLINK_ACCOUNT_SWITCH_INSTANCE || '';
  if (!rawUrl || !token || !instance) return null;
  const base = rawUrl.replace(/\/+$/, '');
  return { base, token, instance };
}

async function postBridge(fetchImpl, bridge, path, payload) {
  const res = await fetchImpl(`${bridge.base}${path}`, {
    method: 'POST',
    headers: {
      'content-type': 'application/json',
      authorization: `Bearer ${bridge.token}`,
    },
    body: JSON.stringify(payload),
    signal: AbortSignal.timeout(BRIDGE_TIMEOUT_MS),
  });
  if (!res.ok) return null;
  const text = await res.text();
  if (!text) return null;
  return JSON.parse(text);
}

function getService(ctx, key) {
  return typeof ctx?.get === 'function' ? ctx.get(key) : ctx?.[key];
}

function fingerprint(value) {
  return createHash('sha256').update(value.trim()).digest('hex');
}

// The credentials live behind the profile's actual apiKeyEnv names. Hard-coded names are
// wrong for custom model settings and would overwrite unrelated credentials. Only built-in
// routes with a single declared nativeAuth env may fall back to that default env.
function configuredPoolRefs(ctx, pool) {
  const llm = getService(ctx, 'llm');
  const settings = getService(ctx, 'settings');
  if (
    typeof llm?.listConfigurableProviders !== 'function' ||
    typeof settings?.describe !== 'function'
  ) {
    return null;
  }
  let providers;
  let descriptors;
  try {
    providers = llm.listConfigurableProviders();
    descriptors = settings.describe({ redactSecrets: true });
  } catch {
    return { error: `读取 ${pool.label} 模型配置失败，已拒绝改写凭据` };
  }
  if (!Array.isArray(providers) || !Array.isArray(descriptors)) {
    return { error: `${pool.label} 模型配置格式无法识别，已拒绝改写凭据` };
  }
  const refs = new Set();
  for (const route of pool.routes) {
    const entry = providers.find((item) => item?.provider === route);
    if (!entry) continue;
    let profile = descriptors.find((item) => item?.ns === entry.settingsNs)?.value;
    for (const key of Array.isArray(entry.settingsPath) ? entry.settingsPath : []) {
      profile = profile?.[key];
    }
    const ref = profile?.apiKeyEnv;
    if (typeof ref === 'string' && ref.trim()) {
      refs.add(ref.trim());
      continue;
    }
    const nativeEnv = entry.nativeAuth?.env;
    if (
      profile !== null &&
      typeof profile === 'object' &&
      Array.isArray(nativeEnv) &&
      nativeEnv.length === 1 &&
      typeof nativeEnv[0] === 'string' &&
      nativeEnv[0].trim()
    ) {
      refs.add(nativeEnv[0].trim());
    }
  }
  if (refs.size === 0) {
    return { error: `模型设置没有指定 ${pool.label} 的 apiKeyEnv，无法安全同步` };
  }
  return { refs: [...refs] };
}

export function createAccountSwitchPlugin(deps = {}) {
  const fetchImpl = deps.fetch ?? globalThis.fetch;
  const env = deps.env ?? process.env;

  return function apply(ctx) {
    const bridge = readBridgeConfig(env);
    if (!bridge || typeof fetchImpl !== 'function' || typeof ctx?.on !== 'function') {
      return;
    }

    const appliedRevision = new Map();
    const knownAccountCounts = new Map();
    const stepRetries = new Map();

    const getCredentials = () => getService(ctx, 'credentials');

    function hasCredentials(creds) {
      return ['describe', 'set', 'resolve', 'unset'].every(key => typeof creds?.[key] === 'function');
    }

    async function reportHandshake() {
      try {
        const creds = getCredentials();
        return await postBridge(fetchImpl, bridge, '/v1/account-switch/handshake', {
          protocol: 1,
          instance: bridge.instance,
          hooks: { preStep: true },
          credentials: {
            describe: typeof creds?.describe === 'function',
            set: typeof creds?.set === 'function',
            resolve: typeof creds?.resolve === 'function',
            unset: typeof creds?.unset === 'function',
          },
        });
      } catch {
        // fail-open：桥不可用不影响工作台正常启动。
      }
    }

    async function reportConflict(provider, code, detail) {
      try {
        await postBridge(fetchImpl, bridge, '/v1/account-switch/sync', {
          provider,
          instance: bridge.instance,
          conflict: { code, detail },
        });
      } catch {
        // fail-open
      }
    }

    async function checkUsageGuard(provider) {
      for (let i = 0; i < 32; i += 1) {
        let decision;
        try {
          decision = await postBridge(fetchImpl, bridge, '/v1/account-switch/usageGuard', {
            provider,
            instance: bridge.instance,
          });
        } catch {
          return;
        }
        if (decision?.switched !== true) return;
      }
    }

    function stopOrThrow(throwOnFailure, detail) {
      if (throwOnFailure) throw new Error(detail);
      return false;
    }

    function credentialProblem(info, { clearing = false } = {}) {
      if (!info || info.writable !== true) return '不可写';
      if (clearing) {
        if (info.configured !== true || info.source !== 'file') return '不存在于工作台凭据文件';
        return null;
      }
      if (info.configured === true && info.source !== 'file') return `来源为 ${info.source ?? 'unknown'}`;
      return null;
    }

    let syncQueue = Promise.resolve();
    function syncKeyPool(pool, provider, options) {
      const result = syncQueue.then(() => syncKeyPoolOnce(pool, provider, options));
      syncQueue = result.catch(() => {});
      return result;
    }

    async function syncKeyPoolOnce(pool, provider, { force = false, throwOnFailure = false } = {}) {
      const creds = getCredentials();
      if (!hasCredentials(creds)) {
        return stopOrThrow(
          throwOnFailure,
          `当前内核缺少 ctx.credentials 能力，无法安全同步 ${pool.label} Key`
        );
      }
      const config = configuredPoolRefs(ctx, pool);
      if (!config) {
        return stopOrThrow(
          throwOnFailure,
          `当前内核无法读取模型配置，无法安全同步 ${pool.label} Key`
        );
      }
      if (config.error) {
        await reportConflict(provider, 'credential-config', config.error);
        return stopOrThrow(throwOnFailure, config.error);
      }
      const refs = config.refs;

      const fingerprints = {};
      const previousValues = new Map();
      for (const ref of refs) {
        let resolved;
        try {
          resolved = await creds.resolve(ref);
        } catch {
          const detail = `无法读取 ${ref} 的当前值，已拒绝改写`;
          await reportConflict(provider, 'credential-conflict', detail);
          return stopOrThrow(throwOnFailure, detail);
        }
        const raw = typeof resolved?.value === 'string' ? resolved.value : '';
        previousValues.set(ref, raw);
        if (raw.trim()) fingerprints[ref] = fingerprint(raw);
      }

      let data;
      try {
        data = await postBridge(fetchImpl, bridge, '/v1/account-switch/sync', {
          provider,
          instance: bridge.instance,
          appliedRevision: force ? null : (appliedRevision.get(pool.poolKey) ?? null),
          refs,
          fingerprints,
        });
      } catch (error) {
        if (throwOnFailure) throw error;
        return false;
      }
      if (!data || data.ok === false) {
        return stopOrThrow(
          throwOnFailure,
          data?.error ? `同步 ${pool.label} 凭据失败（${data.error}）` : `同步 ${pool.label} 凭据失败：桥不可用`
        );
      }
      if (typeof data.accountCount === 'number') {
        knownAccountCounts.set(pool.poolKey, data.accountCount);
      }
      if (data.conflict) {
        return stopOrThrow(
          throwOnFailure,
          data.conflictDetail || `${pool.label} 凭据不属于当前账号池，已拒绝改写`
        );
      }

      const clears = Array.isArray(data.clears)
        ? data.clears.filter((ref) => typeof ref === 'string' && ref)
        : [];
      if (clears.length > 0) {
        if (clears.length !== new Set(clears).size || clears.some((ref) => !refs.includes(ref))) {
          return stopOrThrow(throwOnFailure, `同步返回了未请求的 ${pool.label} 凭据清理引用，未清理`);
        }
        for (const ref of clears) {
          let info;
          try {
            info = await creds.describe(ref);
          } catch {
            const detail = `无法确认 ${ref} 的凭据归属，未清理`;
            await reportConflict(provider, 'credential-conflict', detail);
            return stopOrThrow(throwOnFailure, detail);
          }
          const problem = credentialProblem(info, { clearing: true });
          if (problem) {
            const detail = `${ref} ${problem}，未清理`;
            await reportConflict(provider, 'credential-conflict', detail);
            return stopOrThrow(throwOnFailure, detail);
          }
        }
        let conflict = '';
        for (const ref of clears) {
          try {
            const current = await creds.resolve(ref);
            if (!current?.value?.trim() || fingerprint(current.value) !== fingerprints[ref]) {
              conflict = `${ref} 的当前值在清理前发生变化，已拒绝清理`;
              break;
            }
            await creds.unset(ref);
          } catch {
            conflict = `${ref} 清理失败，已暂停自动切换`;
            break;
          }
          let left;
          try {
            left = await creds.resolve(ref);
          } catch {
            conflict = `${ref} 清理后无法确认是否仍生效，已暂停自动切换`;
            break;
          }
          const raw = typeof left?.value === 'string' ? left.value : '';
          if (raw.trim() && fingerprint(raw) === fingerprints[ref]) {
            conflict = `${ref} 在清理后仍由其他来源提供，已暂停自动切换`;
            break;
          }
        }
        if (typeof data.revision === 'number') {
          appliedRevision.set(pool.poolKey, data.revision);
        }
        if (conflict) {
          await reportConflict(provider, 'credential-conflict', conflict);
          return stopOrThrow(throwOnFailure, conflict);
        }
        if (throwOnFailure) throw new Error('账号已移除，已清理旧 Key 并中止重试');
        return true;
      }

      const rawWrites = Array.isArray(data.writes) ? data.writes : [];
      if (rawWrites.length === 0) {
        if (throwOnFailure) throw new Error(`同步未返回可写入的 ${pool.label} Key`);
        if (typeof data.revision === 'number') {
          appliedRevision.set(pool.poolKey, data.revision);
        }
        return true;
      }
      const writes = [];
      const writeRefs = new Set();
      for (const item of rawWrites) {
        const ref = item?.ref;
        const key = item?.key;
        if (typeof ref !== 'string' || !ref || typeof key !== 'string' || !key.trim()) {
          return stopOrThrow(throwOnFailure, `同步返回了不完整的 ${pool.label} 凭据，未写入`);
        }
        if (writeRefs.has(ref) || !refs.includes(ref)) {
          return stopOrThrow(throwOnFailure, `同步返回了重复或未请求的 ${pool.label} 凭据引用，未写入`);
        }
        writeRefs.add(ref);
        writes.push({ ref, key });
      }
      if (writes.length !== refs.length) {
        return stopOrThrow(throwOnFailure, `同步没有覆盖全部 ${pool.label} 凭据引用，未写入`);
      }

      // Check every reference before writing any of them. A credential owned by the user
      // (environment, dotenv, or an edited file value) must never be replaced silently.
      for (const { ref } of writes) {
        let info;
        try {
          info = await creds.describe(ref);
        } catch {
          const detail = `无法确认 ${ref} 的凭据状态，未写入`;
          await reportConflict(provider, 'credential-conflict', detail);
          return stopOrThrow(throwOnFailure, detail);
        }
        const problem = credentialProblem(info);
        if (problem) {
          const detail = `${ref} ${problem}，已拒绝覆盖`;
          await reportConflict(provider, 'credential-conflict', detail);
          return stopOrThrow(throwOnFailure, detail);
        }
        let resolved;
        try {
          resolved = await creds.resolve(ref);
        } catch {
          const detail = `无法确认 ${ref} 的当前值，未写入`;
          await reportConflict(provider, 'credential-conflict', detail);
          return stopOrThrow(throwOnFailure, detail);
        }
        const raw = typeof resolved?.value === 'string' ? resolved.value : '';
        const current = raw.trim() ? fingerprint(raw) : '';
        if (current !== (fingerprints[ref] ?? '')) {
          const detail = `${ref} 的当前值在同步前发生变化，已拒绝覆盖`;
          await reportConflict(provider, 'credential-conflict', detail);
          return stopOrThrow(throwOnFailure, detail);
        }
      }

      const written = [];
      let currentRef = '';
      try {
        for (const item of writes) {
          currentRef = item.ref;
          await creds.set(item.ref, item.key);
          written.push({ ...item, previous: previousValues.get(item.ref) ?? '' });
          const resolved = await creds.resolve(item.ref);
          if ((typeof resolved?.value === 'string' ? resolved.value : '').trim() !== item.key) {
            throw new Error('verify-failed');
          }
        }
      } catch {
        for (const item of written.reverse()) {
          try {
            const now = await creds.resolve(item.ref);
            if ((typeof now?.value === 'string' ? now.value : '').trim() !== item.key) continue;
            if (item.previous) await creds.set(item.ref, item.previous);
            else await creds.unset(item.ref);
          } catch {
            // 回滚尽力而为；下面报告冲突，不伪装成同步成功。
          }
        }
        const detail = `${currentRef || pool.label} 写入或校验失败，可能被外部设置覆盖`;
        await reportConflict(provider, 'credential-conflict', detail);
        return stopOrThrow(throwOnFailure, detail);
      }
      if (typeof data.revision === 'number') {
        appliedRevision.set(pool.poolKey, data.revision);
      }
      return true;
    }

    let handshake = reportHandshake();
    if (typeof ctx.inject === 'function') {
      try {
        // 凭据服务可能晚于本插件激活；服务就绪（或重载）后必须重报能力。
        ctx.inject(['credentials'], () => {
          handshake = handshake.then(reportHandshake);
        });
      } catch {
        // fail-open：拿不到注入入口时仍保留启动握手。
      }
    }

    ctx.on('agent/pre-step', async (payload, next) => {
      const provider = payload?.modelSelection?.provider;
      const pool = POOL_BY_ROUTE.get(provider);
      if (pool) {
        try {
          await checkUsageGuard(provider);
          await syncKeyPool(pool, provider);
        } catch {
          // fail-open：预同步异常不阻断用户发送。
        }
      }
      return typeof next === 'function' ? next() : undefined;
    });

    ctx.on('agent/request-finish', async (payload, next) => {
      const pass = () => (typeof next === 'function' ? next() : undefined);
      const reason = payload?.reason;
      const provider = payload?.config?.provider;
      // RATE_LIMIT（429）也上报：MiniMax 等把套餐额度用尽报成限流，由 broker 按用量读数或正文措辞确认后换号。
      const code = reason?.failure?.code;
      if (reason?.kind !== 'error' || (code !== 'QUOTA' && code !== 'RATE_LIMIT') || !isManaged(provider)) {
        return pass();
      }
      // 放弃换号的每个分支都留一行内核日志（含 broker 给的原因）：否则下次只能靠猜。
      const skip = (detail) => {
        try {
          ctx.logger?.warn?.(`account-switch: ${provider} ${detail}`);
        } catch {
          // 日志不能反过来打断这一轮。
        }
        return pass();
      };
      const pool = POOL_BY_ROUTE.get(provider);
      const handshakeKey = pool ? pool.handshakeKey : 'chatgpt';
      const poolKey = pool ? pool.poolKey : 'chatgpt';
      let ready = await handshake;
      try {
        if (!ready?.ok || (pool && ready[handshakeKey] !== true && hasCredentials(getCredentials()))) {
          handshake = handshake.then(reportHandshake);
          ready = await handshake;
        }
        if (!ready?.ok || ready[handshakeKey] !== true) return skip('限额事件未切换：握手未就绪');
        if (pool && (!hasCredentials(getCredentials()) || !configuredPoolRefs(ctx, pool)?.refs)) {
          return skip('限额事件未切换：凭据能力或模型配置不可用');
        }
      } catch {
        return skip('限额事件未切换：握手或读取模型配置异常');
      }
      const stepKey = `${payload?.agent?.id ?? 'unknown'}:${payload?.turn ?? 0}:${payload?.step ?? 0}`;
      const used = stepRetries.get(stepKey) ?? 0;
      const cap = knownAccountCounts.get(poolKey);
      if (typeof cap === 'number' && cap > 0 && used >= cap) {
        return pass();
      }

      let decision;
      try {
        decision = await postBridge(fetchImpl, bridge, '/v1/account-switch/quotaHit', {
          provider,
          instance: bridge.instance,
          attemptId: payload?.attemptId ?? '',
          startTime: payload?.startTime ?? 0,
          rateLimited: code === 'RATE_LIMIT',
          // 本池正文已写明额度用尽：用量读数滞后或读不到都不该拦住换号，交给 broker 决定冷却时间。
          quotaExhausted: code === 'RATE_LIMIT' && Boolean(pool?.quotaExhaustedText?.test(reason?.failure?.message ?? '')),
        });
      } catch {
        return skip('限额事件未切换：broker 不可达');
      }
      if (!decision?.retry) {
        return skip(`限额事件未切换：${decision?.reason ?? 'broker 无响应'}`);
      }
      if (typeof decision.accountCount === 'number' && decision.accountCount > 0) {
        knownAccountCounts.set(poolKey, decision.accountCount);
        if (used >= decision.accountCount) {
          return pass();
        }
      }
      stepRetries.set(stepKey, used + 1);
      if (stepRetries.size > 256) {
        const firstKey = stepRetries.keys().next().value;
        stepRetries.delete(firstKey);
      }

      if (pool) {
        return {
          kind: 'retry',
          beforeResend: async () => {
            await syncKeyPool(pool, provider, { force: true, throwOnFailure: true });
          },
        };
      }
      return { kind: 'retry' };
    });
  };
}

export function apply(ctx) {
  return createAccountSwitchPlugin()(ctx);
}
