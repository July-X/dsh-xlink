import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { createAccountSwitchPlugin } from '../host/index.js';

const DEFAULT_ROUTES = {
  opencode: 'OPENCODE_API_KEY',
  'opencode-go': 'OPENCODE_GO_API_KEY',
};

function sha(value) {
  return createHash('sha256').update(value.trim()).digest('hex');
}

function modelServices(routes = DEFAULT_ROUTES, { nativeAuth = {} } = {}) {
  const entries = Object.entries(routes);
  const providers = entries.map(([provider]) => ({
    provider,
    settingsNs: provider === 'xlink-opendesign' ? 'xlink-opendesign-provider' : 'llm-pi-ai',
    settingsPath: provider === 'xlink-opendesign' ? [] : ['providers', provider],
    ...(nativeAuth[provider] ? { nativeAuth: nativeAuth[provider] } : {}),
  }));
  const profiles = Object.fromEntries(entries.map(([provider, ref]) => [
    provider,
    ref && typeof ref === 'object' ? ref : { apiKeyEnv: ref },
  ]));
  return {
    llm: { listConfigurableProviders: () => providers },
    settings: {
      describe: () => [
        { ns: 'llm-pi-ai', value: { providers: profiles } },
        ...(profiles['xlink-opendesign']
          ? [{
              ns: 'xlink-opendesign-provider',
              value: { provider: 'xlink-opendesign', apiKeyEnv: profiles['xlink-opendesign'].apiKeyEnv },
            }]
          : []),
      ],
    },
  };
}

function makeHarness({ creds, getCredentials, bridgeHandler, env, routes, modelOptions, llm, inject = true } = {}) {
  const listeners = new Map();
  const requests = [];
  const injections = [];
  const logs = [];
  const infoLogs = [];
  const services = modelServices(routes, modelOptions);
  if (llm) Object.assign(services.llm, llm);
  const ctx = {
    logger: {
      warn: (line) => logs.push(line),
      info: (line) => infoLogs.push(line),
    },
    get: (key) => {
      if (key === 'credentials') return getCredentials ? getCredentials() : creds;
      if (key === 'llm') return services.llm;
      if (key === 'settings') return services.settings;
      return undefined;
    },
    on: (event, fn) => {
      listeners.set(event, fn);
      return () => listeners.delete(event);
    },
    inject: (deps, callback) => {
      const injection = { deps, callback };
      injections.push(injection);
      return { dispose() {} };
    },
  };
  const fetch = async (url, init) => {
    const body = JSON.parse(init.body);
    requests.push({ url, auth: init.headers.authorization, body, signal: init.signal });
    const out = bridgeHandler ? await bridgeHandler(url, body) : { ok: true };
    return {
      ok: true,
      text: async () => JSON.stringify(url.endsWith('/handshake')
        ? { chatgpt: true, opencode: true, minimaxCn: true, opendesign: true, ...out } : out),
    };
  };
  const apply = createAccountSwitchPlugin({
    fetch,
    env: env ?? {
      DSH_XLINK_BUILTIN_BRIDGE_URL: 'http://127.0.0.1:45678/',
      DSH_XLINK_BUILTIN_BRIDGE_TOKEN: 'secret-token',
      XLINK_ACCOUNT_SWITCH_INSTANCE: 'dsh/default',
    },
  });
  if (!inject) delete ctx.inject;
  apply(ctx);
  return { listeners, requests, injections, logs, infoLogs };
}

function catalogLlm(catalogs) {
  return {
    listModels: async (route) => (catalogs[route] ?? []).map((model) => ({ id: model.id, name: model.name ?? model.id })),
    resolveModelInfo: async (route, id) => {
      const model = (catalogs[route] ?? []).find((entry) => entry.id === id);
      if (!model) throw new Error('model not found');
      return {
        id,
        name: model.name ?? id,
        ...(model.efforts || model.defaultEffort
          ? {
              reasoning: {
                efforts: model.efforts ?? [],
                ...(model.defaultEffort ? { defaultEffort: model.defaultEffort } : {}),
              },
            }
          : {}),
      };
    },
    isModelInCatalog: async (route, id) => (catalogs[route] ?? []).some((entry) => entry.id === id),
  };
}

function fakeAgent(initial = null) {
  let current = initial;
  const agent = {
    id: 'agent-1',
    status: 'running',
    selected: [],
    sent: [],
    model: {
      current: () => current,
      select: (selection) => {
        agent.selected.push(selection);
        current = { ...selection };
      },
    },
    send: (message, target, wakeup) => {
      agent.sent.push({ message, target, wakeup });
    },
    setCurrent: (selection) => {
      current = selection;
    },
  };
  return agent;
}

function relayFinishPayload(agent, provider, { turn = 1, step = 1, code = 'QUOTA' } = {}) {
  return {
    agent,
    turn,
    step,
    attemptId: `${provider}:${turn}:${step}`,
    startTime: 100,
    config: { provider },
    reason: { kind: 'error', failure: { code } },
  };
}

function writableOpenCodeCreds(initial = new Map()) {
  const values = new Map(initial);
  const unsets = [];
  return {
    values,
    unsets,
    creds: {
      describe: async (ref) => values.has(ref)
        ? { configured: true, source: 'file', writable: true }
        : { configured: false, writable: true },
      set: async (ref, value) => { values.set(ref, value); },
      unset: async (ref) => { unsets.push(ref); values.delete(ref); },
      resolve: async (ref) => {
        const value = values.get(ref);
        return value === undefined ? undefined : { value, source: 'file' };
      },
    },
  };
}

test('启动上报 handshake 能力；缺 bridge 时静默 fail-open', async () => {
  const creds = {
    describe: async () => ({}),
    set: async () => {},
    resolve: async () => ({}),
    unset: async () => {},
  };
  const { requests } = makeHarness({ creds });
  await new Promise((r) => setImmediate(r));
  assert.equal(requests.length, 1);
  assert.match(requests[0].url, /\/v1\/account-switch\/handshake$/);
  assert.equal(requests[0].auth, 'Bearer secret-token');
  assert.ok(requests[0].signal instanceof AbortSignal, '桥请求必须带超时 AbortSignal');
  assert.equal(requests[0].signal.aborted, false);
  assert.deepEqual(requests[0].body.credentials, {
    describe: true,
    set: true,
    resolve: true,
    unset: true,
  });
  assert.deepEqual(requests[0].body.hooks, { preStep: true, relay: false });
  assert.deepEqual(requests[0].body.catalogs, {});

  const empty = makeHarness({ env: {} });
  assert.equal(empty.listeners.size, 0);
  const legacy = makeHarness({
    env: {
      XLINK_BUILTIN_BRIDGE_URL: 'http://127.0.0.1:45678/',
      XLINK_BUILTIN_BRIDGE_TOKEN: 'secret-token',
      XLINK_ACCOUNT_SWITCH_INSTANCE: 'dsh/default',
    },
  });
  assert.equal(legacy.listeners.size, 0, '只认生产环境变量 DSH_XLINK_BUILTIN_BRIDGE_*');
});

test('握手不支持或缺凭据接口时保留原错误，不提交 quotaHit', async () => {
  for (const [provider, ready] of [['opencode-go', true], ['xlink-openai-chatgpt', false]]) {
    const { listeners, requests } = makeHarness({
      bridgeHandler: () => ({ ok: true, chatgpt: ready, opencode: ready }),
    });
    const result = await listeners.get('agent/request-finish')({
      config: { provider }, reason: { kind: 'error', failure: { code: 'QUOTA' } },
    }, () => 'pass');
    assert.equal(result, 'pass');
    assert.equal(requests.length, 1);
  }
});

test('凭据服务晚到时会重新握手并恢复 OpenCode 自动切换', async () => {
  let creds;
  const fullCreds = {
    describe: async () => ({}),
    set: async () => {},
    resolve: async () => ({}),
    unset: async () => {},
  };
  const { listeners, requests, injections } = makeHarness({
    getCredentials: () => creds,
    bridgeHandler: (url, body) => {
      if (url.endsWith('/handshake')) {
        const c = body.credentials;
        return {
          ok: true,
          chatgpt: true,
          opencode: Boolean(c.describe && c.set && c.resolve && c.unset),
        };
      }
      if (url.endsWith('/quotaHit')) return { retry: true, accountCount: 2 };
      return { ok: true };
    },
  });
  await new Promise((r) => setImmediate(r));
  assert.equal(requests.filter((r) => r.url.endsWith('/handshake')).length, 1);
  assert.equal(requests[0].body.credentials.describe, false);

  creds = fullCreds;
  const injected = injections.find((entry) => entry.deps.includes('credentials'));
  assert.ok(injected);
  assert.ok(injections.some((entry) => entry.deps.includes('llm')), 'llm 就绪后也要补报接力能力');
  await injected.callback();
  const handshakes = requests.filter((r) => r.url.endsWith('/handshake'));
  assert.equal(handshakes.length, 2);
  assert.equal(handshakes[1].body.credentials.unset, true);

  const result = await listeners.get('agent/request-finish')({
    agent: { id: 'a-late' },
    turn: 1,
    step: 1,
    attemptId: 's:1',
    startTime: 100,
    config: { provider: 'opencode-go' },
    reason: { kind: 'error', failure: { code: 'QUOTA' } },
  }, () => 'pass');
  assert.equal(result.kind, 'retry');
  assert.equal(requests.filter((r) => r.url.endsWith('/quotaHit')).length, 1);
});

test('启动握手尚未返回时注入凭据，后续握手串行读取最新能力', async () => {
  let creds;
  let release;
  const pending = new Promise(resolve => { release = resolve; });
  const applied = [];
  const { requests, injections } = makeHarness({
    getCredentials: () => creds,
    bridgeHandler: async (_, body) => {
      if (!body.credentials.set) await pending;
      applied.push(body.credentials.set);
      return { ok: true, opencode: body.credentials.set };
    },
  });
  injections[0].callback();
  creds = writableOpenCodeCreds().creds;
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(requests.length, 1);
  release();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(applied, [false, true]);
});

test('宿主没有 inject 时，额度事件会为晚到的凭据补握手', async () => {
  let creds;
  const { requests, listeners } = makeHarness({
    inject: false,
    getCredentials: () => creds,
    bridgeHandler: (url, body) => url.endsWith('/handshake')
      ? { ok: true, opencode: body.credentials.set }
      : { retry: true, accountCount: 2 },
  });
  creds = writableOpenCodeCreds().creds;
  const result = await listeners.get('agent/request-finish')({
    config: { provider: 'opencode-go' }, reason: { kind: 'error', failure: { code: 'QUOTA' } },
  });
  assert.equal(result.kind, 'retry');
  assert.deepEqual(requests.map(r => r.body.credentials?.set), [false, true, undefined]);
  assert.ok(requests[2].url.endsWith('/quotaHit'));
});

test('握手临时失败会在下一次额度事件前重试', async () => {
  let handshakeCalls = 0;
  const { listeners, requests } = makeHarness({
    bridgeHandler: (url) => {
      if (url.endsWith('/handshake')) {
        handshakeCalls += 1;
        return handshakeCalls === 1 ? { ok: false, error: 'temporary' } : { ok: true };
      }
      if (url.endsWith('/quotaHit')) return { retry: true, accountCount: 2 };
      return { ok: true };
    },
  });
  const result = await listeners.get('agent/request-finish')({
    agent: { id: 'a-retry' },
    turn: 1,
    step: 1,
    attemptId: 's:1',
    startTime: 100,
    config: { provider: 'xlink-openai-chatgpt' },
    reason: { kind: 'error', failure: { code: 'QUOTA' } },
  }, () => 'pass');
  assert.equal(result.kind, 'retry');
  assert.equal(handshakeCalls, 2);
  assert.equal(requests.filter((r) => r.url.endsWith('/quotaHit')).length, 1);
});

test('ChatGPT 仅接管 QUOTA；非 QUOTA、非托管路由与无候选直接透传 next()', async () => {
  const { listeners } = makeHarness({
    bridgeHandler: (url) => {
      if (url.endsWith('/quotaHit')) {
        return { retry: true, accountCount: 2, activeAccountId: 'u2' };
      }
      return { ok: true };
    },
  });
  const finish = listeners.get('agent/request-finish');
  let nextCalls = 0;
  const next = async () => {
    ++nextCalls;
    return { kind: 'next' };
  };

  await finish({ config: { provider: 'xlink-openai-chatgpt' }, reason: { kind: 'error', failure: { code: 'RATE_LIMIT' } } }, next);
  await finish({ config: { provider: 'xlink-openai-chatgpt' }, reason: { kind: 'error', failure: { code: 'SERVER' } } }, next);
  await finish({ config: { provider: 'xlink-openai-chatgpt' }, reason: { kind: 'aborted', failure: { code: 'QUOTA' } } }, next);
  await finish({ config: { provider: 'other-provider' }, reason: { kind: 'error', failure: { code: 'QUOTA' } } }, next);
  assert.equal(nextCalls, 3);

  const res = await finish(
    {
      agent: { id: 'a1' },
      turn: 1,
      step: 1,
      attemptId: 's:1',
      startTime: 100,
      config: { provider: 'xlink-openai-chatgpt' },
      reason: { kind: 'error', failure: { code: 'QUOTA' } },
    },
    next,
  );
  assert.deepEqual(res, { kind: 'retry' });

  await finish(
    { agent: { id: 'a1' }, turn: 1, step: 1, attemptId: 's:2', startTime: 200, config: { provider: 'xlink-openai-chatgpt' }, reason: { kind: 'error', failure: { code: 'QUOTA' } } },
    next,
  );
  const capped = await finish(
    { agent: { id: 'a1' }, turn: 1, step: 1, attemptId: 's:3', startTime: 300, config: { provider: 'xlink-openai-chatgpt' }, reason: { kind: 'error', failure: { code: 'QUOTA' } } },
    next,
  );
  assert.deepEqual(capped, { kind: 'next' });
});

test('RATE_LIMIT 也上报 quotaHit 并标记 rateLimited，由 broker 决定是否换号', async () => {
  const quotaBodies = [];
  const { listeners, logs } = makeHarness({
    bridgeHandler: (url, body) => {
      if (url.endsWith('/quotaHit')) {
        quotaBodies.push(body);
        return { retry: false, reason: 'rate-limit-not-exhausted' };
      }
      return { ok: true };
    },
  });
  const result = await listeners.get('agent/request-finish')({
    agent: { id: 'a1' }, turn: 1, step: 1, attemptId: 's:1', startTime: 100,
    config: { provider: 'xlink-openai-chatgpt' },
    reason: { kind: 'error', failure: { code: 'RATE_LIMIT' } },
  }, () => 'pass');
  assert.equal(result, 'pass');
  assert.deepEqual(quotaBodies, [{
    provider: 'xlink-openai-chatgpt',
    instance: 'dsh/default',
    attemptId: 's:1',
    startTime: 100,
    rateLimited: true,
    quotaExhausted: false,
  }]);
  assert.deepEqual(logs, ['account-switch: xlink-openai-chatgpt 限额事件未切换：rate-limit-not-exhausted']);
});

test('只有 MiniMax 国内站的额度用尽措辞才带 quotaExhausted', async () => {
  const quotaBodies = [];
  const { listeners } = makeHarness({
    routes: { 'minimax-cn': 'MINIMAX_CN_API_KEY', 'opencode-go': 'OPENCODE_GO_API_KEY' },
    creds: {
      describe: async () => ({ configured: false, writable: true }),
      set: async () => {},
      resolve: async () => undefined,
      unset: async () => {},
    },
    bridgeHandler: (url, body) => {
      if (url.endsWith('/quotaHit')) {
        quotaBodies.push(body);
        return { retry: false, reason: 'rate-limit-not-exhausted' };
      }
      return { ok: true };
    },
  });
  const finish = (provider, step, message) => listeners.get('agent/request-finish')({
    agent: { id: 'a1' }, turn: 1, step, attemptId: `${provider}:${step}`, startTime: 100,
    config: { provider },
    reason: { kind: 'error', failure: { code: 'RATE_LIMIT', message } },
  }, () => 'pass');
  const exhausted = '429 {"type":"error","error":{"type":"rate_limit_error","message":"当前已达到 Token Plan 用量上限。 (2067)"}}';
  const transient = '429 {"type":"error","error":{"type":"rate_limit_error","message":"触发限流，请稍后再试 (1002)"}}';
  await finish('minimax-cn', 1, exhausted);
  await finish('minimax-cn', 2, transient);
  await finish('opencode-go', 3, exhausted);
  await finish('xlink-openai-chatgpt', 4, exhausted);
  assert.deepEqual(quotaBodies.map((body) => [body.provider, body.quotaExhausted]), [
    ['minimax-cn', true],
    ['minimax-cn', false],
    ['opencode-go', false],
    ['xlink-openai-chatgpt', false],
  ]);
});

test('OpenCode 只读取 opencode-go 的实际 apiKeyEnv，忽略 opencode Zen 路线', async () => {
  const routes = {
    opencode: 'CUSTOM_ZEN_KEY',
    'opencode-go': 'CUSTOM_GO_KEY',
  };
  const { creds, values } = writableOpenCodeCreds(new Map([
    ['CUSTOM_ZEN_KEY', 'sk-old'],
    ['CUSTOM_GO_KEY', 'sk-old'],
  ]));
  let syncRequest;
  const { listeners } = makeHarness({
    creds,
    routes,
    bridgeHandler: (url, body) => {
      if (url.endsWith('/sync') && !body.conflict) {
        syncRequest = body;
        return {
          ok: true,
          revision: 3,
          accountCount: 2,
          writes: body.refs.map((ref) => ({ ref, key: 'sk-new-2222' })),
        };
      }
      return { ok: true };
    },
  });
  await listeners.get('agent/pre-step')({ modelSelection: { provider: 'opencode-go' } }, async () => {});
  assert.deepEqual(syncRequest.refs, ['CUSTOM_GO_KEY']);
  assert.deepEqual(syncRequest.fingerprints, { CUSTOM_GO_KEY: sha('sk-old') });
  assert.equal(values.get('CUSTOM_ZEN_KEY'), 'sk-old', 'Zen 路线凭据不得被改动');
  assert.equal(values.get('CUSTOM_GO_KEY'), 'sk-new-2222');
});

for (const clearing of [false, true]) {
  test(`并发 pre-step 在${clearing ? '清理' : '写入'}后重新读取指纹，不误报冲突`, async () => {
    const ref = 'CUSTOM_KEY';
    const { creds, values } = writableOpenCodeCreds(new Map([[ref, 'old']]));
    const syncs = [];
    const { listeners } = makeHarness({
      creds,
      routes: { 'opencode-go': ref },
      bridgeHandler: (url, body) => {
        if (!url.endsWith('/sync')) return { ok: true };
        syncs.push(body);
        if (syncs.length > 1) return { ok: true, revision: 2 };
        return { ok: true, revision: 2, ...(clearing
          ? { clears: [ref] } : { writes: [{ ref, key: 'new' }] }) };
      },
    });
    const step = () => listeners.get('agent/pre-step')({ modelSelection: { provider: 'opencode-go' } });
    await Promise.all([step(), step()]);
    assert.deepEqual(syncs.map(s => s.conflict), [undefined, undefined]);
    assert.deepEqual(syncs.map(s => s.fingerprints), [{ [ref]: sha('old') }, clearing ? {} : { [ref]: sha('new') }]);
    assert.equal(syncs[1].appliedRevision, 2);
    assert.equal(values.get(ref), clearing ? undefined : 'new');
  });
}

test('外部来源（.env）凭据在写入前被拒绝，不会覆盖', async () => {
  const conflicts = [];
  let setCalls = 0;
  const creds = {
    describe: async () => ({ configured: true, source: 'project-env', writable: true }),
    set: async () => { setCalls += 1; },
    unset: async () => { throw new Error('unexpected unset'); },
    resolve: async () => ({ value: 'sk-user' }),
  };
  const { listeners } = makeHarness({
    creds,
    bridgeHandler: (url, body) => {
      if (url.endsWith('/sync') && body.conflict) {
        conflicts.push(body.conflict);
        return { ok: true };
      }
      if (url.endsWith('/sync')) {
        return {
          ok: true,
          revision: 2,
          accountCount: 2,
          writes: body.refs.map((ref) => ({ ref, key: 'sk-pool' })),
        };
      }
      return { ok: true };
    },
  });
  await listeners.get('agent/pre-step')({ modelSelection: { provider: 'opencode-go' } }, async () => {});
  assert.equal(setCalls, 0);
  assert.equal(conflicts.length, 1);
  assert.match(conflicts[0].detail, /project-env|不可写/);
});

test('broker 的归属冲突不会继续写入', async () => {
  let setCalls = 0;
  let conflictReports = 0;
  const { creds } = writableOpenCodeCreds();
  const { listeners } = makeHarness({
    creds,
    bridgeHandler: (url, body) => {
      if (url.endsWith('/sync')) {
        if (body.conflict) {
          conflictReports += 1;
          return { ok: true };
        }
        return {
          ok: true,
          revision: 2,
          accountCount: 2,
          conflict: true,
          conflictDetail: 'OPENCODE_API_KEY 当前值不属于账号池',
        };
      }
      return { ok: true };
    },
  });
  creds.set = async () => { setCalls += 1; };
  await listeners.get('agent/pre-step')({ modelSelection: { provider: 'opencode-go' } }, async () => {});
  assert.equal(setCalls, 0);
  assert.equal(conflictReports, 0);
});

test('移除最后一个账号后按 clears 清理已管理的引用', async () => {
  const initial = new Map([['OPENCODE_GO_API_KEY', 'sk-old']]);
  const { creds, values, unsets } = writableOpenCodeCreds(initial);
  const { listeners } = makeHarness({
    creds,
    bridgeHandler: (url, body) => {
      if (url.endsWith('/sync')) {
        return { ok: true, revision: 4, accountCount: 0, clears: body.refs };
      }
      return { ok: true };
    },
  });
  await listeners.get('agent/pre-step')({ modelSelection: { provider: 'opencode-go' } }, async () => {});
  assert.equal(values.size, 0);
  assert.deepEqual(unsets, ['OPENCODE_GO_API_KEY']);
});

test('OpenCode 写入前检查引用来源，发现环境来源就拒绝整次写入', async () => {
  const conflicts = [];
  let unsets = 0;
  const values = new Map([['OPENCODE_GO_API_KEY', 'sk-old']]);
  const creds = {
    describe: async () => ({ configured: true, source: 'env', writable: true }),
    set: async (ref, value) => { throw new Error('must not write env'); },
    unset: async (ref) => { unsets += 1; values.delete(ref); },
    resolve: async (ref) => {
      const value = values.get(ref);
      return value === undefined ? undefined : { value, source: 'file' };
    },
  };
  const { listeners } = makeHarness({
    creds,
    bridgeHandler: (url, body) => {
      if (url.endsWith('/sync') && body.conflict) {
        conflicts.push(body.conflict);
        return { ok: true };
      }
      if (url.endsWith('/sync')) {
        return {
          ok: true,
          revision: 5,
          accountCount: 2,
          writes: body.refs.map((ref) => ({ ref, key: 'sk-new' })),
        };
      }
      return { ok: true };
    },
  });
  await listeners.get('agent/pre-step')({ modelSelection: { provider: 'opencode-go' } }, async () => {});
  assert.equal(values.get('OPENCODE_GO_API_KEY'), 'sk-old');
  assert.equal(unsets, 0);
  assert.equal(conflicts.length, 1);
  assert.match(conflicts[0].detail, /env/);
});

test('写入后回读抛错时恢复原值并上报冲突', async () => {
  const initial = new Map([['OPENCODE_GO_API_KEY', 'old']]);
  const { creds, values } = writableOpenCodeCreds(initial);
  const resolve = creds.resolve;
  let failed = false;
  creds.resolve = async (ref) => {
    if (!failed && ref === 'OPENCODE_GO_API_KEY' && values.get(ref) === 'new') {
      failed = true;
      throw new Error('read failed');
    }
    return resolve(ref);
  };
  const { listeners, requests } = makeHarness({
    creds,
    bridgeHandler: (_, body) => ({ ok: true, writes: body.refs?.map(ref => ({ ref, key: 'new' })) }),
  });
  await listeners.get('agent/pre-step')({ modelSelection: { provider: 'opencode-go' } });
  assert.ok(failed);
  assert.deepEqual(values, initial);
  assert.equal(requests.at(-1).body.conflict.code, 'credential-conflict');
});

test('OpenCode 写入失败时保留原值并上报冲突', async () => {
  const conflicts = [];
  const values = new Map([['OPENCODE_GO_API_KEY', 'sk-old']]);
  const creds = {
    describe: async () => ({ configured: true, source: 'file', writable: true }),
    set: async (ref, value) => {
      throw new Error('disk full');
    },
    unset: async (ref) => { values.delete(ref); },
    resolve: async (ref) => {
      const value = values.get(ref);
      return value === undefined ? undefined : { value, source: 'file' };
    },
  };
  const { listeners } = makeHarness({
    creds,
    bridgeHandler: (url, body) => {
      if (url.endsWith('/sync') && body.conflict) {
        conflicts.push(body.conflict);
        return { ok: true };
      }
      if (url.endsWith('/sync')) {
        return {
          ok: true,
          revision: 5,
          accountCount: 2,
          writes: body.refs.map((ref) => ({ ref, key: 'sk-new' })),
        };
      }
      return { ok: true };
    },
  });
  await listeners.get('agent/pre-step')({ modelSelection: { provider: 'opencode-go' } }, async () => {});
  assert.equal(values.get('OPENCODE_GO_API_KEY'), 'sk-old');
  assert.equal(conflicts.length, 1);
  assert.match(conflicts[0].detail, /写入或校验失败/);
});

test('OpenCode beforeResend 校验 describe 与 resolve，失败中止重试并上报冲突', async () => {
  const conflicts = [];
  const written = new Map();
  let mode = 'ok';
  let unsets = 0;
  const creds = {
    describe: async () => (mode === 'env'
      ? { configured: true, source: 'env', writable: true }
      : { configured: true, source: 'file', writable: true }),
    set: async (ref, val) => written.set(ref, val),
    unset: async (ref) => { unsets += 1; written.delete(ref); },
    resolve: async (ref) => ({ value: mode === 'mismatch' ? 'wrong-key' : written.get(ref) }),
  };
  const { listeners } = makeHarness({
    creds,
    bridgeHandler: (url, body) => {
      if (url.endsWith('/sync')) {
        if (body.conflict) {
          conflicts.push(body.conflict);
          return { ok: true };
        }
        return {
          ok: true,
          revision: 2,
          accountCount: 2,
          writes: body.refs.map((ref) => ({ ref, key: 'sk-new-2222' })),
        };
      }
      if (url.endsWith('/quotaHit')) return { retry: true, accountCount: 2, revision: 2 };
      return { ok: true };
    },
  });

  const finish = listeners.get('agent/request-finish');
  const action = await finish(
    { agent: { id: 'a2' }, turn: 1, step: 1, attemptId: 's:1', startTime: 100, config: { provider: 'opencode-go' }, reason: { kind: 'error', failure: { code: 'QUOTA' } } },
    async () => undefined,
  );
  assert.equal(action.kind, 'retry');
  assert.equal(typeof action.beforeResend, 'function');
  await action.beforeResend();
  assert.equal(written.get('OPENCODE_GO_API_KEY'), 'sk-new-2222');
  assert.equal(written.get('OPENCODE_API_KEY'), undefined, 'Zen 路线不参与同步');

  mode = 'env';
  await assert.rejects(() => action.beforeResend(), /来源为 env|不可写/);
  assert.equal(conflicts.length, 1);

  mode = 'mismatch';
  await assert.rejects(() => action.beforeResend(), /校验失败/);
  assert.equal(conflicts.length, 2);
  assert.equal(unsets, 0);
});

test('OpenCode beforeResend 在接口失败或强制同步无写入时中止重试', async () => {
  for (const [syncReply, pattern] of [
    [{ ok: false, error: 'state_unavailable' }, /state_unavailable/],
    [{ ok: true, revision: 2, accountCount: 2 }, /未返回可写/],
  ]) {
    const { creds } = writableOpenCodeCreds();
    const { listeners } = makeHarness({
      creds,
      bridgeHandler: (url) => {
        if (url.endsWith('/sync')) return syncReply;
        if (url.endsWith('/quotaHit')) return { retry: true, accountCount: 2 };
        return { ok: true };
      },
    });
    const finish = listeners.get('agent/request-finish');
    const action = await finish(
      { agent: { id: 'a3' }, turn: 1, step: 1, attemptId: 's:1', startTime: 100, config: { provider: 'opencode-go' }, reason: { kind: 'error', failure: { code: 'QUOTA' } } },
      async () => undefined,
    );
    await assert.rejects(() => action.beforeResend(), pattern);
  }
});

test('OpenCode pre-step 先循环处理用量阈值切换，再同步最终账号', async () => {
  const { creds, values } = writableOpenCodeCreds(new Map([
    ['OPENCODE_GO_API_KEY', 'sk-old'],
  ]));
  let guardCalls = 0;
  let syncCalls = 0;
  const { listeners } = makeHarness({
    creds,
    bridgeHandler: (url, body) => {
      if (url.endsWith('/usageGuard')) {
        guardCalls += 1;
        return { switched: guardCalls <= 3, accountCount: 3, revision: guardCalls };
      }
      if (url.endsWith('/sync')) {
        syncCalls += 1;
        return {
          ok: true,
          revision: guardCalls,
          accountCount: 3,
          writes: body.refs.map((ref) => ({ ref, key: 'sk-final' })),
        };
      }
      return { ok: true };
    },
  });
  await listeners.get('agent/pre-step')({ modelSelection: { provider: 'opencode-go' } }, async () => {});
  assert.equal(guardCalls, 4);
  assert.equal(syncCalls, 1);
  assert.equal(values.get('OPENCODE_GO_API_KEY'), 'sk-final');
  assert.equal(values.get('OPENCODE_API_KEY'), undefined);
});


test('忽略 minimax 国际站、minimax-2api 与未知路由', async () => {
  const { creds } = writableOpenCodeCreds(new Map([
    ['MINIMAX_CN_API_KEY', 'sk-cn'],
  ]));
  const { listeners, requests } = makeHarness({
    creds,
    routes: { 'minimax-cn': 'MINIMAX_CN_API_KEY' },
    bridgeHandler: (url) => {
      if (url.endsWith('/quotaHit')) return { retry: true, accountCount: 2 };
      return { ok: true };
    },
  });
  const finish = listeners.get('agent/request-finish');
  const preStep = listeners.get('agent/pre-step');
  for (const provider of ['minimax', 'minimax-en', 'minimax-2api', 'minimax_cn', 'openai']) {
    const result = await finish({
      agent: { id: 'ignored' },
      turn: 1,
      step: 1,
      attemptId: 'a1',
      startTime: 100,
      config: { provider },
      reason: { kind: 'error', failure: { code: 'QUOTA' } },
    }, () => 'pass');
    assert.equal(result, 'pass', provider);
    await preStep({ modelSelection: { provider } }, async () => undefined);
  }
  assert.equal(requests.filter((r) => r.url.endsWith('/quotaHit')).length, 0);
  assert.equal(requests.filter((r) => r.url.endsWith('/usageGuard')).length, 0);
  assert.equal(requests.filter((r) => r.url.endsWith('/sync')).length, 0);
});

test('MiniMax-CN 路由同步独立 Key 并只触发自身的用量保护', async () => {
  const { creds, values } = writableOpenCodeCreds(new Map([
    ['MINIMAX_CN_API_KEY', 'sk-old'],
  ]));
  const { listeners, requests } = makeHarness({
    creds,
    routes: { 'minimax-cn': 'MINIMAX_CN_API_KEY' },
    bridgeHandler: (url, body) => {
      if (url.endsWith('/usageGuard')) return { switched: false };
      if (url.endsWith('/sync')) {
        return {
          ok: true,
          revision: 7,
          accountCount: 2,
          writes: body.refs.map((ref) => ({ ref, key: 'sk-minimax-new' })),
        };
      }
      return { ok: true };
    },
  });
  await listeners.get('agent/pre-step')({ modelSelection: { provider: 'minimax-cn' } }, async () => {});
  const guard = requests.find((r) => r.url.endsWith('/usageGuard'));
  assert.deepEqual(guard.body, { provider: 'minimax-cn', instance: 'dsh/default' });
  const sync = requests.find((r) => r.url.endsWith('/sync'));
  assert.equal(sync.body.provider, 'minimax-cn');
  assert.deepEqual(sync.body.refs, ['MINIMAX_CN_API_KEY']);
  assert.deepEqual(sync.body.fingerprints, { MINIMAX_CN_API_KEY: sha('sk-old') });
  assert.equal(sync.body.appliedRevision, null);
  assert.equal(values.get('MINIMAX_CN_API_KEY'), 'sk-minimax-new');
});

test('OpenDesign 路由同步 OPENDESIGN_API_KEY 并用 opendesign 标识上报限额与用量保护', async () => {
  const { creds, values } = writableOpenCodeCreds(new Map([
    ['OPENDESIGN_API_KEY', 'sk-od-old'],
  ]));
  const { listeners, requests } = makeHarness({
    creds,
    routes: { 'xlink-opendesign': 'OPENDESIGN_API_KEY' },
    bridgeHandler: (url, body) => {
      if (url.endsWith('/usageGuard')) return { switched: false };
      if (url.endsWith('/sync')) {
        return {
          ok: true,
          revision: 3,
          accountCount: 2,
          writes: body.refs.map((ref) => ({ ref, key: 'sk-od-new' })),
        };
      }
      if (url.endsWith('/quotaHit')) return { retry: true, accountCount: 2 };
      return { ok: true };
    },
  });
  await listeners.get('agent/pre-step')({ modelSelection: { provider: 'xlink-opendesign' } }, async () => {});
  const guard = requests.find((r) => r.url.endsWith('/usageGuard'));
  assert.deepEqual(guard.body, { provider: 'xlink-opendesign', instance: 'dsh/default' });
  const sync = requests.find((r) => r.url.endsWith('/sync'));
  assert.equal(sync.body.provider, 'xlink-opendesign');
  assert.deepEqual(sync.body.refs, ['OPENDESIGN_API_KEY']);
  assert.equal(values.get('OPENDESIGN_API_KEY'), 'sk-od-new');

  const finish = listeners.get('agent/request-finish');
  const action = await finish({
    agent: { id: 'od-agent' },
    turn: 1,
    step: 1,
    attemptId: 'od:1:1',
    startTime: 100,
    config: { provider: 'xlink-opendesign' },
    reason: { kind: 'error', failure: { code: 'QUOTA' } },
  }, async () => undefined);
  assert.equal(action.kind, 'retry');
  const quotaHit = requests.find((r) => r.url.endsWith('/quotaHit'));
  assert.equal(quotaHit.body.provider, 'xlink-opendesign');
});

test('MiniMax-CN 内置路由未写 apiKeyEnv 时回退唯一原生默认 env，自定义多 env 不猜', async () => {
  const { creds, values } = writableOpenCodeCreds(new Map([
    ['MINIMAX_CN_API_KEY', 'sk-old'],
  ]));
  const { listeners, requests } = makeHarness({
    creds,
    routes: { 'minimax-cn': {} },
    modelOptions: {
      nativeAuth: { 'minimax-cn': { env: ['MINIMAX_CN_API_KEY'] } },
    },
    bridgeHandler: (url, body) => {
      if (url.endsWith('/sync')) {
        if (body.conflict) return { ok: true };
        return {
          ok: true,
          revision: 3,
          accountCount: 1,
          writes: body.refs.map((ref) => ({ ref, key: 'sk-fallback' })),
        };
      }
      return { ok: true };
    },
  });
  await listeners.get('agent/pre-step')({ modelSelection: { provider: 'minimax-cn' } }, async () => {});
  const sync = requests.find((r) => r.url.endsWith('/sync') && !r.body.conflict);
  assert.deepEqual(sync.body.refs, ['MINIMAX_CN_API_KEY']);
  assert.equal(values.get('MINIMAX_CN_API_KEY'), 'sk-fallback');

  const ambiguous = writableOpenCodeCreds(new Map([
    ['MINIMAX_CN_API_KEY', 'sk-old'],
  ]));
  let setCalls = 0;
  ambiguous.creds.set = async () => { setCalls += 1; };
  const harness = makeHarness({
    creds: ambiguous.creds,
    routes: { 'minimax-cn': {} },
    modelOptions: {
      nativeAuth: { 'minimax-cn': { env: ['MINIMAX_A', 'MINIMAX_B'] } },
    },
    bridgeHandler: (url) => {
      if (url.endsWith('/sync')) return { ok: true };
      return { ok: true };
    },
  });
  await harness.listeners.get('agent/pre-step')(
    { modelSelection: { provider: 'minimax-cn' } },
    async () => {},
  );
  assert.equal(setCalls, 0);
  const conflict = harness.requests.find((r) => r.url.endsWith('/sync') && r.body.conflict);
  assert.equal(conflict.body.conflict.code, 'credential-config');
  assert.match(conflict.body.conflict.detail, /MiniMax-CN.*apiKeyEnv/);
});

test('两个账号池的 appliedRevision 相互隔离，不被彼此同步版本覆盖', async () => {
  const { creds } = writableOpenCodeCreds(new Map([
    ['OPENCODE_API_KEY', 'sk-oc'],
    ['MINIMAX_CN_API_KEY', 'sk-mm'],
  ]));
  const observed = [];
  const { listeners } = makeHarness({
    creds,
    routes: {
      'opencode-go': 'OPENCODE_GO_API_KEY',
      'minimax-cn': 'MINIMAX_CN_API_KEY',
    },
    bridgeHandler: (url, body) => {
      if (url.endsWith('/usageGuard')) return { switched: false };
      if (url.endsWith('/sync')) {
        observed.push({
          provider: body.provider,
          appliedRevision: body.appliedRevision,
        });
        return {
          ok: true,
          revision: body.provider === 'minimax-cn' ? 20 : 10,
          accountCount: 1,
          writes: body.refs.map((ref) => ({ ref, key: body.provider === 'minimax-cn' ? 'sk-mm-2' : 'sk-oc-2' })),
        };
      }
      return { ok: true };
    },
  });
  const preStep = listeners.get('agent/pre-step');
  await preStep({ modelSelection: { provider: 'opencode-go' } }, async () => {});
  await preStep({ modelSelection: { provider: 'minimax-cn' } }, async () => {});
  await preStep({ modelSelection: { provider: 'opencode-go' } }, async () => {});
  await preStep({ modelSelection: { provider: 'minimax-cn' } }, async () => {});
  assert.deepEqual(observed, [
    { provider: 'opencode-go', appliedRevision: null },
    { provider: 'minimax-cn', appliedRevision: null },
    { provider: 'opencode-go', appliedRevision: 10 },
    { provider: 'minimax-cn', appliedRevision: 20 },
  ]);
});

test('MiniMax-CN QUOTA 切换重试并在 beforeResend 强制同步新 Key', async () => {
  const { creds, values } = writableOpenCodeCreds(new Map([
    ['MINIMAX_CN_API_KEY', 'sk-old'],
  ]));
  const quotaBodies = [];
  let syncMode = 'plain';
  const { listeners, requests } = makeHarness({
    creds,
    routes: { 'minimax-cn': 'MINIMAX_CN_API_KEY' },
    bridgeHandler: (url, body) => {
      if (url.endsWith('/quotaHit')) {
        quotaBodies.push(body);
        return { retry: true, accountCount: 2, revision: 8 };
      }
      if (url.endsWith('/sync')) {
        if (syncMode === 'plain') return { ok: true, revision: 7, accountCount: 2 };
        return {
          ok: true,
          revision: 8,
          accountCount: 2,
          writes: body.refs.map((ref) => ({ ref, key: 'sk-minimax-next' })),
        };
      }
      return { ok: true };
    },
  });
  const action = await listeners.get('agent/request-finish')({
    agent: { id: 'mm-agent' },
    turn: 1,
    step: 1,
    attemptId: 'mm:1',
    startTime: 100,
    config: { provider: 'minimax-cn' },
    reason: { kind: 'error', failure: { code: 'QUOTA' } },
  }, () => 'pass');
  assert.equal(action.kind, 'retry');
  assert.equal(typeof action.beforeResend, 'function');
  assert.deepEqual(quotaBodies, [{
    provider: 'minimax-cn',
    instance: 'dsh/default',
    attemptId: 'mm:1',
    startTime: 100,
    rateLimited: false,
    quotaExhausted: false,
  }]);
  assert.equal(requests.filter((r) => r.url.endsWith('/quotaHit')).length, 1);

  syncMode = 'force';
  await action.beforeResend();
  const forced = requests.filter((r) => r.url.endsWith('/sync')).at(-1);
  assert.equal(forced.body.provider, 'minimax-cn');
  assert.equal(forced.body.appliedRevision, null);
  assert.equal(values.get('MINIMAX_CN_API_KEY'), 'sk-minimax-next');

  const rateLimit = await listeners.get('agent/request-finish')({
    agent: { id: 'mm-agent' },
    turn: 1,
    step: 2,
    attemptId: 'mm:2',
    startTime: 200,
    config: { provider: 'minimax-cn' },
    reason: { kind: 'error', failure: { code: 'RATE_LIMIT' } },
  }, () => 'pass');
  assert.equal(rateLimit.kind, 'retry');
  assert.equal(requests.filter((r) => r.url.endsWith('/quotaHit')).length, 2);
  assert.equal(quotaBodies[1].rateLimited, true, '限流上报必须带 rateLimited 标记');
});

test('MiniMax-CN 握手 minimaxCn 未就绪时保留原错误', async () => {
  const { listeners, requests } = makeHarness({
    bridgeHandler: (url) => {
      if (url.endsWith('/handshake')) {
        return { ok: true, minimaxCn: false };
      }
      if (url.endsWith('/quotaHit')) return { retry: true, accountCount: 2 };
      return { ok: true };
    },
  });
  const result = await listeners.get('agent/request-finish')({
    config: { provider: 'minimax-cn' },
    reason: { kind: 'error', failure: { code: 'QUOTA' } },
  }, () => 'pass');
  assert.equal(result, 'pass');
  assert.equal(requests.length, 1);
});

test('握手上报 relay 能力与各路由模型目录，单个路由或模型失败不阻断', async () => {
  const llm = catalogLlm({
    'opencode-go': [
      { id: 'good', name: 'Good', efforts: [{ id: 'low', name: '低' }, { id: 'high', name: '高' }], defaultEffort: 'high' },
      { id: 'bad', name: 'Bad' },
    ],
    'xlink-openai-chatgpt': [{ id: 'gpt-5', name: 'GPT-5', efforts: [{ id: 'high', name: '高' }] }],
  });
  const baseList = llm.listModels;
  llm.listModels = async (route) => {
    if (route === 'minimax-cn') throw new Error('offline');
    return baseList(route);
  };
  const baseResolve = llm.resolveModelInfo;
  llm.resolveModelInfo = async (route, id) => {
    if (route === 'opencode-go' && id === 'bad') throw new Error('boom');
    return baseResolve(route, id);
  };
  const { requests } = makeHarness({ llm });
  for (let i = 0; i < 10 && requests.filter((request) => request.url.endsWith('/handshake')).length < 2; i += 1) {
    await new Promise((resolve) => setImmediate(resolve));
  }
  const handshakes = requests.filter((request) => request.url.endsWith('/handshake'));
  assert.equal(handshakes.length, 2, '基础握手先发，目录随后补发握手');
  assert.deepEqual(handshakes[0].body.catalogs, {}, '目录收集不阻塞基础握手');
  const handshake = handshakes.at(-1);
  assert.ok(handshake);
  assert.deepEqual(handshake.body.hooks, { preStep: true, relay: true });
  assert.deepEqual(handshake.body.catalogs['opencode-go'], [{
    id: 'good',
    name: 'Good',
    efforts: [{ id: 'low', name: '低' }, { id: 'high', name: '高' }],
    defaultEffort: 'high',
  }]);
  assert.deepEqual(handshake.body.catalogs['xlink-openai-chatgpt'], [{
    id: 'gpt-5',
    name: 'GPT-5',
    efforts: [{ id: 'high', name: '高' }],
  }]);
  assert.equal(handshake.body.catalogs.opencode, undefined, 'Zen 路线不在目录采集范围内');
  assert.equal(handshake.body.catalogs['minimax-cn'], undefined);
});

test('额度类失败触发跨厂商接力：校验目录后 select 到 B，visited 传给下一次 relay', async () => {
  const creds = writableOpenCodeCreds().creds;
  const relayBodies = [];
  const { listeners, logs, infoLogs } = makeHarness({
    creds,
    llm: catalogLlm({
      'opencode-go': [{ id: 'kimi-k2', name: 'Kimi K2', efforts: [{ id: 'high', name: '高' }], defaultEffort: 'high' }],
    }),
    bridgeHandler: (url, body) => {
      if (url.endsWith('/quotaHit')) return { retry: false, reason: 'no-other-account' };
      if (url.endsWith('/relay')) {
        relayBodies.push(body);
        if (body.current === 'chatgpt') {
          return {
            reason: 'ok',
            next: { provider: 'opencode', route: 'opencode-go', model: 'kimi-k2', reasoningEffort: 'high' },
          };
        }
        return { reason: 'all-visited' };
      }
      return { ok: true };
    },
  });
  const agent = fakeAgent();
  const finish = listeners.get('agent/request-finish');
  const result = await finish(relayFinishPayload(agent, 'xlink-openai-chatgpt'), () => 'pass');
  assert.equal(result, 'pass');
  assert.deepEqual(agent.selected, [{ provider: 'opencode-go', model: 'kimi-k2', reasoningEffort: 'high' }]);
  assert.deepEqual(relayBodies[0], {
    instance: 'dsh/default',
    current: 'chatgpt',
    visited: [],
  });
  assert.equal(logs.length, 0);
  assert.equal(infoLogs.length, 1);
  assert.match(infoLogs[0], /^account-switch: 接力 chatgpt → opencode/);
  assert.match(infoLogs[0], /opencode-go\/kimi-k2/);
  assert.match(infoLogs[0], /档位 high/);
  assert.match(infoLogs[0], /原因 no-other-account/);

  const second = await finish(
    relayFinishPayload(agent, 'opencode-go', { turn: 2, code: 'RATE_LIMIT' }),
    () => 'pass',
  );
  assert.equal(second, 'pass');
  assert.equal(relayBodies.length, 2);
  assert.equal(relayBodies[1].current, 'opencode');
  assert.deepEqual([...relayBodies[1].visited].sort(), ['chatgpt', 'opencode']);
  assert.equal(agent.selected.length, 1, '未拿到下一个目标时不能改模型');
  assert.deepEqual(logs, ['account-switch: opencode-go 限额事件未切换：no-other-account']);
});

test('接力记账只在 model.select 成功后确认：抛错或用户中途改模型都不写历史', async () => {
  const confirms = [];
  const catalog = catalogLlm({
    'opencode-go': [{ id: 'kimi-k2', name: 'Kimi K2', efforts: [{ id: 'high', name: '高' }] }],
  });
  let onCatalogCheck = null;
  const originalInCatalog = catalog.isModelInCatalog;
  catalog.isModelInCatalog = async (route, id) => {
    if (onCatalogCheck) {
      const hook = onCatalogCheck;
      onCatalogCheck = null;
      hook();
    }
    return originalInCatalog(route, id);
  };
  const { listeners } = makeHarness({
    creds: writableOpenCodeCreds().creds,
    llm: catalog,
    bridgeHandler: (url, body) => {
      if (url.endsWith('/quotaHit')) return { retry: false, reason: 'no-other-account' };
      if (url.endsWith('/relayConfirm')) { confirms.push(body); return { reason: 'ok' }; }
      if (url.endsWith('/relay')) {
        return {
          reason: 'ok',
          next: { provider: 'opencode', route: 'opencode-go', model: 'kimi-k2', reasoningEffort: 'high' },
        };
      }
      return { ok: true };
    },
  });
  const finish = listeners.get('agent/request-finish');
  const agent = fakeAgent();
  await finish(relayFinishPayload(agent, 'xlink-openai-chatgpt'), () => 'pass');
  assert.deepEqual(confirms, [{ instance: 'dsh/default', from: 'chatgpt', to: 'opencode' }]);

  confirms.length = 0;
  const failing = fakeAgent();
  failing.model.select = () => { throw new Error('select failed'); };
  await finish(relayFinishPayload(failing, 'xlink-openai-chatgpt', { turn: 2 }), () => 'pass');
  assert.deepEqual(failing.selected, [], 'select 抛错不得改模型');
  assert.equal(confirms.length, 0, 'select 抛错不得确认记账');

  confirms.length = 0;
  const racing = fakeAgent({ provider: 'xlink-openai-chatgpt', model: 'gpt-5' });
  onCatalogCheck = () => racing.setCurrent({ provider: 'opencode-go', model: 'manual-pick', reasoningEffort: 'high' });
  await finish(relayFinishPayload(racing, 'xlink-openai-chatgpt', { turn: 3 }), () => 'pass');
  assert.deepEqual(racing.selected, [], '用户中途改模型后不得再接力');
  assert.equal(confirms.length, 0, '用户中途改模型不得确认记账');
});

test('接力目录校验失败跳过厂商并 warn，不静默降级档位', async () => {
  const relayBodies = [];
  let relayReplies = [];
  const { listeners, logs, infoLogs } = makeHarness({
    creds: writableOpenCodeCreds().creds,
    llm: catalogLlm({
      'opencode-go': [{ id: 'kimi-k2', name: 'Kimi K2', efforts: [{ id: 'high', name: '高' }] }],
      'minimax-cn': [{ id: 'm2', name: 'M2', efforts: [{ id: 'high', name: '高' }] }],
    }),
    bridgeHandler: (url, body) => {
      if (url.endsWith('/quotaHit')) return { retry: false, reason: 'no-other-account' };
      if (url.endsWith('/relay')) {
        relayBodies.push(body);
        return relayReplies.shift() ?? { reason: 'no-target' };
      }
      return { ok: true };
    },
  });
  const finish = listeners.get('agent/request-finish');

  relayReplies = [
    { reason: 'ok', next: { provider: 'opencode', route: 'opencode-go', model: 'missing-model' } },
    { reason: 'ok', next: { provider: 'minimaxCn', route: 'minimax-cn', model: 'm2', reasoningEffort: 'high' } },
  ];
  const agent = fakeAgent();
  const result = await finish(relayFinishPayload(agent, 'xlink-openai-chatgpt'), () => 'pass');
  assert.equal(result, 'pass');
  assert.deepEqual(agent.selected, [{ provider: 'minimax-cn', model: 'm2', reasoningEffort: 'high' }]);
  assert.equal(relayBodies.length, 2);
  assert.deepEqual(relayBodies[1].visited, ['opencode']);
  assert.ok(
    logs.some((line) => /^account-switch: 跳过接力目标 opencode：模型不在目录中/.test(line)),
    logs.join('\n'),
  );
  assert.equal(infoLogs.length, 1);
  assert.match(infoLogs[0], /接力 chatgpt → minimax_cn/);

  relayReplies = [
    { reason: 'ok', next: { provider: 'opencode', route: 'opencode-go', model: 'kimi-k2', reasoningEffort: 'ultra' } },
    { reason: 'ok', next: { provider: 'minimaxCn', route: 'minimax-cn', model: 'm2', reasoningEffort: 'ultra' } },
    { reason: 'ok', next: { provider: 'minimaxCn', route: 'minimax-cn', model: 'm2', reasoningEffort: 'ultra' } },
  ];
  const badEffort = fakeAgent();
  const failed = await finish(relayFinishPayload(badEffort, 'xlink-openai-chatgpt', { turn: 2 }), () => 'pass');
  assert.equal(failed, 'pass');
  assert.deepEqual(badEffort.selected, [], '档位失效时不能落回默认档位');
  const warnings = logs.filter((line) => line.startsWith('account-switch: 跳过接力目标'));
  assert.ok(warnings.some((line) => /opencode：档位 ultra 不在模型目录中/.test(line)));
  assert.ok(warnings.some((line) => /minimax_cn：档位 ultra 不在模型目录中/.test(line)));
  assert.ok(logs.includes('account-switch: xlink-openai-chatgpt 限额事件未切换：no-other-account'));
});

test('接力被禁用、无目标或桥不可达时 fail-open，保留原错误与原日志', async () => {
  for (const [quotaReason, relayReply, expectRelayCalls] of [
    ['disabled', { reason: 'relay-disabled' }, 1],
    ['no-other-account', { reason: 'no-target' }, 1],
    ['all-cooling-down', null, 1],
    ['credential-conflict', { reason: 'ok', next: { provider: 'opencode', route: 'opencode-go', model: 'kimi-k2' } }, 0],
    ['switch-failed', { reason: 'ok' }, 0],
  ]) {
    const relayBodies = [];
    const { listeners, logs, infoLogs } = makeHarness({
      creds: writableOpenCodeCreds().creds,
      llm: catalogLlm({ 'opencode-go': [{ id: 'kimi-k2', name: 'Kimi', efforts: [] }] }),
      bridgeHandler: (url, body) => {
        if (url.endsWith('/quotaHit')) return { retry: false, reason: quotaReason };
        if (url.endsWith('/relay')) {
          relayBodies.push(body);
          if (relayReply === null) throw new Error('bridge down');
          return relayReply;
        }
        return { ok: true };
      },
    });
    const agent = fakeAgent();
    const result = await listeners.get('agent/request-finish')(
      relayFinishPayload(agent, 'xlink-openai-chatgpt'),
      () => 'pass',
    );
    assert.equal(result, 'pass', quotaReason);
    assert.deepEqual(agent.selected, [], quotaReason);
    assert.equal(relayBodies.length, expectRelayCalls, quotaReason);
    assert.deepEqual(logs, [`account-switch: xlink-openai-chatgpt 限额事件未切换：${quotaReason}`], quotaReason);
    assert.equal(infoLogs.length, 0, quotaReason);
  }
});

test('P2：idle 后只发一条独立接力提示，不重放已入历史的用户消息，不提前复位', async () => {
  const firstUser = { id: 'u1', role: 'user', source: { kind: 'user' }, content: [{ type: 'text', text: '继续' }] };
  const secondUser = { id: 'u2', role: 'user', source: { kind: 'user' }, content: [{ type: 'text', text: '后面的消息' }] };
  const relayBodies = [];
  const resetBodies = [];
  const { listeners } = makeHarness({
    creds: writableOpenCodeCreds().creds,
    llm: catalogLlm({
      'opencode-go': [{ id: 'kimi-k2', name: 'Kimi', efforts: [{ id: 'high', name: '高' }] }],
      'xlink-openai-chatgpt': [{ id: 'gpt-5', name: 'GPT-5', efforts: [{ id: 'high', name: '高' }] }],
    }),
    bridgeHandler: (url, body) => {
      if (url.endsWith('/quotaHit')) return { retry: false, reason: 'no-other-account' };
      if (url.endsWith('/relay')) {
        if (body.reset) {
          resetBodies.push(body);
          return {
            reason: 'ok',
            next: { provider: 'chatgpt', route: 'xlink-openai-chatgpt', model: 'gpt-5', reasoningEffort: 'high' },
          };
        }
        relayBodies.push(body);
        return {
          reason: 'ok',
          next: { provider: 'opencode', route: 'opencode-go', model: 'kimi-k2', reasoningEffort: 'high' },
        };
      }
      return { ok: true };
    },
  });
  const agent = fakeAgent();
  await listeners.get('agent/pre-step')({
    agent,
    turn: 1,
    step: 1,
    messages: [
      { id: 's1', role: 'system', source: { kind: 'system-prompt' } },
      firstUser,
      secondUser,
    ],
    modelSelection: { provider: 'xlink-openai-chatgpt' },
  }, async () => 'ok');
  const finishResult = await listeners.get('agent/request-finish')(
    relayFinishPayload(agent, 'xlink-openai-chatgpt'),
    () => 'pass',
  );
  assert.equal(finishResult, 'pass');
  assert.deepEqual(agent.selected, [{ provider: 'opencode-go', model: 'kimi-k2', reasoningEffort: 'high' }]);

  listeners.get('agent/error')({
    agent,
    turn: 1,
    step: 1,
    error: { failure: { code: 'QUOTA' } },
  });
  agent.status = 'idle';
  listeners.get('agent/status')({ agent, status: 'idle' });
  assert.equal(agent.sent.length, 0, '必须等本轮驱动落定后才投递');
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(agent.sent.length, 1);
  const continuation = agent.sent[0].message;
  assert.notEqual(continuation.id, firstUser.id);
  assert.equal(continuation.role, 'user');
  assert.equal(continuation.source.kind, 'xlink-account-relay');
  assert.match(continuation.content[0].text, /不要重复/);
  assert.deepEqual(firstUser.content, [{ type: 'text', text: '继续' }]);
  assert.equal(agent.sent[0].target, 'next-turn');
  assert.equal(agent.sent[0].wakeup, true);
  assert.equal(resetBodies.length, 0, '重投任务不得触发环首复位');
  assert.equal(agent.selected.length, 1);
  assert.equal(relayBodies.length, 1);

  // 非额度错误不重投，走任务结束复位
  const otherAgent = fakeAgent();
  await listeners.get('agent/pre-step')({
    agent: otherAgent,
    turn: 1,
    step: 1,
    messages: [firstUser],
    modelSelection: { provider: 'xlink-openai-chatgpt' },
  }, async () => 'ok');
  await listeners.get('agent/request-finish')(relayFinishPayload(otherAgent, 'xlink-openai-chatgpt'), () => 'pass');
  listeners.get('agent/error')({ agent: otherAgent, turn: 1, step: 1, error: { code: 'SERVER' } });
  otherAgent.status = 'idle';
  listeners.get('agent/status')({ agent: otherAgent, status: 'idle' });
  await new Promise((resolve) => setImmediate(resolve));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(otherAgent.sent.length, 0, '非额度错误不能自动继续');
  assert.equal(resetBodies.length, 1, '任务结束后回到环首');
  assert.deepEqual(otherAgent.selected.at(-1), {
    provider: 'xlink-openai-chatgpt',
    model: 'gpt-5',
    reasoningEffort: 'high',
  });
});

test('任务结束 idle 且选择仍是 relaySet 时 reset 回环首；无目标清空状态保持当前选择', async () => {
  const resetBodies = [];
  let resetReply = {
    reason: 'ok',
    next: { provider: 'chatgpt', route: 'xlink-openai-chatgpt', model: 'gpt-5', reasoningEffort: 'high' },
  };
  const { listeners, infoLogs } = makeHarness({
    creds: writableOpenCodeCreds().creds,
    llm: catalogLlm({
      'opencode-go': [{ id: 'kimi-k2', name: 'Kimi', efforts: [{ id: 'high', name: '高' }] }],
      'xlink-openai-chatgpt': [{ id: 'gpt-5', name: 'GPT-5', efforts: [{ id: 'high', name: '高' }] }],
    }),
    bridgeHandler: (url, body) => {
      if (url.endsWith('/quotaHit')) return { retry: false, reason: 'no-other-account' };
      if (url.endsWith('/relay')) {
        if (body.reset) {
          resetBodies.push(body);
          return resetReply;
        }
        return {
          reason: 'ok',
          next: { provider: 'opencode', route: 'opencode-go', model: 'kimi-k2', reasoningEffort: 'high' },
        };
      }
      return { ok: true };
    },
  });
  const finish = listeners.get('agent/request-finish');
  const status = listeners.get('agent/status');

  const agent = fakeAgent();
  await finish(relayFinishPayload(agent, 'xlink-openai-chatgpt'), () => 'pass');
  agent.status = 'idle';
  status({ agent, status: 'idle' });
  await new Promise((resolve) => setImmediate(resolve));
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(resetBodies, [{ instance: 'dsh/default', current: 'opencode', visited: [], reset: true }]);
  assert.deepEqual(agent.selected.at(-1), {
    provider: 'xlink-openai-chatgpt',
    model: 'gpt-5',
    reasoningEffort: 'high',
  });
  assert.ok(infoLogs.some((line) => /^account-switch: 任务结束复位 opencode → chatgpt/.test(line)));
  status({ agent, status: 'idle' });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(resetBodies.length, 1, '状态清空后不应重复复位');

  resetReply = { reason: 'no-target' };
  const noHead = fakeAgent();
  await finish(relayFinishPayload(noHead, 'xlink-openai-chatgpt'), () => 'pass');
  const selectedBefore = noHead.selected.at(-1);
  noHead.status = 'idle';
  status({ agent: noHead, status: 'idle' });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(resetBodies.length, 2);
  assert.deepEqual(noHead.selected.at(-1), selectedBefore, '无可用 head 时不改模型');
  status({ agent: noHead, status: 'idle' });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(resetBodies.length, 2, '无可用 head 后也应清空接力状态');
});

test('idle 时用户已手动改模型不复位；reset 选中前复查状态与选择', async () => {
  const resetBodies = [];
  let gate = null;
  const { listeners } = makeHarness({
    creds: writableOpenCodeCreds().creds,
    llm: catalogLlm({
      'opencode-go': [{ id: 'kimi-k2', name: 'Kimi', efforts: [{ id: 'high', name: '高' }] }],
      'xlink-openai-chatgpt': [{ id: 'gpt-5', name: 'GPT-5', efforts: [{ id: 'high', name: '高' }] }],
    }),
    bridgeHandler: async (url, body) => {
      if (url.endsWith('/quotaHit')) return { retry: false, reason: 'no-other-account' };
      if (url.endsWith('/relay')) {
        if (body.reset) {
          resetBodies.push(body);
          if (gate) await gate;
          return {
            reason: 'ok',
            next: { provider: 'chatgpt', route: 'xlink-openai-chatgpt', model: 'gpt-5', reasoningEffort: 'high' },
          };
        }
        return {
          reason: 'ok',
          next: { provider: 'opencode', route: 'opencode-go', model: 'kimi-k2', reasoningEffort: 'high' },
        };
      }
      return { ok: true };
    },
  });
  const finish = listeners.get('agent/request-finish');
  const status = listeners.get('agent/status');

  const manual = fakeAgent();
  await finish(relayFinishPayload(manual, 'xlink-openai-chatgpt'), () => 'pass');
  manual.setCurrent({ provider: 'opencode-go', model: 'manual-model' });
  manual.status = 'idle';
  status({ agent: manual, status: 'idle' });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(resetBodies.length, 0, '用户手动改模型后不复位');
  assert.equal(manual.selected.length, 1);
  status({ agent: manual, status: 'idle' });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(resetBodies.length, 0, '手动改模型后接力状态应清空');

  const during = fakeAgent();
  await finish(relayFinishPayload(during, 'xlink-openai-chatgpt'), () => 'pass');
  let release;
  gate = new Promise((resolve) => { release = resolve; });
  during.status = 'idle';
  status({ agent: during, status: 'idle' });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(resetBodies.length, 1);
  during.setCurrent({ provider: 'opencode-go', model: 'manual-during-reset' });
  release();
  await new Promise((resolve) => setImmediate(resolve));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(during.selected.length, 1, 'reset 返回后选择已变，不得切回');
  gate = null;
});

test('reset 目标目录失效时带 visited 跳过失效厂商再回头', async () => {
  const resetBodies = [];
  const { listeners, logs, infoLogs } = makeHarness({
    creds: writableOpenCodeCreds().creds,
    llm: catalogLlm({
      'opencode-go': [{ id: 'kimi-k2', name: 'Kimi', efforts: [{ id: 'high', name: '高' }] }],
      'minimax-cn': [{ id: 'm2', name: 'M2' }],
      'xlink-openai-chatgpt': [],
    }),
    bridgeHandler: (url, body) => {
      if (url.endsWith('/quotaHit')) return { retry: false, reason: 'no-other-account' };
      if (url.endsWith('/relay')) {
        if (body.reset) {
          resetBodies.push(body);
          if (resetBodies.length === 1) {
            return { reason: 'ok', next: { provider: 'chatgpt', route: 'xlink-openai-chatgpt', model: 'gpt-5' } };
          }
          return { reason: 'ok', next: { provider: 'minimaxCn', route: 'minimax-cn', model: 'm2' } };
        }
        return {
          reason: 'ok',
          next: { provider: 'opencode', route: 'opencode-go', model: 'kimi-k2', reasoningEffort: 'high' },
        };
      }
      return { ok: true };
    },
  });
  const agent = fakeAgent();
  await listeners.get('agent/request-finish')(relayFinishPayload(agent, 'xlink-openai-chatgpt'), () => 'pass');
  agent.status = 'idle';
  listeners.get('agent/status')({ agent, status: 'idle' });
  await new Promise((resolve) => setImmediate(resolve));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(resetBodies.length, 2);
  assert.deepEqual(resetBodies[0], { instance: 'dsh/default', current: 'opencode', visited: [], reset: true });
  assert.deepEqual(resetBodies[1], {
    instance: 'dsh/default',
    current: 'opencode',
    visited: ['chatgpt'],
    reset: true,
  });
  assert.deepEqual(agent.selected.at(-1), { provider: 'minimax-cn', model: 'm2' });
  assert.ok(logs.some((line) => /^account-switch: 跳过复位目标 chatgpt：模型不在目录中/.test(line)));
  assert.ok(infoLogs.some((line) => /任务结束复位 opencode → minimax_cn/.test(line)));
});

test('多 agent 与并发 turn 状态隔离：visited 独立、pendingResend 按 turn 校验', async () => {
  const relayBodies = [];
  const { listeners } = makeHarness({
    creds: writableOpenCodeCreds().creds,
    llm: catalogLlm({
      'opencode-go': [{ id: 'kimi-k2', name: 'Kimi', efforts: [{ id: 'high', name: '高' }] }],
      'minimax-cn': [{ id: 'm2', name: 'M2' }],
    }),
    bridgeHandler: (url, body) => {
      if (url.endsWith('/quotaHit')) return { retry: false, reason: 'no-other-account' };
      if (url.endsWith('/relay')) {
        relayBodies.push(body);
        if (body.current === 'chatgpt') {
          return {
            reason: 'ok',
            next: { provider: 'opencode', route: 'opencode-go', model: 'kimi-k2', reasoningEffort: 'high' },
          };
        }
        return { reason: 'all-visited' };
      }
      return { ok: true };
    },
  });
  const finish = listeners.get('agent/request-finish');
  const preStep = listeners.get('agent/pre-step');
  const status = listeners.get('agent/status');
  const error = listeners.get('agent/error');

  const agentA = fakeAgent();
  const agentB = fakeAgent();
  await finish(relayFinishPayload(agentA, 'xlink-openai-chatgpt'), () => 'pass');
  await finish(relayFinishPayload(agentB, 'xlink-openai-chatgpt'), () => 'pass');
  assert.deepEqual(relayBodies[0].visited, []);
  assert.deepEqual(relayBodies[1].visited, [], '不同 agent 的 visited 互不影响');
  assert.deepEqual(agentB.selected, [{ provider: 'opencode-go', model: 'kimi-k2', reasoningEffort: 'high' }]);
  await finish(relayFinishPayload(agentA, 'opencode-go', { turn: 2 }), () => 'pass');
  assert.deepEqual([...relayBodies[2].visited].sort(), ['chatgpt', 'opencode']);
  assert.equal(relayBodies.length, 3);

  const msg1 = { id: 'm1', role: 'user', source: { kind: 'user' } };
  const msg2 = { id: 'm2', role: 'user', source: { kind: 'user' } };
  const multi = fakeAgent();
  await preStep({
    agent: multi,
    turn: 1,
    step: 1,
    messages: [msg1],
    modelSelection: { provider: 'xlink-openai-chatgpt' },
  }, async () => 'ok');
  await preStep({
    agent: multi,
    turn: 2,
    step: 1,
    messages: [msg2],
    modelSelection: { provider: 'xlink-openai-chatgpt' },
  }, async () => 'ok');
  await finish(relayFinishPayload(multi, 'xlink-openai-chatgpt', { turn: 1 }), () => 'pass');
  error({ agent: multi, turn: 2, step: 1, error: { failure: { code: 'QUOTA' } } });
  error({ agent: multi, turn: 1, step: 1, error: { failure: { code: 'QUOTA' } } });
  multi.status = 'idle';
  status({ agent: multi, status: 'idle' });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(multi.sent.length, 1);
  assert.equal(multi.sent[0].message.source.kind, 'xlink-account-relay');
  assert.equal(multi.sent[0].target, 'next-turn');
  assert.equal(multi.sent[0].wakeup, true);
});

test('quotaHit 带 state-save-failed 错误时不接力', async () => {
  const relayBodies = [];
  const { listeners, logs } = makeHarness({
    creds: writableOpenCodeCreds().creds,
    llm: catalogLlm({ 'opencode-go': [{ id: 'kimi-k2', name: 'Kimi', efforts: [] }] }),
    bridgeHandler: (url, body) => {
      if (url.endsWith('/quotaHit')) {
        return { retry: false, reason: 'all-paused', error: 'state-save-failed' };
      }
      if (url.endsWith('/relay')) {
        relayBodies.push(body);
        return { reason: 'ok', next: { provider: 'opencode', route: 'opencode-go', model: 'kimi-k2' } };
      }
      return { ok: true };
    },
  });
  const agent = fakeAgent();
  const result = await listeners.get('agent/request-finish')(
    relayFinishPayload(agent, 'xlink-openai-chatgpt'),
    () => 'pass',
  );
  assert.equal(result, 'pass');
  assert.equal(relayBodies.length, 0);
  assert.deepEqual(agent.selected, []);
  assert.ok(logs.includes('account-switch: xlink-openai-chatgpt 限额事件未切换：all-paused（state-save-failed）'));
});

test('模型有档位列表但目标未带档位时跳过并 warn，不回落默认档位', async () => {
  const { listeners, logs } = makeHarness({
    creds: writableOpenCodeCreds().creds,
    llm: catalogLlm({ 'opencode-go': [{ id: 'kimi-k2', name: 'Kimi', efforts: [{ id: 'high', name: '高' }] }] }),
    bridgeHandler: (url) => {
      if (url.endsWith('/quotaHit')) return { retry: false, reason: 'no-other-account' };
      if (url.endsWith('/relay')) {
        return { reason: 'ok', next: { provider: 'opencode', route: 'opencode-go', model: 'kimi-k2' } };
      }
      return { ok: true };
    },
  });
  const agent = fakeAgent();
  const result = await listeners.get('agent/request-finish')(
    relayFinishPayload(agent, 'xlink-openai-chatgpt'),
    () => 'pass',
  );
  assert.equal(result, 'pass');
  assert.deepEqual(agent.selected, []);
  assert.ok(logs.some((line) => /^account-switch: 跳过接力目标 opencode：模型需要选择思考档位/.test(line)));
  assert.ok(logs.includes('account-switch: xlink-openai-chatgpt 限额事件未切换：no-other-account'));
});

test('桥返回 skipped 时把未配置厂商写进内核日志', async () => {
  const { listeners, logs, infoLogs } = makeHarness({
    creds: writableOpenCodeCreds().creds,
    llm: catalogLlm({ 'opencode-go': [{ id: 'kimi-k2', name: 'Kimi', efforts: [{ id: 'high', name: '高' }] }] }),
    bridgeHandler: (url) => {
      if (url.endsWith('/quotaHit')) return { retry: false, reason: 'no-other-account' };
      if (url.endsWith('/relay')) {
        return {
          reason: 'ok',
          skipped: ['minimaxCn'],
          next: { provider: 'opencode', route: 'opencode-go', model: 'kimi-k2', reasoningEffort: 'high' },
        };
      }
      return { ok: true };
    },
  });
  const agent = fakeAgent();
  const result = await listeners.get('agent/request-finish')(
    relayFinishPayload(agent, 'xlink-openai-chatgpt'),
    () => 'pass',
  );
  assert.equal(result, 'pass');
  assert.deepEqual(agent.selected, [{ provider: 'opencode-go', model: 'kimi-k2', reasoningEffort: 'high' }]);
  assert.ok(logs.includes('account-switch: 跳过接力目标 minimax_cn：未配置接力模型'));
  assert.equal(infoLogs.length, 1);
});

test('额度错误返回前用户手动改档位，不接力也不复位', async () => {
  const start = { provider: 'xlink-openai-chatgpt', model: 'gpt-5', reasoningEffort: 'high' };
  const agent = fakeAgent(start);
  const { listeners, requests } = makeHarness({
    llm: catalogLlm({}),
    bridgeHandler: (url) => url.endsWith('/quotaHit') ? { retry: false, reason: 'no-other-account' } : { ok: true },
  });
  await listeners.get('agent/pre-step')({
    agent, turn: 1, step: 1, messages: [{ source: { kind: 'user' } }], modelSelection: start,
  }, async () => 'ok');
  agent.setCurrent({ ...start, reasoningEffort: 'max' });
  await listeners.get('agent/request-finish')(relayFinishPayload(agent, start.provider), () => 'pass');
  assert.ok(requests.some(({ url }) => url.endsWith('/quotaHit')));
  assert.ok(!requests.some(({ url }) => url.endsWith('/relay')));
  assert.equal(agent.model.current().reasoningEffort, 'max');
});

test('首次接力等待期间用户手动改模型时不覆盖', async () => {
  let releaseRelay;
  let relayRequested;
  const gate = new Promise((resolve) => { releaseRelay = resolve; });
  const requested = new Promise((resolve) => { relayRequested = resolve; });
  const { listeners, infoLogs } = makeHarness({
    creds: writableOpenCodeCreds().creds,
    llm: catalogLlm({ 'opencode-go': [{ id: 'kimi-k2', name: 'Kimi', efforts: [{ id: 'high', name: '高' }] }] }),
    bridgeHandler: async (url) => {
      if (url.endsWith('/quotaHit')) return { retry: false, reason: 'no-other-account' };
      if (url.endsWith('/relay')) {
        relayRequested();
        await gate;
        return { reason: 'ok', next: { provider: 'opencode', route: 'opencode-go', model: 'kimi-k2', reasoningEffort: 'high' } };
      }
      return { ok: true };
    },
  });
  const agent = fakeAgent({ provider: 'xlink-openai-chatgpt', model: 'gpt-5' });
  const pending = listeners.get('agent/request-finish')(
    relayFinishPayload(agent, 'xlink-openai-chatgpt'),
    () => 'pass',
  );
  await requested;
  agent.setCurrent({ provider: 'minimax-cn', model: 'manual-model' });
  releaseRelay();
  const result = await pending;
  assert.equal(result, 'pass');
  assert.deepEqual(agent.selected, []);
  assert.equal(infoLogs.length, 0);
});

test('自动续跑的新 turn 保留 visited', async () => {
  const relayBodies = [];
  const { listeners } = makeHarness({
    creds: writableOpenCodeCreds().creds,
    llm: catalogLlm({ 'opencode-go': [{ id: 'kimi-k2', name: 'Kimi', efforts: [{ id: 'high', name: '高' }] }] }),
    bridgeHandler: (url, body) => {
      if (url.endsWith('/quotaHit')) return { retry: false, reason: 'no-other-account' };
      if (url.endsWith('/relay')) {
        relayBodies.push(body);
        if (body.current === 'chatgpt') {
          return { reason: 'ok', next: { provider: 'opencode', route: 'opencode-go', model: 'kimi-k2', reasoningEffort: 'high' } };
        }
        return { reason: 'all-visited' };
      }
      return { ok: true };
    },
  });
  const agent = fakeAgent();
  const msg = { id: 'u1', role: 'user', source: { kind: 'user' } };
  const preStep = listeners.get('agent/pre-step');
  await preStep({
    agent, turn: 1, step: 1, messages: [msg], modelSelection: { provider: 'xlink-openai-chatgpt' },
  }, async () => 'ok');
  await listeners.get('agent/request-finish')(relayFinishPayload(agent, 'xlink-openai-chatgpt'), () => 'pass');
  listeners.get('agent/error')({ agent, turn: 1, step: 1, error: { failure: { code: 'QUOTA' } } });
  agent.status = 'idle';
  listeners.get('agent/status')({ agent, status: 'idle' });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(agent.sent.length, 1);
  agent.status = 'running';
  await preStep({
    agent, turn: 2, step: 1, messages: [structuredClone(agent.sent[0].message)], modelSelection: { provider: 'opencode-go' },
  }, async () => 'ok');
  await listeners.get('agent/request-finish')(relayFinishPayload(agent, 'opencode-go', { turn: 2 }), () => 'pass');
  assert.equal(relayBodies.length, 2);
  assert.deepEqual([...relayBodies[1].visited].sort(), ['chatgpt', 'opencode']);
});

test('复位在途时新任务开始：不抢改模型，新任务 visited 清空', async () => {
  let releaseReset;
  let resetRequested;
  const gate = new Promise((resolve) => { releaseReset = resolve; });
  const requested = new Promise((resolve) => { resetRequested = resolve; });
  const relayBodies = [];
  const { listeners } = makeHarness({
    creds: writableOpenCodeCreds().creds,
    llm: catalogLlm({
      'opencode-go': [{ id: 'kimi-k2', name: 'Kimi', efforts: [{ id: 'high', name: '高' }] }],
      'minimax-cn': [{ id: 'm2', name: 'M2' }],
      'xlink-openai-chatgpt': [{ id: 'gpt-5', name: 'GPT-5' }],
    }),
    bridgeHandler: async (url, body) => {
      if (url.endsWith('/quotaHit')) return { retry: false, reason: 'no-other-account' };
      if (url.endsWith('/relay')) {
        if (body.reset) {
          resetRequested();
          await gate;
          return { reason: 'ok', next: { provider: 'chatgpt', route: 'xlink-openai-chatgpt', model: 'gpt-5' } };
        }
        relayBodies.push(body);
        if (body.current === 'chatgpt') {
          return { reason: 'ok', next: { provider: 'opencode', route: 'opencode-go', model: 'kimi-k2', reasoningEffort: 'high' } };
        }
        return { reason: 'ok', next: { provider: 'minimaxCn', route: 'minimax-cn', model: 'm2' } };
      }
      return { ok: true };
    },
  });
  const agent = fakeAgent();
  const finish = listeners.get('agent/request-finish');
  const status = listeners.get('agent/status');
  await finish(relayFinishPayload(agent, 'xlink-openai-chatgpt'), () => 'pass');
  assert.equal(agent.selected.length, 1);
  agent.status = 'idle';
  status({ agent, status: 'idle' });
  await requested;
  agent.status = 'running';
  const msg = { id: 'new', role: 'user', source: { kind: 'user' } };
  await listeners.get('agent/pre-step')({
    agent, turn: 2, step: 1, messages: [msg], modelSelection: { provider: 'opencode-go' },
  }, async () => 'ok');
  releaseReset();
  await new Promise((resolve) => setImmediate(resolve));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(agent.selected.length, 1, '新任务已开始时复位不得改模型');
  await finish(relayFinishPayload(agent, 'opencode-go', { turn: 2 }), () => 'pass');
  assert.equal(relayBodies.length, 2);
  assert.deepEqual(relayBodies[1].visited, [], '新任务清空上一任务 visited');
  assert.deepEqual(agent.selected.at(-1), { provider: 'minimax-cn', model: 'm2' });
});

test('旧内核缺少目录或 agent API 时接力安全跳过，不崩且不改模型', async () => {
  const noCatalog = makeHarness({
    creds: writableOpenCodeCreds().creds,
    bridgeHandler: (url) => {
      if (url.endsWith('/quotaHit')) return { retry: false, reason: 'no-other-account' };
      if (url.endsWith('/relay')) {
        return { reason: 'ok', next: { provider: 'opencode', route: 'opencode-go', model: 'kimi-k2' } };
      }
      return { ok: true };
    },
  });
  const agent = fakeAgent();
  const result = await noCatalog.listeners.get('agent/request-finish')(
    relayFinishPayload(agent, 'xlink-openai-chatgpt'),
    () => 'pass',
  );
  assert.equal(result, 'pass');
  assert.equal(noCatalog.requests.filter((request) => request.url.endsWith('/relay')).length, 0);
  assert.deepEqual(agent.selected, []);
  assert.ok(noCatalog.logs.includes('account-switch: xlink-openai-chatgpt 限额事件未切换：no-other-account'));

  const oldAgent = { id: 'old-kernel', status: 'running' };
  const withCatalog = makeHarness({
    llm: catalogLlm({ 'opencode-go': [{ id: 'kimi-k2', name: 'Kimi' }] }),
    bridgeHandler: (url) => {
      if (url.endsWith('/quotaHit')) return { retry: false, reason: 'no-other-account' };
      if (url.endsWith('/relay')) {
        return { reason: 'ok', next: { provider: 'opencode', route: 'opencode-go', model: 'kimi-k2' } };
      }
      return { ok: true };
    },
  });
  await withCatalog.listeners.get('agent/pre-step')({
    agent: oldAgent,
    turn: 1,
    step: 1,
    messages: [{ id: 'm', source: { kind: 'user' } }],
    modelSelection: { provider: 'xlink-openai-chatgpt' },
  }, async () => 'ok');
  const oldResult = await withCatalog.listeners.get('agent/request-finish')(
    relayFinishPayload(oldAgent, 'xlink-openai-chatgpt'),
    () => 'pass',
  );
  assert.equal(oldResult, 'pass');
  assert.equal(withCatalog.requests.filter((request) => request.url.endsWith('/relay')).length, 0);
  assert.doesNotThrow(() => withCatalog.listeners.get('agent/error')({
    agent: oldAgent,
    turn: 1,
    step: 1,
    error: { failure: { code: 'QUOTA' } },
  }));
  assert.doesNotThrow(() => withCatalog.listeners.get('agent/status')({ agent: oldAgent, status: 'idle' }));
  assert.doesNotThrow(() => withCatalog.listeners.get('agent/status')({}));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(withCatalog.requests.filter((request) => request.url.endsWith('/relay')).length, 0);
});
