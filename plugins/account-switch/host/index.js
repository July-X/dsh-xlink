// AI 账号自动切换（壳内置插件，零 peer 依赖，全程 fail-open）。
// 只做三件事：
// 1. 启动时通过回环桥上报 credentials 与 pre-step 能力；
// 2. agent/pre-step：OpenCode revision 变化时同步 API Key 到 ctx.credentials；
// 3. agent/request-finish：仅接管 QUOTA，问壳侧 broker 后返回 { kind: 'retry', beforeResend }。

export const name = 'xlink-account-switch';

const MANAGED_CHATGPT = new Set(['xlink-openai-chatgpt']);
const MANAGED_OPENCODE = new Set(['opencode', 'opencode-go']);
const DEFAULT_OPENCODE_REFS = ['OPENCODE_API_KEY', 'OPENCODE_GO_API_KEY'];

function isManaged(provider) {
  return MANAGED_CHATGPT.has(provider) || MANAGED_OPENCODE.has(provider);
}

function readBridgeConfig(env = process.env) {
  const rawUrl = env.XLINK_BUILTIN_BRIDGE_URL || env.DSH_XLINK_BUILTIN_BRIDGE_URL || '';
  const token = env.XLINK_BUILTIN_BRIDGE_TOKEN || env.DSH_XLINK_BUILTIN_BRIDGE_TOKEN || '';
  const instance = env.XLINK_ACCOUNT_SWITCH_INSTANCE || '';
  if (!rawUrl || !token) return null;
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
  });
  if (!res.ok) return null;
  const text = await res.text();
  if (!text) return null;
  return JSON.parse(text);
}

export function createAccountSwitchPlugin(deps = {}) {
  const fetchImpl = deps.fetch ?? globalThis.fetch;
  const env = deps.env ?? process.env;

  return function apply(ctx) {
    const bridge = readBridgeConfig(env);
    if (!bridge || typeof fetchImpl !== 'function' || typeof ctx?.on !== 'function') {
      return;
    }

    let appliedRevision = null;
    const knownAccountCounts = new Map();
    const stepRetries = new Map();

    const getCredentials = () => (typeof ctx.get === 'function' ? ctx.get('credentials') : ctx.credentials);

    async function reportHandshake() {
      const creds = getCredentials();
      try {
        await postBridge(fetchImpl, bridge, '/v1/account-switch/handshake', {
          protocol: 1,
          instance: bridge.instance,
          hooks: { preStep: true },
          credentials: {
            describe: typeof creds?.describe === 'function',
            set: typeof creds?.set === 'function',
            resolve: typeof creds?.resolve === 'function',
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

    async function syncOpencode(provider, { force = false, throwOnFailure = false } = {}) {
      const creds = getCredentials();
      const canCreds =
        typeof creds?.describe === 'function' &&
        typeof creds?.set === 'function' &&
        typeof creds?.resolve === 'function';
      if (!canCreds) {
        if (throwOnFailure) {
          throw new Error('当前内核缺少 ctx.credentials 能力，无法安全同步 OpenCode Key');
        }
        return false;
      }
      const data = await postBridge(fetchImpl, bridge, '/v1/account-switch/sync', {
        provider,
        instance: bridge.instance,
        appliedRevision: force ? null : appliedRevision,
        refs: DEFAULT_OPENCODE_REFS,
      });
      if (!data || data.ok === false) return false;
      if (typeof data.accountCount === 'number') {
        knownAccountCounts.set('opencode', data.accountCount);
      }
      const writes = Array.isArray(data.writes) ? data.writes : [];
      if (writes.length === 0) {
        if (typeof data.revision === 'number') appliedRevision = data.revision;
        return true;
      }
      // 先全部 describe 校验，任一不可写或来自环境变量则整体中止，避免半写。
      for (const item of writes) {
        const ref = item?.ref;
        const key = item?.key;
        if (!ref || typeof key !== 'string' || !key) continue;
        const info = await creds.describe(ref);
        if (info?.source === 'env' || info?.writable === false) {
          const detail = `${ref} 来自环境变量或不可写（source=${info?.source ?? 'unknown'}）`;
          await reportConflict(provider, 'credential-conflict', detail);
          if (throwOnFailure) throw new Error(detail);
          return false;
        }
      }
      for (const item of writes) {
        const ref = item?.ref;
        const key = item?.key;
        if (!ref || typeof key !== 'string' || !key) continue;
        await creds.set(ref, key);
        const resolved = await creds.resolve(ref);
        if (resolved?.value !== key) {
          const detail = `${ref} 写入后校验不一致，可能被环境变量或外部设置覆盖`;
          await reportConflict(provider, 'credential-conflict', detail);
          if (throwOnFailure) throw new Error(detail);
          return false;
        }
      }
      if (typeof data.revision === 'number') appliedRevision = data.revision;
      return true;
    }

    void reportHandshake();

    ctx.on('agent/pre-step', async (payload, next) => {
      const provider = payload?.modelSelection?.provider;
      if (MANAGED_OPENCODE.has(provider)) {
        try {
          await syncOpencode(provider);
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
      if (reason?.kind !== 'error' || reason?.failure?.code !== 'QUOTA' || !isManaged(provider)) {
        return pass();
      }
      const isOpencode = MANAGED_OPENCODE.has(provider);
      const poolKey = isOpencode ? 'opencode' : 'chatgpt';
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
        });
      } catch {
        return pass();
      }
      if (!decision?.retry) {
        return pass();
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

      if (isOpencode) {
        return {
          kind: 'retry',
          beforeResend: async () => {
            await syncOpencode(provider, { force: true, throwOnFailure: true });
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
